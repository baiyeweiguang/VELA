use vela_core::{
    program::{InstanceValue as V, ProgramInstance},
    Execution, Options, Output, Program,
};

fn machine() -> Execution {
    Execution::script(Options::default())
}
fn open(p: &Program) -> ProgramInstance {
    ProgramInstance::new(p, Options::default(), usize::MAX).unwrap()
}
fn number(v: V) -> f64 {
    let V::Number(n) = v else { panic!("{v:?}") };
    n
}
fn step(a: &mut ProgramInstance, name: &str) -> f64 {
    number(a.call(name, &[], 0.).unwrap())
}

#[test]
fn once_per_generation() {
    let mut builder = machine();
    builder.options.modules.insert("lib.vela".into(),"vela! 0.9; export const arr=[]; const once=arr.push(10); export function add(){return arr.push(1);}".into());
    let p=builder.prepare("vela! 0.9; import {arr as alias,add} from lib; export const k=2; function hidden(){return 1;} export function step(){add();return alias.length;}").unwrap();
    let pkg = machine().run_program(Output::PROGRAM, &p).unwrap();
    let loaded = machine()
        .load_program(std::str::from_utf8(&pkg).unwrap())
        .unwrap();
    for p in [&p, &loaded] {
        let (mut a, mut b) = (open(p), open(p));
        for name in ["hidden", "add", "k", "missing"] {
            assert_eq!(a.call(name, &[], 0.).unwrap_err().code, "E_MODULE");
        }
        assert_eq!(step(&mut a, "step"), 2.);
        assert_eq!(step(&mut a, "step"), 3.);
        assert_eq!(step(&mut b, "step"), 2.);
        a.reset().unwrap();
        assert_eq!(step(&mut a, "step"), 2.);
        assert_eq!(step(&mut b, "step"), 3.);
    }
}

const WORK: &str = r#"vela! 0.9;
const state={n:0,color:"red"};
const alias=state;
export function inc(){return ++state.n;}
export function clock(){return time+state.n;}
export function read(){return state.color;}
export function paint(c){alias.color=c;}
export function make(){let i=10;return ()=>++i;}
export function id(){return &state;}
export function same(x){return x===&alias;}
export function cycle(){const a={};a.self=a;return a;}
export function intact(a){return a.self===a;}
export function fail(){inc();return null.bad;}
"#;

#[test]
fn roots_and_generations() {
    let p = machine().prepare(WORK).unwrap();
    let (mut a, mut b) = (open(&p), open(&p));
    let V::Handle(f) = a.call("make", &[], 0.).unwrap() else {
        panic!()
    };
    let id = a.call("id", &[], 0.).unwrap();
    let cycle = a.call("cycle", &[], 0.).unwrap();
    for i in 1..=2000 {
        drop(a.call("cycle", &[], 0.).unwrap());
        if i % 500 == 0 {
            assert!(a.collect().is_some());
            assert!(matches!(
                a.call("intact", std::slice::from_ref(&cycle), 0.).unwrap(),
                V::Bool(true)
            ));
            assert!(matches!(
                a.call("same", std::slice::from_ref(&id), 0.).unwrap(),
                V::Bool(true)
            ));
            assert_eq!(
                number(a.call_handle(&f, &[], 0.).unwrap()),
                10. + (i / 500) as f64
            );
        }
    }
    drop(cycle);
    assert!(a.collect().unwrap().2 > 0);
    assert!(b.call("same", &[id], 0.).is_err());
    assert!(b.call_handle(&f, &[], 0.).is_err());
    a.reset().unwrap();
    assert!(a.call_handle(&f, &[], 0.).is_err());
    let V::Handle(new) = a.call("make", &[], 0.).unwrap() else {
        panic!()
    };
    a.close();
    assert!(b.call_handle(&new, &[], 0.).is_err());
}

#[test]
fn recovery_and_limits() {
    let p = machine().prepare(WORK).unwrap();
    let mut a = open(&p);
    assert_eq!(a.call("fail", &[], 0.).unwrap_err().code, "E_TYPE");
    a.set_cancel(Some(Box::new(|| Ok(true))));
    assert_eq!(a.call("inc", &[], 0.).unwrap_err().code, "E_BUDGET");
    a.set_cancel(None);
    assert_eq!(step(&mut a, "inc"), 2.);
    for t in [2., 0., 1., 2.] {
        assert_eq!(number(a.call("clock", &[], t).unwrap()), 2. + t);
    }
    assert!(a.call("inc", &[], f64::NAN).is_err());
    let init = usize::MAX - open(&p).remaining_allocation();
    let mut b = ProgramInstance::new(&p, Options::default(), init + 512).unwrap();
    assert_eq!(step(&mut b, "inc"), 1.);
    for _ in 0..10 {
        let _ = b.call("inc", &[], 0.);
    }
    assert_eq!(b.call("inc", &[], 0.).unwrap_err().code, "E_BUDGET");
    b.reset().unwrap();
    assert_eq!(step(&mut b, "inc"), 1.);
}

