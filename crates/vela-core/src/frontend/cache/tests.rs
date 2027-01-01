use super::*;
use crate::{
    session::{Config, Engine, Files, Patch},
    Execution, Options, Output,
};
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

const ENTRY: &str = "main.vela";

#[derive(Default)]
struct Counts {
    active: usize,
    peak: usize,
    visits: BTreeMap<String, usize>,
}

#[derive(Default)]
pub(super) struct Probe {
    goal: usize,
    counts: Mutex<Counts>,
    ready: Condvar,
    panic: bool,
}

pub(super) struct Active(Arc<Probe>);
impl Drop for Active {
    fn drop(&mut self) {
        self.0.counts.lock().unwrap().active -= 1;
    }
}
impl Probe {
    // Hold the first group at the parser boundary so the assertion doesn't
    // depend on CPU count, input size or sleep timing.
    pub(super) fn enter(self: &Arc<Self>, src: &Source) -> Active {
        let mut counts = self.counts.lock().unwrap();
        *counts.visits.entry(src.name.clone()).or_default() += 1;
        counts.active += 1;
        counts.peak = counts.peak.max(counts.active);
        self.ready.notify_all();
        if src.name != ENTRY {
            let (guard, _) = self
                .ready
                .wait_timeout_while(counts, Duration::from_secs(5), |c| c.peak < self.goal)
                .unwrap();
            drop(guard);
        } else {
            drop(counts);
        }
        let active = Active(self.clone());
        assert!(!(self.panic && src.name == "m1.vela"), "injected panic");
        active
    }
}

