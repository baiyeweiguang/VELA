//! Compare unencoded products of the same archived program. Keep native
//! admission local to this test thread, even if another VM warmed the cache.
use super::map::{Batch, Builder, Kernel, Scratch, Tape, Tier, LANES};
use crate::ir::Op;
#[cfg(feature = "media")]
use crate::{Execution, Options, Output};
use std::cell::Cell;
use vela_stdlib::number::Function::{Cos, Sin};

thread_local! {
    pub(super) static NATIVE: Cell<bool> = const { Cell::new(true) };
}

const SUPPORTED: bool = cfg!(all(
    any(target_arch = "x86_64", target_arch = "aarch64"),
    any(target_os = "linux", target_os = "macos"),
    target_pointer_width = "64",
    target_endian = "little"
));

#[test]
fn validated_tape_preserves_bits_and_rejects_invalid_wiring() {
    let mut b = Builder::default();
    let x = b.input(0).unwrap();
    let z = b.constant(-0.).unwrap();
    let y = b.apply(Kernel::Binary(Op::Add), &[x, z]).unwrap();
    let s = b.apply(Kernel::Math(Sin), &[y]).unwrap();
    let c = b.apply(Kernel::Math(Cos), &[y]).unwrap();
    let p = b.apply(Kernel::Binary(Op::Mul), &[s, c]).unwrap();
    let tape = b.finish(1, vec![z, s, c, p]).unwrap();
    let json = serde_json::to_vec(&tape).unwrap();
    let restored: Tape = serde_json::from_slice(&json).unwrap();
    assert_eq!(tape, restored);
    assert!(size_of_val(&tape.code()[0]) <= 4);
    println!(
        "{} register instructions, {} bytes each, {} serialized JSON bytes",
        tape.code().len(),
        size_of_val(&tape.code()[0]),
        json.len()
    );
    let raw = serde_json::to_value(&tape).unwrap();
    use serde_json::json;
    for (field, index, value) in [
        ("code", 0, json!({"Input":1})),
        ("code", 1, json!({"Constant":1})),
        ("code", 2, json!({"Apply":[{"Binary":"+"},2,0]})),
        ("code", 2, json!({"Apply":[{"Binary":"==="},0,1]})),
        ("code", 2, json!({"Apply":[{"Math":"sin"},0,1]})),
        ("code", 2, json!({"Apply":[{"Math":"bogus"},0,0]})),
        ("outputs", 0, json!(6)),
    ] {
        let mut invalid = raw.clone();
        invalid[field][index] = value;
        assert!(serde_json::from_value::<Tape>(invalid).is_err());
    }
    let mut scratch = Scratch::default();
    let batch = Batch::new(restored, |_| true);
    batch.prepare(&mut scratch, |_| None, false).unwrap();
    let mut scalar = Vec::new();
    let mut native = 0;
    for row in 0..128 {
        let args: [f64; LANES] = std::array::from_fn(|i| {
            if i == 0 {
                -0.
            } else {
                (row * LANES + i) as f64 / 79.
            }
        });
        native += usize::from(batch.run(&mut scratch, |_| args) == Tier::Native);
        for (lane, x) in args.into_iter().enumerate() {
            tape.evaluate(|_| Some(x), &mut scalar).unwrap();
            for (&reg, expected) in tape.outputs().iter().zip([
                -0.,
                crate::math::sincos(x).0,
                crate::math::sincos(x).1,
                crate::math::sincos(x).0 * crate::math::sincos(x).1,
            ]) {
                assert_eq!(scalar[reg.0 as usize].to_bits(), expected.to_bits());
                assert_eq!(scratch.column(reg)[lane].to_bits(), expected.to_bits());
            }
        }
    }
    assert_eq!(native > 0, SUPPORTED);
    println!(
        "scalar and packed f64 matched {} rows, {native} native batches",
        128 * LANES
    );
}

#[cfg(feature = "media")]
const BEATS: &str = r##"vela! 0.9; import {pcm as toPCM} from "std:audio";
    duration! 2s;
    function position(t) {return 80+160*t;}
    macro beat(at,hz,color) {
        circle! $(position(at)) 80 16 fill=$color;
        sound! $(toPCM('125ms',s=>.1*Math.sin(2*Math.PI*hz*s))) begin=$at;
    }
    svg! "0 0 480 160" {
        beat(.5,440,"#ff595e"); beat(1,550,"#ffca3a"); beat(1.5,660,"#8ac926");
        circle! $(position(time)) 80 6 fill=white;
    }"##;

