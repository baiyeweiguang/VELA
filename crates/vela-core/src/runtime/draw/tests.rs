use super::*;
use crate::{
    frontend, ir,
    scene::{Bindings, CancelToken, Geometry, NodeKind, Paint, Scene, Stats, Time},
};
use std::sync::Arc;

pub(super) fn program(source: &str) -> DrawKernel {
    let parsed = frontend::parse_cached(source, None).unwrap();
    let unit = ir::lower(&parsed, None, &mut Stats::default());
    specialize(&unit, None, None, &mut Stats::default()).expect("eligible numeric program")
}

fn run(program: &DrawKernel, cache: &DrawCache, bindings: &Bindings, at: Time) -> (Scene, Stats) {
    let mut stats = Stats::default();
    let scene = program
        .instantiate(
            bindings,
            at,
            cache,
            &CancelToken::default(),
            &mut stats,
            None,
        )
        .unwrap();
    (scene, stats)
}

fn draw(s: &Scene, i: usize) -> (&Arc<Geometry>, Color) {
    let NodeKind::Draw {
        geometry,
        fill: Some(Paint::Solid(fill)),
        ..
    } = &s.nodes[i].kind
    else {
        panic!()
    };
    (geometry, *fill)
}

const WATER: &str = r#"vela! 0.9;
params!(n:ℕ[1,500]=430,op:ℝ[0,1]=1,shift:ℝ[0,40]=4);
svg! "0 0 500 10" {
    for(let i=0;i<n;i++){ellipse! $(shift+i) 1 2 3 fill=#112233 opacity=$op;}
}"#;

#[test]
fn literal_geometry_uses_one_entry_and_evicts_in_order() {
    let source = r#"vela! 0.9; svg! "0 0 8 8" {
        rect! 0 0 1 1; rect! 1 0 1 1; rect! 2 0 1 1;
    }"#;
    let p = program(source);
    let Item::Draw(first) = &p.entry[0].1 else {
        panic!()
    };
    let w = &p.code[first.geometry.args[2]];
    let h = &p.code[first.geometry.args[3]];
    assert!(Arc::ptr_eq(&w.data, &h.data));
    assert_ne!(w.at, h.at);

    // Three distinct shapes and a shared solid paint exactly fill the store.
    let cache = DrawCache::new(4);
    let sample = |p| run(p, &cache, &Bindings::new(), Time::default());
    let (original, cold) = sample(&p);
    assert_eq!(cold.0["geometry_instances_built"], 3);
    let (same, warm) = sample(&p);
    assert_eq!(warm.0["geometry_hits"], 3);
    assert!(Arc::ptr_eq(draw(&original, 0).0, draw(&same, 0).0));

    let changed = program(&source.replace("rect! 2", "rect! 3"));
    let (_, edited) = sample(&changed);
    assert_eq!(edited.0["geometry_instances_built"], 1);
    let first = program(r#"vela! 0.9; svg! "0 0 8 8" {rect! 0 0 1 1;}"#);
    let (_, evicted) = sample(&first);
    assert_eq!(evicted.0["geometry_instances_built"], 1);
}

#[test]
fn column_admission_includes_guards_and_avoids_duplicate_index_entries() {
    let grid = program(
        r#"vela! 0.9; svg! "0 0 150 8" {
        for(let i=0;i<128;i++){rect! $i 0 1 1;}
    }"#,
    );
    let guarded = program(
        r#"vela! 0.9;
        params!(a:ℝ=0,b:ℝ=0,c:ℝ=0,d:ℝ=0,e:ℝ=0,f:ℝ=0,g:ℝ=0,h:ℝ=0);
        svg! "0 0 150 8" {
            for(let i=0;i<128;i++){rect! $(i+a+b+c+d+e+f+g+h) 0 1 1;}
        }"#,
    );
    // Two columns of 64 plus one paint and four feedback units. Eight
    // guarded inputs add one more unit to each column.
    for (p, capacity, hits) in [(&grid, 135, 2), (&guarded, 136, 0), (&guarded, 137, 2)] {
        let cache = DrawCache::new(capacity);
        let sample = || run(p, &cache, &Bindings::new(), Time::default());
        let (first, _) = sample();
        let (again, stats) = sample();
        assert_eq!(first, again);
        assert_eq!(stats.0["column_hits"], hits);
        assert_eq!(stats.0["geometry_hits"], hits * 64);
        assert_eq!(stats.0["geometry_instances_built"], 128 - hits * 64);
    }
}

