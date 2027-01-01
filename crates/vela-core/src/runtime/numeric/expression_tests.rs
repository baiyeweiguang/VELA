use crate::{Execution, Options, Output};

const ROUTE: &str = r#"vela! 0.9;
    let bias=1, count=0;
    function f(x){
        if(x===null) return "skip";
        count++;
        return x + (bias*3 - +bias);
    }
    const alias=f;
    const values=[];
    for(const x of [1,2,3,null,"v",4,5]){
        values.push(alias(x));
        bias++;
    }
    svg! {text! { characters! $([count,...values].join(",")); }}
"#;

#[test]
fn dynamic_function_rebinds_inputs_in_source_and_archive() {
    let bytes = Execution::new(Options::default())
        .compile(Output::PROGRAM, ROUTE)
        .unwrap();
    for archived in [false, true] {
        let run = |numeric| {
            let mut vm = Execution::new(Options {
                numeric,
                ..Default::default()
            });
            let program = if archived {
                vm.load_program(std::str::from_utf8(&bytes).unwrap())
                    .unwrap()
            } else {
                vm.prepare(ROUTE).unwrap()
            };
            let svg = String::from_utf8(vm.run_program(Output::SVG, &program).unwrap()).unwrap();
            assert!(svg.contains(">6,3,6,9,skip,v10,16,19</text>"), "{svg}");
            assert_eq!(vm.numeric_engine.calls, 0);
            // Three numeric returns and the nested RHS of the string append.
            assert_eq!(
                vm.numeric_engine.expression_hits,
                if numeric { 4 } else { 0 }
            );
            assert!(vm.numeric_engine.expressions.is_empty());
            println!("archive={archived} {}", vm.numeric_engine.summary(numeric));
            (svg, vm.budget.steps, vm.budget.allocated)
        };
        assert_eq!(run(false), run(true));
    }
}

#[test]
fn numeric_subtrees_preserve_lazy_effects_and_exact_errors() {
    let src = r#"vela! 0.9;
        let touched=0;
        function run(x){
            if(x===0) return 0;
            const n=(x+1)*x - (x<<1);
            return n && (n + (++touched)*2);
        }
        svg! { text! { characters! $([1,2,3,4,5,6,1,2].map(run).join(",")); } }
    "#;
    let run = |numeric, limit, src: &str| {
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        vm.budget.limits.steps = limit;
        let out = vm
            .compile(Output::SVG, src)
            .map_err(|e| serde_json::to_value(e).unwrap());
        (
            vm.numeric_engine.expression_hits,
            (out, vm.budget.steps, vm.budget.allocated),
        )
    };
    let (hits, expected) = run(true, usize::MAX, src);
    assert_eq!(hits, 6);
    assert_eq!(expected, run(false, usize::MAX, src).1);
    assert!(std::str::from_utf8(expected.0.as_ref().unwrap())
        .unwrap()
        .contains(">0,4,10,18,28,40,0,14</text>"));
    // Cross the budget boundary inside each operand, including the first
    // optimized invocation. Compare source, stack, locals and prior charges.
    for limit in 0..expected.1 {
        assert_eq!(
            run(false, limit, src).1,
            run(true, limit, src).1,
            "step {limit}"
        );
    }
    let src = src.replace("5,6", "5,matrix([1,0,0,1,0,0])");
    let (hits, error) = run(true, usize::MAX, &src);
    assert_eq!(hits, 3);
    assert_eq!(error, run(false, usize::MAX, &src).1);
    assert_eq!(error.0.unwrap_err()["code"], "E_TYPE");
}

#[test]
fn step_tracing_and_host_polling_keep_individual_charges() {
    for steps in [false, true] {
        let run = |numeric| {
            let mut vm = Execution::new(Options {
                numeric,
                steps,
                ..Default::default()
            });
            let polls = std::rc::Rc::new(std::cell::Cell::new(0));
            if !steps {
                let count = polls.clone();
                vm.budget.cancel = Some(Box::new(move || {
                    count.set(count.get() + 1);
                    Ok(false)
                }));
            }
            let svg = vm.compile(Output::SVG, ROUTE).unwrap();
            assert_eq!(vm.numeric_engine.expression_hits, 0);
            assert!(polls.get() > 0 || !vm.trace.events.is_empty());
            (
                svg,
                vm.budget.steps,
                vm.budget.allocated,
                polls.get(),
                vm.trace.events.clone(),
            )
        };
        assert_eq!(run(false), run(true));
    }
}

#[test]
#[cfg(feature = "scene")]
fn time_and_revisions_never_reuse_bound_operands() {
    use crate::scene::{Stats, Time};
    let source = r#"vela! 0.9;
        function x(i){ if(i===0) return 0; return i*3+time*4; }
        svg! "0 0 32 8" {
            for(const i of [1,2,3,4,5]) { rect! $(x(i)) 1 2 5; }
        }"#;
    let mut cache = Default::default();
    let mut render = |source: &str, numeric| {
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        let program = if numeric {
            vm.prepare_revision(source.into(), &mut cache).unwrap()
        } else {
            vm.prepare(source).unwrap()
        };
        let scene = vm.run_program(Output::scene(Time(0, 1)), &program).unwrap();
        assert!(vm.reads_time());
        assert_eq!(
            vm.numeric_engine.expression_hits,
            if numeric { 3 } else { 0 }
        );
        let frames = [Time(0, 1), Time(1, 2)].map(|at| {
            scene
                .frame(at, None, None, &mut Stats::default())
                .unwrap()
                .1
                .rgba()
                .unwrap()
        });
        assert_ne!(frames[0], frames[1]);
        (frames, vm.budget.steps, vm.budget.allocated)
    };
    let base = render(source, true);
    assert_eq!(base, render(source, false));
    let edit = source.replace("time*4", "time*6");
    let changed = render(&edit, true);
    assert_eq!(changed, render(&edit, false));
    assert_eq!(base.0[0], changed.0[0]);
    assert_ne!(base.0[1], changed.0[1]);
}
