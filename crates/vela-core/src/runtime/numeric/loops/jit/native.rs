//! Shared machine code is keyed by instructions and proven numeric domains.
//! Actual values, VM identities and source positions stay out of the key.
use super::{Frame, Instruction, Operation, HOT};
use crate::ir::Op as Operator;
use dynasmrt::{cache_control, mmap::MutableBuffer, ExecutableBuffer};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

#[cfg(target_arch = "aarch64")]
mod arm64;
#[cfg(target_arch = "aarch64")]
use arm64 as isa;
#[cfg(target_arch = "x86_64")]
mod x64;
#[cfg(target_arch = "x86_64")]
use x64 as isa;

type Entry = unsafe extern "C" fn(*mut f64, u32);
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct Step {
    op: Instruction,
    unsigned_mod: bool,
    coalesce: bool,
}
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct Plan(Vec<Step>);

fn unsigned(x: f64) -> Option<u32> {
    (x.is_sign_positive() && x <= u32::MAX as f64 && x.fract() == 0.).then_some(x as u32)
}

// Only pure, fixed-cost operations are allowed in a native block. Reuse the
// interpreter's actual instructions instead of maintaining a second bytecode.
fn operands(op: Instruction) -> Option<(u8, [u8; 3])> {
    use Instruction::*;
    use Operator::{Eq, Ge, Gt, Le, Lt, Ne};
    match op {
        Add(d, x, y)
        | Sub(d, x, y)
        | Mul(d, x, y)
        | Div(d, x, y)
        | Rem(d, x, y)
        | Binary(Eq | Ne | Lt | Le | Gt | Ge, d, x, y) => Some((d, [x, y, y])),
        Neg(d, x) | Copy(d, x) => Some((d, [x; 3])),
        Select(d, t, x, y) => Some((d, [t, x, y])),
        _ => None,
    }
}

impl Plan {
    fn new(code: &[Instruction], values: &[f64; 256], count: usize) -> Option<Self> {
        use Instruction::*;
        let mut invariant = [true; 256];
        invariant[0] = false;
        let mut steps = Vec::with_capacity(code.len());
        for &op in code {
            let (d, _) = operands(op)?;
            if d == 0 {
                return None;
            }
            invariant[d as usize] = false;
            steps.push(Step {
                op,
                unsigned_mod: false,
                coalesce: false,
            });
        }

        // Parallel feedback copies may arrive in different orders. Never
        // reorder sequential copies, in particular snapshots used by swaps.
        if let Some(start) = steps.iter().position(|s| matches!(s.op, Copy(..))) {
            let copies = &mut steps[start..];
            let mut dst = [false; 256];
            if copies.iter().all(
                |s| matches!(s.op, Copy(d, _) if !std::mem::replace(&mut dst[d as usize], true)),
            ) && copies
                .iter()
                .all(|s| matches!(s.op, Copy(_, x) if !dst[x as usize]))
            {
                copies.sort_unstable_by_key(|s| operands(s.op).unwrap().0);
                #[cfg(target_arch = "aarch64")]
                for step in copies {
                    let Copy(d, x) = step.op else { unreachable!() };
                    // The first interpreted iteration has usually already
                    // synchronized these slots. Only alias if the last read
                    // of d precedes the first write to x in every trip.
                    let mut written = false;
                    step.coalesce = x != 0
                        && values[d as usize].is_finite()
                        && values[d as usize].to_bits() == values[x as usize].to_bits()
                        && code[..start].iter().all(|&op| {
                            let (out, args) = operands(op).unwrap();
                            let safe = out != d && (!written || !args.contains(&d));
                            written |= out == x;
                            safe
                        });
                }
            }
        }
        if steps.iter().any(|s| matches!(s.op, Rem(..))) {
            // Nothing is assumed about loop-carried variables at the top of
            // each iteration. Only values derived here are eligible for u32.
            let mut bounds = [None; 256];
            bounds[0] =
                unsigned(values[0]).and_then(|lo| lo.checked_add(u32::try_from(count).ok()?));
            for s in &mut steps {
                let (d, [x, y, _]) = operands(s.op)?;
                let value = |i: u8| {
                    let i = i as usize;
                    if invariant[i] {
                        unsigned(values[i])
                    } else {
                        bounds[i]
                    }
                };
                let a = value(x);
                let b = value(y);
                bounds[d as usize] = match s.op {
                    Add(..) => a.zip(b).and_then(|(a, b)| a.checked_add(b)),
                    Mul(..) => a.zip(b).and_then(|(a, b)| a.checked_mul(b)),
                    Rem(..) if invariant[y as usize] && a.is_some() && b.is_some_and(|n| n > 0) => {
                        s.unsigned_mod = true;
                        b.map(|n| n - 1)
                    }
                    Copy(..) => a,
                    Binary(..) => Some(1),
                    _ => None,
                };
            }
        }
        Some(Self(steps))
    }
}

