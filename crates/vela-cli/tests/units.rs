//! Each call starts a new process. No module cache, Node executable or
//! frontend state can travel between the compiler, linker and player.
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn run(dir: &Path, args: &[&str], status: i32) -> Vec<u8> {
    let output = Command::new(env!("CARGO_BIN_EXE_vela"))
        .current_dir(dir)
        .env("PATH", "")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(status),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    if status == 0 {
        output.stdout
    } else {
        output.stderr
    }
}

fn unit(dir: &Path, name: &str, body: &str, out: &str) {
    let file = dir.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, body).unwrap();
    run(
        dir,
        &["build", "--unit", name, "--module-root", ".", "-o", out],
        0,
    );
    fs::remove_file(file).unwrap();
}

#[test]
fn source_free_relink_keeps_the_caller_and_provenance() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    let main = r#"vela! 0.9;
import {dot as mark, x} from "../parts.vela";
svg! "0 0 30 20" {mark(x(4));}"#;
    let part = r#"vela! 0.7; import {pcm as toPCM} from "std:audio";
export function x(n){return n+3;}
export macro dot(u){circle! $u 6 3 fill=red id=lamp; sound! $(toPCM('2ms',s=>.125));}"#;
    #[cfg(not(feature = "media"))]
    let part = &part.replace("sound! $(toPCM('2ms',s=>.125));", "");
    unit(dir, "src/main.vela", main, "entry.vprog");
    let original = fs::read(dir.join("entry.vprog")).unwrap();
    assert!(original.starts_with(b"VELA/0.9.0/unit-2 "));
    unit(dir, "parts.vela", part, "one.vprog");
    unit(dir, "parts.vela", &part.replace("n+3", "n+9"), "two.vprog");
    for (dep, folder, expected) in [("one.vprog", "first", "7"), ("two.vprog", "second", "13")] {
        let filename = format!("{folder}/app.vprog");
        run(dir, &["link", "entry.vprog", dep, "-o", &filename], 0);
        let alone = dir.join(folder);
        assert_eq!(fs::read_dir(&alone).unwrap().count(), 1);
        run(
            &alone,
            &[
                "export",
                "app.vprog",
                "-o",
                "image.svg",
                "--manifest",
                "map.json",
            ],
            0,
        );
        let svg = fs::read_to_string(alone.join("image.svg")).unwrap();
        assert!(svg.contains(&format!("cx=\"{expected}\"")));
        #[cfg(feature = "media")]
        {
            run(&alone, &["export", "app.vprog", "-o", "clip.wav"], 0);
            let wave = fs::read(alone.join("clip.wav")).unwrap();
            assert_eq!(wave.len(), 44 + 96 * 4);
        }
        let loc = run(
            &alone,
            &[
                "locate",
                "image.svg",
                "--id",
                "lamp",
                "--manifest",
                "map.json",
            ],
            0,
        );
        let loc: Value = serde_json::from_slice(&loc).unwrap();
        assert_eq!(loc["file"], "parts.vela");
        assert_eq!(loc["line"], 3);
        assert_eq!(loc["calls"][0]["file"], "src/main.vela");
    }
    assert_eq!(original, fs::read(dir.join("entry.vprog")).unwrap());
    #[cfg(feature = "media")]
    assert_eq!(
        fs::read(dir.join("first/clip.wav")).unwrap(),
        fs::read(dir.join("second/clip.wav")).unwrap()
    );
}

