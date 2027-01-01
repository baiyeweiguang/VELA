//! Specialize hot numeric expressions and closures. Registers keep binary64 and
//! use the same operators as the interpreter. No writes are published until
//! *all* type, index, call-depth and budget guards have succeeded.
use crate::{
    builtins::arithmetic,
    ir::{Expr, ExprKind as E},
    Closure, Env, Execution, Value,
};
use std::{
    collections::HashMap,
    rc::{Rc, Weak},
    sync::Arc,
};

use vela_stdlib::number::Function as MathFn;
#[cfg(test)]
mod expression_tests;
mod loops;
pub(super) mod map;
#[cfg(feature = "scene")]
pub(super) use loops::Fold;
mod lower;
#[cfg(test)]
mod shared_tests;
#[cfg(feature = "scene")]
pub(super) use lower::Lexical;

type Slot = usize;

enum Op {
    Num(f64),
    Arg(usize),
    Read(Weak<Closure>, String, Vec<Slot>),
    Neg(Slot),
    Binary(crate::ir::Op, Slot, Slot),
    Select(Slot, Slot, Slot),
    Math(MathFn, Vec<Slot>),
    Noise(Slot, Option<Slot>),
}

// Comparison results are internal predicate slots only. Their representation
// never escapes as a number where the language would return a boolean.
fn binary(op: crate::ir::Op, x: f64, y: f64) -> f64 {
    use crate::ir::Op::*;
    f64::from(match op {
        Lt => x < y,
        Le => x <= y,
        Gt => x > y,
        Ge => x >= y,
        Eq => x == y,
        Ne => x != y,
        _ => return arithmetic(op, x, y),
    })
}

fn select(test: f64, yes: f64, no: f64) -> f64 {
    if test != 0. && !test.is_nan() {
        yes
    } else {
        no
    }
}

fn call_math(f: &MathFn, slots: &[Slot], registers: &[f64]) -> f64 {
    let mut values = [0.; 8];
    for (value, &slot) in values.iter_mut().zip(slots) {
        *value = registers[slot];
    }
    f.call(&values[..slots.len()])
}

struct Plan {
    dispatch: loops::Dispatch,
    tape: Option<Box<map::Tape>>,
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
    fn specialize(&mut self, enabled: bool) {
        self.dispatch = loops::Dispatch::new(&self.ops);
        if !enabled || !self.writes.is_empty() {
            return;
        }
        if let Some(tape) = map::Tape::lower(&self.ops, self.argc, &self.out) {
            // Only the existing single-call scalar emitter needs the
            // original operators after register compaction.
            if matches!(self.dispatch, loops::Dispatch::Interpreted) {
                self.ops = Vec::new();
            }
            self.tape = Some(Box::new(tape));
        }
    }
    // Report a shared scalar evaluation only when its output was actually
    // produced. The older loop emitter can take over very hot single calls.
    fn evaluate(
        &mut self,
        args: &[Value],
        providers: Option<&super::providers::Providers>,
    ) -> Option<bool> {
        if args.len() != self.argc {
            return None;
        }
        let r = &mut self.values;
        if self.cost.is_some() && self.dispatch.evaluate(&self.ops, args, r)? {
            return Some(false);
        }
        if let Some(tape) = &self.tape {
            tape.evaluate(|i| args[i as usize].as_num(), r)?;
            return Some(true);
        }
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
                Op::Binary(op, a, b) => binary(*op, r[*a], r[*b]),
                Op::Select(test, yes, no) => select(r[*test], r[*yes], r[*no]),
                Op::Math(name, slots) => call_math(name, slots, r),
                Op::Noise(n, seed) => {
                    let integer = |x: f64| {
                        (x.fract() == 0. && (0.0..9007199254740992.).contains(&x))
                            .then_some(x as u64)
                    };
                    (providers?.noise)(integer(r[*n])?, integer(seed.map_or(0., |i| r[i]))?)
                }
            };
            r.push(value);
        }
        Some(false)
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
}