// Prioritize values fed back across iterations. A spilled source introduces
// a store/load dependency on the critical path of every iteration.
struct Registers {
    physical: [Option<u8>; 256],
    live: Vec<(u8, u8)>,
}
impl Registers {
    fn assign(plan: &Plan, mut ids: impl Iterator<Item = u8>) -> Self {
        let mut r = Self {
            physical: [None; 256],
            live: vec![],
        };
        let mut pin = |slot: u8| {
            if r.physical[slot as usize].is_none() {
                if let Some(id) = ids.next() {
                    r.physical[slot as usize] = Some(id);
                    r.live.push((slot, id));
                }
            }
        };
        pin(0);
        let mut read = [false; 256];
        for s in &plan.0 {
            for x in operands(s.op).unwrap().1 {
                read[x as usize] = true;
            }
            if let Instruction::Copy(_, x) = s.op {
                pin(x);
            }
        }
        for s in &plan.0 {
            let d = operands(s.op).unwrap().0;
            if read[d as usize] {
                pin(d);
            }
        }
        for s in &plan.0 {
            pin(operands(s.op).unwrap().0);
        }
        r
    }
    fn get(&self, slot: u8) -> Option<u8> {
        self.physical[slot as usize]
    }
}

extern "C" fn remainder(x: f64, y: f64) -> f64 {
    x % y
}

// Map and scalar ABIs are separate variants. Both use the same bounded
// publication cache and W^X mapping lifetime.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum Key {
    Scalar(Plan),
    Map(Arc<[Operation]>),
}

extern "C" fn evaluate_column(frame: &mut Frame, op: &Operation) {
    op.execute(frame)
}

fn publish(key: &Key) -> Option<ExecutableBuffer> {
    let bytes = match key {
        Key::Scalar(tape) => isa::emit(tape)?,
        Key::Map(ops) => isa::emit_map(ops)?,
    };
    if bytes.is_empty() || bytes.len() > MAX_CODE {
        return None;
    }
    let mut page = MutableBuffer::new(bytes.len()).ok()?;
    page.set_len(bytes.len());
    page.copy_from_slice(&bytes);
    cache_control::synchronize_icache(&page);
    // No writable alias remains. A sandbox that denies RX simply uses the VM.
    page.make_exec().ok()
}

const MAX_PLANS: usize = 256;
const MAX_CODE: usize = 8192;

type Slot = Arc<OnceLock<Option<ExecutableBuffer>>>;
#[derive(Default)]
struct Record {
    work: usize,
    used: u64,
    slot: Slot,
}
#[derive(Default)]
struct Cache {
    entries: HashMap<Key, Record>,
    clock: u64,
}
impl Cache {
    fn admit(&mut self, key: &Key, work: usize) -> Option<Slot> {
        self.clock = self.clock.wrapping_add(1);
        if self.entries.len() == MAX_PLANS && !self.entries.contains_key(key) {
            // A compiling or executing VM pins its own slot. Under pressure,
            // gracefully continue in the VM if all entries are busy.
            let victim = self
                .entries
                .iter()
                .filter(|(_, r)| Arc::strong_count(&r.slot) == 1)
                .min_by_key(|(_, r)| r.used)?
                .0
                .clone();
            self.entries.remove(&victim);
        }
        let record = match self.entries.get_mut(key) {
            Some(r) => r,
            None => self.entries.entry(key.clone()).or_default(),
        };
        record.used = self.clock;
        record.work = record.work.saturating_add(work);
        (record.work >= HOT).then(|| record.slot.clone())
    }
}
static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

#[derive(Clone)]
pub(super) struct Kernel {
    _owner: Slot,
    entry: Entry,
}
impl Kernel {
    pub(super) fn prepare(&self) {
        // AArch64 requires each executing thread to synchronize its own
        // instruction pipeline after the writer published executable bytes.
        #[cfg(target_arch = "aarch64")]
        cache_control::prepare_for_execution(self._owner.get().unwrap().as_ref().unwrap());
    }
    /// Caller must preserve all input proofs for the lifetime of this batch.
    pub(super) unsafe fn run(&self, registers: &mut [f64; 256], n: u32) {
        unsafe { (self.entry)(registers.as_mut_ptr(), n) }
    }
}
// One monomorphic hint per immutable fold. Never pin a mapping just
// because an old Program is retained by an editing client. The proof is
// recomputed before every lookup, including when the tape is unchanged.
#[derive(Debug, Default)]
pub(in crate::runtime::numeric::loops) struct Site(Mutex<Option<Hint>>);