#[test]
#[cfg(feature = "media")]
fn shared_registers_drive_real_coordinate_calls_and_waveforms() {
    let run = |numeric| {
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        vm.compile(Output::AUDIO, BEATS).unwrap();
        let svg = crate::serialize(&vm.document.nodes);
        if numeric {
            assert_eq!(vm.numeric_engine.register_calls, 2);
            assert!(vm.numeric_engine.audio_batches > 0);
            println!("mixed work {}", vm.numeric_engine.summary(true));
        }
        (
            svg,
            vm.audio.pcm.clone(),
            vm.budget.steps,
            vm.budget.allocated,
        )
    };
    assert!(run(false) == run(true));
}

#[cfg(feature = "scene")]
use crate::scene::{Stats, Time};
#[cfg(feature = "scene")]
const MIXED: &str = r#"vela! 0.9; import {pcm as toPCM} from "std:audio";
duration! 2s;
svg! "0 0 128 96" {
    sound! $(toPCM('125ms',(s,n)=>.1*Math.sin(2*Math.PI*550*s)*Math.exp(-20*s) + .01*Math.cos(n*.02))) begin=500ms;
    for(let i=0;i<2049;i++){
        const a=i*.25+time, x=i%120+3, y=Math.floor(i/120)*5+5;
        circle! $(x+Math.sin(a)) $(y+Math.cos(a)) 1;
    }
}"#;

#[test]
#[cfg(feature = "scene")]
fn archived_scene_and_pcm_match_before_encoding() {
    let bytes = Execution::new(Options::default())
        .compile(Output::PROGRAM, MIXED)
        .unwrap();
    compare_archive(
        std::str::from_utf8(&bytes).unwrap(),
        [Time(1, 24), Time(1, 2)],
        true,
    );
}

#[test]
#[ignore = "48-frame differential, set VELA_NUMERIC_APP to the linked .vprog"]
#[cfg(feature = "scene")]
fn linked_work_before_encoding() {
    let app = if let Some(path) = std::env::var_os("VELA_NUMERIC_APP") {
        std::fs::read_to_string(path).unwrap()
    } else {
        // Standalone 0.9 fixture when the integration artifact is absent.
        let bytes = Execution::new(Options::default())
            .compile(Output::PROGRAM, BEATS)
            .unwrap();
        String::from_utf8(bytes).unwrap()
    };
    compare_archive(&app, (0..48).map(|k| Time(k, 24)), false);
}

