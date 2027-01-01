//! Element declarations lower to ordinary functions returning a deferred body.
use vela_core::{
    frontend::format_source,
    scene::{Bindings, CancelToken, FrameSpec, Stats, Time},
    session::{Engine, Files, Patch, Product, Query},
    Execution, Options, Output,
};

const LIB: &str = r#"vela! 0.9; import {pcm as toPCM} from "std:audio";
    export function position(t) { return 80 + 160*t; }
    export function cue(at, hz, color) { fragment {
        circle! $(position(at)) 80 16 fill=$color;
        sound! $(toPCM('125ms',s => .1*Math.sin(2*Math.PI*hz*s))) begin=$at;
    } }"#;
const MAIN: &str = r##"vela! 0.9;
    import { cue as beat, position } from beat;
    // 编辑单个实例
    duration! 2s;
    svg! "0 0 480 160" {
        rect! 0 0 480 160 fill=#101820;
        beat! 500ms 440 #ff595e;
        const middle = beat(1, 550, "#ffca3a");
        emit! $(middle);
        beat! 1500ms 660 #8ac926;
        circle! $(position(time)) 80 6 id=ball fill=white;
    }"##;

fn machine() -> Execution {
    Execution::new(Options::default())
}

#[test]
fn module_portable_replay_uses_one_clock_and_the_callers_color() {
    let mut vm = Execution::new(Options {
        modules: [("beat.vela".into(), LIB.into())].into(),
        ..Default::default()
    });
    let archive = vm.compile(Output::PROGRAM, MAIN).unwrap();
    let loaded = machine()
        .load_program(std::str::from_utf8(&archive).unwrap())
        .unwrap();
    let mut vm = machine();
    let scene = vm
        .run_program(Output::scene(Time(1, 1)).preserve_svg(), &loaded)
        .unwrap();
    let events = &vm.audio.events;
    assert_eq!(events.len(), 3);
    // The mixer ends at the last event. Delivery pads the remaining silence.
    let (wav, clip) = vela_core::delivery::media::prepare_native_video(
        &vm,
        [480, 160],
        &vm.timing(),
        0.,
        None,
        24,
    )
    .unwrap();
    assert_eq!((clip.video_frames, clip.audio_frames), (48, 96000));
    assert_eq!(wav.len(), 44 + 96000 * 4);
    assert!(wav[44 + 78000 * 4..].iter().all(|x| *x == 0));
    for (i, e) in events.iter().enumerate() {
        assert_eq!((e.start, e.frames), (24000 * (i + 1), 6000));
        assert!(e.pcm.iter().any(|&x| x != 0.));
    }
    for frame in [12, 24, 36] {
        let t = Time(frame, 24);
        let svg = String::from_utf8(scene.svg(t, &mut Stats::default()).unwrap()).unwrap();
        let x = 80 + 160 * frame / 24;
        assert_eq!(svg.matches(&format!("cx=\"{x}\"")).count(), 2, "{svg}");
    }
    let doc = vm.manifest(&[]);
    let mut replay = Stats::default();
    scene.frame(Time(2, 3), None, None, &mut replay).unwrap();
    // A mixed draw kernel can retain the entire static part. Otherwise
    // the visual replay must bypass the already registered event bodies.
    if let Some(&skipped) = replay.0.get("fragment_sounds_skipped") {
        assert_eq!(skipped, 3);
    }
    // A native hit points at the call (bytes), then its instance resolves
    // the individual argument (scalar offset, including the opening quote).
    let call = &doc["origins"][3]["calls"][0];
    assert_eq!(
        call["offset"],
        MAIN.split("beat(1, 550").next().unwrap().chars().count() + 4
    );
    assert_eq!(call, &doc["audio"]["events"][1]["calls"][0]);
    let info = &doc["inspection"];
    let instance = &info["instances"][3];
    let field = &info["headers"][instance["header"].as_u64().unwrap() as usize]["fill"];
    assert_eq!(field["binding"], "color");
    let offset = MAIN.split("\"#ffca3a\"").next().unwrap().chars().count();
    assert_eq!(field["argument"]["file"], "main.vela");
    assert_eq!(field["argument"]["offset"], offset);
    let frame = &info["frames"][instance["frame"].as_u64().unwrap() as usize - 1][1];
    assert_eq!(frame["args"]["color"], "#ffca3a");
    assert_eq!(
        frame["offset"],
        MAIN.split("emit! $(middle)")
            .next()
            .unwrap()
            .chars()
            .count()
    );
    assert_eq!(vm.audio.sample_calls, 18000);
}