#[test]
fn diamond_matches_ordinary_build_with_one_initializer_per_module() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    let files = [
        ("main.vela", "vela! 0.9; import {a} from one; import {b} from \"./sub/two.vela\"; svg! count=$(String(a===b)) { characters! $(a.join(\"-\")); }", "entry.vprog"),
        ("one.vela", "vela! 0.9; import {list} from shared; const init=list.push(\"a\"); export const a=list;", "one.vprog"),
        ("sub/two.vela", "vela! 0.9; import {list} from \".././shared.vela\"; const init=list.push(\"b\"); export const b=list;", "two.vprog"),
        ("shared.vela", "vela! 0.9; export const list=[];", "shared.vprog"),
    ];
    for (name, source, out) in files {
        unit(dir, name, source, out);
    }
    let linked = run(
        dir,
        &[
            "link",
            "entry.vprog",
            "two.vprog",
            "shared.vprog",
            "one.vprog",
            "-o",
            "-",
        ],
        0,
    );
    assert!(linked.starts_with(b"VELA/0.9.0/linked-2 "));
    fs::write(dir.join("app.vprog"), &linked).unwrap();
    let svg = run(
        dir,
        &["export", "app.vprog", "-o", "-", "--manifest", "m.json"],
        0,
    );
    assert!(String::from_utf8_lossy(&svg).contains("count=\"true\">a-b</svg>"));
    let meta: Value = serde_json::from_slice(&fs::read(dir.join("m.json")).unwrap()).unwrap();
    assert_eq!(meta["sources"].as_array().unwrap().len(), 4);
    assert_eq!(meta["budget_used"]["modules"], 3);
    assert_eq!(meta["budget_used"]["module_depth"], 2);
    for (name, source, _) in files {
        fs::write(dir.join(name), source).unwrap();
    }
    assert_eq!(linked, run(dir, &["build", "main.vela", "-o", "-"], 0));
    assert_eq!(
        svg,
        run(
            dir,
            &["export", "main.vela", "-o", "-", "--manifest", "s.json"],
            0
        )
    );
    let direct: Value = serde_json::from_slice(&fs::read(dir.join("s.json")).unwrap()).unwrap();
    assert_eq!(meta["budget_used"], direct["budget_used"]);

    // Give both siblings substantial independent bodies. Their initializers
    // mutate the same object and must still run exactly once, in source order.
    for (name, source, _) in &files[1..3] {
        let body = "x=(x+1)*.99;".repeat(400);
        fs::write(
            dir.join(name),
            format!("{source} function tune(x){{{body}return x;}}"),
        )
        .unwrap();
    }
    let build = |jobs| run(dir, &["build", "main.vela", "--jobs", jobs, "-o", "-"], 0);
    assert_eq!(build("1"), build("4"));
    assert_eq!(svg, run(dir, &["export", "main.vela", "-j4", "-o", "-"], 0));

    // The shared leaf consumes the last bytes before the prefetched file.
    let total: u64 = files
        .iter()
        .map(|(name, ..)| fs::metadata(dir.join(name)).unwrap().len())
        .sum();
    let limit = (total - 5).to_string();
    let fail = |jobs| {
        run(
            dir,
            &[
                "build",
                "main.vela",
                "-j",
                jobs,
                "--max-source-bytes",
                &limit,
                "--json-errors",
                "-o",
                "app.vprog",
            ],
            1,
        )
    };
    let err = fail("1");
    assert_eq!(err, fail("4"));
    assert_eq!(
        serde_json::from_slice::<Value>(&err).unwrap()["code"],
        "E_BUDGET"
    );
    assert_eq!(fs::read(dir.join("app.vprog")).unwrap(), linked);
}

