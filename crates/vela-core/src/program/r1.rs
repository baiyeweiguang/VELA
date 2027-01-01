//! Internal R1 harness only. The borrowed machine cannot outlive with_program.
use super::*;

fn machine() -> Execution {
    Execution::new(Options::default())
}

struct Live<'a> {
    vm: &'a mut Execution,
    entry: Env,
}

fn opened<T>(p: &Program, body: impl FnOnce(&mut Live<'_>) -> Result<T>) -> Result<T> {
    machine().with_program(Target::Script, p, |vm| {
        assert!(p.is_library());
        let entry = vm.run_project(p.graph(), true)?;
        vm.verify_build(None)?;
        body(&mut Live { vm, entry })
    })
}

impl Live<'_> {
    fn invoke(&mut self, f: Value) -> Result<Value> {
        let result = self.vm.call(f, vec![], 0);
        assert!(self.vm.stack.is_empty() && self.vm.call_files.is_empty());
        result
    }
    fn step(&mut self, name: &str) -> Result<Value> {
        let result = self.invoke(self.entry.get(name, 0)?);
        // Keep the return value alive through the boundary, even on a fresh cycle.
        self.vm.globals.trial(true).unwrap();
        result
    }
}

const WORK: &str = r#"vela! 0.9;
const state={n:0,link:null};
const alias=state;
export function inc(){return ++state.n;}
export function id(){return &state;}
export function plain(){const a={x:1};return a.x;}
export function ring(){const a={x:1};a.x=a;return 1;}
export function named(){function f(){return 1;}return f();}
export function make(){let i=10;return ()=>++i;}
export function attach(){const a={};a.self=a;state.link=a;return a;}
export function detach(){alias.link=null;}
export function check(){return alias.link===state.link.self;}
export function fail(){ring();inc();return null.bad;}
export function containers(){
    const a=[];a.push(a.values());
    const m=new Map();m.set(m,a);
    const s=new Set();s.add(s);
    return [a,m,s];
}
"#;

#[test]
fn persistent_boundaries() {
    let p = machine().prepare(WORK).unwrap();
    opened(&p, |a| {
        opened(&p, |b| {
            let id = a.step("id")?;
            let keep = a.step("make")?;
            let root = a.step("attach")?;
            let weak = root.weak_owner().unwrap();
            drop(root);
            for i in 1..=100 {
                assert_eq!(a.step("inc")?.as_num(), Some(i as f64));
                assert_eq!(a.invoke(keep.clone())?.as_num(), Some((10 + i) as f64));
                assert!(matches!(a.step("check")?, Value::Bool(true)));
                assert_eq!(a.step("named")?.as_num(), Some(1.));
                let Value::Identity(ref old) = id else {
                    panic!()
                };
                assert!(matches!(a.step("id")?,Value::Identity(new) if *old==new));
            }
            assert_eq!(b.step("inc")?.as_num(), Some(1.));
            assert!(weak.upgrade().is_some());
            a.step("detach")?;
            assert!(weak.upgrade().is_none());
            let handle = a.step("attach")?;
            let weak = handle.weak_owner().unwrap();
            a.step("detach")?;
            assert_eq!(a.vm.get(&handle, "self", 0)?.identity(), handle.identity());
            drop(handle);
            assert_eq!(a.step("fail").unwrap_err().code, "E_TYPE");
            assert!(weak.upgrade().is_none());
            a.vm.budget.cancel = Some(Box::new(|| Ok(true)));
            assert_eq!(a.step("inc").unwrap_err().code, "E_BUDGET");
            a.vm.budget.cancel = None;
            assert_eq!(a.step("inc")?.as_num(), Some(102.));
            let Value::Array(values) = a.step("containers")? else {
                panic!()
            };
            let weak: Vec<_> = values
                .borrow()
                .iter()
                .map(|v| v.weak_owner().unwrap())
                .collect();
            assert!(weak.iter().all(|w| w.upgrade().is_some()));
            drop(values);
            a.step("plain")?;
            assert!(weak.iter().all(|w| w.upgrade().is_none()));
            Ok(())
        })
    })
    .unwrap();
}

#[test]
fn escaped_recipe_and_callback() {
    let mut cases = vec![
        "vela! 0.9; export function build(){const x=fragment { circle! 1 1 1; };return x;}",
        "vela! 0.9; export function build(){function retained(){return 42;}return retained;}",
    ];
    #[cfg(feature="media")]
    cases.push(r#"vela! 0.9; import {sine} from "std:audio"; export function build(){const x=sine(s=>s+1);return x;}"#);
    for src in cases.drain(..) {
        let p = machine().prepare(src).unwrap();
        opened(&p, |m| {
            let result = m.step("build")?;
            let weak = result.weak_owner().unwrap();
            assert!(weak.upgrade().is_some());
            if matches!(&result, Value::Function(_)) {
                assert_eq!(m.invoke(result.clone())?.as_num(), Some(42.));
            }
            drop(result);
            assert!(weak.upgrade().is_some(), "no cycle in {src}");
            let (_, _, cut) = m.vm.globals.trial(true).unwrap();
            assert!(cut > 0 && weak.upgrade().is_none(), "{src}");
            Ok(())
        })
        .unwrap();
    }
}

#[cfg(feature = "scene")]
#[test]
fn sampling_old_frames_does_not_advance_the_instance() {
    use crate::scene::Stats;
    let scene = machine()
        .compile(
            Output::scene(Time(0, 1)),
            r#"vela! 0.9; duration! 3s; svg! "0 0 32 16" {rect! $(4*time) 0 4 8 fill=red;}"#,
        )
        .unwrap();
    let frame = |t| {
        scene
            .frame(Time(t, 1), None, None, &mut Stats::default())
            .unwrap()
            .1
            .pixels
    };
    let old = [frame(0), frame(1), frame(2)];
    assert_ne!(old[0], old[2]);
    opened(&machine().prepare(WORK).unwrap(), |m| {
        for (i, t) in [2, 0, 1, 2].into_iter().enumerate() {
            m.step("ring")?;
            assert_eq!(frame(t), old[t as usize]);
            assert_eq!(m.step("inc")?.as_num(), Some((i + 1) as f64));
        }
        Ok(())
    })
    .unwrap();
}
