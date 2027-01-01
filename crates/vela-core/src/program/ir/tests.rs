use super::*;
use crate::frontend;
use vela_stdlib::vector::Stats;

fn compile(
    source: &str,
    previous: Option<(&frontend::Parsed, &Program)>,
) -> (frontend::Parsed, Program, Stats) {
    let parsed = frontend::parse_cached(source, previous.map(|(p, _)| p)).unwrap();
    let mut stats = Stats::default();
    let program = lower(&parsed, previous.map(|(_, p)| p), &mut stats);
    // Serialization retains executable allocation plans, never process identities.
    let encoded = serde_json::to_vec(&program).unwrap();
    let reloaded: Program = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(serde_json::to_vec(&reloaded).unwrap(), encoded);
    (parsed, program, stats)
}

#[test]
fn all_computation_tokens_decode_and_compound_assignments_use_their_base_op() {
    let mut source = String::from("vela! 0.9; function operators(x,y){");
    for op in [
        "+", "-", "*", "/", "%", "**", "<<", ">>", ">>>", "&", "|", "^", "&&", "||", "??", "===",
        "==", "!==", "!=", "<", "<=", ">", ">=",
    ] {
        source.push_str(&format!("x {op} y;"));
    }
    for op in [
        "=", "+=", "-=", "*=", "/=", "%=", "**=", "<<=", ">>=", ">>>=", "&=", "|=", "^=", "&&=",
        "||=", "??=",
    ] {
        source.push_str(&format!("x {op} y;"));
        let assignment = Op::decode(op);
        assert_eq!(
            assignment.compound().map(Op::as_str),
            (op != "=").then_some(&op[..op.len() - 1])
        );
    }
    source.push_str("&x; +x; -x; !x; ~x; typeof x; ++x; x++; --y; y--; return x?x:y; }");
    compile(&source, None);
    let mut vm = crate::Execution::new(crate::Options::default());
    vm.compile(crate::Output::SVG, r#"vela! 0.9;import {assert} from "std:error";const x=1;assert(!false && x!=2 && x!==2 && x!="1" && !(x!=1),"inequality");svg!{}"#).unwrap();
    assert_eq!(
        crate::Execution::new(crate::Options::default())
            .compile(crate::Output::SVG, "vela! 0.9;const x=1==1;svg!{}")
            .unwrap_err()
            .code,
        "E_UNSUPPORTED"
    );
    for op in ["!===", "=>=", "><"] {
        assert!(frontend::parse_cached(
            &format!("vela! 0.9; function f(){{return x {op} y;}}"),
            None
        )
        .is_err());
    }
}

#[test]
fn lexical_plan_directives_loop_forms_and_binding_patterns() {
    let source = r#"vela! 0.9;
        const {a:x,b=1,...tail}=obj;
        svg! { sound! $pcm; circle! 1 2 3;
              scene! { camera!; intrinsic!; light!; orbit! 30; } }
        function f([a,,...b]) {
            for(let i=0;i<4;i++) a+=i;
            for(const j of b) a+=j;
            while(a) a--; do a++; while(a<0);
        }
        macro draw(){rect! 0 0 2 3;}
    "#;
    let (_, unit, _) = compile(source, None);
    assert_eq!(unit.block.declarations.as_slice(), &[0, 2, 3]);
    assert_eq!(unit.block.code[0].binding_names(), ["x", "b", "tail"]);
    let StmtKind::Function { params, body, .. } = &unit.block.code[2].kind else {
        panic!()
    };
    let copied = body.clone();
    assert!(std::ptr::eq(body.code.as_slice(), copied.code.as_slice()));
    assert_eq!(params[0].binding_names(), ["a", "b"]);
    let mut visited = vec![];
    let result = params[0].try_for_each_binding(&mut |name| {
        visited.push(name);
        Err("stop")
    });
    assert_eq!(result, Err("stop"));
    assert_eq!(visited, ["a"]);
}

#[test]
fn stable_instructions_share_across_edits_but_never_keep_stale_locations() {
    let source = "vela! 0.9; /*河*/ const m=1;svg!{rect! 1 2 3 4;circle! 4 5 6;}";
    let (old, first, _) = compile(source, None);
    let same_width = source.replace("m=1", "m=2");
    let (edited, second, stats) = compile(&same_width, Some((&old, &first)));
    assert_eq!(stats.0["ir_statements_reused"], 3);
    assert_eq!(stats.0["ir_statements_lowered"], 1);
    assert!(Arc::ptr_eq(&first.block.code[1].0, &second.block.code[1].0));
    assert!(!Arc::ptr_eq(
        &first.block.code[0].0,
        &second.block.code[0].0
    ));
    let moved = same_width.replace('河', "🌿");
    let (_, next, stats) = compile(&moved, Some((&edited, &second)));
    assert_eq!(stats.0["ir_statements_reused"], 4);
    assert_eq!(stats.0["ir_statements_relocated"], 4);
    assert_eq!(stats.0["ir_statements_lowered"], 0);
    assert_eq!(
        serde_json::to_vec(&next).unwrap(),
        serde_json::to_vec(&compile(&moved, None).1).unwrap()
    );
    for (before, after) in second.block.code.iter().zip(next.block.code.iter()) {
        assert!(Arc::ptr_eq(&before.names.0, &after.names.0));
        assert_eq!(before.id, after.id);
        assert_eq!(before.at, after.at);
        assert_eq!(before.byte + 1, after.byte);
    }
    let independent = frontend::parse_cached(source, None).unwrap();
    let mut counters = Stats::default();
    let unrelated = lower(&independent, Some(&first), &mut counters);
    assert_eq!(counters.0["ir_statements_reused"], 0);
    assert_ne!(unrelated.block.code[1].id, first.block.code[1].id);
}

#[test]
fn source_map_covers_utf8_at_page_boundaries_and_eof() {
    let text = format!(
        "{}é🌿{}湖{}終{}",
        "x".repeat(63),
        "a".repeat(62),
        "b".repeat(250),
        "c".repeat(150)
    );
    let map = Positions::new(&text);
    for (i, (byte, _)) in text.char_indices().enumerate() {
        assert_eq!(map.byte(i), byte);
    }
    assert_eq!(map.byte(text.chars().count()), text.len());
}

#[test]
fn nested_blocks_can_be_lowered_cloned_and_released() {
    let source = format!(
        "vela! 0.9;svg!{{{}circle! 1 2 3;{}}}",
        "g!{".repeat(1500),
        "}".repeat(1500)
    );
    let parsed = frontend::parse_cached(&source, None).unwrap();
    let program = lower(&parsed, None, &mut Stats::default());
    drop(program.clone());
    let moved = source.replace("svg", "/*入*/svg");
    let next = frontend::parse_cached(&moved, Some(&parsed)).unwrap();
    let mut stats = Stats::default();
    let shifted = lower(&next, Some(&program), &mut stats);
    assert_eq!(stats.0["ir_statements_relocated"], 1502);
    assert_eq!(shifted.block.code[0].byte, moved.find("svg").unwrap());
}

#[test]
fn nested_declaration_edit_invalidates_ancestors_and_rebuilds_scope() {
    let source = "vela! 0.9;svg!{g!{const x=1;rect! $x 0 1 1;}circle! 1 2 3;}";
    let (old, first, _) = compile(source, None);
    let edited = source.replace("const x=1", "const y=2");
    let (_, second, stats) = compile(&edited, Some((&old, &first)));
    fn body(stmt: &Stmt) -> &Block {
        let StmtKind::Element(_, _, Some(body)) = &stmt.kind else {
            panic!()
        };
        body
    }
    let (svg1, svg2) = (&first.block.code[0], &second.block.code[0]);
    assert_ne!(svg1.id, svg2.id);
    let (g1, g2) = (&body(svg1).code[0], &body(svg2).code[0]);
    assert_ne!(g1.id, g2.id);
    assert_eq!(body(g1).code[0].binding_names(), ["x"]);
    assert_eq!(body(g2).code[0].binding_names(), ["y"]);
    assert_eq!(body(g2).declarations.as_slice(), &[0]);
    // The executable rect reads x from its runtime scope. It holds no binding
    // or computed value from the first revision.
    assert!(Arc::ptr_eq(&body(g1).code[1].0, &body(g2).code[1].0));
    assert_eq!(stats.0["ir_statements_reused"], 2);
    assert_eq!(stats.0["ir_statements_lowered"], 3);
}

#[test]
fn relocated_subtrees_share_plans_and_literals_and_match_cold_locations() {
    let source = r##"vela! 0.9; /*湖*/
        function f({a=1}, ...args) {
            const g = ([x,,...xs]) => `值${x}:${xs?.[0]}`;
            switch(a){case 1: return a+args[0]; default: return -a;}
        }
        svg! 64 64 {
            rect! 0 0 12 12 fill="#112233";
            title! {|湖心亭 🌿|}
            for(let i=0;i<3;i++) { if(i) circle! $i $(f({a:i}, 1)) 3; else continue; }
        }"##;
    let (parsed, program, original) = compile(source, None);
    let count = original.0["ir_statements_lowered"];
    let encoded = serde_json::to_vec(&program).unwrap();
    let moved = source.replace("湖*/", "海🌊 新*/");
    let (after_parse, after, stats) = compile(&moved, Some((&parsed, &program)));
    assert_eq!(stats.0["ir_statements_relocated"], count);
    assert_eq!(stats.0["ir_statements_reused"], count);
    assert_eq!(stats.0["ir_statements_lowered"], 0);
    assert_eq!(
        serde_json::to_vec(&after).unwrap(),
        serde_json::to_vec(&compile(&moved, None).1).unwrap()
    );

    fn declarations(p: &Program) -> &List<usize> {
        let StmtKind::Function { body, .. } = &p.block.code[0].kind else {
            panic!()
        };
        &body.declarations
    }
    fn color(p: &Program) -> &Arc<str> {
        let StmtKind::Element(_, _, Some(body)) = &p.block.code[1].kind else {
            panic!()
        };
        let StmtKind::Element(_, fields, _) = &body.code[0].kind else {
            panic!()
        };
        let Field::Named(
            _,
            _,
            Expr {
                kind: ExprKind::Str(s),
                ..
            },
        ) = &fields[4]
        else {
            panic!()
        };
        s
    }
    assert!(!declarations(&program).is_empty());
    assert!(Arc::ptr_eq(
        &declarations(&program).0,
        &declarations(&after).0
    ));
    assert!(Arc::ptr_eq(color(&program), color(&after)));

    let (_, back, _) = compile(source, Some((&after_parse, &after)));
    assert_eq!(serde_json::to_vec(&back).unwrap(), encoded);
    assert_eq!(serde_json::to_vec(&program).unwrap(), encoded);
    assert!(Arc::ptr_eq(color(&back), color(&program)));
}
