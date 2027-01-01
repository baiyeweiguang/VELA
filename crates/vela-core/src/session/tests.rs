use super::*;
use crate::scene::{Bindings, CancelToken, FrameSpec, Time};
use std::{
    sync::{mpsc, Arc, Mutex},
    thread,
    time::Duration,
};

const FILE: &str = "main.vela";
const SOURCE: &str = r#"vela! 0.9; svg! "0 0 64 64" { rect! 0 0 64 64 fill=#112233; }"#;
const TIMEOUT: Duration = Duration::from_secs(5);

// Hold the first worker-side poll, after the subscriber table has been
// unlocked. Submission itself checks cancellation on the calling thread.
fn pause_producer() -> (CancelToken, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let caller = thread::current().id();
    let (enter, started) = mpsc::channel();
    let (go, wait) = mpsc::channel();
    let first = Mutex::new(Some(wait));
    let cancel = CancelToken::new(move || {
        if thread::current().id() != caller {
            if let Some(wait) = first.lock().unwrap().take() {
                enter.send(()).unwrap();
                wait.recv_timeout(TIMEOUT).unwrap();
            }
        }
        false
    });
    (cancel, started, go)
}

#[test]
fn one_hundred_cold_queries_one_producer_independent_cancellation() {
    let e = Engine::new(Config {
        max_requests: 100,
        workers: 1,
        ..Default::default()
    });
    let open = |source: &str| {
        e.open(FILE, Files::from([(FILE.to_owned(), Arc::from(source))]))
            .unwrap()
    };
    let rev = open(SOURCE);
    let (out, inbox) = mpsc::channel();
    let query = |i: i64| {
        Query::Frame(FrameSpec {
            at: Time(i + 1, (i + 1) as u64),
            viewport_px: [64, 64],
            roi_px: Some([8, 8, 16, 16]),
        })
    };
    let submit = |revision: &Revision, i, token| {
        let out = out.clone();
        e.submit(
            revision,
            &Bindings::new(),
            query(i),
            token,
            Box::new(move |r| out.send((i, r)).unwrap()),
        )
    };
    let (group, started, resume) = pause_producer();
    submit(&rev, 0, group.clone()).unwrap();
    started.recv_timeout(TIMEOUT).unwrap();
    for i in 1..100 {
        let token = if i % 5 == 0 {
            group.clone()
        } else {
            CancelToken::default()
        };
        submit(&rev, i, token).unwrap();
    }
    assert_eq!(e.resident().requests, 100);
    assert_eq!(e.resident().jobs, 1);
    assert_eq!(
        submit(&rev, 100, CancelToken::default()).unwrap_err().code,
        "E_QUEUE_FULL"
    );
    group.cancel();
    resume.send(()).unwrap();
    let mut results = vec![];
    let mut scenes = 0;
    let mut products = 0;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..100 {
        let (i, result) = inbox.recv_timeout(TIMEOUT).unwrap();
        assert!(seen.insert(i));
        if i % 5 == 0 {
            assert_eq!(result.unwrap_err().code, "E_CANCELLED");
        } else {
            let result = result.unwrap();
            scenes += result.stats.0.get("scene_producers").copied().unwrap_or(0);
            products += result
                .stats
                .0
                .get("product_producers")
                .copied()
                .unwrap_or(0);
            let Product::Frame(frame) = result.product else {
                panic!("Expected frame")
            };
            assert!(frame.pixels.chunks_exact(4).all(|p| p == [17, 34, 51, 255]));
            results.push(frame.pixels);
        }
    }
    assert_eq!((scenes, products), (1, 1));
    assert!(results.iter().all(|p| Arc::ptr_eq(p, &results[0])));
    assert_eq!(e.resident().jobs, 0);

    // Static SVG ignores the clock. Edit the actual paint for a fresh job.
    let edited = open(&SOURCE.replace("#112233", "#332211"));
    let (lone, started, resume) = pause_producer();
    submit(&edited, 101, lone.clone()).unwrap();
    started.recv_timeout(TIMEOUT).unwrap();
    lone.cancel();
    resume.send(()).unwrap();
    assert_eq!(
        inbox.recv_timeout(TIMEOUT).unwrap().1.unwrap_err().code,
        "E_CANCELLED"
    );
    let retry = e
        .evaluate(
            &edited,
            &Bindings::new(),
            query(101),
            &CancelToken::default(),
        )
        .unwrap();
    assert_eq!(retry.stats.0["scene_producers"], 1);
    let Product::Frame(frame) = retry.product else {
        panic!("Expected frame")
    };
    assert_eq!(&frame.pixels[..4], &[51, 34, 17, 255]);
}