#[test]
fn water_columns_survive_literal_binding_and_domain_edits() {
    let cache = DrawCache::default();
    let (old, cold) = run(&program(WATER), &cache, &Bindings::new(), Time::default());
    assert_eq!(cold.0["geometry_instances_built"], 430);
    assert_eq!(cold.0["geometry_unique_bytes"], 13760);
    assert_eq!(cold.0["paint_updates"], 1);
    let p = program(&WATER.replace("#112233", "#335577"));
    let (new, warm) = run(&p, &cache, &Bindings::new(), Time::default());
    assert_eq!(warm.0["geometry_instances_built"], 0);
    assert_eq!(warm.0["column_hits"], 7);
    assert!(warm.0["program_ops"] < cold.0["program_ops"]);
    assert_eq!(draw(&new, 0).1, [51, 85, 119, 255]);
    let args = Bindings::from([("op".into(), 0.25), ("n".into(), 431.)]);
    let (longer, stats) = run(&p, &cache, &args, Time(3, 2));
    assert_eq!(stats.0["geometry_instances_built"], 1);
    assert_eq!(stats.0["column_hits"], 6);
    assert_eq!(longer.nodes[1].opacity, 0.25);
    assert_eq!(longer.nodes.len(), 431);
    for i in 0..430 {
        assert!(Arc::ptr_eq(draw(&old, i).0, draw(&longer, i).0));
    }
    let (reference, stats) = run(&p, &DrawCache::new(0), &args, Time(3, 2));
    assert_eq!(stats.0["specialized_instances"], 0);
    assert_eq!(longer, reference);
    let (shifted, stats) = run(
        &p,
        &cache,
        &Bindings::from([("shift".into(), 22.25)]),
        Time::default(),
    );
    assert_eq!(stats.0["geometry_instances_built"], 430);
    assert_ne!(draw(&shifted, 0).0, draw(&old, 0).0);
}

#[test]
fn guarded_reads_skip_dead_ops_and_rebind_diagnostics() {
    let source = r#"vela! 0.9;
    params!(flag:ℕ[0,1]=1,b:ℝ[0,5]=0);
    svg! "0 0 40 10" {
        if(flag>0 || 1/b > 0){ rect! $(flag>0 ? 2 : 1/b) 0 5 5; }
    }"#;
    let p = program(source);
    let cache = DrawCache::default();
    let (_, cold) = run(&p, &cache, &Bindings::new(), Time::default());
    let (_, warm) = run(
        &p,
        &cache,
        &Bindings::from([("b".into(), 3.)]),
        Time::default(),
    );
    assert!(warm.0["program_ops"] < cold.0["program_ops"]);
    assert_eq!(warm.0["geometry_hits"], 1);
    let args = Bindings::from([("flag".into(), 0.)]);
    let err = p
        .instantiate(
            &args,
            Time::default(),
            &cache,
            &CancelToken::default(),
            &mut Stats::default(),
            None,
        )
        .unwrap_err();
    assert_eq!(err.code, "E_NUMERIC");
    assert_eq!(err.origin, source.find("/b").unwrap());
}

#[test]
fn opacity_and_geometry_sample_the_same_time() {
    let p = program(
        r#"vela! 0.9; svg! "0 0 100 100" {
        g! opacity=$(time*time) {circle! $(50*time) 2 3;}
    }"#,
    );
    assert!(p.uses_time());
    let cache = DrawCache::default();
    let (a, _) = run(&p, &cache, &Bindings::new(), Time(1, 4));
    assert_eq!(a.nodes[0].opacity, 0.0625);
    let NodeKind::Group(g) = &a.nodes[0].kind else {
        panic!()
    };
    let NodeKind::Draw { geometry, .. } = &g[0].kind else {
        panic!()
    };
    assert_eq!(**geometry, Geometry::Circle(12.5, 2., 3.));
    let (b, _) = run(&p, &cache, &Bindings::new(), Time(1, 2));
    assert_ne!(a.nodes[0], b.nodes[0]);
    assert_eq!(run(&p, &cache, &Bindings::new(), Time(2, 8)).0, a);
}