#[cfg(feature = "scene")]
fn compare_archive(data: &str, times: impl IntoIterator<Item = Time> + Clone, hot: bool) {
    let run = |numeric, native| {
        NATIVE.set(native);
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        let program = vm.load_program(data).unwrap();
        let scene = vm.run_program(Output::scene(Time(0, 1)), &program).unwrap();
        let mut stats = Stats::default();
        let mut pixels = Vec::new();
        for at in times.clone() {
            let frame = scene.frame(at, None, None, &mut stats).unwrap().1;
            pixels.extend(frame.rgba().unwrap());
        }
        let draw = |k: &str| stats.0.get(k).copied().unwrap_or_default();
        let audio = &vm.numeric_engine;
        let event = vm
            .audio
            .events
            .iter()
            .flat_map(|e| &e.pcm)
            .map(|v| v.to_bits())
            .collect::<Vec<_>>();
        println!(
            "numeric={numeric} native={native} draw batches={} native={} audio={} RGBA={} PCM={} event samples={}",
            draw("math_kernel_batches"), draw("math_native_batches"),
            audio.summary(numeric), pixels.len(), vm.audio.pcm.len(), event.len()
        );
        assert_eq!(audio.audio_batches > 0, numeric);
        if hot {
            assert_eq!(audio.expression_hits > 0, numeric);
            assert_eq!(draw("math_kernel_batches") > 0, numeric);
            assert_eq!(
                draw("math_native_batches") > 0,
                numeric && native && SUPPORTED
            );
            assert_eq!(
                audio.audio_native_batches > 0,
                numeric && native && SUPPORTED
            );
            assert_eq!(
                audio.audio_native_fallbacks > 0,
                numeric && !(native && SUPPORTED)
            );
            assert_eq!(event.len(), 6000);
        } else {
            assert_eq!(
                vm.audio
                    .events
                    .iter()
                    .map(|e| (e.start, e.frames))
                    .collect::<Vec<_>>(),
                [(24000, 6000), (48000, 6000), (72000, 6000)]
            );
            assert_eq!(event.len(), 18000);
            assert_eq!(pixels.len(), 48 * 480 * 160 * 4);
            let (wav, clip) =
                crate::media::prepare_native_video(&vm, [480, 160], &vm.timing(), 0., None, 24)
                    .unwrap();
            assert_eq!((clip.video_frames, clip.audio_frames), (48, 96000));
            assert_eq!(wav.len(), 44 + 96000 * 4);
            assert!(wav[44 + 78000 * 4..].iter().all(|&b| b == 0));
        }
        assert!(event.iter().any(|&v| v != 0));
        (
            pixels,
            event,
            vm.audio.pcm.clone(),
            (vm.budget.steps, vm.budget.allocated),
        )
    };
    let reference = run(false, false);
    for native in [false, true] {
        let actual = run(true, native);
        assert!(reference.0 == actual.0, "RGBA mismatch");
        assert!(reference.1 == actual.1, "event PCM mismatch");
        assert!(reference.2 == actual.2, "mixed PCM mismatch");
        assert_eq!(reference.3, actual.3, "logical budget mismatch");
    }
}

#[test]
#[cfg(feature = "media")]
fn partial_window_keeps_local_indices_and_signed_zeros() {
    let source = r#"vela! 0.9; import {pcm as toPCM} from "std:audio"; svg! {
        sound! $(toPCM('1s',(s,n)=>-Math.min(1,1/(n-12000))*Math.sin(n%4)*s)) begin=1s;
    }"#;
    let run = |numeric| {
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        vm.audio_window(1.15, Some(0.181), None).unwrap();
        vm.compile(Output::AUDIO, source).unwrap();
        assert_eq!(vm.numeric_engine.audio_batches > 0, numeric);
        let event = &vm.audio.events[0];
        assert_eq!(event.pcm_start, 55200);
        let bits = event.pcm.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits[12000 - 7200], (-0.0f32).to_bits());
        (
            bits,
            vm.audio.pcm.clone(),
            vm.budget.steps,
            vm.budget.allocated,
        )
    };
    assert!(run(false) == run(true));
}

#[test]
#[cfg(feature = "media")]
fn sample_diagnostics_and_effects_survive_bailout() {
    let run = |numeric, wave: &str, limit| {
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        vm.budget.limits.steps = limit;
        let source = format!(
            r#"vela! 0.9; import {{pcm as toPCM}} from "std:audio"; svg! {{ let calls=0; sound! $(toPCM('125ms',(s,n)=>{wave})) begin=500ms; circle! $calls 0 1; }}"#
        );
        let result = vm
            .compile(Output::SVG, &source)
            .map_err(|e| serde_json::to_value(e).unwrap());
        (
            result,
            vm.budget.steps,
            vm.budget.allocated,
            vm.audio.pcm.clone(),
        )
    };
    for (wave, limit) in [
        ("n/(n-4999)", usize::MAX),
        (".2*Math.sin(s*440)", 5123),
        ("{calls+=1;return n%2?.1:0;}", usize::MAX),
        ("Math.min(1,2,3)*.01", usize::MAX),
    ] {
        let expected = run(false, wave, limit);
        assert!(expected == run(true, wave, limit));
        if wave.starts_with("n/") {
            assert_eq!(expected.0.unwrap_err()["details"]["sample_index"], 4999);
        } else if limit == usize::MAX {
            expected.0.unwrap();
        } else {
            assert_eq!(expected.0.unwrap_err()["code"], "E_BUDGET");
        }
    }
}

