//! Public API invariants of a portable, reusable executable.
use vela_core::{
    scene::{Stats, Time},
    Execution, Options, Output, Program,
};
fn machine() -> Execution {
    Execution::new(Options::default())
}
fn build(text: &str) -> Vec<u8> {
    machine().compile(Output::PROGRAM, text).unwrap()
}

#[test]
fn archive_and_source_choose_the_same_instructions() {
    let s = r#"vela! 0.9; svg! "0 0 1024 512" {
      for(let i=0;i<8192;i++){rect! $(8*(i%128)) $(8*Math.floor(i/128)) 6 6 fill=#284b63;}
    }"#;
    let a = build(s);
    build("vela! 0.9;svg! {circle! 2 2 1;}");
    assert!(a == build(s));
    let source = machine().prepare(s).unwrap();
    let archive = machine()
        .load_program(std::str::from_utf8(&a).unwrap())
        .unwrap();
    let render = |p: &Program| {
        let t = Time(0, 1);
        let scene = machine().run_program(Output::scene(t), p).unwrap();
        let mut stats = Stats::default();
        let svg = scene.svg(t, &mut stats).unwrap();
        let pixels = scene.frame(t, None, None, &mut Stats::default()).unwrap().1;
        (svg, pixels, stats.0)
    };
    let (doc, pixels, stats) = render(&source);
    let (archived, image, loaded) = render(&archive);
    assert!(doc == archived && image == pixels);
    assert_eq!(stats.get("map_rows_visited"), Some(&8192));
    assert_eq!(
        loaded.get("map_rows_visited"),
        stats.get("map_rows_visited")
    );
    assert_eq!(loaded.get("program_ops"), stats.get("program_ops"));
}

#[test]
fn independent_bindings_share_the_linked_module_without_source_access() {
    let source = r#"vela! 0.9; import {offset} from "./m.vela"; params!(x:ℝ[0,9]=1); svg! "0 0 16 16" {circle! $(x+offset) 3 1;}"#;
    let opts = Options {
        modules: [(
            "m.vela".to_owned(),
            "vela! 0.9; export const offset=2;".to_owned(),
        )]
        .into(),
        ..Default::default()
    };
    let linked = Execution::new(opts).prepare(source).unwrap();
    let archive = machine().run_program(Output::PROGRAM, &linked).unwrap();
    let decoded = machine()
        .load_program(std::str::from_utf8(&archive).unwrap())
        .unwrap();
    std::thread::scope(|scope| {
        for p in [&linked, &decoded] {
            for x in 0..10 {
                scope.spawn(move || {
                    let mut vm = machine();
                    vm.options.params.insert("x".into(), f64::from(x));
                    let bytes = vm.run_program(Output::SVG, p).unwrap();
                    assert!(String::from_utf8(bytes)
                        .unwrap()
                        .contains(&format!("cx=\"{}\"", x + 2)));
                });
            }
        }
    });
}

