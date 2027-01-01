use super::{parse_cached, Parsed};
use crate::frontend::parse;
use std::sync::Arc;

fn check(source: &str, previous: Option<&Parsed>) -> Parsed {
    let cached = parse_cached(source, previous).unwrap();
    assert_eq!(cached.parsed_bytes + cached.reused_bytes, source.len());
    assert_eq!(
        serde_json::to_value(cached.program.as_ref()).unwrap(),
        serde_json::to_value(parse(source).unwrap()).unwrap(),
        "{source}"
    );
    cached
}

#[test]
fn edits_relocate_every_scalar_offset_and_keep_descendant_spans() {
    let source = r#"vela! 0.9;
        import {noise as n} from "std:audio";
        params!(t:ℝ[0,1]=.5)
        export const label="湖心";
        function f(a:ℝ,b=2):ℝ { switch(a){ case 1: return a+b; default: return -b; } }
        const x:ℝ=f(t);
        const g=({a=1},...args)=>`x${a}:${args?.[0]}`;
        svg! 100 100 {
            title! {|湖心亭 🌿|} g! { circle! 5 6 7; rect! 1 2 3 4 fill="teal"; }
            for(let i=0;i<3;i++) { if(i) circle! $i $(f(i)) 3; else continue; }
        } verify! { x ≠ 0; }"#;
    let cold = check(source, None);
    assert_eq!(cold.reused_bytes, 0);
    let exact = check(source, Some(&cold));
    assert!(Arc::ptr_eq(&cold.program, &exact.program));
    assert_eq!(exact.parsed_bytes, 0);
    let longer = source.replace("湖心\"", "湖心🌿XYZ\"");
    let shifted = check(&longer, Some(&cold));
    let unchanged = longer
        .split_once("function")
        .unwrap()
        .1
        .split_once("verify!")
        .unwrap()
        .0;
    let bytes = "function".len()
        + unchanged
            .lines()
            .map(|line| line.trim().len())
            .sum::<usize>();
    assert!(shifted.reused_bytes >= bytes);
    let inner = longer.replace("circle! 5", "circle! 505");
    let edited = check(&inner, Some(&shifted));
    assert!(
        edited.reused_bytes >= "rect! 1 2 3 4 fill=\"teal\";".len() + "title! {|湖心亭 🌿|}".len()
    );
    let shorter = inner.replace("湖心🌿XYZ", "海");
    check(&shorter, Some(&edited));
    check(source, Some(&cold));
}

#[test]
fn interior_edits_reuse_unchanged_siblings_once() {
    let source = "vela! 0.9;const n=2;svg!{circle! 1 2 3;g!{rect! 0 1 2 3;}circle! 4 5 6;}";
    let first = check(source, None);
    let next = source
        .replace("n=2", "n=12345")
        .replace("circle! 4", "circle! 9");
    let edited = check(&next, Some(&first));
    assert_eq!(
        edited.reused_bytes,
        "circle! 1 2 3;g!{rect! 0 1 2 3;}".len()
    );
}

#[test]
fn lookahead_context_and_global_checks_match_cold_parse() {
    for (before, after) in [
        (
            "if(true) circle! 1 2 3;",
            "if(true) circle! 1 2 3; else rect! 0 1 2 3;",
        ),
        ("while(x) if(y) x++;", "while(x) if(y) x++;else x--;"),
        ("function f(){}//end", "function f(){}//end svg{}"),
        ("function f(){}svg!{}", "function f(){};svg!{}"),
        ("function f(){return x;}", "macro f(){return x;}"),
        ("for(;;){break;}", "svg!{break;}"),
        ("const x=1;svg!{}", "const x=2;const x=1;svg!{}"),
        ("const x=1;svg!{}", "params!(x=1) const x=1;svg!{}"),
        (
            "svg!{title! {|a|} circle! 1 2 3;}",
            "svg!{title! {|a circle 1 2 3;}",
        ),
    ] {
        let before = check(&format!("vela! 0.9;{before}"), None);
        let source = format!("vela! 0.9;{after}");
        if let Err(cold) = parse(&source) {
            let err = parse_cached(&source, Some(&before)).unwrap_err();
            assert_eq!(
                (cold.code, cold.at, cold.message),
                (err.code, err.at, err.message),
                "{source}"
            );
        } else {
            check(&source, Some(&before));
        }
    }
}

#[test]
fn splices_near_delimiters_never_bypass_parser_errors() {
    let source = "vela! 0.9;const x=1;svg!{if(x) g!{title! {|🌿|} rect! 0 0 2 2;}circle! 4 8 3;}";
    let first = check(source, None);
    for (i, ch) in source.char_indices() {
        for insertion in ["", ";", "/*", "else ", "草"] {
            let edited = format!(
                "{}{}{}",
                &source[..i],
                insertion,
                &source[i + ch.len_utf8()..]
            );
            let actual = parse_cached(&edited, Some(&first));
            match parse(&edited) {
                Ok(program) => assert_eq!(
                    serde_json::to_value(actual.unwrap().program.as_ref()).unwrap(),
                    serde_json::to_value(program).unwrap(),
                    "{edited}"
                ),
                Err(expected) => {
                    let error = actual.unwrap_err();
                    assert_eq!(
                        (error.code, error.at, error.message),
                        (expected.code, expected.at, expected.message),
                        "{edited}"
                    );
                }
            }
        }
    }
}

#[test]
fn identities_survive_relocation_and_distinguish_reparsed_subtrees() {
    let source = "vela! 0.9;const a=1;svg!{rect! 0 0 1 1;circle! 3 4 5;}";
    let base = check(source, None);
    let added = source.replace("const", "/*移🌿*/ const");
    let shifted = check(&added, Some(&base));
    let edited = added.replace("circle! 3", "circle! 6");
    let next = check(&edited, Some(&shifted));
    for word in ["const", "svg", "rect", "circle"] {
        let position = |text: &str| text.split_once(word).unwrap().0.chars().count();
        let id = base.statement_id(position(source)).unwrap();
        assert_eq!(next.statement_byte(position(&edited)), edited.find(word));
        assert_eq!(shifted.statement_id(position(&added)), Some(id));
        assert_eq!(
            next.statement_id(position(&edited)).unwrap() == id,
            matches!(word, "const" | "rect")
        );
    }
    assert!(next.statement_id(0).is_none());
}

#[test]
fn inserting_an_identical_sibling_never_duplicates_a_statement_identity() {
    let base = check("vela! 0.9;svg!{rect! 0 0 1 1;}", None);
    let source = "vela! 0.9;svg!{rect! 0 0 1 1;rect! 0 0 1 1;}";
    let edited = check(source, Some(&base));
    let first = source.find("rect").unwrap();
    let second = source.rfind("rect").unwrap();
    assert_eq!(edited.statement_id(first), base.statement_id(first));
    assert_ne!(edited.statement_id(first), edited.statement_id(second));
}
