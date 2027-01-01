use super::{
    lexer::{Piece, Role},
    parse_error, Parser,
};
use crate::Result;

fn separated(a: &str, b: &str) -> bool {
    let (Some(last), Some(first)) = (a.chars().next_back(), b.chars().next()) else {
        return false;
    };
    let ident = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    (ident(last) && ident(first))
        || matches!(
            (last, first),
            ('+', '+')
                | ('-', '-')
                | ('*', '*')
                | ('/', '/' | '*')
                | ('=', '=' | '>')
                | ('&', '&')
                | ('|', '|')
                | ('!' | '>' | '<', '=')
        )
        || (last.is_ascii_digit() && first == '.')
        || (last == '.' && first.is_ascii_digit())
}

fn tokens(source: &str) -> Result<Vec<Piece<'_>>> {
    let mut parser = Parser::new(source, true);
    parser.program()?;
    Ok(parser.pieces.unwrap())
}

/// Change only the whitespace between tokens, preserving all raw bodies and
/// string literals. Always validate the resulting boundaries by reparsing.
pub fn format_source(source: &str, compact: bool) -> Result<String> {
    use Role::*;
    let pieces = tokens(source)?;
    let mut out = String::with_capacity(source.len());
    let mut depth = 0usize;
    let mut cases = Vec::new();
    let mut prev = "";
    let mut role = Js;
    for &Piece { word, role: kind } in &pieces {
        if matches!(kind, Close | Label) && cases.last() == Some(&depth) {
            cases.pop();
            depth -= 1;
        }
        if kind == Close {
            depth -= 1
        }
        let mut gap = kind == Field || separated(prev, word);
        if matches!(kind, Value | Chunk | Member)
            || (matches!(prev, "$" | "...") && matches!(role, Field | Value | Member))
        {
            gap = false
        }
        let mut newline = !compact
            && !out.is_empty()
            && (matches!(role, Open | End | LabelEnd | Close | RawText) || kind == Close);
        if role == Close
            && (kind == DoWhile || matches!(word, "else" | ")" | "," | ";" | "]" | "."))
        {
            newline = false
        }
        if !compact
            && word != ";"
            && (matches!(kind, Open | DoWhile | RawText)
                || word == "else"
                || matches!(
                    prev,
                    "if" | "while" | "for" | "switch" | "case" | "return" | "," | ";"
                )
                || prev == "import" && word == "{"
                || prev == "}" && word == "from")
        {
            gap = true
        }
        if newline {
            out.push('\n');
            out.push_str(&"  ".repeat(depth))
        } else if gap && !out.is_empty() {
            out.push(' ')
        }
        out.push_str(word);
        if matches!(kind, Open | LabelEnd) {
            depth += 1;
            if kind == LabelEnd {
                cases.push(depth)
            }
        }
        prev = word;
        role = kind;
    }
    if !compact {
        out.push('\n')
    }
    if tokens(&out)? != pieces {
        return Err(parse_error(0, "Formatting changed token boundaries"));
    }
    Ok(out)
}
