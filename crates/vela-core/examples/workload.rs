//! cargo run --release -p vela-core --example workload -- [rounds] [clients] [interval_us]
//!
//! Use `-- mixed` for the artwork and multi-revision acceptance run.
//! Fixed CPU workload with strict full-viewport controls. By default run three
//! warmups, ten measured rounds and 1,8,32,100 simultaneous clients. Nonzero
//! interval_us staggers request arrival. No file I/O or image encoding is timed.
use serde_json::{json, Value};
use std::{
    sync::{Arc, Barrier},
    thread,
    time::{Duration, Instant},
};
use vela_core::{
    scene::{Bindings, CancelToken, Frame, FrameSpec, Stats, Time},
    session::{Config, Engine, Files, Patch, Product, Query, Revision},
};

#[path = "workload/mixed.rs"]
mod mixed;

const FILE: &str = "water.vela";
const WATER: &str = r##"
vela! 0.9;
params!(op:ℝ[0,1]=0.3);
svg! "0 0 768 512" {
    g! opacity=$op {
        for(let i=0;i<430;i++) {
            ellipse! $(i*157%724+20) $(i*317%500+6) 20 4 fill=#112233;
        }
    }
}
"##;
const WARMUPS: usize = 3;
const WORKERS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    Cold,
    Hot,
    Regions,
    Revisions,
    Bindings,
}
type Sample = (u64, Stats, Frame);

fn request(engine: &Engine, base: &Revision, group: Group, i: usize, round: usize) -> Sample {
    // Include creation of the new revision, its compiler pass and queueing.
    let start = Instant::now();
    let mut bindings = Bindings::new();
    let mut rev = base.clone();
    let tint = || format!("#{:06x}", 0x334400 + round * 100 + i);
    let roi = match group {
        Group::Regions => {
            if i.is_multiple_of(2) {
                [i as u32, 48, 64, 64]
            } else {
                [(i * 59 % 704) as u32, (i * 113 % 448) as u32, 64, 64]
            }
        }
        Group::Revisions => {
            rev = engine
                .revise(
                    base,
                    vec![Patch::replace(FILE, WATER.replace("#112233", &tint()))],
                )
                .unwrap();
            [48, 48, 64, 64]
        }
        Group::Bindings => {
            let opacity = 0.4 + ((round + i) % 100) as f64 / 200.;
            bindings.insert("op".into(), opacity);
            [48, 48, 64, 64]
        }
        _ => [48, 48, 64, 64],
    };
    let query = Query::Frame(FrameSpec {
        at: Time(0, 1),
        viewport_px: [768, 512],
        roi_px: Some(roi),
    });
    let response = engine
        .evaluate(&rev, &bindings, query, &CancelToken::default())
        .unwrap();
    let elapsed = start.elapsed().as_nanos() as u64;
    assert_eq!(response.revision, rev.id());
    let Product::Frame(frame) = response.product else {
        panic!("Expected numerical frame")
    };
    (elapsed, response.stats, frame)
}

#[derive(Default)]
struct Report {
    latencies: Vec<u64>,
    batches: Vec<u64>,
    opens: Vec<u64>,
    stats: Stats,
}
impl Report {
    fn record(&mut self, batch: &[Sample], wall: u64, open: u64) {
        self.batches.push(wall);
        self.opens.push(open);
        for (latency, stats, _) in batch {
            self.latencies.push(*latency);
            for (k, n) in &stats.0 {
                self.stats.add(k, *n);
            }
        }
    }
    fn report(mut self) -> Value {
        fn percentiles(samples: &mut [u64]) -> Value {
            samples.sort_unstable();
            // Nearest rank. Suppress tails with fewer than one observation
            // in the upper 5% or 1%, respectively.
            let q = |p: usize| samples[(p * samples.len()).div_ceil(100) - 1] as f64 / 1000.;
            json!({"n":samples.len(),"p50":q(50),"p95":(samples.len()>=20).then(||q(95)),"p99":(samples.len()>=100).then(||q(99))})
        }
        json!({"request_us":percentiles(&mut self.latencies),"batch_us":percentiles(&mut self.batches),
            "open_us":percentiles(&mut self.opens),"totals":self.stats})
    }
}

