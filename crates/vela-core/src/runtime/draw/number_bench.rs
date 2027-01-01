//! Standalone, test-only adapter for benchmarks/m1/kernels.py. The compiler
//! selects the actual fold and map instructions. No scene is instantiated.
use super::*;
use crate::scene::CancelToken;
use serde_json::{json, Value as Json};
use std::{env, fs, hint::black_box, time::Instant};

enum Plan<'a> {
    Fold {
        fold: &'a crate::runtime::numeric::Fold,
        args: Vec<Op>,
        xy: [usize; 2],
        cancel: CancelToken,
    },
    Map(Batch, map::Scratch),
}

impl<'a> Plan<'a> {
    fn compile(p: &'a DrawKernel) -> Self {
        let [(_, item)] = &p.entry[..] else {
            panic!("unexpected entry")
        };
        match item {
            Item::Draw(draw) => {
                let axis = |r: Reg| match p.code[r].op {
                    Op::Fold(0, slot) => slot,
                    op => panic!("expected fold output, found {op:?}"),
                };
                let [x, y, _] = *draw.geometry.args else {
                    panic!()
                };
                Self::Fold {
                    fold: &p.folds[0],
                    args: p.code[x].args.iter().map(|&r| p.code[r].op).collect(),
                    xy: [axis(x), axis(y)],
                    cancel: CancelToken::default(),
                }
            }
            Item::Loop(INDEX, _, _, body) => {
                let [(_, Item::Draw(draw))] = &body[..] else {
                    panic!()
                };
                // Select only x and y as output registers, omitting radius.
                let mut port = draw.geometry.clone();
                port.args = port.args[..2].into();
                Self::Map(lower(&port, &p.code).unwrap(), Default::default())
            }
            _ => panic!("not a single numeric kernel"),
        }
    }

    // A single scalar input k substitutes for the original frame clock.
    // The first untimed call allocates the column scratch and probes tiering.
    fn run<const PROBE: bool>(&mut self, k: f64, out: &mut [f64]) -> [usize; 4] {
        let mut counts = [0; 4]; // scalar steps, packed, native, fallback batches
        match self {
            Self::Fold {
                fold,
                args,
                xy,
                cancel,
            } => {
                let captured = args.iter().map(|op| match op {
                    Op::Literal(Value::Scalar(x)) => *x,
                    Op::Input(1) => k,
                    _ => panic!("unexpected capture {op:?}"),
                });
                let (work, rest, native) = fold
                    .run(
                        captured,
                        0,
                        cancel,
                        eval::MAX_OPS,
                        &mut Vec::new(),
                        |slot, x| {
                            if slot == xy[0] {
                                out[0] = x;
                            }
                            if slot == xy[1] {
                                out[1] = x;
                            }
                        },
                    )
                    .unwrap();
                if PROBE {
                    // Fold::run returns the actual native admission and trip count.
                    // Derive the number of body.run calls from its chunk policy.
                    let chunk = (1024 / (work / (rest + 1))).clamp(1, 64);
                    counts[0] = if native { 1 } else { rest as usize + 1 };
                    counts[if native { 2 } else { 3 }] = rest.div_ceil(chunk) as usize;
                }
            }
            Self::Map(batch, scratch) => {
                batch
                    .prepare(scratch, |s| (s == 1).then_some(k), true)
                    .unwrap();
                let [x, y] = *batch.outputs() else { panic!() };
                for (page, dst) in out.chunks_exact_mut(2 * LANES).enumerate() {
                    let tier = batch.run(scratch, |slot| {
                        assert_eq!(slot as usize, INDEX);
                        std::array::from_fn(|i| (page * LANES + i) as f64)
                    });
                    if PROBE {
                        counts[match tier {
                            map::Tier::Packed => 1,
                            map::Tier::Native => 2,
                            map::Tier::Fallback => 3,
                        }] += 1;
                        assert_eq!(batch.finite_prefix(scratch), LANES);
                    }
                    let (xs, ys) = (scratch.column(x), scratch.column(y));
                    for i in 0..LANES {
                        dst[2 * i] = xs[i];
                        dst[2 * i + 1] = ys[i];
                    }
                }
            }
        }
        counts
    }
}

#[test]
#[ignore = "release numeric benchmark, use benchmarks/m1/kernels.py"]
fn measure_number_plan() {
    assert!(!cfg!(debug_assertions), "this benchmark requires --release");
    let job: Json =
        serde_json::from_slice(&fs::read(env::var("VELA_NUMBER_JOB").unwrap()).unwrap()).unwrap();
    if env::var_os("VELA_PORTABLE_MAP").is_some() {
        crate::runtime::numeric::portable_maps_for_test();
    }
    let compile = Instant::now();
    let program = super::super::tests::program(job["vela"].as_str().unwrap());
    let mut plan = Plan::compile(&program);
    let compile_ns = compile.elapsed().as_nanos();
    let width = job["width"].as_u64().unwrap() as usize;
    let inner = job["inner"].as_u64().unwrap() as usize;
    assert!(width == 2 || width.is_multiple_of(2 * LANES));
    let ks: Vec<u32> = serde_json::from_value(job["inputs"].clone()).unwrap();
    assert_eq!(ks.len(), 120 * inner);
    let reference = fs::read(job["reference"].as_str().unwrap()).unwrap();
    assert_eq!(reference.len(), ks.len() * width * 8);
    let tolerance = job["atol"].as_f64().unwrap();
    let mut out = vec![f64::NAN; inner * width];
    let mut samples = [0u64; 120];
    let mut max_abs = 0f64;
    let first = Instant::now();
    let cold = plan.run::<true>(0., &mut out[..width]);
    let first_ns = first.elapsed().as_nanos();
    for (round, inputs) in ks.chunks_exact(inner).enumerate() {
        let start = Instant::now();
        for (&k, dst) in inputs.iter().zip(out.chunks_exact_mut(width)) {
            plan.run::<false>(k as f64, dst);
        }
        black_box(&out);
        samples[round] = start.elapsed().as_nanos() as u64;
        let pos = round * out.len() * 8;
        for (&x, bytes) in out.iter().zip(reference[pos..].chunks_exact(8)) {
            let y = f64::from_le_bytes(bytes.try_into().unwrap());
            assert!(x.is_finite() && y.is_finite());
            let error = (x - y).abs();
            if tolerance == 0. {
                assert_eq!(x.to_bits(), y.to_bits());
            } else {
                assert!(error <= tolerance, "round {round}: {x} vs {y}");
            }
            max_abs = max_abs.max(error);
        }
    }
    let hot = plan.run::<true>(119., &mut out[..width]);
    println!(
        "NUMBER_RESULT {}",
        json!({"samples_ns": &samples[..], "cold": cold, "hot": hot,
        "compile_ns": compile_ns, "first_ns": first_ns, "max_abs": max_abs, "checked": ks.len()*width, "lanes": LANES})
    );
}
