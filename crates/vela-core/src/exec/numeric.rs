//! Specialize hot, branch-free numeric closures. Registers keep binary64 and
//! use the same operators as the interpreter. No writes are published until
//! *all* type, index, call-depth and budget guards have succeeded.
use crate::{
    builtins::{arithmetic, math_call},
    Closure, Value, Vm,
};
use std::{
    collections::HashMap,
    rc::{Rc, Weak},
};

mod lower;

type Slot = usize;

enum Op {
    Num(f64),
    Arg(usize),
    Read(Weak<Closure>, String, Vec<Slot>),
    Neg(Slot),
    Binary(String, Slot, Slot),
    Math(String, Vec<Slot>),
    Noise(Slot, Option<Slot>),
}

struct Plan {
    ops: Vec<Op>,
    origins: Vec<(usize, usize)>,
    values: Vec<f64>,
    out: Vec<Slot>,
    vector: bool,
    writes: Vec<(String, Slot)>,
    depth: usize,
    argc: usize,
    cost: Option<(usize, usize)>,
}

impl Plan {
    fn evaluate(&mut self, args: &[Value]) -> Option<()> {
        if args.len() != self.argc {
            return None;
        }
        let r = &mut self.values;
        r.clear();
        for op in &self.ops {
            let value = match op {
                Op::Num(n) => *n,
                Op::Arg(i) => args[*i].as_num()?,
                Op::Read(owner, name, indices) => {
                    let mut value = owner.upgrade()?.env.get(name, 0).ok()?;
                    for index in indices {
                        let x = r[*index];
                        if x < 0. || x.fract() != 0. {
                            return None;
                        }
                        let Value::Array(a) = value else { return None };
                        value = a.borrow().get(x as usize)?.clone();
                    }
                    value.as_num()?
                }
                Op::Neg(a) => -r[*a],
                Op::Binary(op, a, b) => arithmetic(op, r[*a], r[*b]),
                Op::Math(name, slots) => {
                    let mut xs = [0.; 8];
                    for (x, i) in xs.iter_mut().zip(slots) {
                        *x = r[*i];
                    }
                    math_call(name, &xs[..slots.len()])
                }
                Op::Noise(n, seed) => {
                    let integer = |x: f64| {
                        (x.fract() == 0. && (0.0..9007199254740992.).contains(&x))
                            .then_some(x as u64)
                    };
                    crate::audio::noise(integer(r[*n])?, integer(seed.map_or(0., |i| r[i]))?)
                }
            };
            r.push(value);
        }
        Some(())
    }
    fn commit(&self, owner: &Closure) -> Value {
        for (name, slot) in &self.writes {
            // Only mutable lexical cells are admitted, and no user code has
            // run since checking them. Bindings cannot change their identity.
            owner
                .env
                .set(name, Value::Num(self.values[*slot]), 0, false)
                .expect("guarded numeric binding");
        }
        if self.vector {
            Value::array(
                self.out
                    .iter()
                    .map(|s| Value::Num(self.values[*s]))
                    .collect(),
            )
        } else {
            Value::Num(self.values[self.out[0]])
        }
    }
}

enum State {
    Cold,
    Ordinary,
    Ready(Plan),
}
struct Entry {
    owner: Weak<Closure>,
    state: State,
    hits: usize,
    last_call: usize,
}

#[derive(Default)]
pub struct Numeric {
    entries: HashMap<usize, Entry>,
    clock: usize,
    calls: usize,
    batches: usize,
    vector_calls: usize,
}

impl Numeric {
    pub(crate) fn release_working_set(&mut self) {
        self.entries = HashMap::new();
    }

    pub fn summary(&self, enabled: bool) -> serde_json::Value {
        serde_json::json!({"enabled":enabled,"calls":self.calls,"batches":self.batches,"vector_calls":self.vector_calls})
    }
    #[cfg(test)]
    pub(crate) fn calls(&self) -> usize {
        self.calls
    }
    pub(crate) fn hits(&self, v: &Value) -> usize {
        let Value::Function(f) = v else { return 0 };
        self.entries
            .get(&(Rc::as_ptr(f) as usize))
            .map_or(0, |e| e.hits)
    }
    pub(crate) fn batch(&mut self) {
        self.batches += 1;
    }
    pub(super) fn record(&mut self, id: usize, steps: usize, size: usize) {
        if let Some(Entry {
            state: State::Ready(p),
            ..
        }) = self.entries.get_mut(&id)
        {
            p.cost = Some((steps, size));
        }
    }
}

