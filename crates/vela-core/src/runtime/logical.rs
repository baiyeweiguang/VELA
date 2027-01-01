//! Only programs that can observe identities need an allocation ledger.
//! Weak owners keep addresses from being reused without retaining dead values.
//! Only structural paths, never allocation addresses, participate in replay.
use crate::{
    ir::{
        walk::{self, Item},
        ExprKind as E, Op,
    },
    Error, Execution, Result, Value,
};
use std::{collections::HashMap, rc::Weak, sync::Arc};
use vela_stdlib::value::{Logical, Part};
pub(crate) fn uses(g: &crate::program::modules::Graph) -> bool {
    // Child arrays can escape to other functions or units. Only prove the
    // property unread when *all* lookups exclude it, regardless of receiver.
    let mut children = false;
    let mut lookup = false;
    for u in &g.units {
        let mut s = vec![];
        walk::block(&mut s, &u.program.block);
        if !walk::walk(s, |x| {
            use crate::ir::StmtKind as S;
            match x {
                Item::E(e) => match &e.kind {
                    E::Unary(Op::BitAnd, _) => return false,
                    E::Id(k) if k == "children" => children = true,
                    E::Get(_, key, _) => {
                        lookup |= !matches!(&key.kind, E::Str(k) if k.as_ref() != "placements");
                    }
                    E::ObjectPattern(_) => lookup = true,
                    _ => {}
                },
                Item::S(s) => {
                    if let S::Element(_, fields, _)
                    | S::Setting(crate::ir::Directive::Emit, fields, _) = &s.kind
                    {
                        if fields.iter().any(|f| f.placement().is_some()) {
                            return false;
                        }
                    }
                }
            }
            !(children && lookup)
        }) {
            return true;
        }
    }
    false
}
#[derive(Clone)]
enum Snapshot {
    Pending(Vec<Arc<Placement>>),
    Ready(Value),
}
#[derive(Clone)]
pub(crate) struct Table {
    pub(super) frames: Vec<Frame>,
    placements: HashMap<usize, (Weak<dyn std::any::Any>, Snapshot)>,
    scope: Arc<()>,
    next: HashMap<Vec<(usize, usize)>, usize>,
    seen: HashMap<usize, (Weak<dyn std::any::Any>, Arc<Logical>)>,
}
impl Table {
    pub(crate) fn new(scope: Arc<()>) -> Box<Self> {
        Box::new(Self {
            frames: vec![Frame::default()],
            placements: Default::default(),
            scope,
            next: Default::default(),
            seen: Default::default(),
        })
    }
}
impl Execution {
    pub(super) fn remember_children(&mut self, array: &Value) {
        let Some(t) = self.logical.as_mut() else {
            return;
        };
        // Save the submission order independently of subsequent array edits.
        let items = std::mem::take(&mut t.frames.last_mut().unwrap().children);
        if t.placements.len() >= 1024 && t.placements.len().is_power_of_two() {
            t.placements.retain(|_, (w, _)| w.strong_count() > 0);
        }
        t.placements.insert(
            array.identity().unwrap(),
            (array.weak_owner().unwrap(), Snapshot::Pending(items)),
        );
    }

    pub(super) fn child_placements(&mut self, array: &Value, at: usize) -> Result<Value> {
        let Some((_, snapshot)) = self
            .logical
            .as_mut()
            .and_then(|t| t.placements.get_mut(&array.identity()?))
        else {
            return Ok(Value::Undefined);
        };
        match snapshot {
            Snapshot::Ready(v) => Ok(v.clone()),
            Snapshot::Pending(items) => {
                self.budget.charge(at, items.len(), 320 * items.len())?;
                let value = Value::array(items.iter().map(|p| metadata(p)).collect());
                *snapshot = Snapshot::Ready(value.clone());
                self.freeze_input(&value);
                Ok(value)
            }
        }
    }

