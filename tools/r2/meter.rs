use serde_json::json;
use vela_core::{
    program::{InstanceValue as V, ProgramInstance},
    Execution, Options,
};

const WORK: &str = r#"vela! 0.9;
const state={n:0,roots:[]};
const alias=state;
export function inc(){return ++state.n;}
export function id(){return &state;}
export function same(x){return x===&alias;}
export function plain(){const a={x:1};return a.x;}
export function ring(){const a={x:1};a.x=a;return 1;}
export function named(){function f(){return 1;}return f();}
export function make(){let i=10;return ()=>++i;}
export function cycle(){const a={};a.self=a;return a;}
export function intact(a){return a.self===a;}
export function grow(){alias.roots.push(cycle());}
export function verify(){let n=0;for(let i=0;i<state.roots.length;i++){if(intact(state.roots[i])){n++;}}return n;}
"#;

fn main() {
    let name = std::env::args().nth(1).unwrap();
    let mode = std::env::args().nth(2).unwrap();
    let mut opts = Options::default();
    opts.limits.steps = 10_000_000;
    let p = Execution::script(opts.clone()).prepare(WORK).unwrap();
    let names: &[&str] = match name.as_str() {
        "mixed" => &["plain", "ring", "named", "make", "cycle", "inc"],
        "large" => &["ring"],
        _ => &[name.as_str()],
    };
    let mut pauses = Vec::with_capacity(10000);
    let mut rows = Vec::with_capacity(8);
    let root_count = if name == "large" { 10000 } else { 0 };
    let rss0 = rss();
    let base = LIVE.load(Relaxed);
    let mut a = ProgramInstance::new(&p, opts.clone(), usize::MAX).unwrap();
    let V::Handle(keep) = a.call("make", &[], 0.).unwrap() else {
        panic!()
    };
    let id = a.call("id", &[], 0.).unwrap();
    let cycle = a.call("cycle", &[], 0.).unwrap();
    for _ in 0..root_count {
        a.call("grow", &[], 0.).unwrap();
    }
    let initial = a.collect().unwrap();
    let mut elapsed = 0;
    let mut start = Instant::now();
    for i in 1..=1_000_000 {
        drop(a.call(names[(i - 1) % names.len()], &[], 0.).unwrap());
        if let Some(s) = a.last_collection() {
            pauses.push((i, a.pause, s));
        }
        if !matches!(i, 10_000 | 50_000 | 100_000 | 500_000 | 1_000_000) {
            continue;
        }
        elapsed += start.elapsed().as_nanos();
        let live = LIVE.load(Relaxed) - base;
        let r = rss();
        rows.push((i, live, r, elapsed, pauses.len()));
        assert!(
            matches!(a.call_handle(&keep,&[],0.).unwrap(),V::Number(n) if n==10.+rows.len() as f64)
        );
        assert!(matches!(
            a.call("same", std::slice::from_ref(&id), 0.).unwrap(),
            V::Bool(true)
        ));
        assert!(matches!(
            a.call("intact", std::slice::from_ref(&cycle), 0.).unwrap(),
            V::Bool(true)
        ));
        assert!(matches!(a.call("verify",&[],0.).unwrap(),V::Number(n) if n==root_count as f64));
        start = Instant::now();
    }
    drop((cycle, id, keep));
    let final_stats = if mode == "on" { a.collect() } else { None };
    let final_live = LIVE.load(Relaxed) - base;
    a.close();
    let closed = LIVE.load(Relaxed) - base;
    println!(
        "{}",
        json!({"work":name,"mode":mode,"rss0":rss0,"initial":initial,"rows":rows,"pauses":pauses,"final":final_stats,"final_live":final_live,"closed":closed,"rss_end":rss()})
    );
}
