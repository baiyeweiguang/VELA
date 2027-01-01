//! Library elements travel through the same staged calls and portable modules.
use vela_core::{
    scene::{Stats, Time},
    Execution, Options, Output,
};

fn machine(name: &str) -> Execution {
    Execution::new(Options {
        filename: name.into(),
        ..Default::default()
    })
}
fn unit(name: &str, source: &str) -> String {
    String::from_utf8(machine(name).compile_unit(source).unwrap()).unwrap()
}

#[test]
fn event_replay_executes_headers_before_subsequent_geometry() {
    let source = r#"vela! 0.9; import {pcm as toPCM} from "std:audio";
function d(){ fragment {let i=0;sound! $(toPCM('1ms',s=>.25)) begin=$(i++);circle! $(time+i) 2 1;} }svg! "0 0 20 20"{d!;}"#;
    let mut cost = None;
    for p in [
        machine("main.vela").prepare(source).unwrap(),
        machine("main.vela")
            .link_units(&[unit("main.vela", source)])
            .unwrap(),
    ] {
        for bind in [0, 1] {
            let mut vm = machine("main.vela");
            let scene = vm
                .run_program(Output::scene(Time(bind, 1)).preserve_svg(), &p)
                .unwrap();
            let used = (vm.budget.steps, vm.budget.allocated);
            assert_eq!(*cost.get_or_insert(used), used);
            for i in [0, 1, 3, 1, 0] {
                let t = Time(i, 1);
                let mut stats = Stats::default();
                let svg = String::from_utf8(scene.svg(t, &mut stats).unwrap()).unwrap();
                assert!(svg.contains(&format!("cx=\"{}\"", i + 1)), "{svg}");
                if i != bind {
                    assert_eq!(stats.0.get("fragment_sounds_skipped"), Some(&1));
                }
                let (_, image) = scene.frame(t, None, None, &mut Stats::default()).unwrap();
                let mass = |power: usize| {
                    image
                        .pixels
                        .chunks_exact(4)
                        .enumerate()
                        .map(|(j, p)| p[3] as usize * (j % 20).pow(power as u32))
                        .sum::<usize>()
                };
                assert_eq!(2 * mass(1), mass(0) * (2 * i as usize + 1));
            }
            assert_eq!(
                (
                    vm.audio.events.len(),
                    vm.audio.sample_calls,
                    vm.audio.pcm.len()
                ),
                (1, 48, 384)
            );
            let mut limited = machine("main.vela");
            limited.budget.limits.steps = used.0 - 1;
            assert_eq!(
                limited
                    .run_program(Output::scene(Time(bind, 1)).preserve_svg(), &p)
                    .err()
                    .unwrap()
                    .code,
                "E_BUDGET"
            );
        }
    }
}

