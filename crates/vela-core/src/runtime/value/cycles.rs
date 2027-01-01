//! Trial deletion. Only run between outer calls, with no user code running.
use super::*;
use crate::Execution;
use std::any::Any;
type Owner = Rc<dyn Any>;

fn environment(e: &Env, out: &mut Vec<Owner>) {
    out.push(e.cells.clone());
    if let Some(parent) = &e.parent {
        out.push(parent.clone());
    }
}

// Emit one entry per actual strong pointer, including duplicate aliases.
// Unmodelled owners contribute external counts, so their targets stay live.
fn edges(owner: &dyn Any) -> Option<Vec<Owner>> {
    let mut out = vec![];
    let add = |out: &mut Vec<Owner>, v: &Value| {
        if v.may_retain() {
            out.extend(v.weak_owner().and_then(|w| w.upgrade()));
        }
    };
    if let Some(c) = owner.downcast_ref::<Bindings>() {
        for cell in c.try_borrow().ok()?.values() {
            add(&mut out, &cell.value);
        }
    } else if let Some(e) = owner.downcast_ref::<Env>() {
        environment(e, &mut out);
    } else if let Some(f) = owner.downcast_ref::<Closure>() {
        environment(&f.env, &mut out);
    } else if let Some(f) = owner.downcast_ref::<crate::runtime::fragment::Fragment>() {
        for v in f.references(|e| environment(e, &mut out))? {
            add(&mut out, v);
        }
    } else if let Some(a) = owner.downcast_ref::<RefCell<Vec<Value>>>() {
        for v in a.try_borrow().ok()?.iter() {
            add(&mut out, v);
        }
    } else if let Some(o) = owner.downcast_ref::<RefCell<IndexMap<String, Value>>>() {
        for v in o.try_borrow().ok()?.values() {
            add(&mut out, v);
        }
    } else if let Some(c) = owner.downcast_ref::<RefCell<crate::builtins::Collection>>() {
        for v in c.try_borrow().ok()?.references() {
            add(&mut out, v);
        }
    } else if let Some(c) = owner.downcast_ref::<RefCell<crate::builtins::Cursor>>() {
        add(&mut out, &c.try_borrow().ok()?.source);
    }
    #[cfg(feature = "media")]
    if let Some(w) = owner.downcast_ref::<vela_stdlib::audio::wave::Wave<Value>>() {
        for v in &w.args {
            add(&mut out, v);
        }
    }
    Some(out)
}

struct Node {
    pin: Owner,
    incoming: usize,
    children: Vec<usize>,
    live: bool,
}

#[derive(Default)]
struct Graph {
    index: HashMap<usize, usize>,
    nodes: Vec<Node>,
}
impl Graph {
    fn intern(&mut self, pin: Owner) -> usize {
        let id = Rc::as_ptr(&pin) as *const () as usize;
        *self.index.entry(id).or_insert_with(|| {
            self.nodes.push(Node {
                pin,
                incoming: 0,
                children: vec![],
                live: false,
            });
            self.nodes.len() - 1
        })
    }

    fn mark(&mut self) -> Option<()> {
        let mut i = 0;
        while i < self.nodes.len() {
            for owner in edges(self.nodes[i].pin.as_ref())? {
                let j = self.intern(owner);
                self.nodes[j].incoming += 1;
                self.nodes[i].children.push(j);
            }
            i += 1;
        }
        // All transient clones have gone. Exactly one graph pin per allocation.
        let mut work = vec![];
        for (i, n) in self.nodes.iter().enumerate() {
            if Rc::strong_count(&n.pin).checked_sub(1 + n.incoming)? > 0 {
                work.push(i);
            }
        }
        while let Some(i) = work.pop() {
            if !std::mem::replace(&mut self.nodes[i].live, true) {
                work.extend_from_slice(&self.nodes[i].children);
            }
        }
        Some(())
    }
}

// Collapse the common private cycles without allocating graph nodes. There
// must be exactly one strong edge besides our temporary pin, and we prove
// where it comes from. A returned function has another owner and falls back.
fn isolated(pin: &Owner) -> Option<bool> {
    if Rc::strong_count(pin) != 2 {
        return Some(false);
    }
    if let Some(c) = pin.downcast_ref::<Bindings>() {
        let cells = c.try_borrow().ok()?;
        if cells.len() == 1 {
            if let Value::Function(f) = &cells[0].value {
                return Some(Rc::strong_count(f) == 1 && std::ptr::eq(c, f.env.cells.as_ref()));
            }
        }
    }
    if let Some(o) = pin.downcast_ref::<RefCell<IndexMap<String, Value>>>() {
        let fields = o.try_borrow().ok()?;
        return Some(
            fields.len() == 1
                && matches!(&fields[0],Value::Object(v) if std::ptr::eq(o,v.as_ref())),
        );
    }
    Some(false)
}

#[derive(Default)]
pub(super) struct Schedule {
    survivors: usize,
    age: usize,
    charges: usize,
}

impl Schedule {
    fn due(&mut self, candidates: usize, charge: usize) -> bool {
        self.age = self.age.saturating_add(1);
        self.charges = self.charges.saturating_add(charge);
        let growth = candidates.saturating_sub(self.survivors);
        // Amortize a large surviving graph. Pressure overrides that backoff.
        // The age limit also revisits cycles detached without a new insertion.
        let threshold = (self.survivors / 2).clamp(512, 8192);
        growth >= threshold || (growth > 0 && self.charges >= 4 << 20) || self.age >= 16384
    }
}