#[test]
fn recipes_are_values_and_each_emission_has_an_identity() {
    let src = r#"vela! 0.9; import {pcm as toPCM} from "std:audio";
        function dot(x) {return fragment { circle! $x 2 1; sound! $(toPCM('1ms',s=>.25)); };}
        function twice(item) { fragment { emit! $(item); emit! $(item); } }
        const unused = dot(99);
        const a = dot(4);
        const list = [a, circle(7, 8, 2, {fill:"pink"})];
        svg! {
            twice! $list[0];
            emit! $(list[1]);
            emit! $(fragment { rect! 0 0 2 2; });
        }"#;
    for source in [
        src.to_string(),
        format_source(src, true).unwrap(),
        format_source(src, false).unwrap(),
    ] {
        let mut vm = machine();
        let svg = String::from_utf8(vm.compile(Output::SVG, &source).unwrap()).unwrap();
        assert_eq!(svg.matches("cx=\"4\"").count(), 2);
        assert!(!svg.contains("99"));
        assert!(svg.contains("fill=\"pink\""));
        let nodes = &vm.document.nodes[0].children;
        assert_eq!(nodes.len(), 4);
        assert_ne!(nodes[0].trace, nodes[1].trace);
        assert_eq!(vm.audio.events.len(), 2);
        assert_eq!(vm.audio.sample_calls, 96);
    }
}

#[test]
fn both_element_call_forms_preserve_shared_argument_identity() {
    let source = r#"vela! 0.9;
        function marker(x, y) { fragment { circle! $(x === y ? 4 : 8) 3 1; } }
        const obj = {n: 2};
        svg! { marker! $obj y=$obj; emit! $(marker(obj, obj)); }"#;
    let svg = String::from_utf8(machine().compile(Output::SVG, source).unwrap()).unwrap();
    assert_eq!(svg.matches("cx=\"4\"").count(), 2, "{svg}");
}

#[test]
fn captures_defaults_and_lexical_time_are_bound_for_each_observation() {
    let src = r#"vela! 0.9; params!(dx:ℝ[0,20]=1);
        let x = 1;
        function marker(t, color="blue") { fragment { circle! $(dx+t+x+time) 4 1 fill=$color; } }
        const a = marker(1);
        x = 4;
        svg! "0 0 64 16" {
            const x = 40;
            emit! $(a);
            marker! color=red t=500ms;
        }"#;
    let p = machine().prepare(src).unwrap();
    for dx in [1, 6] {
        let mut vm = machine();
        vm.options.params.insert("dx".into(), dx as f64);
        let scene = vm
            .run_program(Output::scene(Time(0, 1)).preserve_svg(), &p)
            .unwrap();
        assert!(vm.reads_time());
        for t in [1, 3, 0] {
            let svg =
                String::from_utf8(scene.svg(Time(t, 1), &mut Stats::default()).unwrap()).unwrap();
            assert!(svg.contains(&format!("cx=\"{}\"", dx + t + 5)), "{svg}");
            assert!(svg.contains(&format!("cx=\"{}.5\"", dx + t + 4)), "{svg}");
            assert!(svg.contains("fill=\"blue\"") && svg.contains("fill=\"red\""));
        }
    }
}

#[test]
fn rejects_invalid_uses_and_honors_budgets_and_contracts() {
    for (src, code) in [
        ("svg! { emit! $(42); }", "E_FRAGMENT"),
        ("function mark(v){ fragment {circle! $v 0 1;} } svg! {mark! 1 v=2;}","E_DUP_ATTR"),
        ("function mark(v){ fragment {circle! $v 0 1;} } svg! {mark! p=2;}","E_FRAGMENT"),
        ("function mark(t){ fragment {sound! $(toPCM('1ms',s=>s)) begin=$t;} } svg! {mark! $time;}","E_STAGE"),
        ("const f=fragment{sound! $(toPCM('1ms',s=>s));};svg!{if(time>0){emit! $(f);}}","E_STAGE"),
        ("function mark(t){ fragment {sound! $(toPCM('1ms',s=>s*t));} }svg!{mark! $time;}","E_STAGE"),
        ("const f=fragment{sound! $(toPCM('1ms',s=>s));};svg!{emit! $(time>0?f:circle(1,2,3));}","E_STAGE"),
        ("let n=0;const f=fragment{n++;};svg!{emit! $(f);}","E_STAGE_EFFECT"),
        ("const a=[];const f=fragment{const b=a; b.push(3);};svg!{emit! $(f);}","E_STAGE_EFFECT"),
        ("function mark(n:ℕ){ fragment {circle! $n 0 1;} } svg!{mark! -1;}","E_DOMAIN"),
        ("function mark(){ fragment {duration! 2s;} } svg!{}","E_DURATION"),
        ("function mark(){ fragment {circle! 5 5 4 id=dot;} } svg! \"0 0 10 10\" width=10 height=10 {mark!;} verify! artifact{centerError(\"dot\",0,3,5)≤px(0);}","E_VERIFY"),
    ] {
        let mut vm=machine();
        vm.options.check=true;
        let err=vm.compile(Output::SVG,&format!("vela! 0.9; import {{pcm as toPCM}} from \"std:audio\"; {src}")).unwrap_err();
        assert_eq!(err.code,code,"{src} {err:?}");
    }
    let mut vm = machine();
    vm.budget.limits.nodes = 2;
    let err = vm
        .compile(
            Output::SVG,
            "vela! 0.9; const a=fragment {circle! 1 2 3;};svg!{emit! $(a);emit! $(a);}",
        )
        .unwrap_err();
    assert_eq!(err.code, "E_BUDGET");
}