fn project(shape: &str, n: usize, rows: usize) -> Files {
    let mut files = Files::new();
    let mut main = String::from("vela! 0.9;\n");
    let mut draws = String::new();
    for i in 0..n {
        let dep = match shape {
            "chain" if i + 1 < n => Some(i + 1),
            "diamond" if i + 1 < n => Some(n - 1),
            _ => None,
        };
        let (import, init) = dep.map_or((String::new(), "x"), |j| {
            (format!("import {{f as g}} from m{j};"), "g(x)")
        });
        let body = "v=(v+1)*.99;".repeat(rows);
        let source = format!(
            "vela! 0.9;\n{import}\n\
            export function f(x){{let v={init};{body}return v+{i};}}\n\
            export macro paint(){{circle! $(f(3)) 10 1;}}"
        );
        files.insert(format!("m{i}.vela"), source.into());
        if shape != "chain" || i == 0 {
            main += &format!("import {{paint as p{i}}} from m{i};\n");
            draws += &format!("p{i}();");
        }
    }
    main += &format!(r#"import {{f as again}} from "././m0.vela"; svg! "0 0 256 20" {{{draws}}}"#);
    files.insert(ENTRY.into(), main.into());
    files
}

fn prepare(files: &Files, jobs: usize, cache: &mut SourceCache) -> Result<crate::Program> {
    cache.files = files.clone();
    Execution::new(Options {
        jobs,
        modules_enabled: true,
        ..Default::default()
    })
    .prepare_revision(files[ENTRY].clone(), cache)
}

#[test]
fn overlap_is_bounded_and_a_shared_leaf_is_lowered_once() {
    for (shape, jobs, rows, peak) in [
        ("wide", 1, 360, 1),
        ("wide", 3, 360, 3),
        ("diamond", 4, 360, 4),
        ("chain", 4, 360, 1),
        ("wide", 4, 1, 1),
    ] {
        let files = project(shape, 8, rows);
        let probe = Arc::new(Probe {
            goal: peak,
            ..Default::default()
        });
        let pool = Arc::new(Pool::new(Config {
            workers: jobs,
            ..Default::default()
        }));
        let mut cache = SourceCache {
            probe: Some(probe.clone()),
            pool: Arc::downgrade(&pool),
            ..Default::default()
        };
        let program = prepare(&files, jobs, &mut cache).unwrap();
        let c = probe.counts.lock().unwrap();
        assert_eq!(
            (c.active, c.peak, c.visits.len()),
            (0, peak, files.len()),
            "{shape}"
        );
        assert!(c.visits.values().all(|&n| n == 1));
        assert_eq!(program.sources().len(), files.len());
    }
}

fn options(files: &Files, jobs: usize) -> Options {
    Options {
        jobs,
        modules: files
            .iter()
            .filter(|(k, _)| *k != ENTRY)
            .map(|(k, v)| (k.clone(), v.to_string()))
            .collect(),
        ..Default::default()
    }
}

#[test]
fn archive_exports_origins_and_charges_follow_depth_first_order() {
    let files = project("diamond", 4, 350);
    let compile = |jobs| {
        let mut vm = Execution::new(options(&files, jobs));
        let p = vm.prepare(&files[ENTRY]).unwrap();
        assert_eq!(
            p.sources()
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            [ENTRY, "m0.vela", "m3.vela", "m1.vela", "m2.vela"]
        );
        assert_eq!(p.graph().order, [2, 1, 3, 4, 0]);
        let bytes = vm.run_program(Output::PROGRAM, &p).unwrap();
        let mut player = Execution::new(Options {
            steps: true,
            ..Default::default()
        });
        let svg = player.run_program(Output::SVG, &p).unwrap();
        let manifest = player.manifest(&svg);
        assert!(manifest["origins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["file"] == "m2.vela"));
        (
            bytes,
            svg,
            manifest,
            std::mem::take(&mut player.trace.events),
            vm.binding.stats.0.clone(),
            vm.via.clone(),
        )
    };
    let expected = compile(1);
    for jobs in [2, 4, 0] {
        assert!(expected == compile(jobs));
    }
    // The M1 unit linker must preserve the same numbering and import charges.
    let mut units = vec![];
    for name in [ENTRY, "m2.vela", "m3.vela", "m1.vela", "m0.vela"] {
        let mut vm = Execution::new(Options {
            filename: name.into(),
            ..Default::default()
        });
        units.push(String::from_utf8(vm.compile_unit(&files[name]).unwrap()).unwrap());
    }
    let mut vm = Execution::new(Options::default());
    let p = vm.link_units(&units).unwrap();
    assert!(vm.run_program(Output::PROGRAM, &p).unwrap() == expected.0);
}

#[test]
fn first_error_is_stable_even_when_a_later_sibling_fails_first() {
    let files = project("diamond", 4, 350);
    let check = |options: Options, code: &str, cancel_at: usize| {
        let fail = |jobs| {
            let mut vm = Execution::new(Options {
                jobs,
                ..options.clone()
            });
            let caller = std::thread::current().id();
            let mut polls = 0;
            vm.budget.cancel = Some(Box::new(move || {
                assert_eq!(std::thread::current().id(), caller);
                polls += 1;
                Ok(polls == cancel_at)
            }));
            let err = vm.prepare(&files[ENTRY]).err().unwrap();
            assert_eq!(err.code, code, "{err:?}");
            (
                vm.diagnostic(&err),
                vm.via.clone(),
                vm.budget.steps,
                vm.budget.allocated,
                vm.binding.stats.0.clone(),
            )
        };
        assert_eq!(fail(1), fail(4));
    };
    for (replacement, code) in [
        (None, "E_IMPORT_NOT_FOUND"),
        (
            Some("import {f as g} from m0; export function f(x){return g(x);}"),
            "E_IMPORT_CYCLE",
        ),
        (Some("export const other=1;"), "E_EXPORT"),
        (Some("const 湖=;"), "E_UNSUPPORTED"),
        (Some("svg!;"), "E_MODULE"),
    ] {
        let mut opts = options(&files, 1);
        opts.modules
            .get_mut("m1.vela")
            .unwrap()
            .push_str("const broken=;");
        opts.modules.remove("m3.vela");
        if let Some(body) = replacement {
            opts.modules
                .insert("m3.vela".into(), format!("vela! 0.9;\n{body}"));
        }
        check(opts, code, 0);
    }
    for (key, limit) in [
        ("modules", 2),
        ("module_depth", 1),
        ("steps", 8),
        ("allocation", 41000),
        ("source_bytes", 11000),
    ] {
        let mut opts = options(&files, 1);
        assert!(opts.limits.set(key, limit));
        check(opts, "E_BUDGET", 0);
    }
    for poll in [4, 6, 9] {
        check(options(&files, 1), "E_BUDGET", poll);
    }
}

#[test]
fn failed_jobs_cannot_publish_partial_revisions_or_poison_the_pool() {
    let files = project("wide", 5, 350);
    let probe = Arc::new(Probe {
        panic: true,
        ..Default::default()
    });
    let mut cache = SourceCache {
        probe: Some(probe.clone()),
        ..Default::default()
    };
    let err = prepare(&files, 3, &mut cache).err().unwrap();
    assert_eq!((err.code.as_str(), err.file), ("E_WORKER", Some(2)));
    assert_eq!(probe.counts.lock().unwrap().active, 0);
    cache.probe = None;
    prepare(&files, 3, &mut cache).unwrap();

    let edit = |workers| {
        let engine = Engine::new(Config {
            workers,
            ..Default::default()
        });
        let base = engine.open(ENTRY, files.clone()).unwrap();
        let hot = engine.open(ENTRY, files.clone()).unwrap();
        assert_eq!(hot.compile_stats().0["frontend_snapshot_hits"], 1);
        let patch = |i| {
            let path = format!("m{i}.vela");
            let text = files[&path].replace("f(3)", "f(4)");
            Patch::replace(path, text)
        };
        let before = engine.resident();
        let mut bad = patch(1);
        bad.replace.as_mut().unwrap().push_str("const broken=;");
        let error = engine
            .revise(&base, vec![patch(0), bad, patch(2)])
            .unwrap_err();
        let after = engine.resident();
        assert_eq!(
            (before.roots, before.source_bytes),
            (after.roots, after.source_bytes)
        );
        let single = engine.revise(&base, vec![patch(1)]).unwrap();
        assert_eq!(single.compile_stats().0["frontend_unit_hits"], 5);
        let many = engine.revise(&base, (0..3).map(patch).collect()).unwrap();
        assert_eq!(many.compile_stats().0["frontend_unit_hits"], 3);
        assert!(many.compile_stats().0["ir_statements_reused"] > 0);
        assert!(base.source("m1.vela").unwrap().contains("f(3)"));
        (
            error,
            base.digest(),
            single.digest(),
            many.digest(),
            single.compile_stats().0.clone(),
            many.compile_stats().0.clone(),
        )
    };
    assert_eq!(edit(1), edit(4));
}

// Compare the same source bytes and edit, alternating order every round.
// The engines are warm. Each cold open starts without a live revision.
#[test]
#[ignore = "release timing; run in isolation with --nocapture"]
fn module_timings() {
    use std::time::Instant;
    let engines = [1, 4].map(|workers| {
        Engine::new(Config {
            workers,
            ..Default::default()
        })
    });
    for shape in ["chimes", "small", "wide", "chain", "diamond"] {
        let files = match shape {
            "chimes" => [ENTRY, "chimes.vela", "music.vela"]
                .map(|name| {
                    (
                        name.to_string(),
                        Arc::from(
                            std::fs::read_to_string(format!(
                                "{}/../../examples/modules/{name}",
                                env!("CARGO_MANIFEST_DIR")
                            ))
                            .unwrap(),
                        ),
                    )
                })
                .into(),
            "small" => project("wide", 3, 1),
            _ => project(shape, 16, 640),
        };
        let path = if shape == "chimes" {
            "chimes.vela"
        } else {
            "m1.vela"
        };
        let patch = Patch::replace(
            path,
            files[path]
                .replace("f(3)", "f(4)")
                .replace("#e77551", "#e77550"),
        );
        let mut expected = None;
        let mut times = BTreeMap::<_, Vec<_>>::new();
        for round in 0..22 {
            for i in [round % 2, 1 - round % 2] {
                let jobs = [1, 4][i];
                let engine = &engines[i];
                let mut vm = Execution::new(options(&files, jobs));
                let start = Instant::now();
                let p = vm.prepare(&files[ENTRY]).unwrap();
                let prepare = start.elapsed();
                let archive = vm.run_program(Output::PROGRAM, &p).unwrap();
                let build = start.elapsed();
                assert!(&archive == expected.get_or_insert_with(|| archive.clone()));
                let start = Instant::now();
                let rev = engine.open(ENTRY, files.clone()).unwrap();
                let cold = start.elapsed();
                assert_eq!(rev.compile_stats().0["frontend_compiles"], 1);
                let start = Instant::now();
                let repeat = engine.open(ENTRY, files.clone()).unwrap();
                let hot = start.elapsed();
                assert_eq!(repeat.compile_stats().0["frontend_snapshot_hits"], 1);
                let start = Instant::now();
                let edit = engine.revise(&rev, vec![patch.clone()]).unwrap();
                let local = start.elapsed();
                assert_ne!(rev.digest(), edit.digest());
                let next = Patch::replace(
                    path,
                    files[path]
                        .replace("f(3)", "f(5)")
                        .replace("#e77551", "#e77552"),
                );
                let start = Instant::now();
                let edited = engine.revise(&edit, vec![next]).unwrap();
                let again = start.elapsed();
                assert_ne!(edit.digest(), edited.digest());
                if round >= 2 {
                    for (stage, elapsed) in [
                        ("prepare", prepare),
                        ("build", build),
                        ("cold", cold),
                        ("hot", hot),
                        ("edit", local),
                        ("next", again),
                    ] {
                        times
                            .entry((stage, jobs))
                            .or_default()
                            .push(elapsed.as_nanos());
                    }
                }
            }
        }
        println!(
            "{shape} source={} archive={} bytes",
            files.values().map(|s| s.len()).sum::<usize>(),
            expected.unwrap().len()
        );
        for ((stage, jobs), mut samples) in times {
            samples.sort_unstable();
            println!(
                "{stage} jobs={jobs} p50/p95 {:.1}/{:.1} us",
                samples[9] as f64 / 1000.,
                samples[18] as f64 / 1000.
            );
        }
    }
}

#[test]
fn diamond_script_keeps_ordered_output_when_arithmetic_plans_go_hot() {
    let mut files = Files::new();
    files.insert(
        ENTRY.into(),
        r#"vela! 0.9;
        import {print as left} from "./a/left.vela";
        import {print as right} from "./b/right.vela";
        export function main(args) {
            const b=+args[0];
            left(b);
            right(b+1);
            return args.length;
        }"#
        .into(),
    );
    files.insert(
        "shared.vela".into(),
        r#"vela! 0.9;
        import {println as write} from "std:io";
        export function values(label,b) {
            const line=write;
            line(label);
            for (const x of [1,2,3,null,4,"v",5]) {
                x!==null && line(x + (b*3 - +b));
            }
        }"#
        .into(),
    );
    // Cross the parallel prefetch threshold without adding initialization work.
    for (path, label) in [("a/left.vela", "L"), ("b/right.vela", "R")] {
        let body = format!(
            r#"vela! 0.9;
            import {{values}} from "../shared.vela";
            export function print(b) {{values("{label}",b);}}
            // {}"#,
            "padding".repeat(600)
        );
        files.insert(path.into(), body.into());
    }
    let pool = Arc::new(Pool::new(Config {
        workers: 2,
        ..Default::default()
    }));
    let probe = Arc::new(Probe {
        goal: 2,
        ..Default::default()
    });
    let mut cache = SourceCache {
        editable: true,
        probe: Some(probe.clone()),
        pool: Arc::downgrade(&pool),
        ..Default::default()
    };
    let parallel = prepare(&files, 2, &mut cache).unwrap();
    let warm = prepare(&files, 2, &mut cache).unwrap();
    {
        let c = probe.counts.lock().unwrap();
        assert_eq!((c.peak, c.visits.len()), (2, 4));
        assert!(c.visits.values().all(|&n| n == 1));
        println!("script: peak={}, parses={:?}", c.peak, c.visits);
    }
    let serial = prepare(&files, 1, &mut SourceCache::default()).unwrap();
    let units = [ENTRY, "shared.vela", "b/right.vela", "a/left.vela"].map(|name| {
        let mut vm = Execution::new(Options {
            filename: name.into(),
            ..Default::default()
        });
        String::from_utf8(vm.compile_unit(&files[name]).unwrap()).unwrap()
    });
    let linked = Execution::new(Options::default())
        .link_units(&units)
        .unwrap();
    let archive = |p| {
        Execution::new(Options::default())
            .run_program(Output::PROGRAM, p)
            .unwrap()
    };
    let bytes = archive(&serial);
    let loaded = Execution::new(Options::default())
        .load_program(std::str::from_utf8(&bytes).unwrap())
        .unwrap();
    let run = |p, numeric, input: &str, limit| {
        let mut vm = Execution::new(Options {
            numeric,
            ..Default::default()
        });
        vm.budget.limits.output = limit;
        let status = vm
            .run_script(p, vec![input.into(), "extra".into()])
            .map_err(|e| vm.diagnostic(&e));
        let hits = vm.manifest(&[])["numeric"]["expression_hits"]
            .as_u64()
            .unwrap();
        (hits, (status, vm.budget.steps, vm.budget.allocated))
    };
    let (hits, expected) = run(&serial, false, "3", 100);
    assert_eq!(hits, 0);
    assert_eq!(
        expected.0.as_ref().unwrap(),
        &(
            2,
            b"L\n7\n8\n9\n10\nv6\n11\nR\n9\n10\n11\n12\nv8\n13\n".to_vec()
        )
    );
    let error = run(&serial, false, "3", 25).1;
    assert!(error.0.as_ref().unwrap_err()["file"]
        .as_str()
        .unwrap()
        .ends_with("shared.vela"));
    for p in [&serial, &parallel, &warm, &linked, &loaded] {
        assert!(archive(p) == bytes);
        let (hits, actual) = run(p, true, "3", 100);
        println!(
            "script: hits={hits}, steps={}, bytes={}",
            actual.1, actual.2
        );
        assert!(hits > 0);
        assert_eq!(actual, expected);
        assert_eq!(run(p, true, "3", 25).1, error);
        assert_eq!(run(p, true, "7", 100).1, run(&serial, false, "7", 100).1);
    }
}