fn run(group: Group, n: usize, rounds: usize, interval: Duration) {
    let mut reports = [Report::default(), Report::default()];
    for round in 0..rounds + WARMUPS {
        let mut expected = None;
        // Alternate order to avoid always running one side first.
        for reference in [round % 2 == 0, round % 2 != 0] {
            let engine = Engine::new(Config {
                workers: WORKERS,
                reference,
                ..Default::default()
            });
            let start = Instant::now();
            let base = engine
                .open(FILE, Files::from([(FILE.into(), Arc::from(WATER))]))
                .unwrap();
            let opened = start.elapsed().as_nanos() as u64;
            if group != Group::Cold {
                let (_, stats, _) = request(&engine, &base, Group::Cold, 0, 0);
                assert_eq!(stats.0["geometry_instances_built"], 430);
                assert_eq!(stats.0["geometry_unique_bytes"], 13_760);
            }
            let ready = Barrier::new(n + 1);
            let go = Barrier::new(n + 1);
            let (samples, wall) = thread::scope(|s| {
                let (engine, base, ready, go) = (&engine, &base, &ready, &go);
                let workers: Vec<_> = (0..n)
                    .map(|i| {
                        s.spawn(move || {
                            ready.wait();
                            go.wait();
                            if !interval.is_zero() {
                                thread::sleep(interval * i as u32);
                            }
                            request(engine, base, group, i, round)
                        })
                    })
                    .collect();
                ready.wait();
                let start = Instant::now();
                go.wait();
                let samples: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
                (samples, start.elapsed().as_nanos() as u64)
            });
            assert_eq!(engine.resident().requests, 0);
            if !reference {
                let count = |key: &str| {
                    samples
                        .iter()
                        .map(|s| s.1 .0.get(key).copied().unwrap_or(0))
                        .sum::<u64>()
                };
                if group == Group::Cold {
                    assert_eq!(count("scene_producers"), 1);
                    assert_eq!(count("product_producers"), 1);
                } else {
                    assert_eq!(count("geometry_instances_built"), 0);
                }
            }
            if round >= WARMUPS {
                reports[usize::from(reference)].record(&samples, wall, opened);
            }
            let frames: Vec<_> = samples.into_iter().map(|s| s.2).collect();
            if let Some(ref previous) = expected {
                assert!(
                    &frames == previous,
                    "Frame mismatch at {group:?} round {round}"
                );
            } else {
                expected = Some(frames);
            }
        }
    }
    let [optimized, reference] = reports;
    println!(
        "{}",
        json!({"group":format!("{group:?}"),"workers":WORKERS,"clients":n,"rounds":rounds,
        "interval_us":interval.as_micros(),"warmups":WARMUPS,"equal":true,
        "optimized":optimized.report(),"reference":reference.report()})
    );
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.get(1).is_some_and(|s| s == "mixed") {
        for n in [1, 8, 32, 100] {
            mixed::run(n);
        }
        return;
    }
    let rounds: usize = args.get(1).map_or(10, |s| s.parse().unwrap());
    let clients: Vec<usize> = args
        .get(2)
        .map_or_else(|| vec![1, 8, 32, 100], |s| vec![s.parse().unwrap()]);
    let interval = Duration::from_micros(args.get(3).map_or(0, |s| s.parse().unwrap()));
    assert!((1..=1000).contains(&rounds));
    for n in clients {
        assert!((1..=100).contains(&n));
        for group in [
            Group::Cold,
            Group::Hot,
            Group::Regions,
            Group::Revisions,
            Group::Bindings,
        ] {
            run(group, n, rounds, interval);
        }
    }
}