    pub(crate) fn observe_object(&mut self, v: &Value, at: usize) -> Result<()> {
        let Some(t) = &mut self.logical else {
            return Ok(());
        };
        let Some(key) = v.identity() else {
            return Ok(());
        };
        if t.seen.contains_key(&key) {
            return Ok(());
        }
        self.budget.charge(at, 1, 192 + 64 * self.stack.len())?;
        if t.seen.len() >= 1024 && t.seen.len().is_power_of_two() {
            t.seen.retain(|_, (w, _)| w.strong_count() > 0);
        }
        let mut site: Vec<_> = self
            .call_files
            .iter()
            .copied()
            .zip(self.stack.iter().map(|s| s.1))
            .collect();
        site.push((self.file, at));
        let n = t.next.entry(site.clone()).or_default();
        *n += 1;
        let mut path: Vec<_> = site.into_iter().map(|(f, p)| Part::Site(f, p, 0)).collect();
        if let Some(Part::Site(_, _, i)) = path.last_mut() {
            *i = *n;
        }
        t.seen.insert(
            key,
            (
                v.weak_owner().unwrap(),
                Arc::new(Logical(t.scope.clone(), path)),
            ),
        );
        Ok(())
    }
    pub(crate) fn identity_of(&self, v: &Value, at: usize) -> Result<Value> {
        v.identity()
            .and_then(|k| self.logical.as_ref()?.seen.get(&k))
            .map(|x| Value::Identity(x.1.clone()))
            .ok_or_else(|| Error::new(at, "E_TYPE", "identity requires an object"))
    }
    pub(crate) fn derive(&mut self, v: &Value, args: &[Value], at: usize) -> Result<Value> {
        if let Value::Identity(id) = v {
            self.budget.charge(at, id.1.len(), 64 + 48 * id.1.len())?;
            let mut x = (**id).clone();
            x.1.push(match args {
                [Value::Str(s)] => Part::Label(s.as_str().into()),
                [Value::Num(n)] if n.fract() == 0. && n.abs() <= 9007199254740991. => {
                    Part::Index(*n as i64)
                }
                _ => {
                    return Err(Error::new(
                        at,
                        "E_TYPE",
                        "child requires a string or safe integer",
                    ))
                }
            });
            return Ok(Value::Identity(Arc::new(x)));
        }
        Err(Error::new(at, "E_TYPE", "identity receiver required"))
    }
}
#[cfg(test)]
mod checks {
    use super::*;
    use crate::{Options, Output, Program, Target};
    use vela_stdlib::vector::Time;
    #[test]
    fn length_only_skips_the_ledger_and_unread_snapshots_stay_lazy() {
        for key in ["", "key=p"] {
            let src = format!("vela! 0.9; function Panel(children){{const x=children;fragment {{circle! $(x.length) 0 1;}}}} svg! {{Panel! {key} {{circle! 0 0 1;}}}}");
            let mut vm = Execution::new(Options::default());
            let p = vm.prepare(&src).unwrap();
            vm.run_with(Target::Document, Time(0, 1), &p, |_, _, _| Ok(()))
                .unwrap();
            if key.is_empty() {
                assert!(vm.logical.is_none());
            } else {
                let table = vm.logical.as_ref().unwrap();
                assert_eq!(table.placements.len(), 1);
                assert!(
                    matches!(&table.placements.values().next().unwrap().1, Snapshot::Pending(v) if v.len() == 1)
                );
            }
        }
    }