const LIB: &str = r#"vela! 0.9;
import {float32} from "std:audio";
export function ramp(frames) {
    function read(start,count) {
        const out=[];
        for(let i=0;i<count;i++){ const x=(1+start+i)/32; out.push(x); out.push(-x); }
        return float32(out);
    }
    return {sampleRate:48000,channels:2,frames:frames,read:read};
}"#;
const MAIN: &str = r#"vela! 0.9;
import {ramp} from library;
function burst(t) { fragment { let i=0; sound! $(ramp(8)) begin=$(t+i++);circle! $(time+i) 3 1; } }
svg! "0 0 20 20" {
    const unused=burst(3);
    const twice=burst(0);
    emit! $(twice); emit! $(twice);
    sound! $(ramp(8)) begin=1ms;
}"#;
#[test]
fn user_pcm_is_registered_only_on_emit_and_windows_use_local_frames() {
    let app = machine("main.vela")
        .link_units(&[unit("main.vela", MAIN), unit("library.vela", LIB)])
        .unwrap();
    let mut vm = machine("main.vela");
    let scene = vm
        .run_program(Output::scene(Time(0, 1)).preserve_svg(), &app)
        .unwrap();
    assert_eq!(
        vm.audio.events.iter().map(|e| e.start).collect::<Vec<_>>(),
        [0, 0, 48]
    );
    assert_eq!(vm.audio.sample_calls, 24);
    for i in [2, 0, 1, 2] {
        let mut stats = Stats::default();
        let svg = String::from_utf8(scene.svg(Time(i, 1), &mut stats).unwrap()).unwrap();
        assert_eq!(svg.matches(&format!("cx=\"{}\"", i + 1)).count(), 2);
        if i != 0 {
            assert_eq!(stats.0.get("fragment_sounds_skipped"), Some(&3));
        }
    }
    assert_eq!(&vm.audio.pcm[..4], &(2f32 / 32.).to_le_bytes());
    assert_eq!(&vm.audio.pcm[4..8], &(-2f32 / 32.).to_le_bytes());
    let mut cut = machine("main.vela");
    cut.audio_window(50. / 48000., Some(4. / 48000.), None)
        .unwrap();
    cut.run_program(Output::AUDIO, &app).unwrap();
    assert_eq!(cut.audio.pcm, vm.audio.pcm[50 * 8..54 * 8]);
    assert_eq!(cut.audio.sample_calls, 4);
    for n in [0, 1] {
        let mut vm = machine("main.vela");
        if n == 0 {
            vm.budget.limits.audio_events = 2;
        } else {
            vm.budget.limits.audio_samples = 23;
        }
        assert_eq!(
            vm.run_program(Output::AUDIO, &app).unwrap_err().code,
            "E_BUDGET"
        );
    }
}