#[test]
fn link_failures_are_atomic_and_never_resolve_source() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    unit(
        dir,
        "main.vela",
        "vela! 0.9;import {n} from a;svg! x=$n;",
        "main.vprog",
    );
    unit(dir, "a.vela", "vela! 0.9;export const n=2;", "a.vprog");
    unit(
        dir,
        "a.vela",
        "vela! 0.9;const n=missing; export const m=2;",
        "private.vprog",
    );
    unit(
        dir,
        "a.vela",
        "vela! 0.9;import {b} from other;export const n=b;",
        "cycle.vprog",
    );
    unit(
        dir,
        "other.vela",
        "vela! 0.9;import {n} from a;export const b=n;",
        "other.vprog",
    );
    unit(
        dir,
        "a.vela",
        "vela! 0.9;export const n=2;svg!;",
        "scene.vprog",
    );
    fs::write(dir.join("a.vela"), "vela! 0.9;export const n=123;").unwrap();
    fs::write(dir.join("app.vprog"), "previous").unwrap();
    for (inputs, code) in [
        (&["main.vprog"][..], "E_IMPORT_NOT_FOUND"),
        (&["main.vprog", "private.vprog"], "E_EXPORT"),
        (&["main.vprog", "scene.vprog"], "E_MODULE"),
        (&["main.vprog", "a.vprog", "a.vprog"], "E_MODULE"),
        (&["main.vprog", "a.vprog", "other.vprog"], "E_MODULE"),
        (&["a.vprog", "main.vprog"], "E_MODULE"),
        (
            &["main.vprog", "cycle.vprog", "other.vprog"],
            "E_IMPORT_CYCLE",
        ),
        (&["main.vprog", "a.vprog", "--max-modules", "0"], "E_BUDGET"),
        (
            &["main.vprog", "a.vprog", "--max-module-depth", "0"],
            "E_BUDGET",
        ),
        (
            &["main.vprog", "a.vprog", "--max-source-bytes", "44"],
            "E_BUDGET",
        ),
        (
            &["main.vprog", "a.vprog", "--max-export-bytes", "4"],
            "E_BUDGET",
        ),
    ] {
        let args = [&["link"][..], inputs, &["--json-errors", "-o", "app.vprog"]].concat();
        let err: Value = serde_json::from_slice(&run(dir, &args, 1)).unwrap();
        assert_eq!(err["code"], code, "{args:?}: {err}");
        assert_eq!(fs::read(dir.join("app.vprog")).unwrap(), b"previous");
    }
    for cmd in ["export", "check"] {
        let err = run(dir, &[cmd, "main.vprog", "--json-errors"], 1);
        assert_eq!(
            serde_json::from_slice::<Value>(&err).unwrap()["code"],
            "E_PROGRAM"
        );
    }
    run(dir, &["link", "main.vprog", "a.vprog", "-o", "a.vprog"], 2);
    let err = run(
        dir,
        &[
            "link",
            "main.vprog",
            "cycle.vprog",
            "-o",
            "-",
            "--json-errors",
        ],
        1,
    );
    let err: Value = serde_json::from_slice(&err).unwrap();
    assert_eq!(err["file"], "a.vela");
    assert_eq!(err["imports"][0]["file"], "main.vela");
}

#[cfg(feature = "scene")]
fn snapshot(dir: &Path, source: &str, start: &str, stem: &str) {
    run(
        dir,
        &[
            "export",
            source,
            "--no-cache",
            "--start",
            start,
            "-o",
            &format!("{stem}.svg"),
            "--manifest",
            &format!("{stem}.json"),
        ],
        0,
    );
}

#[cfg(feature = "scene")]
fn locate(dir: &Path, svg: &str, selector: &str, target: &str) -> Value {
    serde_json::from_slice(&run(dir, &["locate", svg, selector, target], 0)).unwrap()
}