#[test]
#[ignore = "release-mode timing, use --ignored --nocapture"]
#[cfg(feature = "media")]
fn measure_waveform_batches() {
    // Time one fresh execution of an already prepared program, including
    // scheduling, mixing and budget checks. Alternate order after warm-up.
    let source = r#"vela! 0.9; import {pcm as toPCM} from "std:audio";
    svg! {
        const hz=440;
        sound! $(toPCM('1s',(s,n)=>{
            const a=2*Math.PI*hz*s;
            return .1*Math.sin(a) + .02*Math.cos(2*a) + .01*Math.sin(n*.014);
        }));
    }"#;
    let prepare = || {
        let mut vm = Execution::new(Options::default());
        let start = std::time::Instant::now();
        let program = vm.prepare(source).unwrap();
        (program, start.elapsed().as_nanos())
    };
    let (program, first) = prepare();
    let mut compilation = std::array::from_fn::<_, 7, _>(|_| prepare().1);
    compilation.sort_unstable();
    println!(
        "fresh prepare first={first} ns p50={} ns source={} bytes",
        compilation[3],
        source.len()
    );
    let mut samples = [vec![], vec![], vec![]];
    let mut expected = None;
    for round in 0..8 {
        for j in 0..3 {
            let mode = (round + j) % 3;
            NATIVE.set(mode == 2);
            let mut vm = Execution::new(Options {
                numeric: mode > 0,
                ..Default::default()
            });
            let start = std::time::Instant::now();
            vm.run_program(Output::AUDIO, &program).unwrap();
            let elapsed = start.elapsed().as_micros();
            if round > 0 {
                samples[mode].push(elapsed);
            } else {
                println!(
                    "mode={mode} first={elapsed} us {}",
                    vm.numeric_engine.summary(mode > 0)
                );
            }
            assert_eq!(vm.audio.pcm.len(), 48000 * 8);
            let result = (vm.audio.pcm.clone(), vm.budget.steps, vm.budget.allocated);
            assert!(expected.get_or_insert_with(|| result.clone()) == &result);
            assert_eq!(
                vm.numeric_engine.audio_native_batches > 0,
                mode == 2 && SUPPORTED
            );
        }
    }
    for (name, mut times) in ["VM", "packed", "auto"].into_iter().zip(samples) {
        times.sort_unstable();
        println!(
            "{name} p50={} us for 48000 frames, samples={times:?}",
            times[3]
        );
    }
}

#[test]
fn consecutive_remainder_and_nonintegral_or_clamped_pages_match_scalar_bits() {
    let mut b = Builder::default();
    let i = b.input(0).unwrap();
    let d = b.input(1).unwrap();
    let rem = b.apply(Kernel::Binary(Op::Rem), &[i, d]).unwrap();
    let plan = Batch::new(b.finish(2, vec![rem]).unwrap(), |_| true);
    let mut scratch = Scratch::default();
    plan.prepare(&mut scratch, |_| None, false).unwrap();
    let mut seed = 719u32;
    for page in 0..1024 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let d = f64::from(LANES as u32 + (seed % 100_000));
        let mut dividend = std::array::from_fn(|i| f64::from(seed) + i as f64);
        let mut divisor = [d; LANES];
        let exceptional = [
            -0.,
            -2.,
            0.,
            1.5,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            1e20,
            2f64.powi(32),
            (LANES - 1) as f64,
        ];
        let value = exceptional[page % exceptional.len()];
        let pos = (seed as usize) % LANES;
        match (page / exceptional.len()) % 8 {
            0 => dividend = std::array::from_fn(|i| d - 5. + i as f64),
            1 => dividend[pos] = value,
            2 => divisor[pos] = value,
            3 => dividend[0] = value,
            4 => divisor.fill(value),
            5 => dividend[LANES - 1] = dividend[LANES - 2],
            6 => dividend = std::array::from_fn(|i| i as f64),
            _ => {}
        }
        plan.run(
            &mut scratch,
            |slot| if slot == 0 { dividend } else { divisor },
        );
        for (lane, got) in scratch.column(rem).iter().enumerate() {
            let want = dividend[lane] % divisor[lane];
            assert_eq!(got.to_bits(), want.to_bits(), "page {page} lane {lane}");
        }
    }
}

