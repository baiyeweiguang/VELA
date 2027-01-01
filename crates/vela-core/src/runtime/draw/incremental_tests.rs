use super::*;
use crate::{
    frontend, ir,
    scene::{Bindings, CancelToken, Stats, Time},
};

const BASE: &str = r#"vela! 0.9;
params!(op:ℝ[0,1]=0.2);
const width=30;
const x=width+0;
svg! "0 0 48 20" {
    for(let j=0;j<4;j++){
        g! opacity=$op {
            if(j<2){ circle! $x $j 1; } else { rect! 0 0 1 1; }
        }
    }
    rect! 2 3 4 5 fill=#bb0000;
    circle! 9 $x 9;
}
"#;

struct Version {
    parsed: frontend::Parsed,
    unit: ir::Program,
    program: DrawKernel,
}

impl Version {
    fn compile(source: &str, old: Option<&Self>) -> (Self, Stats) {
        let parsed = frontend::parse_cached(source, old.map(|p| &p.parsed)).unwrap();
        let mut stats = Stats::default();
        let unit = ir::lower(&parsed, old.map(|p| &p.unit), &mut stats);
        let program = specialize(&unit, None, old.map(|p| &p.program), &mut stats)
            .expect("eligible numeric program");
        assert_eq!(
            stats.0["frontend_lowered_ops"] + stats.0["frontend_reused_ops"],
            program.code.len() as u64
        );
        (
            Self {
                parsed,
                unit,
                program,
            },
            stats,
        )
    }

    /// Compare every executable field, including current positions, operands,
    /// fingerprints and dependency masks, against a fresh lowering.
    fn revise(&self, source: &str) -> (Self, Stats) {
        let (p, stats) = Self::compile(source, Some(self));
        let cold = Self::compile(source, None).0.program;
        assert_eq!(p.program.params, cold.params);
        assert_eq!(p.program.code, cold.code);
        assert_eq!(p.program.entry, cold.entry);
        assert_eq!(p.program.size, cold.size);
        (p, stats)
    }
}

#[test]
fn changing_a_default_preserves_the_input_and_all_consumers() {
    let (base, _) = Version::compile(BASE, None);
    let (next, stats) = base.revise(&BASE.replace("=0.2", "=0.7"));
    assert_eq!(stats.0["frontend_lowered_ops"], 0);
    for (a, b) in base.program.code.iter().zip(&next.program.code) {
        assert!(Arc::ptr_eq(&a.data, &b.data));
    }
    assert_eq!(next.program.params[1].default, 0.7);
    assert_eq!(base.program.params[1].default, 0.2);
}

#[test]
fn declaration_edits_invalidate_transitive_reads_but_keep_independent_draws() {
    let (base, _) = Version::compile(BASE, None);
    let (_, stats) = base.revise(&BASE.replace("width=30", "width=31"));
    assert!(stats.0["frontend_reused_ops"] >= 8);
    assert!(stats.0["frontend_lowered_ops"] > 0);
}

#[test]
fn insertions_relocate_inputs_control_flow_and_runtime_errors() {
    let (mut p, _) = Version::compile(BASE, None);
    let mut source = BASE.to_string();
    for (before, after) in [
        ("params!(", "params!(extra:ℝ=1,"),
        ("const x", "const spare=1+2; const x"),
        ("extra:ℝ=1,", ""),
        ("width+0", "width/0"),
        ("const width", "/* 波浪 🌊 */ const width"),
    ] {
        source = source.replace(before, after);
        let (next, stats) = p.revise(&source);
        assert!(stats.0["frontend_reused_ops"] > 0);
        p = next;
    }
    let error = p
        .program
        .instantiate(
            &Bindings::new(),
            Time::default(),
            &DrawCache::new(0),
            &CancelToken::default(),
            &mut Stats::default(),
            None,
        )
        .unwrap_err();
    assert_eq!(error.origin, source.find("/0").unwrap());
}

#[test]
fn a_changed_parameter_domain_rechecks_loop_eligibility() {
    let source =
        r#"vela! 0.9;params!(n:ℕ[0,10]=2);svg! "0 0 16 16"{for(let i=0;i<n;i++){circle! $i 0 1;}}"#;
    let (base, _) = Version::compile(source, None);
    let parsed = frontend::parse_cached(&source.replace('ℕ', "ℝ"), Some(&base.parsed)).unwrap();
    let unit = ir::lower(&parsed, Some(&base.unit), &mut Stats::default());
    assert!(specialize(&unit, None, Some(&base.program), &mut Stats::default()).is_none());
}

#[test]
fn an_alias_that_becomes_a_separate_value_rebinds_each_use() {
    let source = r#"vela! 0.9;const a=1;const b=a;svg! "0 0 10 10" {circle! $a $b 1;}"#;
    let (p, _) = Version::compile(source, None);
    p.revise(&source.replace("b=a", "b=1"));
}

#[test]
fn combined_declarations_relocate_internal_reads_and_external_aliases() {
    let src = r#"vela! 0.9;
        const x=2;
        const a=x, b=a+1, c=b;
        svg! "0 0 32 16" {
            const r=a+c, y=r+b;
            circle! $c $y $r;
        }"#;
    let (base, _) = Version::compile(src, None);
    let moved = src.replace("const a", "const extra=4; const a");
    let (next, stats) = base.revise(&moved);
    assert_eq!(stats.0["frontend_lowered_ops"], 1);
    next.revise(&moved.replace("x=2", "x=5+1"));
}

#[test]
fn nested_shadows_do_not_capture_outer_bindings_after_an_edit() {
    let source = r#"vela! 0.9;const x=1;svg! "0 0 32 16" {
        for(let x=0;x<16;x++){rect! $x 0 1 1;}
        g! {const x=8; circle! $x 5 1;}
        g! {circle! $x 5 1;}
    }"#;
    let (base, _) = Version::compile(source, None);
    let changed = source.replace("const x=1;", "const x=2+3;");
    let (next, stats) = base.revise(&changed);
    // Two instructions for the captured draw, plus the revised declaration.
    assert_eq!(stats.0["frontend_lowered_ops"], 2 + 3);
    let cache = DrawCache::default();
    let run = |p: &DrawKernel, cache: &DrawCache| {
        p.instantiate(
            &Bindings::new(),
            Time::default(),
            cache,
            &CancelToken::default(),
            &mut Stats::default(),
            None,
        )
        .unwrap()
    };
    let before = run(&base.program, &cache);
    let after = run(&next.program, &cache);
    assert_eq!(after, run(&next.program, &DrawCache::new(0)));
    assert_ne!(
        before.nodes.last().unwrap().kind,
        after.nodes.last().unwrap().kind
    );
}

#[test]
fn mutable_inputs_only_guard_their_own_statement() {
    let edit = "for(let i=0;i<2;i++){x+=1;}";
    let source = format!(
        r#"vela! 0.9;
        let x=1,y=x;
        {edit}
        for(let i=0;i<2;i++){{y+=1;}}
        svg! "0 0 16 16" {{ circle! $x $y 1; }}"#
    );
    let (a, _) = Version::compile(&source, None);
    let (b, _) = a.revise(&source.replace(edit, ""));
    let (c, _) = b.revise(&source);
    let _ = c.revise(&source.replace("x+=1", "x+=2"));
}