#[cfg(feature = "scene")]
#[test]
fn snapshots_keep_the_source_map_and_reject_unrelated_files() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    let main = "vela! 0.9;\nfunction d(x,c){ fragment {circle! $x 1 1 fill=$c id=dot;} }svg!{const a=d(2,\"red\");emit! $(a);}";
    let motion = "vela! 0.9;\nduration! 2s;svg! \"0 0 20 20\"{circle! $(1+2*time) 1 1 id=dot;}";
    for (src, stem) in [(main, "still"), (motion, "motion")] {
        let path = format!("{stem}.vela");
        fs::write(dir.join(&path), src).unwrap();
        let whole = format!("{stem}.vprog");
        run(dir, &["build", &path, "-o", &whole], 0);
        snapshot(dir, &path, "1", stem);
        let svg = format!("{stem}.svg");
        let live = locate(dir, &svg, "--id", "dot");
        assert_eq!(live["name"], "circle");
        assert_eq!(live, locate(dir, &svg, "--index", "1"));
        unit(dir, &path, src, "single.vprog");
        run(dir, &["link", "single.vprog", "-o", "app.vprog"], 0);
        for archive in [&whole, "app.vprog"] {
            snapshot(dir, archive, "1", stem);
            let spot = locate(dir, &svg, "--index", "1");
            assert_eq!(spot["file"], path);
            assert_eq!(spot["program"], archive);
            assert_eq!(spot["id"], "dot");
            assert_eq!(spot["offset"], live["offset"]);
            assert_eq!(spot, locate(dir, &svg, "--id", "dot"));
            if stem == "still" {
                assert_eq!(spot["calls"][0]["name"], "d");
                assert_eq!(spot["calls"][0]["args"]["c"], "red");
                let fill = &spot["fields"]["fill"]["argument"];
                assert_eq!(fill["file"], path);
                assert_eq!(fill["offset"], src.find("\"red\"").unwrap());
            } else {
                assert!(fs::read_to_string(dir.join(&svg))
                    .unwrap()
                    .contains("cx=\"3\""));
            }
        }
    }
    // The first SVG still has exactly the right bytes, but its archive has
    // been replaced. A manifest paired with another pose must also fail.
    for args in [
        vec!["locate", "still.svg", "--id", "dot"],
        vec![
            "locate",
            "motion.svg",
            "--manifest",
            "still.json",
            "--id",
            "dot",
        ],
    ] {
        let err = run(dir, &args, 1);
        assert!(String::from_utf8_lossy(&err).contains("SHA-256 mismatch"));
    }
    snapshot(dir, "app.vprog", "0", "other");
    let err = run(
        dir,
        &[
            "locate",
            "motion.svg",
            "--manifest",
            "other.json",
            "--index",
            "1",
        ],
        1,
    );
    assert!(String::from_utf8_lossy(&err).contains("SHA-256 mismatch"));
}

#[cfg(feature = "scene")]
#[test]
fn sampled_library_calls_trace_the_selected_color_after_removing_sources() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    let main = r#"vela! 0.9;import * as ui from lib;
    svg! "0 0 30 20"{g! id=A{ui.Dot! 1 c="red";}g! id=B{ui.Dot! 4 c="blue";}}"#;
    let lib =
        "vela! 0.9;export function Dot(x,c){ fragment {circle! $(x+time) 2 1 fill=$c id=dot;} }";
    unit(dir, "main.vela", main, "main.vprog");
    unit(dir, "lib.vela", lib, "lib.vprog");
    run(
        dir,
        &["link", "main.vprog", "lib.vprog", "-o", "app.vprog"],
        0,
    );
    snapshot(dir, "app.vprog", "1", "pose");
    let path = dir.join("pose.svg");
    for (id, color) in [("A.dot", "red"), ("B.dot", "blue")] {
        let spot = locate(dir, "pose.svg", "--id", id);
        assert_eq!(spot["file"], "lib.vela");
        let call = &spot["calls"][0];
        assert_eq!(call["file"], "main.vela");
        assert_eq!(call["args"]["c"], color);
        let arg = &spot["fields"]["fill"]["argument"];
        assert_eq!(arg["file"], "main.vela");
        assert_eq!(arg["offset"], main.find(&format!("\"{color}\"")).unwrap());
    }
    let svg = fs::read_to_string(&path).unwrap();
    fs::write(path, svg.replace("blue", "cyan")).unwrap();
    let err = run(dir, &["locate", "pose.svg", "--id", "B.dot"], 1);
    assert!(String::from_utf8_lossy(&err).contains("SHA-256 mismatch"));
}

