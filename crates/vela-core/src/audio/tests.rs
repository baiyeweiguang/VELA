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

fn reuse_program(body: &str) -> String {
    format!(
        r#"!vela 0.8;
    import {{mix,pan,stereo,sine,white,lowpass,highpass,gain,sample,envelope,delay,fade,reverb}} from "std:audio";
    svg {{ {body} }}"#
    )
}

// Compare per-event bits as well as the delivered mix. Clipping, track selection
// and the float32 conversion must not hide mistakes in an intermediate buffer.
fn compare_graphs(body: &str, rate: usize) -> Vm {
    let run = |numeric| {
        let mut vm = Vm::new(Options {
            numeric,
            sample_rate: rate,
            seed: Some(17),
            ..Options::default()
        });
        let svg = vm.compile(&reuse_program(body)).unwrap();
        (vm, svg)
    };
    let (a, svg) = run(false);
    let (b, fast) = run(true);
    assert_eq!(svg, fast);
    assert_eq!(a.audio.pcm, b.audio.pcm);
    assert_eq!(a.steps, b.steps);
    assert_eq!(a.allocated, b.allocated);
    assert_eq!(a.audio.sample_calls, b.audio.sample_calls);
    assert_eq!(a.audio.events.len(), b.audio.events.len());
    for (left, right) in a.audio.events.iter().zip(&b.audio.events) {
        assert_eq!(
            (left.start, left.track, left.channels),
            (right.start, right.track, right.channels)
        );
        assert!(left
            .pcm
            .iter()
            .map(|x| x.to_bits())
            .eq(right.pcm.iter().map(|x| x.to_bits())));
    }
    assert_eq!(a.audio.reuse_stats.events, 0);
    b
}

#[test]
fn complete_and_structural_hits_use_longest_successful_prefix() {
    for rate in [44100, 48000] {
        let vm = compare_graphs(
            r#"
        const instrument=f=>gain(stereo(sine(f),delay(white(7),.002,.1,.25)),.1);
        const w=instrument(440);
        !sound 1 4ms $w;
        !sound 2 8ms $w begin=2ms;
        !sound 3 5ms $(instrument(440));
        !sound 3 8ms $w begin=1ms;
        !sound 3 5ms $(instrument(441));
        "#,
            rate,
        );
        assert_eq!(vm.audio.reuse_stats.complete_hits, 2);
        assert_eq!(vm.audio.cache_hits, 2);
        assert_eq!(
            vm.audio.events[2].pcm,
            vm.audio.events[1].pcm[..vm.audio.events[2].pcm.len()]
        );
    }
}

#[test]
fn reused_subgraph_preserves_precision_and_shared_children() {
    let vm = compare_graphs(
        r#"
        const x=sine(230);
        const dry=mix(x,gain(sine(351),.1));
        !sound 8ms $(pan(gain(dry,.01),-.5));
        !sound 6ms $(pan(gain(dry,.03),.6));
        !sound 5ms $(gain(mix(x,dry),.02));
        !sound 4ms $(gain(lowpass(dry,1200),.04));
        const src=mix(sample([1]),sample([1e-10]));
        !sound 5ms $(gain(src,.01)) begin=.02;
        !sound 4ms $(gain(mix(src,sample([-1])),1e8)) begin=.03;
    "#,
        48000,
    );
    assert!(vm.audio.reuse_stats.subgraph_hits >= 4);
    assert!(vm.audio.events.last().unwrap().pcm[0] > 0.009);
}

#[test]
fn reuse_resets_dsp_and_leaves_direct_readers_independent() {
    let vm = compare_graphs(
        r#"
        const source=()=>reverb(lowpass(stereo(white(3),sine(330)),1200),.1,.4);
        const w=source(), first=w(0);
        !sound 80ms $(gain(w,.12));
        !sound 63ms $(gain(source(),.08)) begin=10ms;
        !sound 48ms $(gain(highpass(w,500),.06));
        const next=w(1/sampleRate,1);
        circle $(next[0]) 1 1;
    "#,
        48000,
    );
    assert!(vm.audio.reuse_stats.subgraph_hits >= 2);
    assert_eq!(vm.audio.events[1].channels, Some(2));
}

