//! End-to-end scheduling control. Keep this separate from the synthetic
//! microbenchmarks: real scenes, different branches, shuffled times and cameras.
use super::*;
use vela_core::Inputs;

const PELICAN: &str = include_str!("../../../../examples/pelican.vela");
const ORBIT: &str = include_str!("../../../../examples/orbit.vela");

fn open(engine: &Engine, source: &str) -> Revision {
    engine
        .open(FILE, Files::from([(FILE.into(), Arc::from(source))]))
        .unwrap()
}

fn batch(n: usize, reference: bool) -> (Vec<Frame>, Value) {
    let config = Config {
        reference,
        workers: WORKERS,
        ..Default::default()
    };
    let limit = config.cache_bytes;
    let engine = Engine::new(config);
    let pelican = PELICAN.replace("cadence=1.25", "cadence=(state.cadence??1.25)");
    let film = open(&engine, &pelican);
    let orbit = open(&engine, ORBIT);
    let edit = |r: &Revision, s: String| engine.revise(r, vec![Patch::replace(FILE, s)]).unwrap();
    let branches = [
        edit(&film, pelican.replace("#ee4339", "#9033ee")),
        edit(&orbit, ORBIT.replace("!seed 35", "!seed 19")),
        edit(&orbit, ORBIT.replace("i<220", "i<163")),
        film,
        orbit,
    ];
    let barrier = Barrier::new(n + 1);
    let (mut samples, wall) = thread::scope(|s| {
        let mut clients = Vec::new();
        for i in 0..n {
            let (e, gate) = (&engine, &barrier);
            let branch = i % branches.len();
            let r = branches[branch].clone();
            clients.push(s.spawn(move || {
                let film = matches!(branch, 0 | 3);
                let viewport_px = if film { [640, 360] } else { [480, 360] };
                let large = i % 10 == i / 10 % 10;
                let roi_px =
                    (!large).then_some([((i * 71) % 416) as u32, ((i * 53) % 296) as u32, 64, 64]);
                let at = Time(((i * 29) % 13) as i64, 6);
                let spec = FrameSpec {
                    at,
                    viewport_px,
                    roi_px,
                };
                let inputs = if film {
                    Inputs {
                        state: Some(
                            json!({"cadence":if i%2==0{1.25}else{1.5}})
                                .as_object()
                                .unwrap()
                                .clone(),
                        ),
                        ..Default::default()
                    }
                } else {
                    Inputs {
                        camera: Some(json!({"eye":[4+(i%2),4.5,10]}).as_object().unwrap().clone()),
                        ..Default::default()
                    }
                };
                let q = Query::Frame(spec).with_inputs(inputs);
                gate.wait();
                let start = Instant::now();
                let resp = e
                    .evaluate(&r, &Bindings::new(), q, &CancelToken::default())
                    .unwrap();
                assert_eq!(resp.revision, r.id());
                let Product::Frame(f) = resp.product else {
                    panic!()
                };
                (start.elapsed().as_nanos() as u64, resp.stats, f)
            }));
        }
        drop(branches);
        let start = Instant::now();
        barrier.wait();
        let frames = clients
            .into_iter()
            .map(|w| w.join().unwrap())
            .collect::<Vec<_>>();
        (frames, start.elapsed().as_nanos() as u64)
    });
    let resident = engine.resident();
    assert_eq!(
        (
            resident.jobs,
            resident.requests,
            resident.scratch_bytes,
            resident.queued_scene_bytes,
            resident.roots
        ),
        (0, 0, 0, 0, 0)
    );
    assert!(resident.cache_bytes <= limit);
    let mut report = Report::default();
    report.record(&samples, wall, 0);
    let mut data = report.report();
    data.as_object_mut().unwrap().remove("open_us");
    data["resident"] = json!(resident);
    (samples.drain(..).map(|(_, _, f)| f).collect(), data)
}

pub(super) fn run(n: usize) {
    let (actual, optimized) = batch(n, false);
    let (baseline, reference) = batch(n, true);
    for (i, (a, b)) in actual.iter().zip(baseline.iter()).enumerate() {
        assert!(a == b, "client {i} differs from a cold full-frame crop");
    }
    println!(
        "{}",
        json!({"group":"Mixed","workers":WORKERS,"clients":n,"equal":true,"optimized":optimized,"reference":reference})
    );
}