#[test]
fn source_metadata_range_precision_and_channel_count_are_checked() {
    let run = |text: &str| {
        let s = format!(r#"vela! 0.9; import {{float32,sample}} from "std:audio";svg! {{{text}}}"#);
        let mut vm = machine("main.vela");
        vm.compile(Output::AUDIO, &s)
            .map(|_| std::mem::take(&mut vm.audio.pcm))
    };
    for invalid in [
        "sound! bad.wav;",
        "sound! $(s=>s);",
        "sound! 1ms $(s=>s);",
        "sound! $({{}});",
    ] {
        assert!(run(invalid).is_err(), "{invalid}");
    }
    for (rate, frames, channels, block) in [
        (0, "1", 1, "float32([0])"),
        (48000, ".5", 1, "float32([0])"),
        (48000, "1", 3, "float32([0])"),
        (48000, "1", 2, "float32([0])"),
        (48000, "1", 1, "[0]"),
        (48000, "1", 1, "float32([1/0])"),
    ] {
        let err=run(&format!("sound! $({{sampleRate:{rate},channels:{channels},frames:{frames},read:(s,n)=>{block}}});")).unwrap_err();
        assert!(
            matches!(err.code.as_str(), "E_AUDIO_SOURCE" | "E_AUDIO_SAMPLE"),
            "{err:?}"
        );
        assert_eq!(err.details["event_index"], 0);
    }
    let s = "const a=sample([0,.5,0],24000);";
    assert!(run(&format!("{s} const x=a.read(3,1);")).is_err());
    let bytes = run(&format!("{s} const x=a.read(1,1);sound! $a;")).unwrap();
    assert_eq!(bytes.len(), 6 * 8);
    assert_eq!(bytes[8..12], 0.25f32.to_le_bytes());
}

#[test]
fn source_reads_are_isolated_cancellable_and_location_aware() {
    let src = r#"vela! 0.9; import {float32} from "std:audio";
        let calls=0;
        const b={channels:1,frames:2,sampleRate:48000,read:(s,n)=>float32([++calls/8,0])};
        svg! {sound! $b; sound! $b; circle! $calls 0 2;}"#;
    let mut vm = machine("main.vela");
    let svg = vm.compile(Output::EXPORT, src).unwrap();
    assert!(String::from_utf8(svg).unwrap().contains("cx=\"0\""));
    assert_eq!(vm.audio.pcm[..4], 0.25f32.to_le_bytes());
    let mut vm = machine("main.vela");
    vm.budget.cancel = Some(Box::new(|| Ok(true)));
    assert_eq!(vm.compile(Output::AUDIO, src).unwrap_err().code, "E_BUDGET");
    let err = machine("main.vela")
        .compile(
            Output::AUDIO,
            &src.replace("sound! $b;", "sound! $b begin=$time;"),
        )
        .unwrap_err();
    assert_eq!(err.code, "E_STAGE");
    let bad = LIB.replace("return float32(out);", "return missing(start);");
    let app = machine("main.vela")
        .link_units(&[unit("main.vela", MAIN), unit("library.vela", &bad)])
        .unwrap();
    let e = machine("main.vela")
        .run_program(Output::AUDIO, &app)
        .unwrap_err();
    assert_eq!(e.file, Some(1));
    assert_eq!(e.details["event_index"], 0);
}

#[test]
fn deferred_and_declarative_scenes_use_the_same_visible_paths() {
    let prefix = r#"vela! 0.9;
        import {box,scene,mesh,light} from "std:3d";
        const b=box(2,2,2);
        svg! "0 0 100 100" {"#;
    let old = r##"scene! camera=$({eye:[0,0,10],fx:30,fy:30,lights:[{type:"directional",direction:[1,3,5]}]}) {
        mesh! $b $({fill:"#f00"});
        mesh! $b $({fill:"#00f",transform:"translate(0 0 -3)"});
    }}"##;
    let new = r##"const children=[mesh(b,{fill:"#f00"}),mesh(b,{fill:"#00f",transform:"translate(0 0 -3)"}),light({type:"directional",direction:[1,3,5]})];
        const unused=scene([mesh({})]);
        const world=scene({eye:[0,0,10],fx:30,fy:30},children);
        emit! $(world);
    }"##;
    let render = |body: &str| {
        let mut vm = machine("main.vela");
        let scene = vm
            .compile(
                Output::scene(Time(0, 1)).preserve_svg(),
                &format!("{prefix}{body}"),
            )
            .unwrap();
        let svg = scene.svg(Time(0, 1), &mut Stats::default()).unwrap();
        let frame = scene
            .frame(Time(0, 1), None, None, &mut Stats::default())
            .unwrap()
            .1;
        assert!(frame.pixels.chunks_exact(4).any(|p| p[3] != 0));
        (svg, frame.pixels.clone())
    };
    assert_eq!(render(old), render(new));
}

#[test]
fn child_records_preserve_their_defining_module_on_error() {
    let main = r#"vela! 0.9;import {scene} from "std:3d";import {make} from child;svg! "0 0 40 40"{ emit! $(scene([make()])); }"#;
    let library = r#"vela! 0.9;import {point} from "std:3d";
    export function make(){return point({x:0,y:0,z:0,r:-1});}"#;
    let p = machine("main.vela")
        .link_units(&[unit("main.vela", main), unit("child.vela", library)])
        .unwrap();
    let e = machine("main.vela")
        .run_program(Output::SVG, &p)
        .unwrap_err();
    assert_eq!(e.code, "E_3D", "{e:?}");
    assert_eq!(e.file, Some(1));
    assert_eq!(e.at, library.find("point({").unwrap() + "point".len());
}

