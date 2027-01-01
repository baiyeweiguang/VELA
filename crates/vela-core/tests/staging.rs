//! Observation legality is a property of the program, independent of the
//! selected sample. Optimized and ordinary evaluation must agree.
use std::sync::Arc;
use vela_core::{
    scene::{Bindings, CancelToken, FrameSpec, Time},
    session::{Engine, Files, Patch, Product, Query},
    Execution, Options, Output,
};

fn error(body: &str, code: &str) {
    let source = format!(
        r#"vela! 0.9; import {{pcm as toPCM}} from "std:audio"; svg! "0 0 64 64" {{{body}}}"#
    );
    let doc = Execution::new(Options::default())
        .compile(Output::SVG, &source)
        .err()
        .unwrap_or_else(|| panic!("Expected {code} from {body}"));
    assert_eq!(doc.code, code, "{body} {doc:?}");
    let entry = Engine::default()
        .open(
            "main.vela",
            Files::from([("main.vela".into(), Arc::from(source))]),
        )
        .unwrap_err();
    assert_eq!(entry.code, code, "{body} {entry:?}");
    assert!(doc.at > 0);
}

#[test]
fn bounded_controls_and_local_scratch_are_valid() {
    for body in [
        "for(let i=0;i<Math.min(10,time);i++){circle! $i 5 1;}",
        "const n=time>0?2:7; for(let i=0;i<n;i++){circle! $i 5 1;}",
        "const n=Math.floor(time%7); for(let i=0;i<n;i++){circle! $i 5 1;}",
        "const a=[time,1]; for(const x of a){circle! $x 1 1;}",
        "const a=[0,1].map(x=>x+time);for(const x of a){circle! $x 1 1;}",
        "const a=[];if(time>0){a.push(time);}for(const x of a){circle! $x 1 1;}",
        "for(let i=0;i<time && i<5;i++){circle! $i 5 1;}",
        "function f(t){let x=0;if(t>0){x++;} return x;} circle! $(f(time)) 0 1;",
        "function f(n){if(n<=0)return 0;return 1+f(n-1);} circle! $(f(Math.min(4,Math.floor(time)))) 0 1;",
        "const a=timeline(time,2); for(let i=0;i<5*a.progress;i++){circle! $i 1 1;}",
        "const p=time===0?1:1/time; circle! $p 1 1;",
        "const moves=[()=>time]; circle! $(moves[0]()) 1 1;",
        "const moves={x:()=>time}; circle! $(moves.x()) 1 1;",
        "const a=Array.from({length:Math.min(time,4)},(_,i)=>i);for(const x of a){circle! $x 1 1;}",
    ] {
        let src=format!(r#"vela! 0.9; import {{pcm as toPCM}} from "std:audio"; svg! "0 0 64 64" {{{body}}}"#);
        let mut vm=Execution::new(Options::default());
        vm.compile(Output::scene(Time(1,1)),&src).unwrap_or_else(|e|panic!("{body}: {e:?}"));
        assert!(vm.reads_time(),"{body}");
    }
}
#[test]
fn unbounded_observations_fail_before_first_frame() {
    for body in [
        "for(let i=0;i<time;i++){circle! $i 1 1;}",
        "let n=1; for(let i=0;i<n;i++){n=time;}",
        "let i=0; while(true){if(i++>=time) break;}",
        "for(let i=0;i<Math.min(time,i+1);i++){circle! $i 1 1;}",
        "function again(){if(time<=0)return 0;return again();} circle! $(again()) 1 1;",
        "const n=Math.floor(time); for(let i=0;i<n;i++){circle! $i 5 1;}",
        "function n(t){return Math.floor(t);} for(let i=0;i<n(time);i++){circle! $i 5 1;}",
        "const a=[]; let i=0; while(i<time){a.push(i);i++;}",
        "const a=Array.from({length:Math.floor(time)},(_,i)=>i);",
        "const a=[]; a[Math.floor(time)]=0;",
        "const a=[time]; for(const value of a){a.push(value);}",
        "const a=timeline(time,2); for(let i=0;i<a.iteration;i++){circle! $i 1 1;}",
        "const a=timeline(time,time+1); for(let i=0;i<a.time;i++){circle! $i 1 1;}",
        "for(let i=0;i<1/(time%1);i++){circle! $i 1 1;}",
        "for(let i=0; i<state.players.length; i++){circle! $i 1 1;}",
        "for(let i=0; i<Math.min(4,time); i++){i--;}",
        "function f(n){if(n<=0)return 0; return 1+f(n-1);} circle! $(f(Math.floor(time))) 1 1;",
    ] {
        error(body, "E_STAGE_BOUND")
    }
    error("if (time>1){circle! $missing 0 1;}", "E_NAME");
    error("if (time>1){ sound! $(toPCM('1ms',t=>0)); }", "E_STAGE");
    error("sound! $(toPCM('1ms',t=>0)) begin=$time;", "E_STAGE");
    error(
        "let z=0; function f(t){z++; return t;} circle! $(f(time)) 1 1;",
        "E_STAGE_EFFECT",
    );
    for args in ["{easing:bad}", "opt", "{...opt}"] {
        let body=format!("let z=0; const bad=u=>{{z++;return u;}}; const opt={{}}; opt.easing=bad; const v=keyframes(time,[[0,0],[1,1]],{args});");
        error(&body, "E_STAGE_EFFECT");
    }
}

#[test]
fn lexical_calls_and_contracts_preserve_regional_work_across_revisions() {
    let source = r#"vela! 0.9;
        params!(n:ℕ[1,10000]=10000) where {n>1;}
        const base=10;
        function x(t){ const y=Math.sin(t); return base+y; }
        const move=t=>x(t);
        svg! "0 0 1000 1000" {
            for(let i=0;i<n;i++){rect! $(i%100*10) $(Math.floor(i/100)*10) 6 6 fill=red;}
            circle! $(move(time)) 5 2 fill=blue;
        }"#;
    let engine = Engine::default();
    let a = engine
        .open(
            "main.vela",
            Files::from([("main.vela".into(), Arc::from(source))]),
        )
        .unwrap();
    let observed = |revision, bindings: &Bindings| {
        engine.evaluate(
            revision,
            bindings,
            Query::Frame(FrameSpec {
                at: Time(1, 2),
                viewport_px: [1000, 1000],
                roi_px: Some([8, 4, 8, 8]),
            }),
            &CancelToken::default(),
        )
    };
    let first = observed(&a, &Bindings::default()).unwrap();
    assert!(first.stats.0["scene_nodes_skipped"] > 9000);
    assert_eq!(
        observed(&a, &Bindings::from([("n".into(), 1.)]))
            .err()
            .unwrap()
            .code,
        "E_PARAM"
    );
    let b = engine
        .revise(
            &a,
            vec![Patch::replace(
                "main.vela",
                source.replace("base+y", "base+50+y"),
            )],
        )
        .unwrap();
    let second = observed(&b, &Bindings::default()).unwrap();
    assert!(b.compile_stats().0["frontend_reused_ops"] > 5);
    let (Product::Frame(blue), Product::Frame(red)) = (first.product, second.product) else {
        panic!()
    };
    assert_ne!(blue, red);
}

#[test]
fn nested_shadowing_and_guarded_calls_match_the_general_vm() {
    let source = r#"vela! 0.9;
        const x=12;
        function f(t){ if(t===0)return x; return x+2/t;}
        svg! "0 0 32 2" {for(let x=0;x<2;x++){rect! $(f(time)) $x 1 1;}}"#;
    for t in [Time(0, 1), Time(1, 1)] {
        let image = |numeric| {
            let mut vm = Execution::new(Options {
                numeric,
                ..Default::default()
            });
            let program = vm.compile(Output::scene(t), source).unwrap();
            program
                .frame(t, None, None, &mut Default::default())
                .unwrap()
                .1
        };
        assert_eq!(image(true), image(false));
    }
}

#[test]
fn dependencies_follow_imported_functions_back_to_the_callee() {
    let source = r#"vela! 0.9; import {draw} from "./lib.vela"; svg! "0 0 64 64"{draw(time);}"#;
    let lib = "vela! 0.9; export macro draw(n){ for(let i=0;i<n;i++){circle! $i 3 1;} }";
    let err = Execution::new(Options {
        modules: std::collections::HashMap::from([("lib.vela".into(), lib.into())]),
        ..Options::default()
    })
    .compile(Output::SVG, source)
    .unwrap_err();
    assert_eq!(err.code, "E_STAGE_BOUND");
    assert_eq!(err.file, Some(1));
    assert_eq!(
        err.details["observation_inputs"],
        serde_json::json!(["time"])
    );
    assert_eq!(err.call_files, vec![0]);
    assert_eq!(err.stack[0].0, "draw");
    assert!(err.stack[0].1 >= source.find("draw(time)").unwrap());
}

#[test]
fn dynamic_errors_name_inputs_and_point_back_to_the_write() {
    let source = r#"vela! 0.9; let v=0;
        function change(t) { v++; return t; }
        const read = t => change(t);
        svg! "0 0 32 2" {circle! $(read(state.x + viewport.width)) 1 1;}"#;
    let err = Execution::new(Options::default())
        .compile(Output::SVG, source)
        .unwrap_err();
    assert_eq!(err.code, "E_STAGE_EFFECT");
    assert_eq!(
        err.details["observation_inputs"],
        serde_json::json!(["state", "viewport"])
    );
    assert_eq!(
        err.stack
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        vec!["read", "change"]
    );
    let at = source.find("v++").unwrap();
    assert!((at..at + 3).contains(&err.at), "{err:?}");
}

#[test]
fn imported_numeric_calls_keep_their_lexical_module_across_edits() {
    let main = r#"vela! 0.9; import {shift as x} from "./a.vela";
        const base=1; svg! "0 0 32 2" {rect! $(x(time)) 0 1 2 fill=red;}"#;
    let a = r#"vela! 0.9; import {calc} from "./b.vela";
        const base=2; export function shift(t){return base+calc(t);}"#;
    let b = "vela! 0.9; const base=3; export function calc(t){return base+t;}";
    let engine = Engine::default();
    let files = Files::from([
        ("main.vela".into(), Arc::from(main)),
        ("a.vela".into(), Arc::from(a)),
        ("b.vela".into(), Arc::from(b)),
    ]);
    let first = engine.open("main.vela", files).unwrap();
    let second = engine
        .revise(&first, vec![Patch::replace("b.vela", b.replace("3", "4"))])
        .unwrap();
    for (revision, x) in [(&second, 7), (&first, 6)] {
        assert!(revision.compile_stats().0["frontend_lowered_ops"] > 0);
        let result = engine
            .evaluate(
                revision,
                &Bindings::default(),
                Query::Frame(FrameSpec {
                    at: Time(1, 1),
                    viewport_px: [32, 2],
                    roi_px: Some([x, 0, 1, 1]),
                }),
                &CancelToken::default(),
            )
            .unwrap();
        let Product::Frame(frame) = result.product else {
            panic!()
        };
        assert_eq!(frame.pixels.as_ref(), &[255, 0, 0, 255]);
    }
}

#[test]
fn state_projection_keeps_reads_through_aliases_calls_and_enumeration() {
    use serde_json::json;
    let engine = Engine::default();
    for (code, expr) in [
        ("", "state.player.x"),
        ("const p=state.player;", "p.x"),
        ("const p=state;", "p.player.x"),
        ("const {player:{x}}=state;", "x"),
        ("function read(p){return p.player.x;}", "read(state)"),
        ("function read(){return state.player;}", "read().x"),
        ("const p={...state};", "p.player.x"),
        ("const p={x:()=>state.player.x}; const {x}=p;", "x()"),
        ("const k='play'+'er';", "state[k].x"),
        ("", "Object.keys(state).length"),
    ] {
        let src = format!(r#"vela! 0.9; {code} svg! "0 0 10 10" {{rect! $({expr}) 0 1 1;}}"#);
        let rev = engine
            .open(
                "main.vela",
                Files::from([("main.vela".into(), Arc::from(src))]),
            )
            .unwrap();
        let sample = |x, noise| {
            let mut host = json!({"player":{"x":x},"extra":noise})
                .as_object()
                .unwrap()
                .clone();
            if x == 3 {
                host.insert("more".into(), json!(1));
            }
            let inputs = vela_core::Inputs {
                state: Some(host),
                ..Default::default()
            };
            engine
                .evaluate(
                    &rev,
                    &Bindings::default(),
                    Query::Svg(Time(0, 1)).with_inputs(inputs),
                    &CancelToken::default(),
                )
                .unwrap_or_else(|e| panic!("{code} {expr} {e:?}"))
        };
        let first = sample(2, 0);
        if expr == "state.player.x" || code.starts_with("const p=state.player;") {
            assert_eq!(first.input_sha256, sample(2, 1).input_sha256);
        }
        for (response, x) in [(first, 2), (sample(3, 0), 3), (sample(2, 0), 2)] {
            let Product::Svg(svg) = response.product else {
                panic!()
            };
            let text = std::str::from_utf8(&svg).unwrap();
            assert!(text.contains(&format!("x=\"{x}\"")), "{code} {expr} {text}");
        }
    }
}

#[test]
fn composed_audio_callbacks_keep_the_audio_clock_out_of_visual_scheduling() {
    let render = |expression| {
        let source = format!(
            r#"vela! 0.9; import {{pcm as toPCM}} from "std:audio"; import {{ gain }} from "std:audio";
            const w=gain(t=>{expression},.5); svg! {{ sound! $(toPCM('10ms',w)); }}"#
        );
        let mut vm = Execution::new(Options::default());
        vm.compile(Output::EXPORT, &source).unwrap();
        assert!(!vm.reads_time());
        std::mem::take(&mut vm.audio.pcm)
    };
    let samples = render("time");
    assert!(samples.iter().any(|&b| b != 0));
    assert_eq!(samples, render("t"));
}

#[test]
fn observation_dependencies_survive_aliases_and_callable_choices() {
    let code = [
        ("const a=[1];const b=a;b[0]=time;", "a[0]"),
        ("const a={n:1};const k='n';const b=a;b[k]=time;", "a.n"),
        ("const a=[1];const {row}={row:a};row[0]=time;", "a[0]"),
        ("const a=[1];const b=[a];b[0][0]=time;", "a[0]"),
        ("const a=[1];const b=[a];a[0]=time;", "b[0][0]"),
        ("const a=[1];const b=true?a:[2];b[0]=time;", "a[0]"),
        ("const a=[1];const b=[a,[2]][1-1];b[0]=time;", "a[0]"),
        ("const a=[1];const get=()=>a;get()[0]=time;", "a[0]"),
        ("const a=[1];function put(b){b[0]=time;}put(a);", "a[0]"),
        (
            "const a=Array.from({length:1},()=>1);const b=a;b[0]=time;",
            "a[0]",
        ),
        ("const a=[1].map(x=>x);const b=a;b.fill(time);", "a[0]"),
        ("const a=[];const b=a;b.push(time);", "a[0]"),
        ("const a=new Map();const b=a;b.set('n',time);", "a.get('n')"),
        ("const a=[];const b=a;b.push(()=>time);", "a[0]()"),
        ("const a=[()=>time,()=>1];", "a[1-1]()"),
        ("const a=new Map([['n',()=>time]]);", "a.get('n')()"),
        ("const get=true?(()=>time):(()=>1);", "get()"),
        ("const get=x=>()=>x;const f=get(time);", "f()"),
        ("const get=x=>()=>time;const a=[1].map(get);", "a[0]()"),
        ("const a=[1];for(const b of [a]){b[0]=time;}", "a[0]"),
        ("const a=[1];const b={a};b.self=b;b.self.a[0]=time;", "a[0]"),
    ];
    for (setup, n) in code {
        for (body, expected) in [
            (format!("duration! $({n}+1); svg!;"), "E_STAGE"),
            (
                format!("svg! {{for(let i=0;i<{n};i++){{circle! $i 0 1;}}}}"),
                "E_STAGE_BOUND",
            ),
        ] {
            let source = format!("vela! 0.9; {setup} {body}");
            let err = Engine::default()
                .open(
                    "main.vela",
                    Files::from([("main.vela".into(), Arc::from(source.as_str()))]),
                )
                .expect_err(&source);
            assert_eq!(err.code, expected, "{source}: {err:?}");
            assert!(err.message.contains("depends on time"), "{source}: {err:?}");
        }
    }
    for body in [
        "const a=[time]; const b=a; for(const value of a){b.push(value);}",
        "const a=[time]; const b=a; for(let i=0;i<a.length;i++){b.push(i);}",
        "const a=[1]; const b=a; for(let i=0;i<a[0];i++){b[0]=time;}",
        "const a=[1]; const n=()=>a[0]; for(let i=0;i<n();i++){a[0]=time;}",
    ] {
        error(body, "E_STAGE_BOUND");
    }
}

#[test]
fn revising_an_alias_matches_cold_staging_and_preserves_old_frames() {
    let program = |value: &str| {
        format!(
            r#"vela! 0.9; const a=[1]; const box={{a}}; const b=box.a;
        b[0]={value}; svg! "0 0 8 8" {{for(let i=0;i<a[0];i++){{rect! $i 0 1 1;}}}}"#
        )
    };
    let files = |value| Files::from([("main.vela".into(), Arc::from(program(value)))]);
    let cache = Engine::default();
    let a = cache.open("main.vela", files("1")).unwrap();
    let edit = |value| cache.revise(&a, vec![Patch::replace("main.vela", program(value))]);
    let bad = edit("time").unwrap_err();
    let cold = Engine::default()
        .open("main.vela", files("time"))
        .unwrap_err();
    assert_eq!(bad.code, "E_STAGE_BOUND");
    assert_eq!(
        (bad.code, bad.origin, bad.message),
        (cold.code, cold.origin, cold.message)
    );
    let fixed = "Math.min(4,time)";
    let b = edit(fixed).unwrap();
    let fresh = Engine::default();
    let c = fresh.open("main.vela", files(fixed)).unwrap();
    let render = |engine: &Engine, revision, time| {
        let result = engine
            .evaluate(
                revision,
                &Bindings::default(),
                Query::Svg(Time(time, 1)),
                &CancelToken::default(),
            )
            .unwrap();
        let Product::Svg(svg) = result.product else {
            panic!()
        };
        svg
    };
    let first = render(&cache, &a, 2);
    for time in [0, 2, 8, 2] {
        let warm = render(&cache, &b, time);
        assert_eq!(warm, render(&fresh, &c, time));
        assert_ne!(warm, first);
    }
    assert_eq!(first, render(&cache, &a, 8));
}

#[test]
fn deferred_bodies_and_aliases_survive_shallow_collection_operations() {
    for container in [
        "[f].concat([])",
        "[].concat([f])",
        "[[f]].flat()",
        "Object.values({k:f})",
    ] {
        let src = format!(
            "vela! 0.9; const f=fragment{{circle! $time 1 1;}}; svg!{{emit! $({container}[0]);}}"
        );
        let mut vm = Execution::new(Options::default());
        let scene = vm
            .compile(Output::scene(Time(0, 1)).preserve_svg(), &src)
            .unwrap();
        assert!(vm.reads_time(), "{src}");
        let xml = scene.svg(Time(1, 1), &mut Default::default()).unwrap();
        assert!(
            String::from_utf8(xml).unwrap().contains("cx=\"1\""),
            "{src}"
        );
        error(
            &format!(
                "const f={{x:1}}; const g=fragment{{const a={container}[0];a.x++;}};emit! $(g);"
            ),
            "E_STAGE_EFFECT",
        );
    }
    error(
        "const f=fragment{circle! $missing 1 1;};if(time>0){emit! $([f].concat([])[0]);}",
        "E_NAME",
    );
    error(
        "const f=fragment{sound! $(toPCM('1ms',s=>.25));};emit! $([f,circle(1,2,3)].concat([])[time?0:1]);",
        "E_STAGE",
    );
    error(
        "const obj={x:1};function read(t){const x=obj;x.x+=t;return x.x;}circle! $(read(time)) 1 1;",
        "E_STAGE_EFFECT",
    );
    error(
        "const obj={x:1};function read(t,x){x.x+=t;return x.x;}circle! $(read(time,obj)) 1 1;",
        "E_STAGE_EFFECT",
    );
}

#[test]
fn conditional_overwrites_join_incoming_bindings() {
    for overwrite in [
        "if(false){x=0;}",
        "if(true){}else{x=0;}",
        "false && (x=0);",
        "true ? 1 : (x=0);",
        "for(let j=0;j<0;j++){x=0;}",
    ] {
        error(
            &format!("let x=time;{overwrite}sound! $(toPCM('1ms',s=>.25)) begin=$x;"),
            "E_STAGE",
        );
        error(
            &format!("let x=time;{overwrite}for(let i=0;i<x;i++)circle! $i 0 1;"),
            "E_STAGE_BOUND",
        );
    }
    let mut vm = Execution::new(Options::default());
    let src = "vela! 0.9; import {pcm as toPCM} from \"std:audio\";params!(a:ℕ[0,1]=0) let x=time;if(a){x=0;}svg!{sound! $(toPCM('1ms',s=>x/10));}";
    assert_eq!(vm.prepare(src).err().unwrap().code, "E_STAGE");
    for overwrite in ["x=0;", "if(true){x=0;}else{x=1;}"] {
        let src = format!("vela! 0.9; import {{pcm as toPCM}} from \"std:audio\";let x=time;{overwrite}svg!{{sound! $(toPCM('1ms',s=>.25)) begin=$x;}}");
        Execution::new(Options::default()).prepare(&src).unwrap();
    }
}

#[test]
fn dynamic_loops_respect_the_execution_budget() {
    let mut opts = Options::default();
    opts.inputs.state = Some(serde_json::from_str(r#"{"xs":[2,4]}"#).unwrap());
    let source = r#"vela! 0.9; svg! {for(const x of state.xs){circle! $x 1 1;}}"#;
    let xml = Execution::new(opts.clone())
        .compile(Output::SVG, source)
        .unwrap();
    assert_eq!(
        String::from_utf8(xml).unwrap().matches("<circle").count(),
        2
    );
    opts.limits.steps = 1000;
    let indexed = "vela! 0.9; svg! {for(let i=0;i<state.xs.length;i++){circle! $i 1 1;}}";
    let mut vm = Execution::new(opts.clone());
    let p = vm.prepare(indexed).unwrap();
    let xml = vm.run_program(Output::SVG, &p).unwrap();
    assert_eq!(
        String::from_utf8(xml).unwrap().matches("<circle").count(),
        2
    );
    let err = Execution::new(Options::default())
        .run_program(Output::SVG, &p)
        .unwrap_err();
    assert_eq!(err.code, "E_STAGE_BOUND");
    let bad = "vela! 0.9;svg!{while(time>=0){}}";
    let err = Execution::new(opts).compile(Output::SVG, bad).unwrap_err();
    assert_eq!(err.code, "E_BUDGET");
}
