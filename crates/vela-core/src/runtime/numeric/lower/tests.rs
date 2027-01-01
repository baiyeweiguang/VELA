use crate::{Execution, Options, Output};

fn compare(body: &str, accelerated: bool) {
    let source = format!("vela! 0.9; svg! {{ {body} }}");
    let run = |numeric| {
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        let svg = vm.compile(Output::SVG, &source).unwrap();
        assert_eq!(
            vm.binding.stats.0.contains_key("numeric_loop_iterations"),
            numeric && accelerated,
            "{body}"
        );
        (
            vm.manifest(&svg)["inspection"].clone(),
            svg,
            vm.budget.steps,
            vm.budget.allocated,
        )
    };
    assert_eq!(run(false), run(true), "{body}");
}

#[test]
fn numeric_conditionals_keep_costs_and_boolean_semantics() {
    compare(
        r#"
        let x=0,y=0,z=0;
        for(let i=0;i<271;i++){
            if(i%3===0){x+=i;}else{x-=i;}
            y+=i%2 ? x-1 : x+1;
            z+=i!==2 ? x : y;
        }
        text! { characters! $([x,y,z].join(",")); }
    "#,
        true,
    );
    compare(
        r#"
        let x=0,y=0;
        for(let i=0;i<131;i++){
            const v=i/(i-1), n=v-v;
            x+= n ? 3 : 7;
            y+= n!==n ? 11 : 13;
            y+= n<=v ? 23 : 17;
        }
        text! { characters! $([x,y].join(",")); }
    "#,
        true,
    );
}

#[test]
fn pure_helpers_and_fixed_inner_scopes_are_inlined() {
    compare(
        r#"
        const scale=2;
        function choose(t){ if(t<0){return t+scale;}else{return t-scale;} }
        const combine=(a,b)=>choose(a)-b;
        function sum(k) {
            let x=1,y=2;
            for(let i=0;i<250;i++){
                x+=combine(i-8,k);
                for(let j=2;j>=0;--j){
                    const p=i+j;
                    if(p%2){y+=p;}else{y-=p;}
                }
            }
            return x+y;
        }
        text! { characters! $(sum(3)); }
    "#,
        true,
    );
}

#[test]
fn branch_and_alias_guards_preserve_vm_behavior() {
    for body in [
        "x+=i%2 ? i*3 : i;",
        "x+=i%2 ? i : (y+=1);",
        "if(i%2){x+=1;}else{y-=1;}",
        "if(i%2){x+=1;}",
        "x+=read(); y+=1;",
        "x+=mutate();",
        "for(let j=0;j<i%4;j++){x+=j;}",
    ] {
        compare(
            &format!(
                r#"
            function run(){{
                let x=1,y=5;
                function read(){{return y;}}
                function mutate(){{y+=1;return y;}}
                for(let i=0;i<64;i++){{{body}}}
                return x+y;
            }}
            text! {{ characters! $(run()); }}
        "#
            ),
            false,
        );
    }
}

#[test]
fn unchosen_arm_does_not_capture_the_wrong_scope() {
    let src="vela! 0.9; const y=42; let x=0; for(let i=0;i<33;i++){x+=i===3 ? y : 0; const y=1;} svg! { circle! $x 0 1; }";
    let run = |numeric| {
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        let error = vm.compile(Output::SVG, src).unwrap_err();
        assert_eq!(error.code, "E_UNINITIALIZED");
        (
            error.at,
            vm.budget.steps,
            vm.budget.allocated,
            vm.trace.frames.clone(),
        )
    };
    assert_eq!(run(false), run(true));
}

#[test]
#[cfg(feature = "scene")]
fn numeric_scene_replay_keeps_helper_inputs_local() {
    use crate::scene::{Stats, Time};
    let src = r#"vela! 0.9;
    const k=Math.round(time*32);
    function update(a,b){return a<b ? a+b : a-b;}
    let x=1,y=0;
    for(let i=0;i<2049;i++){
        x=update(x,i+k);
        for(let j=1;j<=3;j++){const m=(k+j)%11; y+=x*m;}
    }
    svg! "0 0 1 1" {circle! $x $y .1;}"#;
    let compile = |numeric| {
        Execution::new(Options {
            numeric,
            ..Default::default()
        })
        .compile(Output::scene(Time(0, 1)), src)
        .unwrap()
    };
    let ordinary = compile(false);
    let accelerated = compile(true);
    for at in [Time(1, 2), Time(1, 32), Time(1, 3)] {
        let mut stats = Stats::default();
        let scene = accelerated.instantiate(at, &mut stats).unwrap();
        assert_eq!(
            scene,
            ordinary.instantiate(at, &mut Stats::default()).unwrap()
        );
        assert_eq!(stats.0.get("numeric_loop_iterations"), Some(&2048));
    }
}

#[test]
#[cfg(feature = "scene")]
fn static_fold_checks_lexical_guards_without_a_measured_iteration() {
    use crate::{frontend, ir, runtime::draw, scene::Stats};
    fn eligible(body: &str) -> bool {
        let src = format!(
            r#"vela! 0.9;
        const gain=time*2, y=3;
        let x=1;
        for(let i=0;i<32;i++){{{body}}}
        svg! "0 0 10 10" {{ circle! $x 0 .1; }}"#
        );
        let parsed = frontend::parse_cached(&src, None).unwrap();
        let unit = ir::lower(&parsed, None, &mut Stats::default());
        draw::specialize(&unit, None, None, &mut Stats::default()).is_some()
    }
    assert!(eligible("x+= i%2 ? gain : y;"));
    assert!(eligible("for(let j=2;j>=0;j--){const p=j+i; x+=p*gain;}"));
    for body in [
        "x+= i>8 ? y : 0; const y=2;",
        "const y=y+1; x+=y;",
        "x+= i>8 ? missing : 0;",
        "x+=hidden;",
        "x+=y; y=0;",
        "x+=1; hidden=0;",
        "x+=i; i+=1;",
        "let i=1; x+=i;",
        "const t=1; x+=t; t+=1;",
        "const Math=i; x+=Math.sin(i);",
        "for(let j=0;j<2;j++){x+= i>8 ? y : 0; const y=2;}",
        "for(let j=0;j<2;j++){j+=1; x+=j;}",
    ] {
        assert!(!eligible(body), "unexpectedly accepted {body}");
    }
}