#[test]
fn editing_one_instance_reuses_geometry_and_only_unaffected_samples() {
    let engine = Engine::default();
    let old = engine
        .open(
            "main.vela",
            Files::from([
                ("main.vela".into(), MAIN.into()),
                ("beat.vela".into(), LIB.into()),
            ]),
        )
        .unwrap();
    let spec = FrameSpec {
        at: Time(24, 24),
        viewport_px: [480, 160],
        roi_px: Some([252, 80, 1, 1]),
    };
    let query = |r, q| {
        engine
            .evaluate(r, &Bindings::default(), q, &CancelToken::default())
            .unwrap()
    };
    let visual = |r| {
        let ans = query(r, Query::Frame(spec.clone()));
        eprintln!("Frame {:?}", ans.stats.0);
        let Product::Frame(f) = ans.product else {
            panic!()
        };
        f.pixels
    };
    let sound = |r| {
        let ans = query(
            r,
            Query::Wav {
                at: Time(0, 1),
                duration: Time(2, 1),
            },
        );
        eprintln!("Audio {:?}", ans.stats.0);
        let Product::Wav(wav) = ans.product else {
            panic!()
        };
        (wav, ans.stats.0)
    };
    let initial = visual(&old);
    assert_eq!(&initial[..], &[255, 202, 58, 255]);
    let Product::Inspect(candidates) = query(&old, Query::Inspect(spec.clone())).product else {
        panic!()
    };
    assert!(
        candidates
            .iter()
            .any(|c| c.origin == MAIN.find("beat(1, 550").unwrap() + "beat".len()),
        "{candidates:?}"
    );
    let (base, _) = sound(&old);
    let paint = engine
        .revise(
            &old,
            vec![Patch::replace(
                "main.vela",
                MAIN.replace("#ffca3a", "#0ca518"),
            )],
        )
        .unwrap();
    assert!(paint.compile_stats().0["ir_statements_reused"] > 0);
    assert_ne!(visual(&paint), initial);
    let (repainted, stats) = sound(&paint);
    assert!(repainted == base);
    assert_eq!(stats["audio_sampled_frames"], 0);
    assert_eq!(stats["audio_reused_frames"], 18000);
    let pitch = engine
        .revise(
            &old,
            vec![Patch::replace("main.vela", MAIN.replace("550", "330"))],
        )
        .unwrap();
    assert_eq!(visual(&pitch), initial);
    let (retuned, stats) = sound(&pitch);
    assert_eq!(stats["audio_reused_frames"], 12000);
    assert_eq!(stats["audio_sampled_frames"], 6000);
    let mid = 44 + 48000 * 4..44 + 54000 * 4;
    assert!(base[..mid.start] == retuned[..mid.start] && base[mid.end..] == retuned[mid.end..]);
    assert!(base[mid.clone()] != retuned[mid]);
    assert_eq!(visual(&old), initial);
}

#[test]
fn lexical_functions_and_imports_take_precedence_over_svg() {
    let src = r#"vela! 0.9;
    function circle(x){ fragment {ellipse! $(x+1) 8 7 6;} }
    svg! {emit! $(circle(1));circle! 1;}"#;
    let xml = Execution::new(Options::default())
        .compile(Output::SVG, src)
        .unwrap();
    assert_eq!(
        String::from_utf8(xml)
            .unwrap()
            .matches(r#"<ellipse cx="2""#)
            .count(),
        2
    );
    let source = r#"vela! 0.9;import * as d3 from "std:3d"; import {line as ALIAS} from "std:3d";
    svg! "0 0 100 100"{d3.scene! {CALL! $({x1:0,y1:0,z1:0,x2:1,y2:1,z2:0});}}"#;
    let render = |alias: &str, call: &str| {
        Execution::new(Options::default())
            .compile(
                Output::SVG,
                &source.replace("ALIAS", alias).replace("CALL", call),
            )
            .unwrap()
    };
    assert_eq!(render("line", "line"), render("line3", "line3"));
    assert_eq!(render("line", "line"), render("line3", "d3.line"));
}
