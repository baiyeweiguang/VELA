use crate::{Options, Result, Vm};

fn audio(body: &str) -> Result<Vm> {
    let mut vm = Vm::new(Options::default());
    let program = format!(
        "!vela 0.7; import {{gain,mix,sine,delay,mdct}} from \"std:audio\"; svg {{ {body} }}"
    );
    vm.compile(&program)?;
    Ok(vm)
}

#[test]
fn shared_callback_runs_once_per_frame_and_restarts_each_event() {
    let vm = audio(
        r#"
        let i=0;
        const f=s=>{i+=1;return i/16;};
        const half=gain(f,.5), w=mix(half,half);
        !sound $(3/sampleRate) $w;
        !sound $(2/sampleRate) $w begin=$(3/sampleRate);
    "#,
    )
    .unwrap();
    assert_eq!(vm.audio.events[0].pcm, [0.0625, 0.125, 0.1875]);
    assert_eq!(vm.audio.events[1].pcm, [0.25, 0.3125]);
    assert_eq!(vm.audio.pcm.len(), 40);
}

#[test]
fn event_times_are_absolute_but_sampling_starts_locally() {
    let mut vm = Vm::new(Options {
        sample_rate: 44100,
        ..Options::default()
    });
    vm.compile("!vela 0.7; svg {!sound 7 $(2/sampleRate) $((s,i)=>[i/4,s]) begin=175ms;}")
        .unwrap();
    let event = &vm.audio.events[0];
    assert_eq!(
        (event.track, event.start, event.frames, event.channels),
        (7, 7718, 2, Some(2))
    );
    assert_eq!(event.pcm, [0., 0., 0.25, 1. / 44100.]);
    assert!(vm.audio.pcm[..7718 * 8].iter().all(|&x| x == 0));
}

#[test]
fn sparse_mdct_matches_independent_windowed_cosines() {
    let vm = audio(
        r#"
        const voice=mdct([[48000,7,3],[1,-20,[[0,[0,3,-2,1]]]]]);
        !sound $(14/sampleRate) $voice;
    "#,
    )
    .unwrap();
    for (r, &x) in vm.audio.events[0].pcm.iter().enumerate() {
        let t = r as f64 + 0.5;
        let window = (std::f64::consts::PI * t / 14.).sin();
        let phase = std::f64::consts::PI * (t + 3.5) / 7.;
        let reference = 0.1
            * window
            * ((phase * 0.5).cos() - 4. / 9. * (phase * 1.5).cos() + (phase * 2.5).cos() / 9.);
        assert!((x as f64 - reference).abs() < 5e-8, "sample {r}");
    }
}

#[test]
fn sampling_failure_reports_local_and_global_frames() {
    let err = audio("!sound 3 1ms $((s,i)=>1/(8-i)) begin=1ms;")
        .err()
        .unwrap();
    assert_eq!(err.code, "E_AUDIO_SAMPLE");
    assert_eq!(err.details["track"], 3);
    assert_eq!(err.details["sample_index"], 8);
    assert_eq!(err.details["global_frame"], 56);
    assert_eq!(
        audio("!sound 1ms $(()=>1.25);").err().unwrap().code,
        "E_AUDIO_CLIP"
    );
}

#[test]
fn standalone_svg_skips_only_inaudible_private_computation() {
    let mut vm = Vm::new(Options {
        svg_only: true,
        ..Options::default()
    });
    let svg = vm
        .compile(
            r#"!vela 0.7;
        svg {
            !sound 1s $(s=>Math.sin(440*s));
            let n=0;
            !sound $(4/sampleRate) $(s=>{n+=1;return 0;});
            text { !text $n; }
        }"#,
        )
        .unwrap();
    assert_eq!(vm.audio.events[0].channels, None);
    assert_eq!(vm.audio.events[1].channels, Some(1));
    assert!(vm.audio.pcm.is_empty());
    assert!(String::from_utf8(svg).unwrap().contains(">4</text>"));
}