#[test]
fn long_vector_chains_keep_intermediates_across_spills_and_helper_calls() {
    let mut b = Builder::default();
    let x = b.input(0).unwrap();
    let step = b.constant(0.125).unwrap();
    let mut reg = x;
    for i in 0..60 {
        reg = if i == 30 {
            b.apply(Kernel::Math(Sin), &[reg]).unwrap()
        } else {
            let op = [Op::Div, Op::Sub, Op::Mul, Op::Add][i % 4];
            b.apply(Kernel::Binary(op), &[reg, step]).unwrap()
        };
    }
    let tape = b.finish(1, vec![reg]).unwrap();
    let reference: Tape = serde_json::from_slice(&serde_json::to_vec(&tape).unwrap()).unwrap();
    let plan = Batch::new(tape, |_| true);
    let mut scratch = Scratch::default();
    plan.prepare(&mut scratch, |_| None, false).unwrap();
    let mut scalar = vec![];
    let mut native = false;
    for page in 0..10 {
        let data: [f64; LANES] = std::array::from_fn(|i| (page * LANES + i) as f64 / 7.);
        native |= plan.run(&mut scratch, |_| data) == Tier::Native;
        for (lane, x) in data.into_iter().enumerate() {
            reference.evaluate(|_| Some(x), &mut scalar).unwrap();
            for (reg, &v) in scalar.iter().enumerate() {
                assert_eq!(
                    v.to_bits(),
                    scratch.column(super::map::F64(reg as u8))[lane].to_bits()
                );
            }
        }
    }
    assert_eq!(native, SUPPORTED);
}

#[test]
fn projected_map_shares_live_values_across_consumers_and_spills() {
    let mut b = Builder::default();
    let i = b.input(0).unwrap();
    let k = b.input(1).unwrap();
    let start = b.apply(Kernel::Binary(Op::Mul), &[i, k]).unwrap();
    // More simultaneously live definitions than volatile NEON registers.
    let mut live = vec![start];
    for _ in 0..33 {
        let next = b
            .apply(Kernel::Binary(Op::Add), &[*live.last().unwrap(), i])
            .unwrap();
        live.push(next);
    }
    let mut sum = live[0];
    for &v in &live[1..] {
        sum = b.apply(Kernel::Binary(Op::Add), &[v, sum]).unwrap();
    }
    let sin = b.apply(Kernel::Math(Sin), &[sum]).unwrap();
    let early = b.apply(Kernel::Binary(Op::Sub), &[sum, live[31]]).unwrap();
    let cos = b.apply(Kernel::Math(Cos), &[sum]).unwrap();
    let twice = b.apply(Kernel::Binary(Op::Mul), &[early, early]).unwrap();
    let out = b.apply(Kernel::Binary(Op::Mul), &[twice, cos]).unwrap();
    let tape = b.finish(2, vec![live[4], early, sin, out, early]).unwrap();
    let copy = serde_json::from_slice(&serde_json::to_vec(&tape).unwrap()).unwrap();
    let plan = Batch::new(copy, |s| s == 0).outputs_only();
    let mut scratch = Scratch::default();
    let mut values = vec![];
    let mut native = false;
    for k in [-0., 1.25, -11., 0.125] {
        plan.prepare(&mut scratch, |_| Some(k), true).unwrap();
        for n in [3, 7, 63, 64, 1, 43] {
            let data = std::array::from_fn(|j| (27 + j.min(n - 1)) as f64 / 32.);
            native |= plan.run(&mut scratch, |_| data) == Tier::Native;
            assert_eq!(plan.finite_prefix(&scratch), LANES);
            for (lane, x) in data.into_iter().enumerate() {
                tape.evaluate(|s| Some(if s == 0 { x } else { k }), &mut values)
                    .unwrap();
                for &reg in tape.outputs() {
                    assert_eq!(
                        values[reg.0 as usize].to_bits(),
                        scratch.column(reg)[lane].to_bits()
                    );
                }
            }
        }
    }
    assert_eq!(native, SUPPORTED);
}

