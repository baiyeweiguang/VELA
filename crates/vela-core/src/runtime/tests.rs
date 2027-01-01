use crate::{Execution, Options, Result};

fn rendered(code: &str) -> Result<String> {
    let mut vm = Execution::new(Options::default());
    let bytes = vm.compile(crate::Output::SVG, &format!("vela! 0.7; svg! {{ {code} }}"))?;
    Ok(String::from_utf8(bytes).unwrap())
}

#[test]
fn loop_cells_are_isolated_when_captured() {
    let svg = rendered(
        r#"
        const readers=[];
        for (let i=0;i<4;i++) {
            if (i===2) {continue;}
            readers.push(()=>i);
        }
        text! { characters! $(readers.map(f=>f()).join(",")); }
    "#,
    )
    .unwrap();
    assert!(svg.contains(">0,1,3</text>"), "{svg}");
}

#[test]
fn assignment_preserves_receiver_and_evaluation_order() {
    let svg = rendered(
        r#"
        const old=[7];
        let a=old, count=0;
        function swap(){a=[5]; return 2;}
        a[count++]+=swap();
        text! { characters! $([old[0],a[0],count].join(",")); }
    "#,
    )
    .unwrap();
    assert!(svg.contains(">9,5,1</text>"), "{svg}");
}

#[test]
fn compound_instructions_short_circuit_and_preserve_the_selected_operand() {
    let svg = rendered(
        r#"
        const zero=0, one=1;
        let calls=0;
        zero &&= ++calls;
        zero ??= ++calls;
        one ||= ++calls;
        const items=[null, 0, 5];
        let index=0;
        items[index++] ??= ++calls;
        items[index++] ||= ++calls;
        items[index++] &&= ++calls;
        let value=2;
        value **= 5;
        value >>>= 2;
        text! { characters! $([calls,index,...items,value].join(",")); }
    "#,
    )
    .unwrap();
    assert!(svg.contains(">3,3,1,2,3,8</text>"), "{svg}");
}

#[test]
fn declaration_indices_cover_switch_hoisting_and_nested_loop_patterns() {
    let svg = rendered(
        r#"
        const readers=[];
        for (const [x,{y}] of [[1,{y:2}],[3,{y:4}]]) {
            switch(x) {
                case 1: readers.push(sum); break;
                default: readers.push(sum);
                function sum() { return x+y; }
            }
        }
        text! { characters! $(readers.map(f=>f()).join(",")); }
    "#,
    )
    .unwrap();
    assert!(svg.contains(">3,7</text>"), "{svg}");
    let err =
        rendered("const x=2; switch(1){case 1: const result=x; break; default: const [x]=[4];}")
            .unwrap_err();
    assert_eq!(err.code, "E_UNINITIALIZED");
}

#[test]
fn lexical_defaults_and_temporal_dead_zone() {
    let svg = rendered(
        r#"
        function f(a,b=a*2,...xs){return [b,...xs];}
        const [x,...rest]=f(4,undefined,6,7);
        text! { characters! $([x,...rest].join(",")); }
    "#,
    )
    .unwrap();
    assert!(svg.contains(">8,6,7</text>"), "{svg}");
    let err = rendered("const y=1; function f(x=y,y=2){return x;} f();").unwrap_err();
    assert_eq!(err.code, "E_UNINITIALIZED");
}

#[test]
fn optional_chain_skips_keys_and_arguments_only_within_the_chain() {
    let svg = rendered(
        r#"
        let n=0;
        const a=null;
        const x=a?.[n++].f(++n) ?? 4;
        text! { characters! $(x+n); }
    "#,
    )
    .unwrap();
    assert!(svg.contains(">4</text>"), "{svg}");
    assert_eq!(
        rendered("const a=null; const b=(a?.x).y;")
            .unwrap_err()
            .code,
        "E_TYPE"
    );
}

#[test]
fn recursion_respects_the_configured_depth() {
    let mut options = Options::default();
    options.limits.depth = 72;
    let mut vm = Execution::new(options);
    let err = vm
        .compile(
            crate::Output::SVG,
            "vela! 0.7; function f(){return f();} svg! {f();}",
        )
        .unwrap_err();
    assert_eq!(err.code, "E_BUDGET");
    assert_eq!(err.details["budget"]["metric"], "depth");
    assert_eq!(err.stack.len(), 72);
    assert!(vm.stack.is_empty());
}