#[test]
fn nested_loops_and_dependency_changes_match_cold_results() {
    let p = program(
        r#"vela! 0.9; params!(n:ℕ[1,20]=10,scale:ℝ[0,10]=1);
        svg! "0 0 150 100" {
            for(let j=0;j<4;j++) {
                for(let i=0;i<n;i++) {
                    const y=n*Math.sin(i+time)*scale;
                    if(i%2===0){rect! $(i+j) $y 5 4 fill=#bbff00;}
                    else{rect! $(i+j) $y 5 4 fill=#ffcc00;}
                }
            }
        }
    "#,
    );
    let cache = DrawCache::new(256);
    for i in 0..24 {
        let bindings = Bindings::from([
            ("n".into(), (7 + i % 5) as f64),
            ("scale".into(), (i / 4) as f64),
        ]);
        let t = Time(i % 3, 4);
        let (shared, _) = run(&p, &cache, &bindings, t);
        let (reference, _) = run(&p, &DrawCache::new(0), &bindings, t);
        assert_eq!(shared, reference);
    }
}

const MOTION: &str = r#"vela! 0.9;
params!(speed:ℝ[0,5]=2);
svg! "0 0 800 600" {
    for(let i=0;i<1024;i++){
        const theta=(i+speed*time)*0.23;
        const x=(i*12+Math.sin(theta)*30)%780;
        const y=(i*17+Math.cos(theta)*60)%580;
        ellipse! $x $y $(5+Math.sin(theta)) 5;
    }
}"#;

#[test]
fn feedback_plan_uses_current_inputs_and_falls_back_to_current_origins() {
    let cache = DrawCache::default();
    let p = program(MOTION);
    let params = Bindings::new();
    let t = Time(1, 4);
    let (first, counts) = run(&p, &cache, &params, t);
    assert_eq!(counts.0["math_kernel_builds"], 1);
    assert_eq!(counts.0["math_kernel_runs"], 1024 - 32);
    assert!(counts.0["math_kernel_ops"] > counts.0["math_kernel_runs"]);
    assert_eq!(first, run(&p, &DrawCache::new(0), &params, t).0);
    let (repeat, counts) = run(&p, &cache, &params, t);
    assert_eq!(counts.0["math_kernel_runs"], 0);
    assert_eq!(first, repeat);
    let moved = program(&format!("// 位置変更\n{MOTION}"));
    let params = Bindings::from([("speed".into(), 3.)]);
    let (later, counts) = run(&moved, &cache, &params, t);
    assert_eq!(counts.0["math_kernel_builds"], 0);
    assert_eq!(counts.0["math_kernel_runs"], 1024);
    assert_eq!(later, run(&moved, &DrawCache::new(0), &params, t).0);

    let source = r#"vela! 0.9; params!(k:ℝ[0,200]=200);
        svg! "0 0 2 2" { for(let i=0;i<80;i++){circle! $(1/(k-i)+i*3) 0 1;} }
    "#;
    run(&program(source), &cache, &Bindings::new(), t);
    let source = format!("// moved\n{source}");
    let params = Bindings::from([("k".into(), 42.)]);
    let e = program(&source)
        .instantiate(
            &params,
            t,
            &cache,
            &CancelToken::default(),
            &mut Stats::default(),
            None,
        )
        .unwrap_err();
    assert_eq!(e.code, "E_NUMERIC");
    assert_eq!(e.origin, source.find("/(").unwrap());

    let branch = program(
        r#"vela! 0.9; svg! "0 0 5 5" {
        for(let i=0;i<99;i++){circle! $(i===0 ? 0 : 1/i+Math.sin(i)+Math.cos(i)) 0 1;}
    }"#,
    );
    let (_, counts) = run(&branch, &DrawCache::default(), &Bindings::new(), t);
    assert_eq!(counts.0["math_kernel_runs"], 0);
}

#[test]
fn combined_declarations_and_paired_trig_match_the_interpreter() {
    let p = program(
        r#"vela! 0.9;
        const frame=Math.round(time*60), phase=frame/7;
        svg! "0 0 400 400" {
            for(let i=0;i<131;i++){
                const a=i/11+phase, r=1+i%23, x=r*Math.cos(a), y=r*Math.sin(a);
                ellipse! $x $y $(2+Math.sin(i)) $(2+Math.cos(i));
            }
        }"#,
    );
    // Keep the whole scan larger than the store. The plan should survive
    // without retaining any of the individual frames.
    let cache = DrawCache::new(16);
    for (j, time) in [0, 11, 6, 0].into_iter().enumerate() {
        let at = Time(time, 60);
        let (actual, stats) = run(&p, &cache, &Bindings::new(), at);
        let (expected, _) = run(&p, &DrawCache::new(0), &Bindings::new(), at);
        assert_eq!(actual, expected);
        assert_eq!(
            stats.0["math_kernel_runs"],
            if j == 0 { 131 - 32 } else { 131 }
        );
        assert_eq!(stats.0["geometry_instances_built"], 131);
        assert_eq!(stats.0["geometry_unique_bytes"], 131 * 4 * 8);
        assert_eq!(stats.0["scene_steps"], 1 + 2 * 131);
    }
}

#[test]
fn packed_rows_preserve_tail_zeros_and_first_error() {
    let p = program(
        r#"vela! 0.9;
    params!(n:ℕ[1,100]=77);
    svg! "0 0 500 10" {
        for(let i=0;i<n;i++){
            const t=(i-52)/8;
            circle! $(t*0) $(Math.sqrt(t*t)+Math.abs(t)-i%17) 1;
        }
    }"#,
    );
    let cache = DrawCache::default();
    for n in [77, 80, 65, 100, 35] {
        let params = Bindings::from([("n".into(), f64::from(n))]);
        let t = Time(n as i64, 100);
        let (actual, stats) = run(&p, &cache, &params, t);
        let (expected, _) = run(&p, &DrawCache::new(0), &params, t);
        if n == 77 {
            assert_eq!(stats.0["math_kernel_runs"], 77 - 32);
        }
        assert_eq!(actual, expected);
        for i in 0..actual.nodes.len() {
            let bits = |scene: &Scene| {
                let Geometry::Circle(x, y, r) = **draw(scene, i).0 else {
                    panic!()
                };
                [x, y, r].map(f64::to_bits)
            };
            assert_eq!(bits(&actual), bits(&expected));
        }
    }

    // The first invalid row in source order is the second expression at
    // i=35, even though a speculative lane first sees the error at i=38.
    let src = r#"vela! 0.9; svg! "0 0 99 99" {
        for(let i=0;i<69;i++){circle! $(1/(38-i)+time) $(1/(35-i)+time) 1;}
    }"#;
    let q = program(src);
    for cache in [DrawCache::default(), DrawCache::new(0)] {
        let err = q
            .instantiate(
                &Bindings::new(),
                Time(1, 1),
                &cache,
                &CancelToken::default(),
                &mut Stats::default(),
                None,
            )
            .unwrap_err();
        assert_eq!(err.code, "E_NUMERIC");
        assert_eq!(err.origin, src.find("/(35-i)").unwrap());
    }
}