#[test]
fn native_reuse_does_not_freeze_callbacks_or_reorder_writes() {
    let vm = compare_graphs(
        r#"
        let i=0;
        const src=mix(sine(100),sine(550));
        const level=()=>{ i++;return .01*(i%3)+Math.random()*.01; };
        const w=gain(src,level);
        !sound 4ms $w;
        !sound 4ms $w begin=.1;
        circle $i 0 1;
    "#,
        48000,
    );
    assert_eq!(vm.audio.reuse_stats.complete_hits, 0);
    assert_eq!(vm.audio.reuse_stats.subgraph_hits, 1);
    assert_ne!(vm.audio.events[0].pcm, vm.audio.events[1].pcm);
}

#[test]
fn recipe_keys_distinguish_data_bits_edges_and_rate() {
    let vm = compare_graphs(
        r#"
        !sound 4ms $(sample([0,.2],24000));
        !sound 4ms $(sample([-0,.2],24000));
        !sound 4ms $(sample([0,.2],48000));
        !sound 4ms $(sample([0,.3],24000));
        !sound 4ms $(sample([[0,0],[.2,.2]],24000));
        !sound 4ms $(stereo(sample([.1]),sample([.2])));
        !sound 4ms $(stereo(sample([.2]),sample([.1])));
        !sound 4ms $(gain(sine(440),envelope([[0,.1],[.02,0]])));
        !sound 4ms $(gain(sine(440),envelope([[0,.1],[.03,0]])));
    "#,
        48000,
    );
    assert_eq!(vm.audio.reuse_stats.complete_hits, 0);
}

#[test]
fn failed_or_cancelled_reads_report_original_context() {
    let src = reuse_program(
        r#"
        const w=mix(white(2),sine(110));
        !sound 5ms $(gain(w,.1));
        !sound 5ms $(pan(w,s=>s>.003?2:0)) begin=.1;
    "#,
    );
    let run = |numeric, cancel| {
        let mut vm = Vm::new(Options {
            numeric,
            ..Options::default()
        });
        if cancel {
            vm.cancel = Some(Box::new(|| Ok(false)));
        }
        let e = vm.compile(&src).unwrap_err();
        assert_eq!(e.code, "E_AUDIO_SAMPLE");
        assert_eq!(e.details["event_index"], 1);
        assert_eq!(e.details["global_frame"], 4945);
        assert_eq!(
            vm.audio.reuse_stats.subgraph_hits,
            usize::from(numeric && !cancel)
        );
        (e.at, e.details, vm.steps, vm.allocated)
    };
    assert_eq!(run(false, false), run(true, false));
    assert_eq!(run(false, true), run(true, true));
}

#[test]
fn bounded_reuse_survives_many_distinct_inputs_and_longer_requests() {
    let vm = compare_graphs(
        r#"
        const w=mix(sine(220),sine(330));
        !sound 4ms $(gain(w,.01));
        !sound 8ms $(gain(w,.02));
        !sound 7ms $(gain(w,.03));
        for(let i=0;i<48;i++) {
            const k=lowpass(white(i),500+i);
            !sound 150ms $(gain(k,.01)) begin=$(i*.05+.1);
            !sound 140ms $(gain(k,.02)) begin=$(i*.05+.1);
        }
        !sound 4ms $(gain(w,.01)) begin=3;
    "#,
        48000,
    );
    assert_eq!(vm.audio.reuse_stats.complete_hits, 1);
    assert_eq!(vm.audio.reuse_stats.subgraph_hits, 49);
    assert!(vm.audio.reuse_stats.peak_buffer_bytes <= 2 << 20);
}

#[test]
fn graph_cache_charges_the_original_schedule_before_a_hit() {
    let src = reuse_program(
        r#"
        const w=gain(mix(sine(440),white(23)),.1);
        !sound 10ms $w;
        !sound 10ms $w begin=.03;
    "#,
    );
    let run = |numeric| {
        let mut vm = Vm::new(Options {
            numeric,
            ..Options::default()
        });
        vm.limits.steps = 6000;
        let err = vm.compile(&src).unwrap_err();
        assert_eq!(err.code, "E_BUDGET");
        assert_eq!(err.details["event_index"], 1);
        (err.details, vm.steps, vm.allocated)
    };
    assert_eq!(run(false), run(true));
}