struct Expression {
    tape: map::Tape,
    names: Vec<String>,
    steps: usize,
}

// Keep both allocations identifiable even when a temporary IR tree drops.
// Source positions alone are not unique, particularly in loaded archives.
struct Site {
    operands: [std::sync::Weak<Expr>; 2],
    plan: std::cell::OnceCell<Option<Box<Expression>>>,
}

// A long visual prelude must not fill the table before a hot loop or wave.
// Keep only recent live owners on overflow, leaving half the table free.
// Weak owners prevent pointer reuse without retaining IR trees or closures.
type Sites<K, V> = HashMap<K, (usize, V)>;

fn revisit<'a, K: Eq + std::hash::Hash, V>(
    sites: &'a mut Sites<K, V>,
    clock: &mut usize,
    key: K,
    first: impl FnOnce() -> V,
    live: impl Fn(&V) -> bool,
) -> Option<&'a mut V> {
    const CAPACITY: usize = 256;
    *clock += 1;
    if sites.len() >= CAPACITY && !sites.contains_key(&key) {
        let recent = clock.saturating_sub(CAPACITY / 2);
        sites.retain(|_, (last, site)| *last >= recent && live(site));
    }
    use std::collections::hash_map::Entry::*;
    match sites.entry(key) {
        Vacant(v) => {
            v.insert((*clock, first()));
            None
        }
        Occupied(e) => {
            let (last, site) = e.into_mut();
            *last = *clock;
            Some(site)
        }
    }
}

#[derive(Default)]
pub struct Numeric {
    entries: Sites<usize, Entry>,
    clock: usize,
    seen: u64,
    expressions: Sites<(crate::ir::Op, usize, usize), Site>,
    expression_clock: usize,
    scratch: Vec<f64>,
    expression_hits: usize,
    calls: usize,
    batches: usize,
    vector_calls: usize,
    register_calls: usize,
    audio_batches: usize,
    audio_native_batches: usize,
    audio_native_fallbacks: usize,
}

impl Numeric {
    pub(crate) fn release_working_set(&mut self) {
        self.entries = HashMap::new();
        self.expressions = HashMap::new();
        self.scratch = Vec::new();
    }

    pub fn summary(&self, enabled: bool) -> serde_json::Value {
        serde_json::json!({
            "enabled": enabled, "calls": self.calls, "batches": self.batches,
            "vector_calls": self.vector_calls, "register_calls": self.register_calls,
            "expression_hits": self.expression_hits,
            "audio_batches": self.audio_batches, "audio_native_batches": self.audio_native_batches,
            "audio_native_fallbacks": self.audio_native_fallbacks,
        })
    }
    #[cfg(test)]
    pub(crate) fn calls(&self) -> usize {
        self.calls
    }
    pub(crate) fn hits(&self, v: &Value) -> usize {
        let Value::Function(f) = v else { return 0 };
        self.entries
            .get(&(Rc::as_ptr(f) as usize))
            .map_or(0, |(_, e)| e.hits)
    }
    pub(crate) fn batch(&mut self) {
        self.batches += 1;
    }
    pub(super) fn record(&mut self, id: usize, steps: usize, size: usize) {
        if let Some((
            _,
            Entry {
                state: State::Ready(p),
                ..
            },
        )) = self.entries.get_mut(&id)
        {
            p.cost = Some((steps, size));
        }
    }
}

impl Execution {
    fn numeric_enabled(&self) -> bool {
        self.options.numeric
            && self.budget.sample_scratch == 0
            && !self.options.steps
            && self.budget.cancel.is_none()
            && (!crate::cache::enabled(self) || crate::cache::sampling(self))
    }