#[test]
fn guarded_columns_track_each_branch_across_shuffled_times() {
    let p = program(
        r#"vela! 0.9; params!(toggle:ℕ[0,1]=0,k:ℝ[0,9]=2);
        svg! "0 0 400 20" {
            for(let i=0;i<130;i++){
                const x=i%10===0 ? (toggle===0 ? time : k) : i;
                rect! $x 0 1 1 opacity=$(time/10);
            }
        }"#,
    );
    let cache = DrawCache::default();
    let mut last = None;
    for (time, toggle, k, built) in [
        (4, 0., 2., 130),
        (1, 0., 2., 13),
        (1, 1., 1., 0), // Same geometry, new read set.
        (7, 1., 1., 0),
        (7, 1., 2., 13),
        (4, 0., 1., 13),
    ] {
        let at = Time(time, 1);
        let bindings = Bindings::from([("toggle".into(), toggle), ("k".into(), k)]);
        let (actual, stats) = run(&p, &cache, &bindings, at);
        let (expected, _) = run(&p, &DrawCache::new(0), &bindings, at);
        assert_eq!(actual, expected);
        assert_eq!(stats.0["geometry_instances_built"], built);
        assert_eq!(stats.0["geometry_hits"], 130 - built);
        if let Some(prev) = last {
            assert!(Arc::ptr_eq(draw(&prev, 1).0, draw(&actual, 1).0));
            if built == 0 {
                assert!(Arc::ptr_eq(draw(&prev, 0).0, draw(&actual, 0).0));
            }
        }
        last = Some(actual);
    }
}