    #[test]
    fn identity_replay() {
        let dir = std::env::temp_dir().join(format!("logical-test-{}", std::process::id()));
        let init = || {
            Execution::new(Options {
                cache: Some(dir.clone()),
                ..Options::default()
            })
        };
        let src="vela! 0.9; duration! 4s; function make(t){return {vx:t};} function score(x){return x*2+1;} const a=make(time), k=&a; svg! {circle! $(k==&a?score(a.vx):100) 0 1;}";
        let pkg = init().compile(Output::PROGRAM, src).unwrap();
        let observe = |p: &Program, t: i64| {
            let mut e = init();
            e.run_with(Target::Document, Time(t, 1), p, |_, _, _| Ok(()))
                .unwrap();
            e.save_cache().unwrap();
            let table = e.logical.as_ref().unwrap();
            let k = table
                .seen
                .values()
                .find(|(_, k)| k.1.len() == 2)
                .unwrap()
                .1
                .clone();
            let cx = e.document.nodes[0].children[0].attrs["cx"].clone();
            println!("t={t} cx={cx} cache={}", e.cache_stats);
            assert_eq!(cx, (2 * t + 1).to_string());
            (
                cx,
                k.clone(),
                e.cache_stats["function_hits"].as_u64().unwrap_or(0),
            )
        };
        let p = init().prepare(src).unwrap();
        let old = observe(&p, 3);
        for (index, p) in [
            p.clone(),
            init()
                .load_program(std::str::from_utf8(&pkg).unwrap())
                .unwrap(),
        ]
        .into_iter()
        .enumerate()
        {
            let first = observe(&p, 0);
            let mut hits = 0;
            for t in [3, 1, 0, 2, 3, 1] {
                let now = observe(&p, t);
                assert_eq!(first.1, now.1);
                assert_eq!(now.0, (2 * t + 1).to_string());
                hits += now.2;
            }
            assert!(hits > 0);
            assert_eq!(first.0, "1");
            assert_eq!(old.0, "7");
            assert_eq!(old.1 == first.1, index == 0);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

use crate::ir::{Directive, Field, Stmt, StmtKind as S};
use vela_stdlib::value::Placement;
#[derive(Default, Clone)]
pub(super) struct Frame {
    pub(super) current: Option<Arc<Placement>>,
    key_at: Option<(usize, usize)>,
    counts: HashMap<(usize, usize), usize>,
    keys: std::collections::HashSet<Part>,
    pub(super) children: Vec<Arc<Placement>>,
}
impl Execution {
    /// An inspection has an independent submission tree. Tying the parent
    /// to the inspected recipe keeps repeated reads stable across call sites.
    pub(super) fn inspect_root(&mut self, fragment: &Value, at: usize) -> Result<()> {
        let Some(t) = self.logical.as_mut() else {
            return Ok(());
        };
        let source = t
            .seen
            .get(&fragment.identity().unwrap())
            .map(|(_, k)| k.clone())
            .ok_or_else(|| Error::new(at, "E_FRAGMENT", "Unbound inspection source"))?;
        let instance = Arc::new(Logical(
            t.scope.clone(),
            vec![Part::Placement, Part::Object(source.clone())],
        ));
        t.frames = vec![Frame {
            current: Some(Arc::new(Placement {
                instance,
                source: Some(source),
                keyed: false,
            })),
            ..Default::default()
        }];
        Ok(())
    }
    pub(crate) fn begin_submission(&mut self, s: &Stmt) -> Result<bool> {
        let Some(t) = self.logical.as_mut() else {
            return Ok(false);
        };
        let fields = match &s.kind {
            S::Element(_, f, _) | S::Setting(Directive::Emit, f, _) => f,
            _ => return Ok(false),
        };
        let parent = t.frames.last_mut().unwrap();
        let mut path = parent
            .current
            .as_ref()
            .map_or_else(|| vec![Part::Placement], |p| p.instance.1.clone());
        self.budget
            .charge(s.at, path.len(), 256 + 48 * path.len())?;
        let n = parent.counts.entry((self.file, s.at)).or_default();
        *n += 1;
        path.push(Part::Site(self.file, s.at, *n));
        let instance = Arc::new(Logical(t.scope.clone(), path));
        // The constructor site is independent of the placement key.
        let site = vec![(self.file, s.at)];
        let ordinal = t.next.entry(site).or_default();
        *ordinal += 1;
        let source = Arc::new(Logical(
            t.scope.clone(),
            vec![Part::Site(self.file, s.at, *ordinal)],
        ));
        let mut key_at = None;
        for key in fields.iter().filter_map(Field::placement) {
            if key_at.replace((self.file, key.at)).is_some() {
                return Err(Error::new(key.at, "E_DUP_KEY", "Multiple placement keys"));
            }
        }
        t.frames.push(Frame {
            current: Some(Arc::new(Placement {
                instance,
                source: Some(source),
                keyed: false,
            })),
            key_at,
            ..Default::default()
        });
        Ok(true)
    }
    pub(crate) fn end_submission(&mut self) {
        self.logical.as_mut().unwrap().frames.pop();
    }
    pub(crate) fn current_placement(&self) -> Option<Arc<Placement>> {
        self.logical.as_ref()?.frames.last()?.current.clone()
    }
    pub(crate) fn is_key(&self, f: &Field) -> bool {
        f.placement().is_some_and(|e| {
            self.logical.as_ref().and_then(|t| t.frames.last()?.key_at) == Some((self.file, e.at))
        })
    }
    pub(crate) fn place_key(&mut self, f: &Field, env: &crate::Env) -> Result<()> {
        let e = f.placement().unwrap();
        let v = if let E::Bare(_, n) = e.kind {
            Value::Num(n)
        } else {
            self.eval(e, env)?
        };
        let key = match v {
            Value::Str(s) => Part::Label(s.into()),
            Value::Num(n) if n.fract() == 0. && n.abs() <= 9007199254740991. => {
                Part::Index(n as i64)
            }
            Value::Identity(k) => Part::Object(k),
            _ => {
                return Err(Error::new(
                    e.at,
                    "E_TYPE",
                    "Placement key requires a string, safe integer or identity",
                ))
            }
        };
        let t = self.logical.as_mut().unwrap();
        let (frame, parents) = t.frames.split_last_mut().unwrap();
        if !parents.last_mut().unwrap().keys.insert(key.clone()) {
            return Err(Error::new(
                e.at,
                "E_DUP_KEY",
                "Duplicate placement key under this parent",
            ));
        }
        let p = Arc::make_mut(frame.current.as_mut().unwrap());
        *Arc::make_mut(&mut p.instance).1.last_mut().unwrap() = key;
        p.keyed = true;
        Ok(())
    }
    pub(super) fn submitted_source(&mut self, v: &Value, at: usize) -> Result<()> {
        if self.logical.is_none() {
            return Ok(());
        }
        self.observe_object(v, at)?;
        let source = if let Ok(Value::Identity(k)) = self.identity_of(v, at) {
            Some(k)
        } else {
            None
        };
        let t = self.logical.as_mut().unwrap();
        if let Some(p) = t.frames.last_mut().unwrap().current.as_mut() {
            Arc::make_mut(p).source = source;
        }
        Ok(())
    }
}
pub(super) fn metadata(p: &Placement) -> Value {
    Value::object(indexmap::indexmap! {
     "sourceIdentity".into()=>p.source.clone().map_or(Value::Undefined,Value::Identity),
     "instanceIdentity".into()=>Value::Identity(p.instance.clone())
    })
}