#[test]
fn binding_charges_and_diagnostics_are_independent_of_transport() {
    let s = "vela! 0.9; const 值=1; svg! { for(let i=0;i<128;i++){rect! $i 1 2 3;} }";
    let prog = machine().prepare(s).unwrap();
    let bytes = build(s);
    let opts = Options {
        limits: vela_core::Limits {
            steps: 25,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut src = Execution::new(opts.clone());
    let expected = src.compile(Output::SVG, s).unwrap_err();
    let archive = machine()
        .load_program(std::str::from_utf8(&bytes).unwrap())
        .unwrap();
    for p in [&prog, &archive] {
        let mut vm = Execution::new(opts.clone());
        let err = vm.run_program(Output::SVG, p).unwrap_err();
        assert_eq!(err.code, "E_BUDGET");
        assert_eq!(src.diagnostic(&expected), vm.diagnostic(&err));
    }
}

#[test]
fn a_failed_binding_cannot_bypass_its_limits_by_retrying() {
    let program = machine()
        .prepare("vela! 0.9; svg! {circle! 2 2 1;}")
        .unwrap();
    let mut vm = machine();
    vm.budget.limits.source_bytes = 1;
    assert_eq!(
        vm.run_program(Output::SVG, &program).unwrap_err().code,
        "E_BUDGET"
    );
    assert_eq!(
        vm.run_program(Output::SVG, &program).unwrap_err().code,
        "E_TYPE"
    );
    let mut fresh = machine();
    fresh.run_program(Output::SVG, &program).unwrap();
    assert_eq!(
        fresh.run_program(Output::SVG, &program).unwrap_err().code,
        "E_TYPE"
    );
}

#[test]
fn concurrent_revision_and_portable_observations_agree_on_mixed_work() {
    use vela_core::{
        scene::{Bindings, CancelToken, FrameSpec},
        session::{Engine, Files, Patch, Product, Query, Revision},
    };
    let src = r#"vela! 0.9; import * as d from "std:3d"; import {pcm} from "std:audio";
        params!(unused:ℝ[0,1]=0); const speed=8;
        svg! "0 0 128 128" {
          for(let i=0;i<1024;i++){rect! $(4*(i%32)) $(4*Math.floor(i/32)) 3 3 fill=#284b63;}
          text! 4 110 font-size=8 {|VELA|}
          d.scene! camera=$({eye:[0,0,10],fx:10,fy:10}) {d.point! $({x:1,y:1,z:0,r:2,fill:"red"});}
          g! transform=$(translate(time*speed,0)){rect! 5 5 10 10 fill=blue;}
          sound! $(pcm(.008,s=>.25*s));
        } verify! { speed>0; }"#;
    let engine = Engine::default();
    let old = engine
        .open("main.vela", Files::from([("main.vela".into(), src.into())]))
        .unwrap();
    let archive = build(src);
    let decoded = machine()
        .load_program(std::str::from_utf8(&archive).unwrap())
        .unwrap();
    let t = Time(1, 8);
    let roi = Some([0, 0, 32, 32]);
    let spec = FrameSpec {
        at: t,
        viewport_px: [128, 128],
        roi_px: roi,
    };
    let observe = |r: &Revision, q: Query| {
        let response = engine
            .evaluate(r, &Bindings::new(), q, &CancelToken::default())
            .unwrap();
        for key in ["frontend_compiles", "program_links"] {
            assert_eq!(response.stats.0.get(key).copied().unwrap_or(0), 0);
        }
        response.product
    };
    let frame = |r: &Revision| {
        let Product::Frame(f) = observe(r, Query::Frame(spec.clone())) else {
            panic!()
        };
        f.pixels
    };
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| frame(&old));
        let exported = scope.spawn(|| {
            let scene = machine().run_program(Output::scene(t), &decoded).unwrap();
            scene
                .frame(t, None, roi, &mut Stats::default())
                .unwrap()
                .1
                .pixels
        });
        let next = engine
            .revise(
                &old,
                vec![Patch::replace(
                    "main.vela",
                    src.replace("fill=blue", "fill=lime"),
                )],
            )
            .unwrap();
        let cancelled = CancelToken::default();
        cancelled.cancel();
        assert_eq!(
            engine
                .evaluate(&old, &Bindings::new(), Query::Png(spec.clone()), &cancelled)
                .unwrap_err()
                .code,
            "E_CANCELLED"
        );
        let original = reader.join().unwrap();
        assert!(original == exported.join().unwrap());
        assert!(frame(&next) != original);
        assert!(frame(&old) == original);
        let Product::Wav(audio) = observe(
            &old,
            Query::Wav {
                at: Time(2, 1000),
                duration: Time(4, 1000),
            },
        ) else {
            panic!()
        };
        let mut vm = machine();
        vm.run_program(Output::AUDIO, &decoded).unwrap();
        assert!(
            audio.as_ref()
                == vela_stdlib::audio::export::wav(&vm.audio.pcm[96 * 8..288 * 8], 48000).unwrap()
        );
    });
}

#[test]
fn archived_claims_are_checked_against_the_delivered_bytes() {
    let source = r#"vela! 0.9; import {pcm as toPCM} from "std:audio"; svg! "0 0 10 10" width=10 height=10 {circle! 3 4 1 id=dot; sound! $(toPCM('1ms',t=>.5));}
        verify! artifact{centerError("dot",0,3,4)≤px(0);wav.sample(47,1)=.5;}"#;
    let mut archive = build(source);
    let p = machine()
        .load_program(std::str::from_utf8(&archive).unwrap())
        .unwrap();
    let deliver = |change_svg: bool, change_wav: bool| {
        let mut vm = Execution::new(Options {
            check: true,
            ..Default::default()
        });
        let mut svg = String::from_utf8(vm.run_program(Output::EXPORT, &p).unwrap()).unwrap();
        let mut wav = vela_stdlib::audio::export::wav(&vm.audio.pcm, 48000).unwrap();
        if change_svg {
            svg = svg.replace("cx=\"3\"", "cx=\"6\"");
        }
        if change_wav {
            let last = wav.len() - 2;
            wav[last..].fill(0);
        }
        vm.verify_delivery(Some(svg.as_bytes()), Some(&wav))
    };
    deliver(false, false).unwrap();
    assert_eq!(deliver(true, false).unwrap_err().code, "E_VERIFY");
    assert_eq!(deliver(false, true).unwrap_err().code, "E_VERIFY");
    let last = archive.last_mut().unwrap();
    *last = if *last == b'A' { b'B' } else { b'A' };
    let err = machine()
        .load_program(std::str::from_utf8(&archive).unwrap())
        .err()
        .unwrap();
    assert_eq!(err.code, "E_PROGRAM");
}

#[test]
fn math_lookup_preserves_the_authored_svg_viewport() {
    let text = r#"vela! 0.9; duration! 1s;
        svg! "0 0 256 256" {
            for(let i=0;i<257;i++){
                const x=(i+time+1)/258;
                circle! $i $(90+Math.trunc(x)) 0.5 fill=#283562;
            }
        }"#;
    let at = Time(1, 4);
    let scene = machine()
        .compile(Output::scene(at).preserve_svg(), text)
        .unwrap();
    let svg = String::from_utf8(scene.svg(at, &mut Stats::default()).unwrap()).unwrap();
    let root = svg.split_once('>').unwrap().0;
    assert!(root.contains(r#"viewBox="0 0 256 256""#));
    assert!(!root.contains("preserveAspectRatio"), "{root}");
    assert_eq!(svg.matches(r#"cy="90""#).count(), 257);
}
