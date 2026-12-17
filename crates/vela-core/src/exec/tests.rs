use crate::{Options, Result, Vm};

fn rendered(code: &str) -> Result<String> {
    let mut vm = Vm::new(Options::default());
    let bytes = vm.compile(&format!("!vela 0.7; svg {{ {code} }}"))?;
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
        text { !text $(readers.map(f=>f()).join(",")); }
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
        text { !text $([old[0],a[0],count].join(",")); }
    "#,
    )
    .unwrap();
    assert!(svg.contains(">9,5,1</text>"), "{svg}");
}

#[test]
fn lexical_defaults_and_temporal_dead_zone() {
    let svg = rendered(
        r#"
        function f(a,b=a*2,...xs){return [b,...xs];}
        const [x,...rest]=f(4,undefined,6,7);
        text { !text $([x,...rest].join(",")); }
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
        text { !text $(x+n); }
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
    let mut vm = Vm::new(options);
    let err = vm
        .compile("!vela 0.7; function f(){return f();} svg {f();}")
        .unwrap_err();
    assert_eq!(err.code, "E_BUDGET");
    assert_eq!(err.details["budget"]["metric"], "depth");
    assert_eq!(err.stack.len(), 72);
    assert!(vm.stack.is_empty());
}

fn compare_numeric(body: &str) {
    let source = format!(r#"!vela 0.7; import {{noise}} from "std:audio"; svg {{ {body} }}"#);
    let run = |numeric| {
        let mut vm = Vm::new(Options {
            numeric,
            ..Options::default()
        });
        let svg = vm.compile(&source).unwrap();
        assert_eq!(vm.numeric_engine.calls() > 0, numeric, "{body}");
        (
            svg,
            vm.steps,
            vm.allocated,
            vm.random_calls,
            vm.audio.pcm.clone(),
        )
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn numeric_registers_match_ordinary_calls_including_logical_budgets() {
    compare_numeric(
        r#"
        const a=[.1,.044,.012,.009];
        !sound 1ms $(s=>{
            const w=1382*s;
            let y=0;
            for(let k=0;k<4;k++){y+=a[k]*Math.sin((k+1)*w);}
            return y;
        });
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
        !sound 1ms $wave;
        !sound 1ms $wave begin=1ms;
        text { !text $(p+","+q); }
    "#,
    );
    compare_numeric(
        r#"
        const {sin, PI, exp, min}=Math;
        const env=s=>min(1,s/.001)*exp(-25*s);
        function tone(s,f){return .1*env(s)*sin(2*PI*f*s);}
        !sound 1ms $((s,n)=>[tone(s,330),tone(s,440)]);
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
        text { !text $([f(0,4),y].join(",")); }
    "#,
    );
    compare_numeric(
        r#"
        let count=0;
        const a=[.01,.04,.06,.03,".05"];
        !sound 1ms $((s,n)=>{count+=1;return a[n%5]*2;});
        text { !text $count; }
    "#,
    );
    compare_numeric(
        r#"
        function f(x){return x+1;}
        let sum=0;
        for(let i=0;i<32;i++){sum+=f(i);}
        text { !text $(f("v")+sum); }
    "#,
    );
}

#[test]
fn numeric_fallback_reports_the_same_failure_inside_a_loop() {
    let src = "!vela 0.7; svg {let x=0; !sound 1ms $((s,n)=>{x+=1;return 1/(x-9);});}";
    for limit in [100, 165, 200_000] {
        let run = |numeric| {
            let mut opts = Options {
                numeric,
                ..Options::default()
            };
            opts.limits.steps = limit;
            let mut vm = Vm::new(opts);
            let err = vm.compile(src).unwrap_err();
            (
                err.code,
                err.at,
                err.stack,
                err.details,
                vm.steps,
                vm.allocated,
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
        text { !text $z; }
    "#,
    );
}

#[test]
fn committed_iterations_exclude_an_update_or_do_while_that_fails() {
    for body in [
        "let i=0; do { g x=$i; !sound 1ms $(s=>0); i++; } while(missing());",
        "for(let i=0;i<2;missing()){ g x=$i; !sound 1ms $(s=>0); continue; }",
    ] {
        let mut vm = Vm::new(Options {
            steps: true,
            ..Options::default()
        });
        let e = vm
            .compile(&format!("!vela 0.7; svg {{ {body} }}"))
            .unwrap_err();
        assert_eq!(e.code, "E_NAME");
        assert!(vm.audio.events.is_empty());
        assert!(!crate::serialize(&vm.nodes).contains("<g "));
        assert!(vm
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
        "const x=probe; const wave=sine(s=>x.length+1);",
        "function make(){let keep; const x=probe; {return ()=>{keep=()=>x;};}} const put=make(); put();",
    ] {
        for fail in [false, true] {
            let mut vm = Vm::new(Options::default());
            let Value::Array(probe) = Value::array(vec![]) else {
                unreachable!()
            };
            vm.globals
                .define("probe", Value::Array(probe.clone()), false);
            let end = if fail { "missing();" } else { "" };
            let code =
                format!(r#"!vela 0.7; import {{sine}} from "std:audio"; svg {{ {body} {end} }}"#);
            let result = vm.compile(&code);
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
