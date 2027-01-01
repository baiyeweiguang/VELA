use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
static LIVE: AtomicIsize = AtomicIsize::new(0);
struct Meter;
#[global_allocator]
static M: Meter = Meter;
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(l);
        if !p.is_null() {
            LIVE.fetch_add(l.size() as isize, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, Relaxed);
        System.dealloc(p, l)
    }
}

use std::time::Instant;
fn rss() -> usize {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[test]
fn meter() {
    let name = std::env::var("WORK").unwrap();
    let mode = std::env::var("MODE").unwrap();
    let p = machine().prepare(WORK).unwrap();
    let mut pauses = Vec::with_capacity(100);
    let mut rows = Vec::with_capacity(3);
    let rss0 = rss();
    let base = LIVE.load(Relaxed);
    opened(&p, |m| {
        let names = if name == "mixed" {
            vec![
                "plain",
                "ring",
                "named",
                "make",
                "attach",
                "containers",
                "detach",
                "inc",
            ]
        } else {
            vec![name.as_str()]
        };
        let calls = names
            .iter()
            .map(|n| m.entry.get(n, 0).unwrap())
            .collect::<Vec<_>>();
        let keep = m.invoke(m.entry.get("make", 0)?)?;
        let id = m.invoke(m.entry.get("id", 0)?)?;
        let mut elapsed = 0u128;
        let mut total = 0;
        let mut start = Instant::now();
        for i in 1..=100000 {
            drop(m.invoke(calls[(i - 1) % calls.len()].clone())?);
            if i % 1000 != 0 {
                continue;
            }
            elapsed += start.elapsed().as_nanos();
            let sample = matches!(i, 10000 | 50000 | 100000);
            let before = LIVE.load(Relaxed) - base;
            let r = if sample { rss() } else { 0 };
            let stats = if mode == "on" || (mode == "dry" && sample) {
                let t = Instant::now();
                let s = m.vm.globals.trial(mode == "on").unwrap();
                let time = t.elapsed().as_nanos();
                if mode == "on" {
                    elapsed += time;
                    pauses.push(time);
                }
                total += s.2;
                s
            } else {
                (0, 0, 0)
            };
            if sample {
                let after = LIVE.load(Relaxed) - base;
                let post = rss();
                rows.push((i, before, after, r, post, stats, total, elapsed));
                assert_eq!(
                    m.invoke(keep.clone())?.as_num(),
                    Some(10. + rows.len() as f64)
                );
                let Value::Identity(ref first) = id else {
                    panic!()
                };
                assert!(matches!(m.invoke(m.entry.get("id",0)?)?,Value::Identity(k) if k==*first));
            }
            start = Instant::now();
        }
        Ok(())
    })
    .unwrap();
    let closed = LIVE.load(Relaxed) - base;
    let end = rss();
    println!(
        "DATA {}",
        json!({"name":name,"mode":mode,"rss0":rss0,"rows":rows,"pauses":pauses,"closed":closed,"rssEnd":end})
    );
}
