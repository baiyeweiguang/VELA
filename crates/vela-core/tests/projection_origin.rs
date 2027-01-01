use vela_core::{Execution, Options, Output};

#[test]
fn projection_budget_identifies_the_shape_not_the_first_matching_offset() {
    let main = r#"vela! 0.9;import * as d from "std:3d";import {A} from aa; import {B} from bb; svg! "0 0 100 100" {d.scene! camera=$({eye:[0,0,10],fx:50,fy:50}) {A!; B!;}}"#;
    let a = "vela! 0.9;import {line as segment,point} from \"std:3d\";export function A(){   point({x:1,y:2,z:0}) }";
    for b in [
        "vela! 0.9;import {line as segment,point} from \"std:3d\";export function B(){ segment({x1:1,y1:2,z1:0,x2:2,y2:2,z2:0}) }",
        "vela! 0.9;import {line as segment,point} from \"std:3d\";export function B(){  segment({x1:1,y1:2,z1:0,x2:2,y2:2,z2:0}) }",
    ] {
        let inputs = [("main.vela", main), ("aa.vela", a), ("bb.vela", b)];
        let vm = |name: &str| {
            Execution::new(Options {
                filename: name.into(),
                ..Default::default()
            })
        };
        let mut src = vm("main.vela");
        src.options.modules = inputs[1..]
            .iter()
            .map(|(f, s)| ((*f).into(), (*s).into()))
            .collect();
        let direct = src.prepare(main).unwrap();
        let units = inputs.map(|(f, s)| String::from_utf8(vm(f).compile_unit(s).unwrap()).unwrap());
        let linked = vm("main.vela").link_units(&units).unwrap();
        let bytes = vm("main.vela")
            .run_program(Output::PROGRAM, &linked)
            .unwrap();
        let packaged = vm("main.vela")
            .load_program(std::str::from_utf8(&bytes).unwrap())
            .unwrap();
        for p in [&direct, &packaged] {
            for (limit, used) in [(174, 175), (175, 177)] {
                let mut host = vm("main.vela");
                host.budget.limits.steps = limit;
                let e = host.run_program(Output::SVG, p).unwrap_err();
                assert_eq!(e.code, "E_BUDGET", "{e:?}");
                assert_eq!(e.at, b.rfind("segment(").unwrap() + "segment".len());
                assert_eq!(e.details["budget"]["used"], used);
                assert_eq!(e.details["node"]["name"], "line");
                assert_eq!(e.file, Some(2));
                assert_eq!(e.stack.last().unwrap().0, "B");
            }
        }
    }
}
