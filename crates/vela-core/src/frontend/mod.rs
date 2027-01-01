//! Source-version-neutral VELA parser. Visual headers and computation use
//! distinct lexical modes, but all source positions and token boundaries are
//! tracked by the same scanner.
mod ast;
mod contracts;
pub use contracts::*;
mod expression;
mod formatting;
mod incremental;
mod lexer;
mod statement;
pub(crate) mod walk;

use crate::{Error, Result};
pub use ast::*;
pub use formatting::format_source;
#[cfg(test)]
pub(crate) use incremental::parse_cached;
pub(crate) use incremental::{identity, matching_edges, sibling, Edit, Parsed};
pub(crate) use lexer::ident as identifier_name;
pub(crate) use lexer::word as token_word;
pub use lexer::{check_xml, is_identifier, is_qname, is_xml_name};
use lexer::{Closers, Piece, Role, Word};
pub(crate) use statement::CONCAT_HINT;

pub(crate) use expression::field_number;
pub const VERSION: &str = "0.9";
pub fn parse(source: &str) -> Result<Program> {
    Parser::new(source, false).program()
}

fn parse_error(at: usize, msg: impl Into<String>) -> Error {
    Error::new(at, "E_PARSE", msg)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Context {
    Top,
    Function,
    Macro,
}

struct Parser<'s> {
    source: &'s str,
    pos: usize,
    at: usize,
    pieces: Option<Vec<Piece<'s>>>,
    reuse: Option<incremental::Reuse<'s>>,
    closers: Closers,
    imports: Vec<Import>,
    exports: Vec<String>,
    context: Context,
    loops: usize,
    switches: usize,
    depth: usize,
    quantified_names: Vec<String>,
    observation_spans: Vec<(usize, usize, usize)>,
    artifact_time: bool,
    artifact_math: bool,
    contracts: Contracts,
}

impl<'s> Parser<'s> {
    fn new(source: &'s str, record: bool) -> Self {
        let bom = source.starts_with('\u{feff}');
        Self {
            source,
            pos: if bom { 3 } else { 0 },
            at: usize::from(bom),
            pieces: record.then(Vec::new),
            reuse: None,
            closers: Closers::new(),
            imports: vec![],
            exports: vec![],
            context: Context::Top,
            loops: 0,
            switches: 0,
            depth: 0,
            quantified_names: vec![],
            observation_spans: vec![],
            artifact_time: false,
            artifact_math: false,
            contracts: Contracts::default(),
        }
    }

    // Keep ordinary calls on the caller's stack while providing headroom for
    // deeply nested SVG groups and control flow even on small worker stacks.
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth >= 8192 {
            return Err(Error::new(
                self.at,
                "E_BUDGET",
                "Syntax nesting limit exceeded",
            ));
        }
        self.depth += 1;
        let res = stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || f(self));
        self.depth -= 1;
        res
    }

    fn program(&mut self) -> Result<Program> {
        if self.peek()? != "vela" || !self.rest().starts_with("vela!") {
            return Err(Error::new(
                self.at,
                "E_VERSION",
                format!("Expected version header vela! {VERSION};"),
            ));
        }
        self.emit(5, Role::Tag);
        let end = self.pos;
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let word = self.peek()?;
        if self.pos == end
            || !word
                .split_once('.')
                .is_some_and(|(a, b)| digits(a) && digits(b))
        {
            return Err(Error::new(
                self.at,
                "E_VERSION",
                format!("Use two integers separated by a dot for the version, e.g. {VERSION}"),
            ));
        }
        let version = self.emit(word.len(), Role::Field).into();
        self.take_role(";", Role::End)?;
        let at = self.skip()?;
        let block = if self.rest().starts_with("raw-svg!") {
            self.emit(8, Role::Tag);
            let data = self.xml(Role::Field, Word::Bare)?;
            if !data.quoted {
                return Err(parse_error(data.at, "raw-svg! expects a string"));
            }
            self.take_role(";", Role::End)?;
            if !self.peek()?.is_empty() {
                return Err(parse_error(self.at, "raw-svg! must be the only statement"));
            }
            Block {
                code: vec![Stmt {
                    at,
                    kind: StmtKind::Raw(data.raw()?),
                }],
            }
        } else {
            self.block(true, &[])?
        };
        Ok(Program {
            version,
            contracts: std::mem::take(&mut self.contracts),
            imports: std::mem::take(&mut self.imports),
            exports: std::mem::take(&mut self.exports),
            block,
        })
    }
}
pub fn is_reserved(name: &str) -> bool {
    lexer::reserved(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_and_computation_tokens_share_unicode_offsets() {
        let source = "vela! 0.6; svg! { title! {|湖心亭 🌿|} circle! 1 2 3;";
        let error = parse(source).unwrap_err();
        assert_eq!(
            (error.code.as_str(), error.at),
            ("E_PARSE", source.chars().count())
        );
        let parsed = parse(&format!("{source}}}")).unwrap();
        let StmtKind::Element(_, _, Some(children)) = &parsed.block.code[0].kind else {
            panic!()
        };
        assert_eq!(
            children.code[1].at,
            source.split("circle").next().unwrap().chars().count()
        );
    }

    #[test]
    fn formatted_raw_text_and_nested_templates_are_stable() {
        let source = r#"vela! 0.6;
            import {noise as n} from "std:audio";
            const f=({x=1},...args)=>`${x}:${args.map(v=>`[${v}]`)}`;
            svg! { script! {=|if (a < b) { foo("|}"); }|=} }
        "#;
        for compact in [false, true] {
            let result = format_source(source, compact).unwrap();
            assert_eq!(format_source(&result, compact).unwrap(), result);
            assert!(result.contains(r#"if (a < b) { foo("|}"); }"#));
            let program = parse(&result).unwrap();
            assert_eq!(program.imports[0].names[0].1, "n");
            assert_eq!(program.block.code[0].binding_names(), vec!["f"]);
        }
    }

    #[test]
    fn nested_blocks_survive_cloning_and_unwinding() {
        let source = format!(
            "vela! 0.6;svg!{{{}circle! 1 2 3;{}}}",
            "g!{".repeat(1500),
            "}".repeat(1500)
        );
        let program = parse(&source).unwrap();
        drop(program.clone());
        assert_eq!(format_source(&source, true).unwrap(), source);
    }
}

mod cache;
pub(crate) use cache::{Lowering, SourceCache};

#[cfg(test)]
mod suffix_tests {
    use super::*;
    #[test]
    fn only_function_tails_return() {
        for (body, returns) in [
            ("7", true),
            ("7;", false),
            ("return 7;", true),
            ("fragment {circle! 1 2 3;}", true),
            ("fragment {};", false),
        ] {
            let source = format!("vela! 0.9; function f(){{{body}}}");
            for input in [
                source.clone(),
                format_source(&source, false).unwrap(),
                format_source(&source, true).unwrap(),
            ] {
                let p = parse(&input).unwrap();
                let StmtKind::Function { body, .. } = &p.block.code[0].kind else {
                    panic!()
                };
                assert_eq!(matches!(body.code[0].kind, StmtKind::Return(_)), returns);
            }
        }
        for bad in [
            "!vela 0.9;",
            "vela! 0.9; svg {}",
            "vela! 0.9; element C(){}",
            "vela! 0.9; function f(){if(true){7}}",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
