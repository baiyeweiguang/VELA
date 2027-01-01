//! Each warm build is compared with a fresh compilation of the same edit.
use super::*;
use crate::Options;
use std::{fs, hash::BuildHasher, path::PathBuf};

#[test]
fn resident_fragment_admission_is_only_a_hint() {
    let history = Fragments::default();
    let limit = history.reservation();
    // Both writers pass the check. Only the first publication may fill the
    // reservation. An exact fit is allowed, but even one more byte is not.
    let allocation = limit - store::ENTRY_OVERHEAD;
    let meta = json!({"allocation": allocation});
    assert!(!history.admits_fragment("too big", &json!({"allocation": allocation + 1})));
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for value in ["first", "second"] {
            let history = history.clone();
            let meta = meta.clone();
            let barrier = &barrier;
            scope.spawn(move || {
                let mut vm = Execution::new(Options::default());
                vm.cache.fragments = Some(history.clone());
                assert!(history.admits_fragment("same", &meta));
                assert!(history.admits_fragment("other", &meta));
                barrier.wait();
                for key in ["same", "other"] {
                    store::put(
                        &mut vm,
                        key.into(),
                        "macro",
                        value.into(),
                        vec![],
                        Product::Scene(Fragment {
                            nodes: vec![],
                            frames: vec![],
                            writes: vec![],
                        }),
                        meta.clone(),
                    );
                }
            });
        }
    });
    let mut vm = Execution::new(Options::default());
    vm.cache.fragments = Some(history.clone());
    assert!(!history.admits_fragment("other", &json!({})));
    assert!(store::candidates(&mut vm, "other").is_empty());
    let rows = store::candidates(&mut vm, "same");
    assert_eq!(rows.len(), 1);
    // PCM alone may evict. A reader already holding the row can still use it.
    store::put(
        &mut vm,
        "pcm".into(),
        "pcm",
        String::new(),
        vec![],
        Product::Pcm(vec![0.]),
        Json::Null,
    );
    assert!(store::candidates(&mut vm, "same").is_empty());
    assert!(!history.admits_fragment("pcm", &json!({})));
    assert!(history.admits_fragment("same", &json!({})));
    assert!(matches!(
        &*store::get(&mut vm, "same", &rows[0]).unwrap(),
        Product::Scene(_)
    ));
}

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let id = std::collections::hash_map::RandomState::new().hash_one(std::process::id());
        let dir = std::env::temp_dir().join(format!("vela-cache-test-{id:016x}"));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn build(&self, source: &str, mut options: Options) -> Json {
        let mut fresh = Execution::new(options.clone());
        let reference = fresh.compile(crate::Output::SVG, source).unwrap();
        options.cache = Some(self.0.clone());
        let mut cached = Execution::new(options);
        let output = cached.compile(crate::Output::SVG, source).unwrap();
        assert_eq!(reference, output);
        assert_eq!(fresh.audio.pcm, cached.audio.pcm);
        let mut before = fresh.manifest(&reference);
        let mut after = cached.manifest(&output);
        // A persistent PCM hit skips the per-build audio cache.
        for report in [&mut before, &mut after] {
            if let Some(audio) = report.get_mut("audio") {
                audio.as_object_mut().unwrap().remove("cache_hits");
            }
        }
        for key in [
            "budget_used",
            "origins",
            "inspection",
            "pending",
            "duplicates",
            "svg_optimization",
            "audio",
            "backend3d",
            "random_position",
            "random_calls",
            "seed",
            "active_seed",
        ] {
            assert_eq!(before[key], after[key], "{key}: {}", cached.cache_stats);
        }
        cached.save_cache().unwrap();
        cached.cache_stats.clone()
    }
    fn check(&self, source: &str) -> Json {
        self.build(source, Options::default())
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn selective_reads_and_undo() {
    let dir = Directory::new();
    let code="vela! 0.4; const x=10,y=10,left=true; function select(){return Math.floor((left?x:y)/10);} const r=select(); svg! {g! {circle! 10 10 $r;}}";
    dir.check(code);
    assert_eq!(dir.check(&code.replace("y=10", "y=40"))["function_hits"], 1);
    let changed = code.replace("true", "false").replace("y=10", "y=11");
    let stats = dir.check(&changed);
    assert_eq!(stats["unchanged"], 1);
    assert_eq!(stats["visual_hits"], 1);
    assert_eq!(dir.check(code)["function_hits"], 1);
}

#[test]
fn loops_replay_mutable_cells_and_keep_aliases() {
    let dir = Directory::new();
    let code="vela! 0.4; let a=1,b=2; const values=[], alias=values, read=()=>a+b; for(let i=0;i<12;i++){const next=a+b; a=b; b=next; values.push([i,a]);} svg! {polyline! $alias; circle! $(read()) 0 5;}";
    dir.check(code);
    assert_eq!(dir.check(&code.replace("0 5;", "0 6;"))["loop_hits"], 1);
    assert!(dir.check(&code.replace("b=2", "b=3"))["loop_hits"].is_null());
    let alias="vela! 0.4; let a=0; const data=[1]; for(let i=0;i<2;i++){a=data;} a[0]=4; svg! {circle! $(data[0]) 1 2;}";
    dir.check(alias);
    assert!(dir.check(alias)["loop_hits"].is_null());
}

#[test]
fn macro_instances_and_relocated_origins() {
    let dir = Directory::new();
    let code =
        "vela! 0.4; macro dot(x){g! {use! #unknown x=$x;}} svg! {for(const x of [2,4,6]){dot(x);}}";
    dir.check(code);
    let moved = format!(
        "// moved\n{}",
        code.replace("2,4,6", "2,45,6").replace("use", "   use")
    );
    assert_eq!(dir.check(&moved)["macro_hits"], 2);
}

#[test]
fn single_statement_and_time_literals_reuse_visual_fragment() {
    let dir = Directory::new();
    let original = r#"vela! 0.7;
        macro pulse(d) {
            if (d > 0) { circle! 0 0 $(2*d); }
        }
        svg! { g! { pulse(.32); } }"#;
    let edited = original
        .replace("{ circle! 0 0 $(2*d); }", "circle! 0 0 $(2*d);")
        .replace(".32", "320ms");
    // The enclosing group caches the entire expansion, including pulse.
    assert_eq!(dir.check(original)["visual_stores"], 1);
    assert_eq!(dir.check(&edited)["visual_hits"], 1);
}

#[test]
fn shorthand_reuses_macro_with_current_field_paths() {
    let dir = Directory::new();
    let long = r#"vela! 0.7;
        const theme2 = {dot: {fill: "red", stroke: "black"}};
        macro draw(p2) { circle! $(p2.xy[0]) .5 $(p2.r) ...$(theme2.dot); }
        svg! { draw({xy:[4,5],r:3}); }"#;
    let short = long
        .replace("$(p2.xy[0])", "$p2.xy[0]")
        .replace("$(p2.r)", "$p2.r")
        .replace("...$(theme2.dot)", "...$theme2.dot");
    dir.check(long);
    for compact in [true, false] {
        let formatted = crate::frontend::format_source(&short, compact).unwrap();
        assert!(formatted.contains("$p2.xy[0] .5 $p2.r ...$theme2.dot"));
        // Directory::check compares the entire inspection with a fresh build.
        assert_eq!(dir.check(&formatted)["macro_hits"], 1);
    }
}

#[test]
fn imported_initializer_and_macro() {
    let dir = Directory::new();
    let code = "vela! 0.5; import {draw} from art; svg!{draw();}";
    let mut opts = Options::default();
    opts.modules.insert("art.vela".into(),"vela! 0.5; const [x,y]=[2,3]; const n=x+y,points=Array.from({length:3},(_,i)=>[i,n]); export macro draw(){polyline! $points;}".into());
    dir.build(code, opts.clone());
    let stats = dir.build(code, opts);
    assert_eq!(stats["module_const_hits"], 2);
    assert_eq!(stats["macro_hits"], 1);
}

#[test]
#[cfg(feature = "media")]
fn projection_and_current_camera() {
    let dir = Directory::new();
    let code = r#"vela! 0.9; import * as d from "std:3d";
    const cam={eye:[0,0,10],fx:80,fy:80,orbit:20,cx:50,cy:50};
    svg! "0 0 100 100" {d.scene! camera=$cam {d.line! $({x1:-1,y1:1,z1:0,x2:1,y2:1,z2:0});} g! {circle! $(d.project(cam,[1,0,0])[0]) 50 2;}}"#;
    dir.check(code);
    let stats = dir.check(&format!("  {code}"));
    assert_eq!(stats["projection_hits"], 1);
    assert_eq!(stats["visual_hits"], 1);
    // Inserting a sibling changes the paint-order base on a cache hit.
    let stats = dir.check(&code.replace("d.scene!", "circle! 1 1 1; d.scene!"));
    assert_eq!(stats["projection_hits"], 1);
    let stats = dir.check(&code.replace("0,0,10]", "0,0,20]"));
    assert!(stats["projection_hits"].is_null());
    assert!(stats["visual_hits"].is_null());
}

#[test]
#[cfg(feature = "media")]
fn loop_waveforms_survive_edits_beyond_history() {
    let dir = Directory::new();
    let code = r#"vela! 0.7; import {pcm as toPCM} from "std:audio";
        const notes = [1,2,3,4,5,6,7,8,9,10,11,12];
        svg! {
            for (const [i, note] of notes.entries()) {
                sound! $(toPCM('1ms',s => note / 100)) begin=$(i * .002);
            }
        }"#;
    assert_eq!(dir.check(code)["pcm_stores"], 12);
    assert_eq!(dir.check(code)["pcm_hits"], 12);

    let edited = code.replace("5,6,7", "5,60,7");
    let stats = dir.check(&edited);
    assert_eq!(stats["pcm_hits"], 11);
    assert_eq!(stats["pcm_stores"], 1);
    assert_eq!(dir.check(code)["pcm_hits"], 12);

    // Inserting a repeated note shifts every start time and event index.
    let shifted = code.replace("[1,2", "[12,1,2");
    assert_eq!(dir.check(&shifted)["pcm_hits"], 13);
}

#[test]
#[cfg(feature = "media")]
fn event_local_pcm_and_effects() {
    let dir = Directory::new();
    let code="vela! 0.5; import {pcm} from \"std:audio\"; const level=.08, helper=x=>level*x; const wave=(s,n)=>[helper(s),helper(n%4)]; svg!{ sound! $(pcm(.004,wave,2)); sound! $(pcm(.004,wave,2)) begin=.1;}";
    dir.check(code);
    assert_eq!(
        dir.check(&code.replace("begin=.1", "begin=.2"))["pcm_hits"],
        2
    );
    let write="vela! 0.5; import {pcm as toPCM} from \"std:audio\"; let v=0; const tone=s=>{v+=.001;return v;}; svg! {g! { sound! $(toPCM('1ms',tone)); circle! $v 0 1; } circle! $v 0 1;}";
    dir.check(write);
    assert!(dir.check(write)["pcm_hits"].is_null());
}

#[test]
fn random_budget_and_corrupt_products() {
    let dir = Directory::new();
    let code = "vela! 0.5; svg! {g! {circle! $(Math.random()) 1 2;} circle! $(Math.random()) 2 2;}";
    let mut opts = Options {
        seed: Some(2),
        ..Options::default()
    };
    dir.build(code, opts.clone());
    assert_eq!(dir.build(code, opts.clone())["visual_hits"], 1);
    opts.seed = Some(3);
    assert!(dir.build(code, opts.clone())["visual_hits"].is_null());
    for id in object_names(&dir.0) {
        fs::write(dir.0.join("objects").join(id), "corrupt").unwrap();
    }
    assert_eq!(dir.build(code, opts.clone())["invalid"], 1);
    fs::write(dir.0.join("dep-graph.bin"), "truncated").unwrap();
    assert!(dir.build(code, opts)["visual_hits"].is_null());
}

#[test]
fn replay_keeps_nested_clocks_readonly_and_duration_available() {
    let dir = Directory::new();
    let source = "vela! 0.9; duration! 2s; function phase(){return {clock:timeline(1,2)};} const a=phase(); svg! {circle! $(a.clock.time) 0 1;}";
    dir.check(source);
    let options = Options {
        cache: Some(dir.0.clone()),
        ..Default::default()
    };
    let mut warm = Execution::new(options.clone());
    warm.compile(crate::Output::SVG, source).unwrap();
    assert_eq!(warm.duration, Some(2.0));
    assert_eq!(warm.cache_stats["function_hits"], 1);
    let edited = source.replace(" svg", " a.clock.time=7; svg");
    let mut changed = Execution::new(options);
    let err = changed.compile(crate::Output::SVG, &edited).unwrap_err();
    assert_eq!(err.code, "E_READONLY");
}

#[test]
fn qualified_tags_track_the_module_and_its_effects() {
    let dir = Directory::new();
    let tag = crate::ir::StmtKind::Element("ui.dot".into(), vec![].into(), None);
    let key = Code::instructions(&tag).unwrap();
    assert!(key.names.contains("ui"));
    assert!(!key.names.contains("ui.dot"));
    let source = "vela! 0.9; import * as ui from art; macro stamp(){ui.dot!;} svg! {stamp();}";
    for body in [
        "circle! 1 2 3;",
        "circle! 1 2 4;",
        "circle! 1 2 4; sound! $(toPCM('1ms',s=>.125));",
    ] {
        let mut opts = Options::default();
        opts.modules.insert(
            "art.vela".into(),
            format!("vela! 0.9; import {{pcm as toPCM}} from \"std:audio\"; export function dot(){{ fragment {{{body}}} }}"),
        );
        #[cfg(not(feature = "media"))]
        if body.contains("sound!") {
            opts.cache = Some(dir.0.clone());
            let error = Execution::new(opts)
                .compile(crate::Output::SVG, source)
                .unwrap_err();
            assert_eq!(error.code, "E_UNSUPPORTED");
            assert_eq!(error.file, Some(1));
            assert_eq!(
                error.at,
                format!("vela! 0.9; import {{pcm as toPCM}} from \"std:audio\"; export function dot(){{ fragment {{{body}}} }}")
                    .find("sound!")
                    .unwrap()
            );
            continue;
        }
        dir.build(source, opts.clone());
        dir.build(source, opts);
    }
}