impl Execution {
    /// Called only by a persistent owner after leaving the outermost call,
    /// while the returned value is still pinned. None also covers deferral.
    pub(crate) fn maybe_collect(&mut self) -> Option<(usize, usize, usize)> {
        if !self.stack.is_empty() || !self.call_files.is_empty() {
            return None;
        }
        let mut reg = self.globals.captured.try_borrow_mut().ok()?;
        let n = reg.pending.len();
        if n == 0 || !reg.schedule.due(n, self.budget.allocated) {
            return None;
        }
        drop(reg);
        self.force_collect()
    }

    pub(crate) fn force_collect(&mut self) -> Option<(usize, usize, usize)> {
        if !self.stack.is_empty() || !self.call_files.is_empty() {
            return None;
        }
        self.globals.trial(true)
    }
}

impl Env {
    /// Candidate count, conservatively retained candidates, disconnected destinations.
    pub(crate) fn trial(&self, sweep: bool) -> Option<(usize, usize, usize)> {
        let mut reg = self.captured.try_borrow_mut().ok()?;
        let mut graph = Graph::default();
        let mut dead = vec![];
        let mut candidates = vec![];
        for weak in reg.pending.values() {
            let Some(owner) = weak.upgrade() else {
                continue;
            };
            let pin = owner.erased();
            // Preflight before any disconnection. No user code runs during the pass.
            if sweep && !writable(pin.as_ref()) {
                return None;
            }
            if sweep && isolated(&pin)? {
                // An isolated frame can still pin a parent. That extra edge
                // conservatively delays its parent's collection by one pass.
                dead.push(weak.upgrade()?);
            } else {
                candidates.push((graph.intern(pin), weak));
            }
        }
        let count = candidates.len() + dead.len();
        graph.mark()?;
        let mut reachable = 0;
        for (i, weak) in candidates {
            if graph.nodes[i].live {
                reachable += 1;
            } else if sweep {
                dead.push(weak.upgrade()?);
            }
        }
        for owner in &dead {
            owner.disconnect();
        }
        let cut = dead.len();
        drop(dead);
        drop(graph);
        if sweep {
            reg.pending.retain(|_, w| w.strong_count() != 0);
            reg.schedule = Schedule {
                survivors: reg.pending.len(),
                ..Default::default()
            };
        }
        Some((count, reachable, cut))
    }
}

fn writable(v: &dyn Any) -> bool {
    macro_rules! check {
        ($t:ty) => {
            if let Some(x) = v.downcast_ref::<RefCell<$t>>() {
                return x.try_borrow_mut().is_ok();
            }
        };
    }
    check!(IndexMap<String,Cell>);
    check!(Vec<Value>);
    check!(IndexMap<String,Value>);
    check!(crate::builtins::Collection);
    false
}

#[test]
fn busy_or_externally_held_candidates_survive() {
    let env = Env::new(None);
    let a = Rc::new(RefCell::new(vec![]));
    let value = Value::Array(a.clone());
    a.borrow_mut().push(value.clone());
    env.record_container(&value);
    let weak = Rc::downgrade(&a);
    let held = a.borrow_mut();
    assert_eq!(env.trial(true), None);
    drop(held);
    assert_eq!(env.trial(true), Some((1, 1, 0)));
    drop((a, value));
    assert_eq!(env.trial(false), Some((1, 0, 0)));
    assert_eq!(env.trial(true), Some((1, 0, 1)));
    assert!(weak.upgrade().is_none());
}

#[test]
fn pressure_and_stalled_growth_have_bounded_triggers() {
    let mut schedule = Schedule {
        survivors: 100_000,
        ..Default::default()
    };
    assert!(!schedule.due(108191, 0));
    assert!(schedule.due(108192, 0));
    let mut schedule = Schedule {
        survivors: 100_000,
        ..Default::default()
    };
    assert!(!schedule.due(100001, (4 << 20) - 1));
    assert!(schedule.due(100001, 1));
    let mut schedule = Schedule {
        survivors: 10,
        ..Default::default()
    };
    for _ in 1..16384 {
        assert!(!schedule.due(10, 0));
    }
    assert!(schedule.due(10, 0));
}

#[test]
fn deferred_collection_retries_without_partial_cuts() {
    let mut vm = Execution::new(Default::default());
    let a = Value::object(Default::default());
    vm.put(&a, "x", a.clone(), 0).unwrap();
    let weak = a.weak_owner().unwrap();
    drop(a);
    let b = Value::array(vec![]);
    vm.put(&b, "0", b.clone(), 0).unwrap();
    let Value::Array(ref owner) = b else { panic!() };
    let guard = owner.borrow();
    vm.budget.allocated = 4 << 20;
    assert_eq!(vm.maybe_collect(), None);
    assert!(weak.upgrade().is_some());
    drop(guard);
    vm.stack.push(("nested".into(), 0));
    assert_eq!(vm.force_collect(), None);
    vm.stack.pop();
    vm.budget.allocated = 0;
    assert_eq!(vm.maybe_collect(), Some((2, 1, 1)));
    assert!(weak.upgrade().is_none());
    drop(b);
    assert_eq!(vm.force_collect(), Some((1, 0, 1)));
}