impl Vm {
    /// Measure one ordinary call with proven numeric inputs. Its instruction
    /// count and allocation cost are invariant because accepted loops have
    /// constant trip counts and accepted expressions have no conditional paths.
    pub(super) fn numeric_call(
        &mut self,
        f: &Rc<Closure>,
        args: &[Value],
        probe: &mut Option<usize>,
    ) -> Option<Value> {
        if !self.options.numeric
            || self.sample_scratch != 0
            || f.is_macro
            || self.options.steps
            || self.cancel.is_some()
            || (crate::incremental::enabled(self) && !crate::incremental::sampling(self))
            || args.len() > 16
        {
            return None;
        }
        let id = Rc::as_ptr(f) as usize;
        let engine = &mut self.numeric_engine;
        // Visual generation can leave hundreds of live closures in scope
        // before a long animation or waveform starts. Retain only recent
        // closures on overflow. This leaves at least half the slots free,
        // so a stream of distinct lambdas does not scan the table per call.
        const CAPACITY: usize = 256;
        engine.clock += 1;
        let now = engine.clock;
        if engine.entries.len() >= CAPACITY && !engine.entries.contains_key(&id) {
            let recent = now.saturating_sub(CAPACITY / 2);
            engine
                .entries
                .retain(|_, e| e.last_call >= recent && e.owner.strong_count() != 0);
        }
        // The weak handle prevents pointer reuse while the entry exists,
        // but never pins the closure or its lexical environment.
        let Some(entry) = engine.entries.get_mut(&id) else {
            engine.entries.insert(
                id,
                Entry {
                    owner: Rc::downgrade(f),
                    state: State::Cold,
                    hits: 0,
                    last_call: now,
                },
            );
            return None;
        };
        entry.last_call = now;
        if matches!(entry.state, State::Cold) {
            entry.state = stacker::maybe_grow(512 * 1024, 2 * 1024 * 1024, || {
                lower::compile(f, args.len(), &self.verification)
                    .map_or(State::Ordinary, State::Ready)
            });
        }
        let State::Ready(p) = &mut entry.state else {
            return None;
        };
        if self.stack.len() + p.depth > self.limits.depth {
            return None;
        }
        p.evaluate(args)?;
        let Some((steps, bytes)) = p.cost else {
            *probe = Some(id);
            return None;
        };
        // Near a budget boundary the normal interpreter reports the exact
        // failing instruction, its scope and stack, including any prior writes.
        if steps > self.limits.steps.saturating_sub(self.steps)
            || bytes > self.limits.allocation.saturating_sub(self.allocated)
        {
            return None;
        }
        self.steps += steps;
        self.allocated += bytes;
        engine.calls += 1;
        entry.hits += 1;
        engine.vector_calls += usize::from(p.vector);
        Some(p.commit(f))
    }
}