#[test]
fn nested_columns_keep_outer_cursors_and_skip_unread_inputs() {
    let p = program(
        r#"vela! 0.9; params!(unused:ℝ=0, offset:ℝ=2);
        svg! "0 0 400 20" {
            for(let j=0;j<3;j++){
                for(let i=0;i<67;i++){
                    rect! $(i+(j>0 ? offset : time)) $j 1 1;
                }
            }
        }"#,
    );
    let cache = DrawCache::default();
    for (t, offset, hits) in [(0, 2., 0), (1, 2., 134), (1, 5., 67), (1, 5., 201)] {
        let at = Time(t, 1);
        let b = Bindings::from([("offset".into(), offset)]);
        let (scene, stats) = run(&p, &cache, &b, at);
        assert_eq!(scene, run(&p, &DrawCache::new(0), &b, at).0);
        assert_eq!(stats.0["geometry_hits"], hits);
    }
}

#[test]
fn column_guards_and_unchanged_outputs_preserve_signed_zero() {
    let p = program(
        r#"vela! 0.9; params!(k:ℝ[-1,1]=0);
        svg! "0 0 50 8" {
            for(let i=0;i<45;i++){circle! $i $(k*(1+time)) 1;}
        }"#,
    );
    let cache = DrawCache::default();
    for k in [0.0_f64, -0., 0.] {
        let (s, stats) = run(&p, &cache, &Bindings::from([("k".into(), k)]), Time(1, 2));
        assert_eq!(stats.0["geometry_instances_built"], 45);
        let Geometry::Circle(_, y, _) = **draw(&s, 0).0 else {
            panic!()
        };
        assert_eq!(y.to_bits(), k.to_bits());
    }
}

#[test]
fn a_cancelled_batch_never_publishes_a_partial_column() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let p = program(MOTION);
    let cache = DrawCache::default();
    let checks = AtomicUsize::new(0);
    let cancel = CancelToken::new(move || checks.fetch_add(1, Ordering::Relaxed) >= 3);
    let args = Bindings::new();
    let at = Time(2, 9);
    let error = p
        .instantiate(&args, at, &cache, &cancel, &mut Stats::default(), None)
        .unwrap_err();
    assert_eq!(error.code, "E_CANCELLED");
    let (s, stats) = run(&p, &cache, &args, at);
    assert_eq!(s, run(&p, &DrawCache::new(0), &args, at).0);
    // Publication is atomic for the complete map, including the reverse index.
    assert_eq!(stats.0["column_hits"], 0);
    assert_eq!(
        run(&p, &cache, &args, at).1 .0["column_hits"],
        s.nodes.len().div_ceil(64) as u64
    );
}