#[test]
fn alternating_times_and_bindings_share_one_plan_each() {
    let source = r#"vela! 0.9; params!(x:ℕ[0,10]=1); svg! "0 0 64 64" {circle! $(x+time*3) 31 4;}"#;
    let engine = |reference| {
        Engine::new(Config {
            workers: 4,
            reference,
            ..Default::default()
        })
    };
    let open = |e: &Engine| {
        e.open(FILE, Files::from([(FILE.into(), Arc::from(source))]))
            .unwrap()
    };
    let (hot, cold) = (engine(false), engine(true));
    let (rev, baseline) = (open(&hot), open(&cold));
    let (tx, rx) = mpsc::channel();
    let bindings = |i: i64| Bindings::from([("x".into(), (i % 2 + 1) as f64)]);
    let query = |i| {
        Query::Frame(FrameSpec {
            at: Time(i / 2, 10),
            viewport_px: [64, 64],
            roi_px: Some([0, 24, 24, 16]),
        })
    };
    for i in 0..100 {
        let tx = tx.clone();
        hot.submit(
            &rev,
            &bindings(i),
            query(i),
            CancelToken::default(),
            Box::new(move |r| tx.send((i, r)).unwrap()),
        )
        .unwrap();
    }
    let mut builds = 0;
    let mut hits = 0;
    for _ in 0..100 {
        let (i, r) = rx.recv_timeout(TIMEOUT).unwrap();
        let r = r.unwrap();
        let expected = cold
            .evaluate(&baseline, &bindings(i), query(i), &CancelToken::default())
            .unwrap();
        assert_eq!(r.input_sha256, expected.input_sha256);
        let (Product::Frame(actual), Product::Frame(expected)) = (r.product, expected.product)
        else {
            panic!()
        };
        assert_eq!(actual.pixels, expected.pixels);
        builds += r.stats.0.get("visual_programs").copied().unwrap_or(0);
        hits += r.stats.0.get("binding_hits").copied().unwrap_or(0);
    }
    assert_eq!((builds, hits), (2, 98));
    assert_eq!(hot.resident().jobs, 0);
}

#[test]
fn a_cancelled_or_invalid_first_frame_never_blocks_a_different_time() {
    let src = r#"vela! 0.9; svg! "0 0 64 64" {circle! $(time===0?NaN:time) 1 1 id=ball;}"#;
    for cancel in [true, false] {
        let e = Engine::new(Config {
            workers: 2,
            ..Default::default()
        });
        let rev = e
            .open(FILE, Files::from([(FILE.into(), Arc::from(src))]))
            .unwrap();
        let (token, started, resume) = pause_producer();
        let (tx, rx) = mpsc::channel();
        for t in [0, 1] {
            let tx = tx.clone();
            let c = if t == 0 {
                token.clone()
            } else {
                CancelToken::default()
            };
            e.submit(
                &rev,
                &Bindings::new(),
                Query::Svg(Time(t, 1)),
                c,
                Box::new(move |r| tx.send((t, r)).unwrap()),
            )
            .unwrap();
            if t == 0 {
                started.recv_timeout(TIMEOUT).unwrap();
            }
        }
        drop(rev);
        if cancel {
            token.cancel();
        }
        resume.send(()).unwrap();
        for _ in 0..2 {
            let (t, response) = rx.recv_timeout(TIMEOUT).unwrap();
            if t == 0 {
                let err = response.unwrap_err();
                assert_eq!(err.code == "E_CANCELLED", cancel, "{err:?}");
            } else {
                let r = response.unwrap();
                assert!(matches!(r.product, Product::Svg(_)));
                assert_eq!(r.stats.0["visual_programs"], 1);
            }
        }
        assert_eq!(e.resident().requests, 0);
    }
}

#[test]
fn a_host_may_read_queue_pressure_in_its_cancellation_callback() {
    let e = Engine::default();
    let rev = e
        .open(FILE, Files::from([(FILE.into(), Arc::from(SOURCE))]))
        .unwrap();
    let host = e.clone();
    let token = CancelToken::new(move || host.resident().requests > 100);
    for _ in 0..2 {
        e.evaluate(&rev, &Bindings::new(), Query::Svg(Time::default()), &token)
            .unwrap();
    }
}