#[cfg(feature = "scene")]
#[test]
fn sampled_branches_trace_only_their_emitted_elements() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    let main = r#"vela! 0.9;svg! "0 0 30 20"{
        if(time<0.5) circle! 2 1 1 id=first;
        rect! 5 1 3 1 id=second fill=blue;
    }"#;
    fs::write(dir.join("main.vela"), main).unwrap();
    for (start, index) in [("0", 2), ("1", 1)] {
        snapshot(dir, "main.vela", start, "pose");
        let spot = locate(dir, "pose.svg", "--id", "second");
        assert_eq!(spot["name"], "rect");
        assert_eq!(spot["index"], index);
        assert_eq!(spot["offset"], main.find("rect").unwrap());
        assert_eq!(spot["fields"]["fill"]["offset"], main.find("fill").unwrap());
    }
}

#[test]
fn explicit_children_defaults_and_named_rest() {
    let dir = tempfile::tempdir().unwrap();
    unit(
        dir.path(),
        "main.vela",
        r#"vela! 0.9;
import {assert} from "std:error";
function item(x=9){x}
function pack(children=[1]){fragment {circle! $(children.length) 2 3;}}
function rest(a,...xs,**attrs){xs.length+attrs.b}
assert(rest(2,3,4,b:5)===7,"rest");
assert(item(undefined)===9 && item(null)===null,"default");
svg! "0 0 10 10" {pack!; pack! {} pack! {item(88); emit! $(undefined); emit! $(null); item! $(false); item! 0; item! "";}}"#,
        "entry.vprog",
    );
    run(dir.path(), &["link", "entry.vprog", "-o", "app.vprog"], 0);
    run(dir.path(), &["export", "app.vprog", "-o", "result.svg"], 0);
    assert_eq!(
        fs::read_to_string(dir.path().join("result.svg")).unwrap(),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><circle cx="1" cy="2" r="3"/><circle cx="0" cy="2" r="3"/><circle cx="4" cy="2" r="3"/></svg>"#
    );
}

#[test]
fn named_signature_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    unit(
        dir,
        "main.vela",
        r#"vela! 0.9; import {f} from "./lib.vela"; svg! {circle! $(f(x:3)) 4 5;}"#,
        "main.vprog",
    );
    unit(
        dir,
        "lib.vela",
        "vela! 0.9; export function f(x){x}",
        "lib.vprog",
    );
    run(
        dir,
        &["link", "main.vprog", "lib.vprog", "-o", "ok.vprog"],
        0,
    );
    unit(
        dir,
        "lib.vela",
        "vela! 0.9; export function f(y){y}",
        "lib.vprog",
    );
    let err = run(
        dir,
        &["link", "main.vprog", "lib.vprog", "-o", "bad.vprog"],
        1,
    );
    assert!(String::from_utf8_lossy(&err).contains("parameter x"));
}

#[cfg(feature = "media")]
#[test]
fn interchangeable_projection_libraries() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let library = r#"vela! 0.9;
export function point(p){p}
export function project(c,p){const z=c.eye[2]-p[2]; [50+c.fx*p[0]/z,50-c.fy*p[1]/z]}
export function scene(camera,children){fragment{for(const p of children){const q=project(camera,[p.x,p.y,p.z]);circle! fill=$p.fill r=$p.r cx=$q[0] cy=$q[1];}}}"#;
    let user = r#"vela! 0.9;