#[test]
fn unsupported_constructs_stay_in_the_vm() {
    for body in [
        "rect! 0 0 1 1 fill=$(3);",
        "rect! 0 0 1 1 fill=$unknown;",
        "rect! 0 0 1 1 fill=transparent;",
        "circle! 0 1;",
        "circle! 0 1 true;",
        "for(let i=0;i<2.5;i++){circle! $i 0 1;}",
        "const v=[0,1]; circle! $(v[0]) 0 1;",
        "const v=1; circle! $v 0 1; text! 0 0 {}",
        "const x=1; g! { circle! $x 0 1; const x=2; }",
        "const x=1; g! { const y=x, x=2; circle! $y 0 1; }",
        "const x=1, y=[x]; circle! $x 0 1;",
        "let x=1; circle! $x 0 1;",
    ] {
        let source = format!(r#"vela! 0.9; svg! "0 0 2 2" {{{body}}}"#);
        let parsed = frontend::parse_cached(&source, None).unwrap();
        let unit = ir::lower(&parsed, None, &mut Stats::default());
        assert!(
            specialize(&unit, None, None, &mut Stats::default()).is_none(),
            "{body}"
        );
    }
}

#[test]
fn invalid_domains_stop_and_dead_numeric_errors_are_lazy() {
    let p = program(
        r#"vela! 0.9;params!(n:ℕ[0,10000000]=2);
        svg! "0 0 1 1"{for(let i=0;i<n;i++){circle! $i 0 1;}}"#,
    );
    for (bound, code) in [(0.5, "E_RANGE"), (1e7, "E_LIMIT")] {
        let err = p
            .instantiate(
                &Bindings::from([("n".into(), bound)]),
                Time::default(),
                &DrawCache::default(),
                &CancelToken::default(),
                &mut Stats::default(),
                None,
            )
            .unwrap_err();
        assert_eq!(err.code, code);
    }
    let dead = program(r#"vela! 0.9;svg! "0 0 1 1" {if(false){circle! 0 0 $(1/0);}}"#);
    assert!(run(
        &dead,
        &DrawCache::default(),
        &Bindings::new(),
        Time::default()
    )
    .0
    .nodes
    .is_empty());
}

#[test]
fn one_hundred_parallel_material_bindings_share_frozen_coordinates() {
    let p = program(WATER);
    let cache = DrawCache::default();
    std::thread::scope(|scope| {
        let threads = (0..100)
            .map(|i| {
                let args = Bindings::from([("op".into(), i as f64 / 100.)]);
                let p = &p;
                let cache = &cache;
                scope.spawn(move || run(p, cache, &args, Time::default()))
            })
            .collect::<Vec<_>>();
        let results = threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>();
        for (i, (scene, _)) in results.iter().enumerate() {
            assert_eq!(scene.nodes[0].opacity, i as f64 / 100.);
            for j in 0..430 {
                assert!(Arc::ptr_eq(draw(&results[0].0, j).0, draw(scene, j).0));
            }
        }
        assert_eq!(
            results
                .iter()
                .map(|(_, s)| s.0["geometry_unique_bytes"])
                .sum::<u64>(),
            13760
        );
    });
}

/// Run in release mode with --ignored --nocapture. Alternate order every
/// round and compare full numerical scenes. Only the arithmetic plan varies.
#[test]
#[ignore = "manual timing comparison"]
fn measure_math_kernels() {
    let p = program(MOTION);
    let caches = [
        DrawCache::default().with_math_specialization(false),
        DrawCache::default(),
    ];
    let mut times = [Vec::new(), Vec::new()];
    for frame in 1..=63 {
        let mut previous = None;
        for i in [frame % 2, 1 - frame % 2] {
            let start = std::time::Instant::now();
            let (scene, stats) = run(&p, &caches[i], &Bindings::new(), Time(frame as i64, 60));
            let elapsed = start.elapsed().as_nanos();
            if frame > 3 {
                times[i].push(elapsed);
            }
            if let Some(prev) = previous {
                assert_eq!(scene, prev);
            }
            assert_eq!(stats.0["math_kernel_runs"] > 0, i == 1);
            previous = Some(scene);
        }
    }
    for (label, mut ns) in ["scalar", "feedback"].into_iter().zip(times) {
        ns.sort_unstable();
        println!("{label}: p50={} us p95={} us", ns[29] / 1000, ns[56] / 1000);
    }
}

#[test]
fn scan_emits_every_prefix_and_rebinds_final_state_in_order() {
    let p = program(
        r#"vela! 0.9; let x=0; let y=1;
        svg! "0 0 200 200" {
            for(let i=0;i<2048;i++){x+=i*.001+time; y+=x; circle! $x $y 1;}
            circle! $x $y 2;
        }"#,
    );
    let cache = DrawCache::new(8192);
    for k in [3, 0, 1, 3] {
        let (s, stats) = run(&p, &cache, &Bindings::new(), Time(k, 4));
        assert_eq!(stats.0["scan_rows"], 2048);
        // The first scalar iteration establishes the guarded loop state.
        assert_eq!(stats.0["numeric_loop_iterations"], 2047);
        assert_eq!(s.nodes.len(), 2049);
        let (mut x, mut y) = (0., 1.);
        for i in 0..=2048 {
            if i < 2048 {
                x += i as f64 * 0.001 + k as f64 / 4.;
                y += x;
            }
            let Geometry::Circle(a, b, r) = *draw(&s, i).0.as_ref() else {
                panic!()
            };
            assert_eq!([a.to_bits(), b.to_bits()], [x.to_bits(), y.to_bits()]);
            assert_eq!(r, if i == 2048 { 2. } else { 1. });
        }
    }
}

#[test]
fn style_reads_change_independently_and_stop_at_equal_values() {
    let p = program(
        r#"vela! 0.9; params!(n:ℕ[8,300]=260,cut:ℕ[0,300]=10);
    svg! "0 0 300 10" { for(let i=0;i<n;i++){
        rect! $i 0 1 1 opacity=$(i<cut ? Math.floor(time)/8 : 0);
    }}"#,
    );
    let cache = DrawCache::default();
    let mut first = None;
    for (n, cut, k, visited, changed) in [
        (260, 10, 0, 260, 260),
        (260, 10, 1, 10, 0),
        (260, 10, 2, 10, 10),
        (260, 3, 2, 260, 7),
        (260, 3, 4, 3, 3),
        (65, 3, 4, 0, 65),
        (260, 3, 4, 195, 260),
        (260, 3, 6, 3, 3),
    ] {
        let b = Bindings::from([("n".into(), n as f64), ("cut".into(), cut as f64)]);
        let (scene, s) = run(&p, &cache, &b, Time(k, 2));
        assert_eq!(s.0["map_rows_visited"], visited);
        assert_eq!(s.0["changed_rows"], changed);
        if k == 1 {
            assert_eq!(s.0["geometry_instances_built"], 0);
        }
        assert_eq!(scene, run(&p, &DrawCache::new(0), &b, Time(k, 2)).0);
        first.get_or_insert(scene);
    }
    assert_eq!(first.unwrap().nodes[0].opacity, 0.);
}

#[test]
fn closures_observe_current_prefix_then_final_state() {
    let p = program(
        r#"vela! 0.9; let x=0; function f(){return x;}
        svg! "0 0 32 32" {for(let i=0;i<17;i++){x+=1; circle! $(f()) 2 1;}
        circle! $(f()) 5 1;}"#,
    );
    let (s, _) = run(&p, &DrawCache::default(), &Bindings::new(), Time::default());
    let mut xs = vec![];
    s.nodes.visit_geometry(|g| {
        if let Geometry::Circle(x, ..) = g {
            xs.push(*x)
        }
    });
    assert_eq!(xs, (1..=17).chain([17]).map(f64::from).collect::<Vec<_>>());
}

#[test]
fn archive_decoding_recovers_block_slots_without_parser_identity() {
    let shapes = "circle! 4 5 1;".repeat(257);
    for (body, paged) in [
        ("for(let i=0;i<257;i++){circle! $(i+time) 5 1;}", false),
        (shapes.as_str(), true),
    ] {
        let text =
            format!("vela! 0.9; params!(extra:ℝ[0,1]=0); /*湖*/ svg! \"0 0 32 32\" {{{body}}}");
        let build = || {
            ir::lower(
                &frontend::parse_cached(&text, None).unwrap(),
                None,
                &mut Stats::default(),
            )
        };
        let original = build();
        let bytes = serde_json::to_vec(&original).unwrap();
        let mut decoded: ir::Program = serde_json::from_slice(&bytes).unwrap();
        decoded.restore_positions(&text);
        assert_eq!(decoded.block.code[0].id, None);
        assert_eq!(decoded.pages().is_some(), paged);
        for unit in [&build(), &decoded] {
            assert_eq!(serde_json::to_vec(unit).unwrap(), bytes);
        }
        let observe = |unit: &ir::Program| {
            let p = specialize(unit, None, None, &mut Stats::default()).unwrap();
            run(&p, &DrawCache::default(), &Bindings::new(), Time(1, 2))
        };
        let (a, work) = observe(&original);
        let (b, replay) = observe(&decoded);
        assert_eq!(a, b);
        for key in [
            "scene_pages_reused",
            "scene_nodes_evaluated",
            "program_ops",
            "specialized_instances",
        ] {
            assert_eq!(work.0[key], replay.0[key], "{key}");
        }
    }
}

#[test]
fn mixed_map_storage_survives_group_and_siblings() {
    let p = program(
        r#"vela! 0.9; svg! "0 0 64 16" {
        g! { rect! 0 0 1 1; for (let i=0; i<65; i++) { circle! $i 0 1; } }
        for (let j=0; j<65; j++) { circle! $j 1 1; }
        rect! 128 0 1 1;
    }"#,
    );
    let observe = |store| run(&p, &store, &Bindings::new(), Time::default()).0;
    let scene = observe(DrawCache::default());
    assert_eq!(scene.nodes.fragments().count(), 3);
    let NodeKind::Group(children) = &scene.nodes.authored().next().unwrap().kind else {
        panic!("expected group")
    };
    assert!(children.has_columns());
    assert_eq!(scene, observe(DrawCache::new(0)));
}

#[test]
fn hot_geometry_pages_preserve_origins_bits_change_masks_and_tail() {
    let source = r#"vela! 0.9; svg! "0 0 256 128" {
        for(let i=7;i<202;i++){
            circle! $((i-97)*(time-2)*0) $(i%53+time*(i%2)) 3 fill=#336699 opacity=.4;
        }
    }"#;
    let p = program(source);
    let cache = DrawCache::new(256);
    let mut prev: Option<Vec<[u64; 3]>> = None;
    for k in [0, 5, 2, 1, 2, 0] {
        let at = Time(k, 1);
        let (a, stats) = run(&p, &cache, &Bindings::new(), at);
        let (b, _) = run(&p, &DrawCache::new(0), &Bindings::new(), at);
        assert_eq!(a, b);
        assert!(stats.0["packed_geometry_pages"] >= 2);
        assert_eq!(stats.0["scene_steps"], 391);
        let rows = |s: &Scene| {
            (0..195)
                .map(|i| {
                    assert_eq!(s.nodes[i].origin, source.find("circle").unwrap());
                    let Geometry::Circle(x, y, r) = **draw(s, i).0 else {
                        panic!()
                    };
                    [x, y, r].map(f64::to_bits)
                })
                .collect::<Vec<_>>()
        };
        let current = rows(&a);
        assert_eq!(current, rows(&b));
        if let Some(old) = prev {
            let expected = old.iter().zip(&current).filter(|(a, b)| a != b).count();
            assert_eq!(stats.0["changed_rows"], expected as u64);
            assert_eq!(stats.0["geometry_hits"], (195 - expected) as u64);
        }
        prev = Some(current);
    }
    let edited = program(&source.replace("#336699", "#ddbb22"));
    let (repainted, stats) = run(&edited, &cache, &Bindings::new(), Time::default());
    assert_eq!(stats.0["geometry_instances_built"], 0);
    assert_eq!(draw(&repainted, 111).1, [221, 187, 34, 255]);
}

#[test]
fn rejected_geometry_pages_replay_in_source_order() {
    for expr in [
        "circle! $(1/(101-i)) $(1/(86-i)) 1;",
        "rect! $(i+time+10) 2 $(78-i) 3;",
    ] {
        let src = format!(r#"vela! 0.9; svg! "0 0 200 16" {{for(let i=0;i<195;i++){{{expr}}}}}"#);
        let p = program(&src);
        let error = |capacity| {
            p.instantiate(
                &Bindings::new(),
                Time(1, 1),
                &DrawCache::new(capacity),
                &CancelToken::default(),
                &mut Stats::default(),
                None,
            )
            .unwrap_err()
        };
        let (actual, reference) = (error(256), error(0));
        assert_eq!(
            (actual.code, actual.origin),
            (reference.code, reference.origin)
        );
    }
}