#[test]
fn stereo_pcm_records_and_adapters_share_absolute_windows_and_limits() {
    // 441 frames is exact at 44.1 kHz. The first event begins halfway
    // between output frames, and the second starts at its absolute end.
    let prefix = r#"vela! 0.9; import {pcm,float32} from "std:audio";
    function read(start,count){
        const data=[];
        for(let i=0;i<count;i++){
            const x=(start+i)/512;
            data.push(x);data.push(-x);
        }
        float32(data)
    }
    const source="#;
    let suffix = r#";svg! "0 0 10 10" {
        sound! $source begin=5ms;
        sound! $source begin=15ms;
        circle! $(time+1) 2 1;
    }"#;
    let mut expected = None;
    for value in [
        "{sampleRate:44100,channels:2,frames:441,read:read}",
        "pcm(10ms,(s,n)=>[n/512,-n/512],2)",
    ] {
        let src = format!("{prefix}{value}{suffix}");
        let host = || {
            Execution::new(Options {
                sample_rate: 44100,
                ..Options::default()
            })
        };
        let program = host().prepare(&src).unwrap();
        let mut vm = host();
        let scene = vm
            .run_program(Output::scene(Time(0, 1)).preserve_svg(), &program)
            .unwrap();
        for t in [1, 0, 1] {
            scene.svg(Time(t, 1), &mut Stats::default()).unwrap();
        }
        assert_eq!(
            vm.audio
                .events
                .iter()
                .map(|e| (e.start, e.frames, e.channels))
                .collect::<Vec<_>>(),
            [(221, 441, Some(2)), (662, 441, Some(2))]
        );
        assert_eq!(vm.audio.sample_calls, 882);
        assert_eq!(vm.audio.pcm.len(), 1103 * 8);
        assert_eq!(
            *expected.get_or_insert_with(|| vm.audio.pcm.clone()),
            vm.audio.pcm
        );
        let mut stitched = vec![];
        for (start, count) in [(0, 221), (221, 220), (441, 221), (662, 441)] {
            let mut cut = host();
            cut.audio_window(start as f64 / 44100., Some(count as f64 / 44100.), None)
                .unwrap();
            cut.run_program(Output::AUDIO, &program).unwrap();
            stitched.extend_from_slice(&cut.audio.pcm);
        }
        assert_eq!(stitched, vm.audio.pcm);
        let mut limited = host();
        limited.budget.limits.audio_frames = 1102;
        let err = limited.run_program(Output::AUDIO, &program).unwrap_err();
        assert_eq!(err.code, "E_BUDGET");
        assert_eq!(err.details["event_index"], 1);
    }
}

#[test]
fn fixed_pcm_length_ignores_metadata_and_adapter_uses_explicit_origin_once() {
    let host = || {
        Execution::new(Options {
            sample_rate: 44100,
            ..Default::default()
        })
    };
    let mut expected = None;
    for (source, frames) in [
        ("pcm(5ms,s=>[.5,-.25],2)", 221),
        ("table(221)", 221),
        ("({...table(221),durationSeconds:.005})", 221),
        ("({...table(221),durationSeconds:'notes'})", 221),
        ("pcm(5ms,s=>[.5,-.25],2,begin:at)", 220),
        ("table(220)", 220),
    ] {
        let src = format!(
            r#"vela! 0.9; import {{pcm,float32}} from "std:audio";
        function table(frames){{
            function read(s,n){{const a=[];for(let i=0;i<n;i++){{a.push(.5);a.push(-.25);}}float32(a)}}
            ({{sampleRate:44100,channels:2,frames,read}})
        }}
        let calls=0; function when(){{calls++;5ms}}
        const at=when(); const w={source};
        svg!{{sound! $w begin=$at;circle! $calls 1 1;}}"#
        );
        let mut vm = host();
        let svg = vm.compile(Output::EXPORT, &src).unwrap();
        assert!(String::from_utf8(svg).unwrap().contains("cx=\"1\""));
        let e = &vm.audio.events[0];
        assert_eq!((e.start, e.frames, e.channels), (221, frames, Some(2)));
        assert_eq!(vm.audio.pcm.len(), (221 + frames) * 8);
        let reference = expected.get_or_insert_with(|| vm.audio.pcm.clone());
        assert_eq!(&reference[..vm.audio.pcm.len()], &vm.audio.pcm);
        let mut limited = host();
        limited.budget.limits.audio_frames = 441;
        let result = limited.compile(Output::AUDIO, &src);
        if frames == 221 {
            assert_eq!(result.unwrap_err().code, "E_BUDGET");
        } else {
            result.unwrap();
        }
    }
}