#[test]
fn projection_preserves_first_nonfinite_row_even_when_division_masks_it() {
    let mut b = Builder::default();
    let x = b.input(0).unwrap();
    let y = b.input(1).unwrap();
    let one = b.constant(1.).unwrap();
    let inf = b.apply(Kernel::Binary(Op::Div), &[one, x]).unwrap();
    let hidden = b.apply(Kernel::Binary(Op::Div), &[one, inf]).unwrap();
    let y2 = b.apply(Kernel::Binary(Op::Mul), &[y, y]).unwrap();
    let visible = b.apply(Kernel::Binary(Op::Sub), &[y2, one]).unwrap();
    let plan = Batch::new(b.finish(2, vec![hidden, visible]).unwrap(), |_| true).outputs_only();
    let mut scratch = Scratch::default();
    plan.prepare(&mut scratch, |_| None, false).unwrap();
    for j in 0..LANES {
        let bad = LANES - j - 1;
        let tier = plan.run(&mut scratch, |slot| {
            let mut data = [2.; LANES];
            if slot == 0 {
                data[j] = -0.;
            } else {
                data[bad] = f64::MAX;
            }
            data
        });
        assert_eq!(plan.finite_prefix(&scratch), j.min(bad));
        assert_eq!(scratch.column(hidden)[j].to_bits(), (-0f64).to_bits());
        if j + 1 == LANES {
            assert_eq!(tier == Tier::Native, SUPPORTED);
        }
    }
}

#[test]
fn rebind_map_with_identical_ops_and_different_broadcasts_and_outputs() {
    fn plan(uniform: bool, expose: bool) -> Batch {
        let mut b = Builder::default();
        let x = b.input(0).unwrap();
        let k = b.input(1).unwrap();
        let rem = b.apply(Kernel::Binary(Op::Rem), &[x, k]).unwrap();
        let a = b.apply(Kernel::Binary(Op::Add), &[x, k]).unwrap();
        let y = b.apply(Kernel::Binary(Op::Mul), &[a, rem]).unwrap();
        let cols = if expose { vec![y, a] } else { vec![y] };
        Batch::new(b.finish(2, cols).unwrap(), |s| !uniform || s == 0).outputs_only()
    }
    let mut scratch = Scratch::default();
    for (uniform, allow) in [(true, true), (false, false), (false, true), (true, true)] {
        NATIVE.set(allow);
        for expose in [false, true] {
            let batch = plan(uniform, expose);
            for page in 0..100 {
                let k = [97., -0., 0., 65., 86.25, f64::INFINITY, f64::NAN, 128.][page % 8];
                batch.prepare(&mut scratch, |_| Some(k), false).unwrap();
                let mut x = std::array::from_fn(|i| (i + 211 * page) as f64);
                match page % 7 {
                    0 => x[0] = -0.,
                    1 => x[LANES - 1] = x[LANES - 2],
                    2 => x[7] = f64::NEG_INFINITY,
                    3 => x[23] = 0.125,
                    _ => {}
                }
                let mut y = [k; LANES];
                if !uniform {
                    y[13] = 67.;
                }
                let tier = batch.run(&mut scratch, |s| if s == 0 { x } else { y });
                if page > 64 {
                    assert_eq!(tier == Tier::Native, allow && SUPPORTED);
                    assert_eq!(tier == Tier::Fallback, !allow || !SUPPORTED);
                }
                for i in 0..LANES {
                    let a = x[i] + y[i];
                    let z = a * (x[i] % y[i]);
                    let got = scratch.column(batch.outputs()[0])[i];
                    assert!(z.to_bits() == got.to_bits() || z.is_nan() && got.is_nan());
                    if expose {
                        assert_eq!(scratch.column(batch.outputs()[1])[i].to_bits(), a.to_bits());
                    }
                }
            }
        }
    }
}