fn compare_numeric(body: &str) {
    let source =
        format!(r#"vela! 0.7; import {{pcm as toPCM,noise}} from "std:audio"; svg! {{ {body} }}"#);
    let run = |numeric| {
        let mut vm = Execution::new(Options {
            numeric,
            ..Options::default()
        });
        let svg = vm.compile(crate::Output::SVG, &source).unwrap();
        assert_eq!(vm.numeric_engine.calls() > 0, numeric, "{body}");
        (
            svg,
            vm.budget.steps,
            vm.budget.allocated,
            vm.random.random_calls,
            vm.audio.pcm.clone(),
        )
    };
    assert_eq!(run(false), run(true));
}

#[test]
#[cfg(feature = "media")]
fn numeric_registers_match_ordinary_calls_including_logical_budgets() {
    compare_numeric(
        r#"
        const a=[.1,.044,.012,.009];
        sound! $(toPCM('1ms',s=>{
            const w=1382*s;
            let y=0;
            for(let k=0;k<4;k++){y+=a[k]*Math.sin((k+1)*w);}
            return y;
        }));
    "#,
    );
    compare_numeric(
        r#"
        let p=.02,q=.01;
        const wave=(s,n)=>{
            const y=.75*p-.65*q+.03*noise(n,1);
            q=p; p=y;
            return [p,q];
        };
        sound! $(toPCM('1ms',wave,2));
        sound! $(toPCM('1ms',wave,2)) begin=1ms;
        text! { characters! $(p+","+q); }
    "#,
    );
    compare_numeric(
        r#"
        const {sin, PI, exp, min}=Math;
        const env=s=>min(1,s/.001)*exp(-25*s);
        function tone(s,f){return .1*env(s)*sin(2*PI*f*s);}
        sound! $(toPCM('1ms',(s,n)=>[tone(s,330),tone(s,440)],2));
    "#,
    );
}

#[test]
fn specialization_respects_changed_types_mutations_and_default_arguments() {
    compare_numeric(
        r#"
        let y=0;
        const a=[1,2];
        function f(i,k=2){y+=k*a[i%2];return y;}
        for(let i=0;i<24;i++){f(i);}
        a[0]=5; y=3;
        for(let i=0;i<24;i++){f(i);}
        text! { characters! $([f(0,4),y].join(",")); }
    "#,
    );
    #[cfg(feature = "media")]
    compare_numeric(
        r#"
        let count=0;
        const a=[.01,.04,.06,.03,".05"];
        sound! $(toPCM('1ms',(s,n)=>{count+=1;return a[n%5]*2;}));
        text! { characters! $count; }
    "#,
    );
    compare_numeric(
        r#"
        function f(x){return x+1;}
        let sum=0;
        for(let i=0;i<32;i++){sum+=f(i);}
        text! { characters! $(f("v")+sum); }
    "#,
    );
}

#[test]
#[cfg(feature = "media")]
fn numeric_fallback_reports_the_same_failure_inside_a_loop() {
    let src = "vela! 0.7; import {pcm as toPCM} from \"std:audio\"; svg! {let x=0; sound! $(toPCM('1ms',(s,n)=>{x+=1;return 1/(x-9);}));}";
    for limit in [100, 165, 200_000] {
        let run = |numeric| {
            let mut opts = Options {
                numeric,
                ..Options::default()
            };
            opts.limits.steps = limit;
            let mut vm = Execution::new(opts);
            let err = vm.compile(crate::Output::SVG, src).unwrap_err();
            (
                err.code,
                err.at,
                err.stack,
                err.details,
                vm.budget.steps,
                vm.budget.allocated,
            )
        };
        assert_eq!(run(false), run(true));
    }
}

#[test]
fn unused_callback_positions_do_not_prevent_numeric_evaluation() {
    compare_numeric(
        r#"
        const xs=Array.from({length:48},(_,n)=>n);
        const ys=xs.map(x=>x*2);
        const z=ys.reduce((a,b)=>a+b,0);
        text! { characters! $z; }
    "#,
    );
}

#[test]
#[cfg(feature = "media")]
fn committed_iterations_exclude_an_update_or_do_while_that_fails() {
    for body in [
        "let i=0; do { g! x=$i; sound! $(toPCM('1ms',s=>0)); i++; } while(missing());",
        "for(let i=0;i<2;missing()){ g! x=$i; sound! $(toPCM('1ms',s=>0)); continue; }",
    ] {
        let mut vm = Execution::new(Options {
            steps: true,
            ..Options::default()
        });
        let e = vm
            .compile(
                crate::Output::SVG,
                &format!(
                    "vela! 0.7; import {{pcm as toPCM}} from \"std:audio\"; svg! {{ {body} }}"
                ),
            )
            .unwrap_err();
        assert_eq!(e.code, "E_NAME");
        assert!(vm.audio.events.is_empty());
        assert!(!crate::serialize(&vm.document.nodes).contains("<g "));
        assert!(vm
            .trace
            .events
            .iter()
            .all(|e| e["kind"] != "node" || e["name"] != "loop"));
    }
}

#[test]
fn cycles_release_lexical_and_container_references_even_when_compilation_fails() {
    use crate::Value;
    use std::rc::Rc;

    for body in [
        "let a=[probe]; a.push(a); a=null;",
        "let a=[probe]; a.unshift(a.values()); a=null;",
        "let a=[probe,0]; a[1]=a; a=null;",
        "let a=[probe,0]; a.fill(a,1); a=null;",
        "let a=[probe]; a.splice(0,0,a); a=null;",
        "let o={x:probe}; o.self=o; o=null;",
        "let m=new Map(); m.set(m,probe); m=null;",
        "let s=new Set([probe]); s.add(s); s=null;",
        "const x=probe; const f=[()=>x];",
        "const x=probe; const callback={f:()=>x};",
#[cfg(feature = "media")]
        "const x=probe; const wave=sine(s=>x.length+1);",
        "function make(){let keep; const x=probe; {return ()=>{keep=()=>x;};}} const put=make(); put();",
    ] {
        for fail in [false, true] {
            let mut vm = Execution::new(Options::default());
            let Value::Array(probe) = Value::array(vec![]) else {
                unreachable!()
            };
            vm.globals
                .define("probe", Value::Array(probe.clone()), false);
            let end = if fail { "missing();" } else { "" };
            let code =
                format!(r#"vela! 0.7; import {{sine}} from "std:audio"; svg! {{ {body} {end} }}"#);
            let result = vm.compile(crate::Output::SVG, &code);
            if fail {
                assert_eq!(result.unwrap_err().code, "E_NAME", "{code}");
            } else {
                result.unwrap();
            }
            // Only the host and its injected global still hold the probe.
            assert_eq!(Rc::strong_count(&probe), 2, "{code}");
        }
    }
}

#[test]
fn nonfinite_diagnostic_bindings_use_javascript_names() {
    let parent = crate::Env::new(None);
    let env = crate::Env::new(Some(parent));
    for (name, n) in [
        ("bad", f64::NAN),
        ("high", f64::INFINITY),
        ("low", f64::NEG_INFINITY),
    ] {
        env.define(name, crate::Value::Num(n), false);
    }
    let bindings = env.bindings(true);
    assert_eq!(bindings["bad"], "NaN");
    assert_eq!(bindings["high"], "Infinity");
    assert_eq!(bindings["low"], "-Infinity");
}

#[test]
fn counted_numeric_loops_keep_state_costs_and_inspection_frames() {
    for (count, body) in [
        (
            31,
            r#"
            let x=2, y=-3, last=99, z=0;
            const n=32;
            for (let i=2; i<=n; ++i) {
                const old=x, delta=i-y;
                let t=delta*.25, q=t*2;
                t-=Math.abs(q);
                z+=t;
                x=y;
                y=old;
                last=i;
            }
            text! { characters! $([x,y,z,last].join(",")); }
            for(let j=0;j<2;j++){ circle! $j 1 1; }
        "#,
        ),
        (
            20,
            r#"
            function run(a) {
                let x=4, y=0;
                for (let j=17; j>=-2; j--) {
                    x=(x*3-j+a)%13;
                    y+=(x<<1)^j;
                }
                return x-y;
            }
            text! { characters! $(run(1)); }
        "#,
        ),
        (
            17,
            r#"
            let x=3, y=0, z=0;
            for(let i=1;i<18;i++){
                x/=i-7;
                y=x-x;
                z=(-i)%1;
            }
            text! { characters! $([x,y,1/z].join(",")); }
        "#,
        ),
    ] {
        let source = format!("vela! 0.9; svg! {{ {body} }}");
        let run = |numeric| {
            let mut vm = Execution::new(Options {
                numeric,
                ..Default::default()
            });
            let svg = vm.compile(crate::Output::SVG, &source).unwrap();
            assert_eq!(
                vm.binding
                    .stats
                    .0
                    .get("numeric_loop_iterations")
                    .copied()
                    .unwrap_or(0),
                if numeric { count - 1 } else { 0 },
            );
            let inspection = vm.manifest(&svg)["inspection"].clone();
            (svg, vm.budget.steps, vm.budget.allocated, inspection)
        };
        assert_eq!(run(false), run(true));
    }
}

#[test]
#[cfg(feature = "scene")]
fn numeric_loop_replays_current_scene_inputs() {
    use crate::scene::{Stats, Time};
    let source = r#"vela! 0.9;
        const phase=Math.round(time*40);
        let x=.5,y=1;
        for(let j=3;j<137;++j) {
            const d=(71*j-phase)%121, u=(d-x)/23;
            y=.8*y+.3*u;
            x+=y;
        }
        svg! "0 0 10 10" {circle! $x $y .1;}"#;
    let compile = |numeric| {
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        let program = vm
            .compile(crate::Output::scene(Time(0, 1)), source)
            .unwrap();
        (program, vm.manifest(&[])["inspection"].clone())
    };
    let (fast, frames) = compile(true);
    let (slow, expected) = compile(false);
    assert_eq!(frames, expected);
    assert_eq!(frames["frames"].as_array().unwrap().len(), 134);
    for at in [Time(5, 8), Time(1, 20), Time(2, 3)] {
        let mut stats = Stats::default();
        let result = fast.instantiate(at, &mut stats).unwrap();
        assert_eq!(result, slow.instantiate(at, &mut Stats::default()).unwrap());
        assert_eq!(stats.0["numeric_loop_iterations"], 133);
        assert_eq!(
            fast.svg(at, &mut Stats::default()).unwrap(),
            slow.svg(at, &mut Stats::default()).unwrap()
        );
    }
}

#[test]
fn numeric_loop_guards_preserve_diagnostics_and_host_callbacks() {
    let source =
        "vela! 0.9; let x=0; for(let i=0;i<64;i++){const y=i*2; x+=y;} svg! {circle! $x 0 1;}";
    for (steps, bytes, cancel) in [
        (75, usize::MAX, false),
        (500, usize::MAX, false),
        (usize::MAX, 5200, false),
        (usize::MAX, usize::MAX, true),
    ] {
        let run = |numeric| {
            let mut vm = Execution::new(Options {
                numeric,
                ..Default::default()
            });
            vm.budget.limits.steps = steps;
            vm.budget.limits.allocation = bytes;
            if cancel {
                let mut calls = 0;
                vm.budget.cancel = Some(Box::new(move || {
                    calls += 1;
                    Ok(calls == 101)
                }));
            }
            let error = vm.compile(crate::Output::SVG, source).unwrap_err();
            assert_eq!(error.code, "E_BUDGET");
            (
                serde_json::to_value(error).unwrap(),
                vm.budget.steps,
                vm.budget.allocated,
                vm.trace.frames.clone(),
            )
        };
        assert_eq!(run(false), run(true));
    }
}

#[test]
fn numeric_loop_falls_back_for_changing_bounds_types_and_guards() {
    for body in [
        "let n=30,x=0; for(let i=0;i<n;i++){n-=1; x+=i;}",
        "let x=0; for(let i=0;i<20;i++){i+=2; x+=i;}",
        "let x='s'; for(let i=0;i<20;i++){x+=i;}",
        "let x=0; for(let i=0;i<20;i++){x+=1; const x=3;}",
        "let x:ℕ[0,9]=0; for(let i=0;i<20;i++){x+=1;}",
    ] {
        let source = format!("vela! 0.9; {body} svg! {{ text! {{ characters! $x; }} }}");
        let run = |numeric| {
            let mut vm = Execution::new(Options {
                numeric,
                ..Default::default()
            });
            let result = vm.compile(crate::Output::SVG, &source);
            assert!(!vm.binding.stats.0.contains_key("numeric_loop_iterations"));
            (
                serde_json::to_value(result).unwrap(),
                vm.budget.steps,
                vm.budget.allocated,
            )
        };
        assert_eq!(run(false), run(true), "{body}");
    }
}

#[test]
fn compacted_inspection_preserves_nested_frame_numbers_and_bindings() {
    let source = r#"vela! 0.9;
    svg! {
        for(let group=0;group<3;group++){
            let x=1;
            for(let i=32;i>=-3;i--){x+=i;}
            for(let j=0;j<38;j++){x-=j;}
            for(let k=0;k<2;k++){circle! $x $k 1;}
        }
    }"#;
    let run = |numeric| {
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        let svg = vm.compile(crate::Output::SVG, source).unwrap();
        if numeric {
            assert_eq!(vm.trace.frame_runs.len(), 6);
            assert!(vm.trace.frames.len() < 20);
        }
        let first = vm.manifest(&svg)["inspection"].clone();
        assert_eq!(first, vm.manifest(&svg)["inspection"]);
        (svg, vm.budget.steps, vm.budget.allocated, first)
    };
    assert_eq!(run(true), run(false));
}

#[test]
#[cfg(feature = "scene")]
fn scene_folds_guard_time_captures_and_reuse_template_across_threads() {
    use crate::scene::{Stats, Time};
    let source = r#"vela! 0.9;
        const k=Math.round(time*60), d=k-3;
        let x=1, y=0;
        for(let i=1;i<=2079;i++){
            x=(x+.125)*.5+(i+k)%d;
            y+=x;
        }
        for(let j=0;j<40;j++){x-=j*.125;}
        svg! "0 0 12 12" {circle! $x $y .1;}"#;
    let compile = |numeric| {
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        let p = vm
            .compile(crate::Output::scene(Time(0, 1)), source)
            .unwrap();
        if numeric {
            assert!(vm.binding.kernel.as_ref().is_some_and(|p| p.has_folds()));
        }
        p
    };
    let native = compile(true);
    let reference = compile(false);
    let times = [5, 0, 7, 3, 9, 2, 4, 6, 1, 5];
    std::thread::scope(|scope| {
        for &k in &times {
            let (native, reference) = (&native, &reference);
            scope.spawn(move || {
                let time = Time(k, 60);
                let sample = |p: &crate::scene::SceneProgram| {
                    p.instantiate(time, &mut Stats::default())
                        .map_err(|e| (e.code, e.origin))
                };
                assert_eq!(sample(native), sample(reference));
            });
        }
    });
}

#[test]
#[cfg(feature = "scene")]
fn fold_vector_delivery_keeps_the_editable_source() {
    use crate::scene::{Stats, Time};
    let src = r#"vela! 0.9; let x=time; for(let i=0;i<100;i++){x+=i;} svg! "0 0 10 10" {circle! $x 1 1;}"#;
    let run = |numeric| {
        let p = Execution::new(Options {
            numeric,
            ..Default::default()
        })
        .compile(crate::Output::scene(Time(0, 1)).preserve_svg(), src)
        .unwrap();
        [Time(0, 1), Time(1, 3)].map(|at| p.svg(at, &mut Stats::default()).unwrap())
    };
    assert_eq!(run(true), run(false));
}

#[test]
#[cfg(target_pointer_width = "64")]
#[cfg(feature = "scene")]
fn time_dependent_scene_growth_still_debits_the_loop() {
    use crate::scene::{Stats, Time};
    let n = (Options::default().limits.allocation - 100_000) / 272;
    let src = format!(
        r#"vela! 0.9;
        let x=0;
        for(let i=0;i<{n};i++){{x+=1;}}
        svg! "0 0 20 20" {{ if(time>0){{for(let j=0;j<2000;j++){{circle! $j 2 1;}}}} }}"#
    );
    let plan = Execution::new(Options::default())
        .compile(crate::Output::scene(Time(0, 1)), &src)
        .unwrap();
    let error = plan
        .instantiate(Time(1, 1), &mut Stats::default())
        .unwrap_err();
    assert_eq!(error.code, "E_BUDGET");
    let mut fresh = Execution::new(Options::default());
    let direct = fresh
        .compile(crate::Output::scene(Time(1, 1)), &src)
        .err()
        .unwrap();
    assert_eq!(error.origin, direct.at);
}