import * as v from "./tiny2.vela";
const cam={eye:[0,0,10],fx:100,fy:100,cx:50,cy:50};
svg! "0 0 100 100" {
 v.scene! camera=$cam {
 v.point! $({x:1,y:0,z:0,r:3,fill:"red"});
 v.point! $({x:-1,y:1,z:0,r:2,fill:"blue"});
 }
 const q=v.project(cam,[1,0,0]);circle! $q[0] $q[1] 1;
}"#;
    for grouped in [false, true] {
        let source = if grouped {
            user.replace(" v.scene!", " g! { v.scene!")
                .replace(" }\n const q", " } }\n const q")
        } else {
            user.to_owned()
        };
        let mut pairs = vec![];
        for entry in [source.clone(), source.replace("./tiny2.vela", "std:3d")] {
            fs::write(dir.join("tiny2.vela"), library).unwrap();
            fs::write(dir.join("main.vela"), entry).unwrap();
            run(dir, &["build", "main.vela", "-o", "main.vprog"], 0);
            fs::remove_file(dir.join("tiny2.vela")).unwrap();
            fs::remove_file(dir.join("main.vela")).unwrap();
            let mut media = vec![];
            for output in ["a.svg", "a.png"] {
                run(dir, &["export", "main.vprog", "-o", output], 0);
                media.push(fs::read(dir.join(output)).unwrap());
            }
            let svg = std::str::from_utf8(&media[0]).unwrap();
            assert_eq!(svg.matches(r#"cx="60" cy="50""#).count(), 2);
            assert!(svg.contains(r#"cx="40" cy="40""#));
            assert_eq!(svg.contains("<g>"), grouped);
            pairs.push(media);
        }
        assert_eq!(pairs[0], pairs[1]);
    }
}

#[test]
fn inspect_is_read_only_and_does_not_publish() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = r#"vela! 0.9; import {inspect} from "std:fragment"; import {assert} from "std:error"; const f=fragment {circle! $(24+8*time) 2 3;}; const s=inspect(f,{time:1}); assert(s.children[0].geometry.cx===32,"wrong"); svg! "0 0 50 10" {emit! $f; emit! $f;}"#;
    fs::write(dir.join("main.vela"), source).unwrap();
    let args = ["export", "main.vela", "--start", "0", "-o", "out.svg"];
    if !cfg!(feature = "scene") {
        let msg = run(dir, &args, 1);
        assert!(String::from_utf8_lossy(&msg).contains("E_UNSUPPORTED"));
        assert!(!dir.join("out.svg").exists());
        return;
    }
    run(dir, &args, 0);
    let output = fs::read_to_string(dir.join("out.svg")).unwrap();
    assert_eq!(output.matches(r#"cx="24""#).count(), 2);
    assert!(!output.contains(r#"cx="32""#));
    for (bad, code) in [
        (
            source.replace("assert(s.", "s.children[0].geometry.cx=1; assert(s."),
            "E_READONLY",
        ),
        (source.replace(",{time:1}", ""), "E_INPUT"),
        (
            source.replace("circle!", "sound! $(null); circle!"),
            "E_READONLY",
        ),
        (
            source.replace("circle!", "let x=0; x++; circle!"),
            "E_READONLY",
        ),
    ] {
        fs::write(dir.join("bad.vela"), bad).unwrap();
        let msg = run(dir, &["check", "bad.vela"], 1);
        assert!(
            String::from_utf8_lossy(&msg).contains(code),
            "{}",
            String::from_utf8_lossy(&msg)
        );
    }
}

#[cfg(feature = "scene")]
#[test]
fn forwarded_attribute_sites_survive_two_wrappers() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    let source = r#"vela! 0.9;
    function inner(**attrs){fragment{circle! 1 2 3 ...$attrs;}}
    function outer(**attrs){fragment{inner! ...$attrs;}}
    const style = {opacity:.5,fill:"red"};
    svg! "0 0 10 10" {outer! ...$style fill="blue" id=dot;}"#;
    fs::write(dir.join("main.vela"), source).unwrap();
    snapshot(dir, "main.vela", "0", "pose");
    let spot = locate(dir, "pose.svg", "--id", "dot");
    for (key, token) in [("fill", "\"blue\""), ("opacity", "style fill=")] {
        assert_eq!(
            spot["fields"][key]["argument"]["offset"],
            source.find(token).unwrap(),
            "{spot}"
        );
    }
}