#[cfg(feature = "scene")]
#[test]
fn independent_out_of_order_frames() {
    use vela_core::{
        scene::{Bindings, CancelToken, FrameSpec, Time},
        session::{Engine, Files, Patch, Product, Query},
    };
    let s = r#"vela! 0.9; duration! 3s; svg! "0 0 16 8" {rect! $(4*time) 0 4 8 fill=red;}"#;
    let e = Engine::default();
    let open = |e: &Engine, s: &str| {
        e.open("a.vela", Files::from([("a.vela".into(), s.into())]))
            .unwrap()
    };
    let r = open(&e, s);
    let b = e
        .revise(&r, vec![Patch::replace("a.vela", s.replace("red", "blue"))])
        .unwrap();
    let frame = |e: &Engine, r: &_, t| {
        let res = e
            .evaluate(
                r,
                &Bindings::new(),
                Query::Frame(FrameSpec {
                    at: Time(t, 1),
                    viewport_px: [16, 8],
                    roi_px: None,
                }),
                &CancelToken::default(),
            )
            .unwrap();
        let Product::Frame(f) = res.product else {
            panic!()
        };
        (f.pixels, res.stats)
    };
    let mut a = self::open(&machine().prepare(WORK).unwrap());
    for (rev, col) in [(&r, "red"), (&b, "blue"), (&r, "red")] {
        for t in [2, 0, 1, 2] {
            let (pix, _) = frame(&e, rev, t);
            let fresh = Engine::default();
            assert_eq!(
                pix,
                frame(&fresh, &open(&fresh, &s.replace("red", col)), t).0
            );
            assert_eq!(step(&mut a, "clock"), 0.);
        }
    }
    let other = Engine::default();
    let cold = open(&other, s);
    std::thread::scope(|scope| {
        let mut jobs = vec![];
        for t in [2, 0, 1, 2] {
            let (e, r, f) = (&other, &cold, &frame);
            jobs.push(scope.spawn(move || f(e, r, t).0));
        }
        assert_eq!(step(&mut a, "inc"), 1.);
        for (j, t) in jobs.into_iter().zip([2, 0, 1, 2]) {
            assert_eq!(j.join().unwrap(), frame(&e, &r, t).0);
        }
    });
    assert_eq!(step(&mut a, "clock"), 1.);
}

#[test]
fn single_call_budget_and_output() {
    let mut opts = Options::default();
    opts.limits.steps = 10000;
    let p = Execution::script(opts.clone())
        .prepare(
            r#"vela! 0.9;
    import {println} from "std:io";
    export function long(){println("partial");let n=0;for(let i=0;i<50000;i++){n++;}return n;}
    export function short(){println("ok");return 1;}"#,
        )
        .unwrap();
    let mut a = ProgramInstance::new(&p, opts, usize::MAX).unwrap();
    assert_eq!(a.call("long", &[], 0.).unwrap_err().code, "E_BUDGET");
    assert!(a.take_stdout().is_empty());
    assert_eq!(step(&mut a, "short"), 1.);
    assert_eq!(a.take_stdout(), b"ok\n");
}

#[cfg(feature = "scene")]
#[test]
fn parallel_sample_clocks_do_not_touch_calls() {
    use vela_core::scene::Time;
    let mut a = open(&machine().prepare(WORK).unwrap());
    let p = Execution::new(Options::default())
        .prepare(
            r#"vela! 0.9;
    import {pcm} from "std:audio";
    duration! 3s;
    svg! "0 0 16 8" {rect! $(4*time) 0 4 8 fill=red; sound! $(pcm('2ms',s=>time*.1));}"#,
        )
        .unwrap();
    let sample = |t| {
        let mut vm = Execution::new(Options::default());
        vm.run_program(Output::scene(Time(t, 1)), &p).unwrap();
        vm.audio.pcm.clone()
    };
    std::thread::scope(|s| {
        let jobs = [2, 0, 1, 2].map(|t| s.spawn(move || sample(t)));
        assert_eq!(step(&mut a, "inc"), 1.);
        let reference = sample(0);
        assert!(reference.iter().any(|&x| x != 0));
        for job in jobs {
            assert_eq!(job.join().unwrap(), reference);
        }
    });
    assert_eq!(step(&mut a, "clock"), 1.);
}
