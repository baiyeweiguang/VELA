//! Windowed output must agree with the same absolute slice of a fresh build.
use vela_core::{audio::AudioBlocks, delivery::media, Execution, Options, Output};
use vela_stdlib::audio::export::{self, Pcm};

fn run(
    source: &str,
    rate: usize,
    span: Option<(f64, f64)>,
    blocks: Option<AudioBlocks>,
) -> Execution {
    let mut vm = Execution::new(Options {
        sample_rate: rate,
        ..Default::default()
    });
    if let Some((start, duration)) = span {
        vm.audio_window(start, Some(duration), blocks).unwrap();
    }
    vm.compile(Output::AUDIO, source).unwrap();
    vm
}

#[test]
fn waveform_state_including_aliases_cursors_and_random_stream_is_event_private() {
    let source = r#"vela! 0.9; import {pcm as toPCM} from "std:audio";
        let count=0;
        const obj={n:0, a:[0]};
        const alias=obj.a;
        const table=new Map();
        table.set("k",obj);
        const cursor=[1,2,3].values();
        function advance(){
            let x=0; x++;
            table.get("k").n+=x; alias[0]++; count++;
            return (count+obj.n+alias[0]+cursor.next().value)/16;
        }
        function voice(){seed! 37; Math.random(); return advance();}
        svg! {
            sound! $(toPCM(3/sampleRate,voice));
            sound! $(toPCM(3/sampleRate,voice)) begin=$(3/sampleRate);
            circle! $count $(obj.n) $(alias[0]+cursor.next().value);
            circle! $(Math.random()) 1 2;
        }"#;
    for rate in [44100, 48000] {
        let mut full = Execution::new(Options {
            sample_rate: rate,
            ..Default::default()
        });
        let program = full.prepare(source).unwrap();
        let doc = full.run_program(Output::SVG, &program).unwrap();
        let mut visual = Execution::new(Options {
            svg_only: true,
            sample_rate: rate,
            ..Default::default()
        });
        assert_eq!(doc, visual.run_program(Output::SVG, &program).unwrap());
        assert_eq!(visual.random.seed, full.random.seed);
        assert!(String::from_utf8(doc)
            .unwrap()
            .contains(r#"cx="0" cy="0" r="1""#));
        assert_eq!(
            (full.random.random_calls, full.random.random_position),
            (1, 1)
        );
        for e in &full.audio.events {
            assert_eq!(e.pcm, [0.25, 0.5, 0.75]);
        }
        assert_eq!(visual.audio.sample_calls, 0);
    }
}

#[test]
fn long_sparse_timeline_samples_only_the_requested_intersection() {
    let source = r#"vela! 0.9; import {pcm as toPCM} from "std:audio"; svg! {
        sound! $(toPCM('2s',s=>NaN));
        sound! $(toPCM('5000s',(s,n)=>[s/10000,n/sampleRate/10000],2)) begin=1s;
        sound! $(toPCM('1s',s=>NaN)) begin=9999s;
    }"#;
    let mut options = Options::default();
    options.limits.audio_samples = 48;
    options.limits.audio_frames = 48;
    let mut vm = Execution::new(options);
    vm.audio_window(4001., Some(0.001), None).unwrap();
    vm.compile(Output::AUDIO, source).unwrap();
    assert_eq!((vm.audio.sample_calls, vm.audio.sampled_frames), (48, 48));
    assert_eq!(vm.audio.pcm.len(), 48 * 8);
    assert_eq!(vm.audio.first_frame, 4001 * 48000);
    assert_eq!(&vm.audio.events[1].pcm[..2], &[0.4, 0.4]);
    assert!(vm.audio.events[0].pcm.is_empty() && vm.audio.events[2].pcm.is_empty());
}

#[test]
fn exported_wav_and_video_align_to_absolute_half_open_intervals() {
    let source = r#"vela! 0.9; import {pcm as toPCM} from "std:audio";
        duration! 0.3s;
        svg! "0 0 24 24" {
            sound! $(toPCM('95ms',(s,n)=>[time,s+n%2*.1],2)) begin=5ms;
            sound! $(toPCM('60ms',s=>.1)) begin=120ms;
        }"#;
    for rate in [44_100, 48_000] {
        let full = run(source, rate, None, None);
        for (start, duration) in [(0.005, 0.015), (0.085, 0.080), (0.150, 0.07), (0.2, 0.025)] {
            let part = run(source, rate, Some((start, duration)), None);
            let timing = full.timing();
            let expected = export::encode(
                &[],
                Pcm::full(&full.audio.pcm),
                rate,
                &timing,
                &full.budget.limits,
                "wav",
                start,
                Some(duration),
                None,
                media::validate_player,
            )
            .unwrap();
            let actual = export::encode(
                &[],
                Pcm::from_track(&part.audio),
                rate,
                &timing,
                &part.budget.limits,
                "wav",
                start,
                Some(duration),
                None,
                media::validate_player,
            )
            .unwrap();
            assert_eq!(actual, expected);
            let (wav, info) =
                media::prepare_native_video(&part, [24, 24], &timing, start, Some(duration), 30)
                    .unwrap();
            assert_eq!(wav, expected.0);
            assert_eq!(expected.1["audio_frames"], info.audio_frames);
        }
    }
}

#[test]
fn recurrent_waveforms_warm_up_without_mixing_or_retaining_the_prefix() {
    for (setup, wave) in [
        ("let x=0;", "s=>{x=.98*x+.02;return x*.1;}"),
        ("", "lowpass(sine(440),1000)"),
        ("", "s=>Math.random()*.1"),
        ("", "sine(s=>340+s)"),
    ] {
        let src = format!(
            r#"vela! 0.9; import {{pcm as toPCM}} from "std:audio"; import {{lowpass, sine}} from "std:audio"; seed! 8; {setup}
            svg! {{ sound! $(toPCM('80ms',{wave})) begin=10ms; }}"#
        );
        let full = run(&src, 48_000, None, None);
        let part = run(&src, 48_000, Some((0.035, 0.01)), Some(Default::default()));
        assert_eq!(part.audio.pcm, full.audio.pcm[1680 * 8..2160 * 8]);
        assert_eq!(part.audio.events[0].pcm.len(), 480);
        assert_eq!(part.audio.sample_calls, 1680);
    }
}

#[test]
fn overlapping_windows_share_only_unchanged_blocks() {
    let cache = AudioBlocks::default();
    let source = r#"vela! 0.9; import {pcm as toPCM} from "std:audio";
        const amplitude=.1; svg! {
            circle! 2 2 1;
            sound! $(toPCM('1s',(s,n)=>[s*amplitude,(n%8)*.01],2));
        }"#;
    let render = |source: &str, first, rate| {
        run(
            source,
            rate,
            Some((first as f64 / rate as f64, 3072. / rate as f64)),
            Some(cache.clone()),
        )
    };
    let initial = render(source, 0, 48_000);
    assert_eq!(initial.audio.sampled_frames, 3072);
    let moved = render(&source.replace("circle! 2", "circle! 4"), 1024, 48_000);
    assert_eq!(moved.audio.pcm[..2048 * 8], initial.audio.pcm[1024 * 8..]);
    assert_eq!(
        (moved.audio.sampled_frames, moved.audio.reused_frames),
        (1024, 2048)
    );
    let replayed = render(source, 0, 48_000);
    assert_eq!(replayed.audio.pcm, initial.audio.pcm);
    assert_eq!(
        (replayed.audio.sampled_frames, replayed.audio.reused_frames),
        (0, 3072)
    );
    let changed = render(&source.replace("amplitude=.1", "amplitude=.3"), 0, 48_000);
    assert_eq!(changed.audio.reused_frames, 0);
    assert_ne!(changed.audio.pcm, initial.audio.pcm);
    assert_eq!(render(source, 0, 44100).audio.reused_frames, 0);
}

#[test]
fn clip_errors_and_budget_checks_use_the_correct_frame_domain() {
    let source = "vela! 0.9; import {pcm as toPCM} from \"std:audio\";svg!{sound! $(toPCM('1s',(s,n)=>n===4801?2:0)) begin=10ms;}";
    run(source, 48_000, Some((0., 0.1)), None);
    let mut vm = Execution::new(Options::default());
    vm.audio_window(0.11, Some(0.01), None).unwrap();
    let error = vm.compile(Output::AUDIO, source).unwrap_err();
    assert_eq!(error.code, "E_AUDIO_CLIP");
    assert_eq!(error.details["sample_index"], 4801);
    assert_eq!(error.details["global_frame"], 5281);
}

#[test]
fn concurrent_host_windows_do_not_share_bindings_epochs_or_random_streams() {
    let cache = AudioBlocks::default();
    let jobs: Vec<_> = (0..8)
        .map(|i| {
            let cache = cache.clone();
            std::thread::spawn(move || {
                let source = format!(
                    r#"vela! 0.9; import {{pcm as toPCM}} from "std:audio";
                params!(level:ℕ[1,8]=1);
                const now=()=>time;
                svg! {{
                    sound! $(toPCM('1s',(s,n)=>[level*.01+now(),s+.001*(n%4)],2)) begin={}ms;
                    sound! $(toPCM('1s',s=>Math.random()*.05));
                }}"#,
                    (i % 2) * 10
                );
                let eval = |shared| {
                    let mut options = Options {
                        seed: Some((i / 2) as u64),
                        ..Default::default()
                    };
                    options.params.insert("level".into(), 1.0 + (i % 3) as f64);
                    let mut vm = Execution::new(options);
                    vm.audio_window(0.05, Some(0.04), shared).unwrap();
                    vm.compile(Output::AUDIO, &source).unwrap();
                    (vm.audio.pcm.clone(), vm.audio.reused_frames)
                };
                let (expected, _) = eval(None);
                for _ in 0..2 {
                    let (pcm, _) = eval(Some(cache.clone()));
                    assert_eq!(pcm, expected);
                }
                assert!(eval(Some(cache)).1 >= 1920);
                expected
            })
        })
        .collect();
    let windows: Vec<_> = jobs.into_iter().map(|j| j.join().unwrap()).collect();
    assert_ne!(windows[0], windows[1]);
}

#[test]
fn cached_blocks_validate_channel_transitions_and_keep_absolute_positions() {
    let source = "vela! 0.9; import {pcm as toPCM} from \"std:audio\";svg!{sound! $(toPCM('1s',(s,n)=>n<1024?.1:[.2,.3],1)) begin=10ms;}";
    let cache = AudioBlocks::default();
    // Each warmup declares the width of its own PCM window. The waveform
    // and its captures remain identical across both reads.
    for (first, channels) in [(0, 1), (1024, 2)] {
        let window = source.replace(",1))", &format!(",{channels}))"));
        let warm = run(
            &window,
            48000,
            Some((0.01 + first as f64 / 48000., 1024. / 48000.)),
            Some(cache.clone()),
        );
        assert_eq!(warm.audio.events[0].channels, Some(channels));
    }
    let mut mismatch = Execution::new(Options::default());
    mismatch
        .audio_window(
            0.01 + 1024. / 48000.,
            Some(1024. / 48000.),
            Some(cache.clone()),
        )
        .unwrap();
    let err = mismatch.compile(Output::AUDIO, source).unwrap_err();
    assert_eq!(err.code, "E_AUDIO_SAMPLE");
    assert_eq!(err.details["global_frame"], 1504);
    assert_eq!(err.details["sample_index"], 1024);
    let mut vm = Execution::new(Options::default());
    vm.audio_window(0.01, Some(2048. / 48000.), Some(cache))
        .unwrap();
    let err = vm.compile(Output::AUDIO, source).unwrap_err();
    assert_eq!(err.code, "E_AUDIO_SAMPLE");
    assert_eq!(err.details["global_frame"], 1504);
    assert_eq!(err.details["sample_index"], 1024);
}

#[test]
fn later_video_frames_do_not_recheck_the_unsliced_mix_budget() {
    use vela_core::scene::{Stats, Time};
    let mut options = Options::default();
    options.limits.audio_frames = 4800;
    options.limits.audio_samples = 4800;
    let mut vm = Execution::new(options);
    vm.audio_window(4001., Some(0.1), None).unwrap();
    let program = vm
        .compile(
            Output::scene(Time(4001, 1)),
            r#"vela! 0.9; import {pcm as toPCM} from "std:audio"; duration! 5000s;
        svg! "0 0 64 64" {
            circle! $(31+Math.sin(time)) 32 20;
            sound! $(toPCM('1s',s=>NaN));
            sound! $(toPCM('5000s',s=>.1)) begin=1s;
        }"#,
        )
        .unwrap();
    assert_eq!(vm.audio.sampled_frames, 4800);
    program
        .frame(Time(4001 * 30 + 1, 30), None, None, &mut Stats::default())
        .unwrap();
}

#[test]
fn resource_effects_are_rejected_at_the_sample_that_actually_calls_them() {
    let source = r#"vela! 0.9; import {pcm as toPCM} from "std:audio";
        import {read} from "std:audio";
        const sources = [read];
        svg! { sound! $(toPCM('1ms',(s,n)=>n===7?sources[0]("missing.wav")(s):0)); }"#;
    let mut vm = Execution::new(Options::default());
    let error = vm.compile(Output::AUDIO, source).unwrap_err();
    assert_eq!(error.code, "E_STAGE_EFFECT");
    assert_eq!(error.details["sample_index"], 7);
    run(&source.replace("n===7", "n===77"), 48000, None, None);
}

#[test]
fn a_duration_after_the_svg_also_bounds_the_mix() {
    for (duration, wave) in [("0.1s", "NaN"), ("$(0.05+0.05)", ".25")] {
        let source =
            format!("vela! 0.9; import {{pcm as toPCM}} from \"std:audio\"; svg! {{ sound! $(toPCM('1s',s=>{wave})) begin=4s; }} duration! {duration};");
        let mut vm = Execution::new(Options::default());
        vm.audio_window(0., None, None).unwrap();
        vm.compile(Output::AUDIO, &source).unwrap();
        assert_eq!(vm.audio.pcm.len(), 4800 * 8);
        assert!(vm.audio.pcm.iter().all(|&b| b == 0));
    }
}