    /// The caller already charged the root. On any failed guard, leave the
    /// remaining charges and the precise source of an error to eval_inner.
    pub(super) fn numeric_expression(&mut self, node: &Expr, env: &Env) -> Option<Value> {
        let E::Binary(op, x, y) = &node.kind else {
            return None;
        };
        let compound = |v: &Expr| matches!(v.kind, E::Binary(..) | E::Group(_));
        if !(compound(x) || compound(y)) || !self.numeric_enabled() {
            return None;
        }
        let engine = &mut self.numeric_engine;
        // Skip allocation for cold code. A colliding position only starts
        // tracking sooner. Lowering still requires an exact repeat below.
        let bit = 1u64 << (node.at % 64);
        if engine.seen & bit == 0 {
            engine.seen |= bit;
            return None;
        }
        let key = (*op, Arc::as_ptr(x) as usize, Arc::as_ptr(y) as usize);
        let site = revisit(
            &mut engine.expressions,
            &mut engine.expression_clock,
            key,
            || Site {
                operands: [Arc::downgrade(x), Arc::downgrade(y)],
                plan: Default::default(),
            },
            |s| s.operands.iter().all(|arg| arg.strong_count() != 0),
        )?;
        let plan = site
            .plan
            .get_or_init(|| lower::expression(node, &self.verification).map(Box::new))
            .as_ref()?;
        let remaining = plan.steps - 1;
        if remaining > self.budget.limits.steps.saturating_sub(self.budget.steps) {
            return None;
        }
        plan.tape.evaluate(
            |i| env.get(&plan.names[i as usize], node.at).ok()?.as_num(),
            &mut engine.scratch,
        )?;
        self.budget.steps += remaining;
        engine.expression_hits += 1;
        Some(Value::Num(
            engine.scratch[plan.tape.outputs()[0].0 as usize],
        ))
    }

    /// Measure one ordinary call with proven numeric inputs. Its instruction
    /// count and allocation cost are invariant because accepted loops have
    /// constant trip counts and conditional arms have identical logical costs.
    pub(super) fn numeric_call(
        &mut self,
        f: &Rc<Closure>,
        args: &[Value],
        probe: &mut Option<usize>,
    ) -> Option<Value> {
        if !self.numeric_enabled() || f.external.is_some() || f.is_macro || args.len() > 16 {
            return None;
        }
        let id = Rc::as_ptr(f) as usize;
        let engine = &mut self.numeric_engine;
        let entry = revisit(
            &mut engine.entries,
            &mut engine.clock,
            id,
            || Entry {
                owner: Rc::downgrade(f),
                state: State::Cold,
                hits: 0,
            },
            |e| e.owner.strong_count() != 0,
        )?;
        if matches!(entry.state, State::Cold) {
            entry.state = lower::compile(f, args.len(), &self.verification)
                .map(|mut p| {
                    p.specialize(true);
                    p
                })
                .map_or(State::Ordinary, State::Ready);
        }
        let State::Ready(p) = &mut entry.state else {
            return None;
        };
        if self.stack.len() + p.depth > self.budget.limits.depth {
            return None;
        }
        let shared = p.evaluate(args, self.providers)?;
        let Some((steps, bytes)) = p.cost else {
            *probe = Some(id);
            return None;
        };
        // Near a budget boundary the normal interpreter reports the exact
        // failing instruction, its scope and stack, including any prior writes.
        if steps > self.budget.limits.steps.saturating_sub(self.budget.steps)
            || bytes
                > self
                    .budget
                    .limits
                    .allocation
                    .saturating_sub(self.budget.allocated)
        {
            return None;
        }
        self.budget.steps += steps;
        self.budget.allocated += bytes;
        engine.calls += 1;
        engine.register_calls += usize::from(shared);
        entry.hits += 1;
        engine.vector_calls += usize::from(p.vector);
        Some(p.commit(f))
    }
}

#[cfg(feature = "media")]
mod samples;
#[cfg(feature = "media")]
pub use samples::SamplePlan;
#[cfg(test)]
pub(super) fn portable_maps_for_test() {
    shared_tests::NATIVE.set(false);
}