#[test]
fn paired_trig_rebinds_both_orders_and_mixed_tail_pages() {
    let mut scratch = Scratch::default();
    for allow in [false, true] {
        NATIVE.set(allow);
        for order in [[Sin, Cos], [Cos, Sin]] {
            let mut b = Builder::default();
            let i = b.input(0).unwrap();
            let k = b.input(1).unwrap();
            let x = b.apply(Kernel::Binary(Op::Mul), &[i, k]).unwrap();
            let [p, q] = order.map(|f| b.apply(Kernel::Math(f), &[x]).unwrap());
            let v = b.apply(Kernel::Binary(Op::Sub), &[p, q]).unwrap();
            let plan = Batch::new(b.finish(2, vec![q, v, p]).unwrap(), |s| s == 0).outputs_only();
            for k in [0.75, -0.5, 1.0] {
                plan.prepare(&mut scratch, |_| Some(k), true).unwrap();
                for page in 0..64 {
                    let n = 1 + (page * 17 % LANES);
                    let mut xs =
                        std::array::from_fn(|i| (i.min(n - 1) + page * LANES) as f64 / 13.);
                    xs[0] = -0.;
                    xs[1] = f64::MAX;
                    xs[2] = f64::from_bits(1);
                    xs[3] = 0.125;
                    let tier = plan.run(&mut scratch, |_| xs);
                    if page == 63 {
                        assert_eq!(tier == Tier::Native, allow && SUPPORTED);
                    }
                    assert_eq!(plan.finite_prefix(&scratch), LANES);
                    for (j, x) in xs.into_iter().enumerate() {
                        let (s, c) = crate::math::sincos(x * k);
                        let (a, b) = if order[0] == Sin { (s, c) } else { (c, s) };
                        for (reg, expected) in [(q, b), (p, a), (v, a - b)] {
                            assert_eq!(scratch.column(reg)[j].to_bits(), expected.to_bits());
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn paired_trig_keeps_aliased_source_until_both_results_are_ready() {
    use super::map::{Operation, REGISTERS};
    let mut columns = [[0.; LANES]; REGISTERS];
    let xs = std::array::from_fn(|i| (i as f64 - 31.) / 16.);
    for (target, pair) in [(0, 1), (1, 0), (2, 1)] {
        columns[0] = xs;
        Operation {
            target,
            op: Kernel::Math(Cos),
            x: 0,
            y: 0,
            pair: Some(pair),
            uniform: [false; 2],
            temporary: false,
        }
        .execute(&mut columns);
        for (j, x) in xs.into_iter().enumerate() {
            let (s, c) = crate::math::sincos(x);
            assert_eq!(columns[target as usize][j].to_bits(), c.to_bits());
            assert_eq!(columns[pair as usize][j].to_bits(), s.to_bits());
        }
    }
}

#[test]
#[cfg(feature = "media")]
fn sample_columns_commit_through_the_first_failure_only() {
    let run = |numeric, native, wave: &str, limit| {
        let old = NATIVE.replace(native);
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        vm.budget.limits.steps = limit;
        let source = format!("vela! 0.9; import {{pcm}} from \"std:audio\"; svg! {{sound! $(pcm(.1,(s,n)=>{wave})) begin=1ms;}}");
        let e = vm.compile(Output::AUDIO, &source).unwrap_err();
        NATIVE.set(old);
        assert!(vm.audio.events.is_empty());
        let stats = &vm.numeric_engine;
        if numeric {
            let i = e.details["sample_index"].as_u64().unwrap() as usize;
            assert_eq!(stats.calls, i - usize::from(e.code == "E_BUDGET"));
            assert_eq!(stats.audio_batches, stats.calls.div_ceil(LANES));
            if !native {
                assert_eq!(stats.audio_native_batches, 0);
            }
        }
        (
            e.code.clone(),
            e.details["sample_index"].clone(),
            serde_json::to_value(e).unwrap(),
            vm.budget.steps,
            vm.budget.allocated,
        )
    };
    // NaN, infinity and finite binary64 overflowing binary32 on both sides of
    // the first and last vector lane. The initial call is always interpreted.
    for i in [1, LANES, LANES + 1, 2049, 4799] {
        for wave in [
            format!("0/(n-{i})"),
            format!(".2/(n-{i})"),
            format!("1e39*Math.max(0,n-{})", i - 1),
        ] {
            let reference = run(false, false, &wave, usize::MAX);
            assert_eq!(reference.0, "E_AUDIO_SAMPLE");
            assert_eq!(reference.1, i);
            for native in [false, true] {
                assert_eq!(reference, run(true, native, &wave, usize::MAX));
            }
        }
    }
    for limit in [1031, 24003] {
        let wave = ".2*Math.sin(s*440+n)";
        let reference = run(false, false, wave, limit);
        assert_eq!(reference.0, "E_BUDGET");
        for native in [false, true] {
            assert_eq!(reference, run(true, native, wave, limit));
        }
    }
}