impl Vm {
    /// A sample index and local time are the only varying arguments of a
    /// waveform. Key exact scalar captures, including signed zero, and every
    /// inlined helper's source location. Array reads and state writes are not
    /// candidates for reuse, even if their present values happen to match.
    pub(crate) fn wave_key(&self, wave: &Value, frames: usize) -> Option<[u8; 32]> {
        use sha2::{Digest, Sha256};
        let Value::Function(f) = wave else {
            return None;
        };
        // Step hooks observe committed events only. A hit still commits its
        // own event and replays its budget. Cancellation is sample-sensitive.
        if !self.options.numeric
            || self.cancel.is_some()
            || frames < 8
            || (crate::incremental::enabled(self) && !crate::incremental::sampling(self))
        {
            return None;
        }
        let p = stacker::maybe_grow(512 * 1024, 2 * 1024 * 1024, || {
            lower::compile(f, 2, &self.verification)
        })?;
        if !p.writes.is_empty() || self.stack.len() + p.depth > self.limits.depth {
            return None;
        }
        let mut key = Sha256::new();
        key.update(frames.to_le_bytes());
        key.update(p.origins.len().to_le_bytes());
        for (file, at) in p.origins {
            key.update(file.to_le_bytes());
            key.update(at.to_le_bytes());
        }
        for op in p.ops {
            match op {
                Op::Num(n) => {
                    key.update([0]);
                    key.update(n.to_le_bytes());
                }
                Op::Read(owner, name, indices) if indices.is_empty() => {
                    let n = owner.upgrade()?.env.get(&name, 0).ok()?.as_num()?;
                    key.update([1]);
                    key.update(n.to_le_bytes());
                }
                Op::Read(..) => return None,
                Op::Math(name, _) => {
                    key.update([2]);
                    key.update(name.as_bytes());
                    key.update([0]);
                }
                Op::Noise(..) => key.update([3]),
                // Operators and register wiring are fixed by each definition.
                _ => {}
            }
        }
        Some(key.finalize().into())
    }
}

/// One register file per scalar callback per sound event. Unlike the general
/// closure cache this plan cannot outlive a change of the event's inputs.
pub(crate) struct SamplePlan {
    plan: Plan,
    accelerated: bool,
}

impl SamplePlan {
    /// The caller must establish that *all* callbacks in the graph qualify
    /// before using any plan. A sibling with side effects could change a
    /// captured parameter between two samples.
    pub(crate) fn new(vm: &Vm, wave: &Value) -> Option<Box<Self>> {
        let Value::Function(f) = wave else {
            return None;
        };
        let mut plan = stacker::maybe_grow(512 * 1024, 2 * 1024 * 1024, || {
            lower::compile(f, 2, &vm.verification)
        })?;
        if plan.vector || !plan.writes.is_empty() || vm.stack.len() + plan.depth > vm.limits.depth {
            return None;
        }
        for op in &mut plan.ops {
            match op {
                Op::Read(owner, name, indices) if indices.is_empty() => {
                    *op = Op::Num(owner.upgrade()?.env.get(name, 0).ok()?.as_num()?);
                }
                // These operations have sample-dependent guards.
                Op::Read(..) | Op::Noise(..) => return None,
                _ => {}
            }
        }
        Some(Box::new(Self {
            plan,
            accelerated: false,
        }))
    }

    // Platform-independent budget for the plan header, instructions,
    // operands and reusable binary64 registers.
    pub(crate) fn storage(&self) -> usize {
        256 + 96 * self.plan.ops.len()
    }

    pub(crate) fn accelerated(&self) -> bool {
        self.accelerated
    }

    pub(crate) fn sample(
        &mut self,
        vm: &mut Vm,
        wave: &Value,
        s: f64,
        n: usize,
        at: usize,
    ) -> crate::Result<Value> {
        let args = [Value::Num(s), Value::Num(n as f64)];
        let p = &mut self.plan;
        // The first call checks the interpreter's depth and resource limits
        // and pays for one full call frame. Its step cost includes the call.
        let Some((steps, bytes)) = p.cost else {
            let before = (vm.steps, vm.allocated);
            let value = vm.call(wave.clone(), args.into(), at)?;
            p.cost = Some((vm.steps - before.0, vm.allocated - before.1));
            return Ok(value);
        };
        if vm.options.numeric
            && !vm.options.steps
            && vm.cancel.is_none()
            && steps <= vm.limits.steps.saturating_sub(vm.steps)
            && p.evaluate(&args).is_some()
        {
            vm.steps += steps;
            vm.numeric_engine.calls += 1;
            self.accelerated = true;
            return Ok(Value::Num(p.values[p.out[0]]));
        }
        // Reference execution and exact step-boundary diagnostics use the
        // same logical workspace. Credit is capped by the measured frame,
        // applies only to this pure call and never crosses an event boundary.
        vm.sample_scratch = bytes;
        let result = vm.call(wave.clone(), args.into(), at);
        vm.sample_scratch = 0;
        result
    }
}
