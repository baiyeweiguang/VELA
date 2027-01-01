use super::*;
use crate::Options;

fn compile(source: &str, target: &str) -> (Execution, String) {
    let mut vm = Execution::new(Options {
        optimization: if target == "chromium" { 2 } else { 1 },
        optimize_2d: true,
        svg_target: target.into(),
        ..Default::default()
    });
    let text = String::from_utf8(vm.compile(crate::Output::SVG, source).unwrap()).unwrap();
    (vm, text)
}

#[test]
fn reuse_reports_exact_compression_of_the_complete_svg() {
    use flate2::{read::GzEncoder, Compression};
    use std::io;

    // Recompress the final bytes via the reader, independently of the
    // incremental writer used to evaluate individual optimization passes.
    fn gzip_size(svg: &[u8]) -> usize {
        let mut encoder = GzEncoder::new(svg, Compression::best());
        io::copy(&mut encoder, &mut io::sink()).unwrap() as usize
    }

    for body in [
        r##"defs! { circle! 0 0 1 id=ra; }
        for(let i=0;i<80;i++){
            g! transform=$("translate("+(5+i%10*10)+" "+(5+Math.floor(i/10)*10)+")") {
                circle! 0 0 4 fill=#183e45 data-label="花 & 禽";
                g! { rect! -3 -3 5 5 fill=#d39138; circle! 0 0 1 fill=#b93924; }
            }
        }
        g! style="mix-blend-mode:screen" { use! #ra; }"##,
        r#"for(let i=0;i<100;i++){
            path! "M1 2C9.3 15.1 24.9 12.33 42.3 4.7S78.1 17.4 95.1 3.8"
                transform=$("translate(0 "+i+")") fill=none
                stroke=$(i%2?"red":"blue") stroke-width=$(i/30+0.1) opacity=$(i/100);
        }"#,
    ] {
        let source = format!(r#"vela! 0.7;svg! "0 0 100 100" {{ {body} }}"#);
        let original = Execution::new(Options::default())
            .compile(crate::Output::SVG, &source)
            .unwrap();
        let (vm, optimized) = compile(&source, "portable");
        let before = gzip_size(&original);
        let after = gzip_size(optimized.as_bytes());
        assert!(after < before);
        assert_eq!(
            vm.document.svg_stats["reuse_bytes_saved"],
            original.len() - optimized.len()
        );
        assert_eq!(
            vm.document.svg_stats["reuse_gzip_bytes_saved"],
            before - after
        );
    }
}

#[test]
fn only_leaf_polylines_are_compacted() {
    let source = r#"vela! 0.6; svg! "0 0 800 600" {
        path! "M600 350L620 350L620 370L600 370Z";
        path! "M600 350L620 350" {
            title! {|Original path|}
        }
    }"#;
    let (vm, svg) = compile(source, "portable");
    assert!(svg.contains(r#"d="M600 350h20v20H600Z""#));
    assert!(svg.contains(r#"d="M600 350L620 350""#));
    assert_eq!(vm.document.svg_stats["paths_2d"], 1);
}

#[test]
fn reuse_avoids_collisions_and_rejects_contextual_paint() {
    let source = r##"vela! 0.6; svg! "0 0 100 100" {
        defs! {circle! 0 0 1 id=ra;}
        for(let i=0;i<80;i++){
            g! transform=$("translate("+i+" 0)") {
                circle! 0 0 4 fill=#183e45;
                g! {rect! -3 -3 5 5 fill=#d39138;circle! 0 0 1 fill=#b93924;}
            }
        }
    }"##;
    let (vm, svg) = compile(source, "portable");
    assert_eq!(vm.document.svg_stats["group_defs"], 1);
    assert_eq!(vm.document.svg_stats["group_uses"], 80);
    assert_eq!(svg.matches(r##"href="#rb""##).count(), 80);
    let (vm, svg) = compile(&source.replace("#183e45", "context-fill"), "chromium");
    assert_eq!(vm.document.svg_stats["group_uses"], 0);
    assert!(!svg.contains("<use"));
}

#[test]
fn failed_compression_check_rolls_back_nodes_and_ids() {
    let source = format!(
        "vela! 0.6; svg! \"0 0 100 100\" {{ {} }}",
        "g! {rect! 0 0 5 5;circle! 1 1 1;}".repeat(4)
    );
    let (vm, optimized) = compile(&source, "portable");
    let original = Execution::new(Options::default())
        .compile(crate::Output::SVG, &source)
        .unwrap();
    assert_eq!(optimized.as_bytes(), original);
    assert_eq!(vm.budget.node_count, 13);
    assert_eq!(vm.document.svg_stats["reuse_bytes_saved"], 0);
}

#[test]
fn css_layers_require_a_complete_path_and_numeric_parameters() {
    let source = r##"vela! 0.6; svg! "0 0 100 100" {
        for(let i=0;i<60;i++){
            const d="M1 "+i+"C12 6 15 "+(i+1)+" 32 "+i+"S51 20 82 7";
            g! fill=none stroke-linecap=round {
                path! $(d) stroke=#9a2031 stroke-width=$(5+i/100);
                path! $(d) stroke=#12d7ae stroke-width=3 opacity=.8;
                path! $(d) stroke=#b8d123 stroke-width=1 opacity=$(i/100);
            }
        }
    }"##;
    let (_, portable) = compile(source, "portable");
    assert!(!portable.contains("var(--"));
    let (vm, optimized) = compile(source, "chromium");
    assert_eq!(vm.document.svg_stats["layer_uses"], 60);
    assert!(optimized.contains("opacity:var(--"));
    for bad in ["82 7L", "82 7');fill:red;--x:('"] {
        let (_, svg) = compile(&source.replace("82 7", bad), "chromium");
        assert!(!svg.contains("var(--"));
    }
}