#[derive(Debug)]
struct Hint {
    key: Key,
    slot: std::sync::Weak<OnceLock<Option<ExecutableBuffer>>>,
    hits: u8,
}
impl Site {
    fn lookup(&self, key: &Key) -> Option<Slot> {
        let mut guard = self.0.lock().ok()?;
        let hint = guard.as_mut()?;
        if &hint.key != key {
            return None;
        }
        // Sample the global LRU periodically, keeping the common path
        // independent of compilations by unrelated projects.
        hint.hits += 1;
        if hint.hits >= 64 {
            hint.hits = 0;
            return None;
        }
        hint.slot.upgrade()
    }
}
#[cfg(test)]
fn select(code: &[Instruction], values: &[f64; 256], count: usize) -> Option<Kernel> {
    bind(code, values, count, None)
}
pub(super) fn bind(
    code: &[Instruction],
    values: &[f64; 256],
    count: usize,
    site: Option<&Site>,
) -> Option<Kernel> {
    if code.is_empty() || code.len() > 256 || count == 0 {
        return None;
    }
    let key = Plan::new(code, values, count)?;
    let work = count.saturating_mul(key.0.len());
    let kernel = resolve(key, work, site)?;
    kernel.prepare();
    Some(kernel)
}

pub(super) fn function(code: &[Instruction]) -> Option<Kernel> {
    if code.is_empty() || code.len() > 256 {
        return None;
    }
    // Compile only after the host has observed a hot function. NaN prevents
    // specialization on any particular register or capture value.
    resolve(Plan::new(code, &[f64::NAN; 256], 1)?, HOT, None)
}

fn mapping(key: Key, work: usize, site: Option<&Site>) -> Option<Slot> {
    let cached = site.and_then(|s| s.lookup(&key));
    let slot = match cached {
        Some(slot) => slot,
        None => {
            let slot = CACHE
                .get_or_init(Default::default)
                .lock()
                .ok()?
                .admit(&key, work)?;
            if let Some(site) = site {
                if let Ok(mut hint) = site.0.lock() {
                    *hint = Some(Hint {
                        key: key.clone(),
                        slot: Arc::downgrade(&slot),
                        hits: 0,
                    });
                }
            }
            slot
        }
    };
    // No global mutex during emission or execution. One producer per key.
    // Keep negative results in the bounded LRU too. Failed RX mappings
    // or overlarge programs must not trigger a new assembly on every frame.
    slot.get_or_init(|| publish(&key)).as_ref()?;
    Some(slot)
}

fn resolve(key: Plan, work: usize, site: Option<&Site>) -> Option<Kernel> {
    let slot = mapping(Key::Scalar(key), work, site)?;
    let code = slot.get()?.as_ref()?;

    // SAFETY: The emitter writes an ABI-conformant function with no user-provided
    // code. Publication is RW to RX, and the owning Arc pins the mapping.
    let entry =
        unsafe { std::mem::transmute::<*const u8, Entry>(code.ptr(dynasmrt::AssemblyOffset(0))) };
    Some(Kernel {
        _owner: slot,
        entry,
    })
}

type MapEntry = unsafe extern "C" fn(&mut Frame, *const Operation);
pub(super) struct Map {
    _owner: Slot,
    entry: MapEntry,
    ops: Arc<[Operation]>,
    // Preparation of an AArch64 instruction pipeline is local to this thread.
    _local: std::marker::PhantomData<*const ()>,
}
impl Map {
    pub(super) fn bind(ops: &Arc<[Operation]>, site: &Site) -> Option<Self> {
        use crate::runtime::numeric::map::{Kernel as K, REGISTERS};
        if ops.is_empty()
            || ops.len() > REGISTERS
            || !ops.iter().all(|op| {
                [op.target, op.x, op.y, op.pair.unwrap_or(0)]
                    .into_iter()
                    .all(|n| (n as usize) < REGISTERS)
                    && op
                        .op
                        .operands()
                        .is_some_and(|arity| arity == 2 || op.x == op.y)
                    && (op.pair.is_none()
                        || matches!(
                            op.op,
                            K::Math(
                                vela_stdlib::number::Function::Sin
                                    | vela_stdlib::number::Function::Cos
                            )
                        ))
            })
        {
            return None;
        }
        let slot = mapping(Key::Map(ops.clone()), HOT, Some(site))?;
        let code = slot.get()?.as_ref()?;
        #[cfg(target_arch = "aarch64")]
        cache_control::prepare_for_execution(code);
        // SAFETY: Key::Map only publishes the packed ABI. Each immediate
        // offset is derived from the checked slot and operation counts.
        let entry = unsafe {
            std::mem::transmute::<*const u8, MapEntry>(code.ptr(dynasmrt::AssemblyOffset(0)))
        };
        Some(Self {
            entry,
            _owner: slot,
            ops: ops.clone(),
            _local: std::marker::PhantomData,
        })
    }

    pub(super) fn matches(&self, ops: &Arc<[Operation]>) -> bool {
        Arc::ptr_eq(&self.ops, ops)
    }

    pub(super) fn run(&self, frame: &mut Frame) {
        // SAFETY: this binding owns both immutable mappings and the exact
        // operation descriptors. No pointers escape this synchronous call.
        unsafe { (self.entry)(frame, self.ops.as_ptr()) }
    }
}

#[cfg(test)]
mod tests;