#[test]
fn standalone_svg_keeps_state_visible_through_a_function_alias() {
    let mut vm = Vm::new(Options {
        svg_only: true,
        ..Options::default()
    });
    let svg = vm
        .compile(
            r#"!vela 0.7;
        svg {
            let count=0;
            const wave=s=>++count/8;
            const alias=wave;
            !sound $(3/sampleRate) $alias;
            text { !text $(alias(0)); }
        }"#,
        )
        .unwrap();
    assert!(String::from_utf8(svg).unwrap().contains(">0.5</text>"));
}

#[test]
fn repeated_events_key_transitive_captures_length_and_signed_zero() {
    let body = r#"
        let k=.1;
        const scale=x=>x*k;
        const wave=s=>scale(.5);
        !sound 1ms $wave;
        k=.2;
        !sound 1ms $wave;
        !sound 2ms $wave;
        k=.1;
        !sound 1ms $wave begin=1ms;
        k=0;
        !sound 1ms $wave;
        k=-0;
        !sound 1ms $wave;
    "#;
    let vm = audio(body).unwrap();
    assert_eq!(vm.audio.cache_hits, 1);
    let events = &vm.audio.events;
    assert_eq!(events[0].pcm, events[3].pcm);
    assert_ne!(events[0].pcm, events[1].pcm);
    assert_ne!(events[4].pcm[0].to_bits(), events[5].pcm[0].to_bits());
}

#[test]
fn repeated_waveforms_preserve_cancellation_and_step_budget() {
    let source =
        "!vela 0.7; svg {const wave=s=>.1*Math.sin(s); !sound 1ms $wave; !sound 1ms $wave;}";
    let mut vm = Vm::new(Options::default());
    let mut checks = 0;
    vm.cancel = Some(Box::new(move || {
        checks += 1;
        Ok(checks > 600)
    }));
    assert_eq!(vm.compile(source).unwrap_err().code, "E_BUDGET");
    let run = |numeric| {
        let mut options = Options {
            numeric,
            ..Options::default()
        };
        options.limits.steps = 750;
        let mut vm = Vm::new(options);
        let err = vm.compile(source).unwrap_err();
        (err.code, err.at, err.details, vm.steps, vm.allocated)
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn identical_pure_waveforms_reuse_pcm_without_skipping_step_events() {
    let mut opts = Options {
        steps: true,
        ..Options::default()
    };
    opts.modules.insert(
        "bell.vela".into(),
        r#"!vela 0.7;
        export function tone(f){return s=>.1*Math.sin(f*s);}
        export macro play(t,id){!sound $id 5ms $(tone(440)) begin=$t;}
    "#
        .into(),
    );
    let mut vm = Vm::new(opts);
    vm.compile(r#"!vela 0.7; import {play} from "./bell.vela"; svg { play(0,1); play(.01,2); }"#)
        .unwrap();
    assert_eq!(vm.audio.cache_hits, 1);
    assert_eq!(vm.audio.events[0].pcm, vm.audio.events[1].pcm);
    assert_eq!(vm.audio.events[1].call_files, [0]);
    assert_eq!(vm.events.iter().filter(|e| e["kind"] == "sound").count(), 2);
}

#[test]
fn a_long_lived_gallery_of_closures_does_not_starve_later_waveforms() {
    let source = r#"!vela 0.7;
        const readers=Array.from({length:400},(_,i)=>x=>i+x);
        for(const f of readers){f(1);}
        svg {
            !sound 5ms $((s,n)=>[.25*Math.sin(314*s),.01*(n%3)]);
            circle $(readers[0](2)) $(readers[399](3)) 1;
        }"#;
    let mut vm = Vm::new(Options::default());
    let mut ordinary = Vm::new(Options {
        numeric: false,
        ..Options::default()
    });
    assert_eq!(
        vm.compile(source).unwrap(),
        ordinary.compile(source).unwrap()
    );
    assert_eq!(vm.audio.pcm, ordinary.audio.pcm);
    assert_eq!(
        (vm.steps, vm.allocated),
        (ordinary.steps, ordinary.allocated)
    );
    assert_eq!(vm.audio.optimized_events, 1);
    assert!(vm.numeric_engine.calls() >= 238);
}
