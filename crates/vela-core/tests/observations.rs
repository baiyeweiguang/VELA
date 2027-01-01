//! A query binds inputs. It does not advance a world or consume another query's RNG.
use serde_json::json;
use vela_core::{
    scene::{output, SceneProgram, Stats, Time},
    Execution, Inputs, Options, Output,
};

fn scene(code: &str, inputs: Inputs) -> SceneProgram {
    let mut vm = Execution::new(Options {
        inputs,
        ..Default::default()
    });
    vm.compile(Output::scene(Time(0, 1)), &format!("vela! 0.9; {code}"))
        .unwrap()
}
fn at(p: &SceneProgram, sec: i64) -> String {
    output::svg(&p.instantiate(Time(sec, 1), &mut Stats::default()).unwrap()).unwrap()
}
fn inputs() -> Inputs {
    Inputs {
        state: Some(json!({"player":{"pos":[4,5]}}).as_object().unwrap().clone()),
        camera: Some(json!({"eye":[0,0,20],"x":3}).as_object().unwrap().clone()),
        viewport: Some([120, 80]),
    }
}
#[test]
fn inputs_and_their_aliases_are_readonly() {
    for code in [
        "const p=state.player.pos; p.push(1);",
        "state.player.pos[0]=2;",
        "viewport.width=1;",
        "camera.eye[0]=3;",
    ] {
        let mut vm = Execution::new(Options {
            inputs: inputs(),
            ..Default::default()
        });
        let err = vm
            .compile(Output::SVG, &format!("vela! 0.9; {code} svg!;"))
            .unwrap_err();
        assert_eq!(err.code, "E_READONLY", "{code} {err:?}");
    }
    let p = scene(
        r#"svg! "0 0 64 64" {circle! $(state.player.pos[0]+camera.x+time) $(viewport.height/2) 1;}"#,
        inputs(),
    );
    for (sec, x) in [(1, 8), (5, 12), (1, 8)] {
        let s = at(&p, sec);
        assert!(
            s.contains(&format!("cx=\"{x}\"")) && s.contains("cy=\"40\""),
            "{s}"
        );
    }
}
#[test]
fn branch_samples_do_not_move_other_instances() {
    for branch in [
        "if(time>0){Math.random();}",
        "const v=time>0?Math.random():0;",
        "const v=time>0&&Math.random();",
    ] {
        let p = scene(
            &format!(
                r#"seed! 42; svg! "0 0 200 10" {{ {branch} circle! $(Math.floor(Math.random()*100)) 5 2; }}"#
            ),
            Inputs::default(),
        );
        for sec in [0, 2, 0] {
            let s = at(&p, sec);
            assert!(s.contains("cx=\"74\""), "{branch} {s}");
        }
    }
}
#[test]
fn changing_time_reuses_independent_general_fragments() {
    let code = r#"svg! "0 0 64 64" {
        for(let i=0;i<10;i++){rect! $i 0 1 1;}
        path! d="M0 10L10 10" stroke=blue stroke-width=$(1+time);
    }"#;
    let p = scene(code, Inputs::default());
    let mut stats = Stats::default();
    let s = output::svg(&p.instantiate(Time(1, 1), &mut stats).unwrap()).unwrap();
    assert_ne!(s, at(&p, 0));
    assert_eq!(
        s,
        at(&scene(&code.replace("1+time", "2"), Inputs::default()), 0)
    );
    assert!(
        stats
            .0
            .get("static_fragment_hits")
            .copied()
            .unwrap_or_default()
            > 0,
        "{:?}",
        stats.0
    );
}
#[test]
fn orbit_expression_is_an_angle_and_not_an_eight_second_sweep() {
    let object = |angle: &str, inputs| {
        scene(
            &format!(
                r#"import * as d from "std:3d"; svg! "0 0 100 100" {{ d.scene! camera=$({{eye:[0,0,10],mode:"ortho",fx:10,fy:10,cx:50,cy:50,orbit:{angle}}}) {{ d.line! $({{x1:0,y1:0,z1:0,x2:2,y2:1,z2:0,stroke:"black",fill:"none"}});
    }} }}"#
            ),
            inputs,
        )
    };
    let reference = at(&object("90", Inputs::default()), 1);
    {
        let angle = "time*90";
        let p = object(angle, Inputs::default());
        assert_ne!(at(&p, 0), reference);
        assert_eq!(at(&p, 1), reference);
        let header = scene(
            &format!(
                r#"import * as d from "std:3d"; svg! "0 0 100 100" {{ d.scene! camera=$({{mode:"ortho",fx:10,fy:10,cx:50,cy:50,orbit:{angle}}}) {{ d.line! $({{x1:0,y1:0,z1:0,x2:2,y2:1,z2:0,stroke:"black",fill:"none"}});
        }} }}"#
            ),
            Inputs::default(),
        );
        assert_eq!(at(&header, 1), reference);
    }
    let host = Inputs {
        camera: Some(json!({"eye":[10,0,0]}).as_object().unwrap().clone()),
        ..Default::default()
    };
    assert_ne!(
        at(&object("time*90", host), 0),
        at(&object("time*90", Inputs::default()), 0)
    );
}
#[test]
fn audio_time_is_the_absolute_sample_time() {
    let sample = |expr: &str| {
        let mut vm = Execution::new(Options::default());
        vm.compile(
            Output::EXPORT,
            &format!("vela! 0.9; import {{pcm as toPCM}} from \"std:audio\"; svg! {{ sound! $(toPCM('100ms',t=>{expr})) begin=10ms; }}"),
        )
        .unwrap();
        std::mem::take(&mut vm.audio.pcm)
    };
    let a = sample("time*.1");
    assert!(a.iter().any(|v| *v != 0));
    assert_eq!(a, sample("(t+.01)*.1"));
}

#[test]
fn one_shot_scene_pins_file_modules_and_image_bytes() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::fs;
    let dir = std::env::temp_dir().join(format!(
        "vela-inputs-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let module = dir.join("x.vela");
    let png = dir.join("pixel.png");
    fs::write(&module, "vela! 0.9; export function x(t){return t+3;}").unwrap();
    fs::write(&png,STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap()).unwrap();
    let mut vm = Execution::new(Options {
        module_root: Some(dir.clone()),
        ..Default::default()
    });
    let src = r#"vela! 0.9; import {x} from "./x.vela"; import {read} from "std:image";
      const pixel=read("./pixel.png");
      svg! "0 0 32 32" { image! $(x(time)) 0 8 8 href=$pixel; }"#;
    let p = vm.compile(Output::scene(Time(0, 1)), src).unwrap();
    fs::write(&module, "vela! 0.9; export function x(t){return 30;}").unwrap();
    fs::write(&png, b"bad data").unwrap();
    let vector = at(&p, 1);
    assert!(vector.contains("x=\"4\""), "{vector}");
    fs::remove_file(module).unwrap();
    fs::remove_file(png).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn direct_scene_frame_binds_the_observed_viewport_before_cropping() {
    let p = scene(
        r#"svg! "0 0 64 64" { rect! $(viewport.width/4) 0 1 1 fill=red; }"#,
        Inputs::default(),
    );
    for w in [64, 128, 64] {
        let x = w * w / 256;
        let (_, frame) = p
            .frame(
                Time(0, 1),
                Some([w, w]),
                Some([x, 0, 1, 1]),
                &mut Stats::default(),
            )
            .unwrap();
        assert_eq!(frame.pixels.as_ref(), &[255, 0, 0, 255]);
    }
}
