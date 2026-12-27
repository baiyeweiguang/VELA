//! Contextual scanner shared by the SVG headers, JS expressions and formatter.
//! Keep a byte cursor for cheap UTF-8 slices and expose character offsets.
use super::{parse_error, ExprKind, Parser};
use crate::{Error, Result};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Role {
    Js,
    Chunk,
    Tag,
    Field,
    Member,
    Value,
    Eq,
    Open,
    Close,
    Label,
    LabelEnd,
    DoWhile,
    End,
    RawText,
}

#[derive(PartialEq, Eq, Debug)]
pub(super) struct Piece<'a> {
    pub word: &'a str,
    pub role: Role,
}

#[derive(Clone, Copy)]
pub(super) enum Word {
    Bare,
    Tag,
    Directive,
}

pub(super) struct Token {
    pub value: String,
    pub at: usize,
    pub quoted: bool,
    units: Option<Vec<u16>>,
}

// XML 1.0 Fifth Edition, NCNameStartChar and NCNameChar.
fn start(c: char) -> bool {
    matches!(c, '_' | 'A'..='Z' | 'a'..='z' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}'
        | '\u{f8}'..='\u{2ff}' | '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}'
        | '\u{200c}'..='\u{200d}' | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}'
        | '\u{3001}'..='\u{d7ff}' | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}'
        | '\u{10000}'..='\u{effff}')
}

fn rest(c: char) -> bool {
    start(c)
        || matches!(c, '.' | '-' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}')
}

fn ncname(text: &str) -> usize {
    if text.starts_with(start) {
        text.find(|c| !rest(c)).unwrap_or(text.len())
    } else {
        0
    }
}

fn qname(text: &str) -> &str {
    let len = ncname(text);
    if len > 0 {
        if let Some(s) = text[len..].strip_prefix(':') {
            let n = ncname(s);
            if n > 0 {
                return &text[..len + 1 + n];
            }
        }
    }
    &text[..len]
}

pub fn is_qname(name: &str) -> bool {
    !name.is_empty() && qname(name) == name
}
pub fn is_xml_name(name: &str) -> bool {
    name.starts_with(|c| c == ':' || start(c)) && name.chars().all(|c| c == ':' || rest(c))
}
pub fn check_xml(value: &str, at: usize) -> Result<()> {
    for c in value.chars() {
        if !matches!(c, '\t'|'\n'|'\r'|' '..='\u{d7ff}'|'\u{e000}'..='\u{fffd}'|'\u{10000}'..='\u{10ffff}')
        {
            return Err(Error::new(
                at,
                "E_XML",
                format!("Invalid XML 1.0 character U+{:04X}", c as u32),
            ));
        }
    }
    Ok(())
}
impl Token {
    // An invalid scalar may still occur in an unevaluated branch. Preserve
    // the code units until the value is actually used in XML.
    pub(super) fn into_expr(self) -> super::Expr {
        super::Expr {
            at: self.at,
            kind: match self.units {
                Some(units) => ExprKind::Units(units),
                None => ExprKind::Str(self.value),
            },
        }
    }

    pub(super) fn raw(self) -> Result<String> {
        if self.units.is_some() {
            Err(Error::new(self.at, "E_XML", "Unpaired surrogate in XML"))
        } else {
            Ok(self.value)
        }
    }

    pub fn check_name(&self) -> Result<()> {
        if is_qname(&self.value) {
            Ok(())
        } else {
            Err(Error::new(
                self.at,
                "E_XML",
                format!("Invalid XML QName '{}'", self.value),
            ))
        }
    }
    pub fn atom(&self) -> bool {
        self.quoted
            || self
                .value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-+_./:#%@".contains(&b))
    }
}
pub(super) fn reserved(s: &str) -> bool {
    matches!(
        s,
        "const"
            | "let"
            | "function"
            | "macro"
            | "if"
            | "else"
            | "while"
            | "for"
            | "return"
            | "break"
            | "continue"
            | "true"
            | "false"
            | "null"
            | "var"
            | "class"
            | "new"
            | "import"
            | "export"
            | "with"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "switch"
            | "case"
            | "default"
            | "do"
            | "debugger"
            | "delete"
            | "typeof"
            | "instanceof"
            | "in"
            | "void"
            | "this"
            | "super"
            | "yield"
            | "await"
            | "async"
            | "extends"
            | "static"
    )
}

fn ident_char(c: char) -> bool {
    c == '_' || c == '$' || c.is_alphanumeric()
}
fn ident_start(c: char) -> bool {
    c == '_' || c == '$' || c.is_alphabetic()
}
pub(crate) fn ident(s: &str) -> bool {
    s.starts_with(ident_start) && s.chars().all(ident_char)
}
pub fn is_identifier(s: &str) -> bool {
    !reserved(s) && ident(s)
}

pub(super) fn trivia(input: &str) -> &str {
    let mut s = input;
    loop {
        s = s.trim_start_matches(char::is_whitespace);
        if s.starts_with("//") {
            s = &s[s.find(['\r', '\n']).unwrap_or(s.len())..];
        } else if let Some(rest) = s.strip_prefix("/*") {
            if let Some(n) = rest.find("*/") {
                s = &rest[n + 2..];
            } else {
                break;
            }
        } else {
            break;
        }
    }
    s
}

pub(super) fn number_base(s: &str) -> u32 {
    if s.starts_with('0') {
        match s.as_bytes().get(1) {
            Some(b'x' | b'X') => 16,
            Some(b'b' | b'B') => 2,
            Some(b'o' | b'O') => 8,
            _ => 10,
        }
    } else {
        10
    }
}

fn digits(s: &[u8], mut i: usize, base: u32) -> usize {
    let first = i;
    while let Some(&c) = s.get(i) {
        if (c as char).is_digit(base) {
            i += 1;
        } else if c == b'_'
            && i > first
            && s.get(i + 1).is_some_and(|&b| (b as char).is_digit(base))
        {
            i += 2;
        } else {
            break;
        }
    }
    i
}

fn numeric_len(s: &str) -> usize {
    let base = number_base(s);
    let bytes = s.as_bytes();
    if base != 10 {
        let end = digits(bytes, 2, base);
        if end > 2 {
            return end;
        }
    }
    let mut end = digits(bytes, 0, 10);
    if bytes.get(end) == Some(&b'.') {
        let next = digits(bytes, end + 1, 10);
        if end == 0 && next == 1 {
            return 0;
        }
        end = next;
    }
    if end != 0 && matches!(bytes.get(end), Some(b'e' | b'E')) {
        let p = end + 1 + usize::from(matches!(bytes.get(end + 1), Some(b'-' | b'+')));
        let next = digits(bytes, p, 10);
        if next > p {
            end = next;
        }
    }
    end
}

pub(super) fn is_number(s: &str) -> bool {
    !s.is_empty() && numeric_len(s) == s.len()
}

fn operator(s: &str) -> &str {
    for word in [
        ">>>=", "...", "===", "!==", "**=", "&&=", "||=", "??=", ">>>", ">>=", "<<=", "=>", "++",
        "--", "**", "&&", "||", "??", ">>", "<<", "+=", "-=", "*=", "/=", "%=", "!=", "<=", ">=",
        "==", "&=", "|=", "^=",
    ] {
        if s.starts_with(word) {
            return word;
        }
    }
    if s.starts_with("?.") && !s.as_bytes().get(2).is_some_and(u8::is_ascii_digit) {
        return "?.";
    }
    &s[..s.chars().next().map_or(0, char::len_utf8)]
}

pub(crate) fn word(s: &str) -> &str {
    if s.starts_with(ident_start) {
        return &s[..s.find(|c| !ident_char(c)).unwrap_or(s.len())];
    }
    if let Some(c) = s.as_bytes().first() {
        if c.is_ascii_digit() || *c == b'.' {
            let n = numeric_len(s);
            if n > 0 {
                return &s[..n];
            }
        }
        if b"(){}[],:;~".contains(c) {
            return &s[..1];
        }
    }
    operator(s)
}

fn byte_error(input: &str, base: usize, i: usize, message: impl Into<String>) -> Error {
    parse_error(base + input[..i].chars().count(), message)
}

fn hex(input: &str, i: usize, n: usize) -> Option<u32> {
    let s = input.get(i..i + n)?;
    s.bytes()
        .all(|b| b.is_ascii_hexdigit())
        .then(|| u32::from_str_radix(s, 16).ok())
        .flatten()
}

// JS and XML strings differ in escape syntax. A template chunk starts at the
// opening backtick or at the closing brace of an embedded expression.
fn chunk(input: &str, at: usize, quote: char, json: bool) -> Result<(ExprKind, usize, bool)> {
    let mut pos = 1;
    let mut out = String::new();
    let mut units = Vec::new();
    let finish = |out: String, mut units: Vec<u16>| {
        if units.is_empty() {
            ExprKind::Str(out)
        } else {
            units.extend(out.encode_utf16());
            match String::from_utf16(&units) {
                Ok(s) => ExprKind::Str(s),
                Err(_) => ExprKind::Units(units),
            }
        }
    };
    let error = |i, msg| byte_error(input, at, i, msg);
    while let Some(mut c) = input[pos..].chars().next() {
        let here = pos;
        pos += c.len_utf8();
        if c == quote {
            return Ok((finish(out, units), pos, false));
        }
        if quote == '`' && c == '$' && input[pos..].starts_with('{') {
            return Ok((finish(out, units), pos + 1, true));
        }
        if json && c < ' ' {
            return Err(error(
                here,
                "Invalid JSON string (Invalid control character at)",
            ));
        }
        if matches!(c, '\r' | '\n') {
            if quote != '`' {
                return Err(error(here, "Unexpected newline in string"));
            }
            if c == '\r' && input[pos..].starts_with('\n') {
                pos += 1;
            }
            c = '\n';
        }
        if c == '\\' {
            let Some(next) = input[pos..].chars().next() else {
                break;
            };
            pos += next.len_utf8();
            if json && !matches!(next, '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' | 'u') {
                return Err(error(here, "Invalid JSON string (Invalid \\escape)"));
            }
            if matches!(next, '\r' | '\n') {
                if next == '\r' && input[pos..].starts_with('\n') {
                    pos += 1;
                }
                continue;
            }
            c = match next {
                'u' | 'x' => {
                    let code = if next == 'u' && !json && input[pos..].starts_with('{') {
                        let n = input[pos + 1..]
                            .bytes()
                            .take_while(u8::is_ascii_hexdigit)
                            .count();
                        if !(1..=6).contains(&n) || !input[pos + 1 + n..].starts_with('}') {
                            return Err(error(pos, "Invalid Unicode code point"));
                        }
                        let v = hex(input, pos + 1, n)
                            .filter(|&v| v <= 0x10ffff)
                            .ok_or_else(|| error(pos, "Invalid Unicode code point"))?;
                        pos += n + 2;
                        v
                    } else {
                        let n = if next == 'x' { 2 } else { 4 };
                        let v = hex(input, pos, n).ok_or_else(|| {
                            if json {
                                error(pos - 1, "Invalid JSON string (Invalid \\uXXXX escape)")
                            } else {
                                error(pos, "Invalid escape sequence")
                            }
                        })?;
                        pos += n;
                        v
                    };
                    if (0xd800..0xe000).contains(&code) {
                        units.extend(out.encode_utf16());
                        units.push(code as u16);
                        out.clear();
                        continue;
                    }
                    char::from_u32(code).ok_or_else(|| {
                        Error::new(
                            at,
                            "E_XML",
                            format!("Invalid XML 1.0 character U+{code:04X}"),
                        )
                    })?
                }
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'f' => '\u{c}',
                'b' => '\u{8}',
                'v' => '\u{b}',
                '0' if !input.as_bytes().get(pos).is_some_and(u8::is_ascii_digit) => '\0',
                '0'..='9' => {
                    return Err(Error::new(
                        at + input[..here + 1].chars().count(),
                        "E_UNSUPPORTED",
                        "Octal escapes are unsupported",
                    ))
                }
                c => c,
            }
        }
        out.push(c)
    }
    Err(parse_error(
        at,
        if json {
            "Invalid JSON string (Unterminated string starting at)"
        } else {
            "Unterminated string"
        },
    ))
}

pub(super) type Closers = HashMap<usize, usize>;
impl<'s> Parser<'s> {
    pub(super) fn rest(&self) -> &'s str {
        &self.source[self.pos..]
    }
    fn advance(&mut self, n: usize) -> &'s str {
        let raw = &self.rest()[..n];
        self.pos += n;
        self.at += raw.chars().count();
        raw
    }
    pub(super) fn emit(&mut self, n: usize, role: Role) -> &'s str {
        let word = self.advance(n);
        if let Some(pieces) = &mut self.pieces {
            pieces.push(Piece { word, role })
        }
        word
    }
    pub(super) fn skip(&mut self) -> Result<usize> {
        let text = self.rest();
        let next = trivia(text);
        if text.len() != next.len() {
            self.advance(text.len() - next.len());
        }
        if next.starts_with("/*") {
            return Err(parse_error(self.at, "Unterminated block comment"));
        }
        Ok(self.at)
    }
    pub(super) fn peek(&mut self) -> Result<&'s str> {
        self.skip()?;
        let token = word(self.rest());
        // In artifact math an adjacent superscript c is the postfix
        // complement. Leave Unicode identifiers unchanged in user programs.
        if self.artifact_math {
            if let Some(i) = token.find('ᶜ') {
                return Ok(if i == 0 { "ᶜ" } else { &token[..i] });
            }
        }
        Ok(token)
    }
    pub(super) fn take_role(&mut self, expected: &str, role: Role) -> Result<&'s str> {
        let w = self.peek()?;
        if w.is_empty() || !expected.is_empty() && w != expected {
            return Err(parse_error(
                self.at,
                format!(
                    "Expected {}, got {}",
                    if expected.is_empty() {
                        "an expression"
                    } else {
                        expected
                    },
                    if w.is_empty() { "end of file" } else { w }
                ),
            ));
        }
        Ok(self.emit(w.len(), role))
    }
    pub(super) fn take(&mut self, expected: &str) -> Result<&'s str> {
        self.take_role(expected, Role::Js)
    }
    pub(super) fn accept_role(&mut self, w: &str, role: Role) -> Result<bool> {
        if self.peek()? == w {
            self.emit(w.len(), role);
            Ok(true)
        } else {
            Ok(false)
        }
    }
    pub(super) fn accept(&mut self, w: &str) -> Result<bool> {
        self.accept_role(w, Role::Js)
    }
    pub(super) fn identifier(&mut self) -> Result<String> {
        let name = self.peek()?;
        if !is_identifier(name) {
            return Err(Error::new(
                self.at,
                "E_UNSUPPORTED",
                format!("Expected an identifier, got '{name}'"),
            ));
        }
        Ok(self.emit(name.len(), Role::Js).into())
    }

    pub(super) fn xml_name(&self) -> &'s str {
        qname(self.rest())
    }

    pub(super) fn computation(&self, w: &str) -> bool {
        if matches!(
            w,
            "(" | "++"
                | "--"
                | "["
                | "!"
                | "new"
                | "typeof"
                | "true"
                | "false"
                | "null"
                | "'"
                | "`"
        ) {
            return true;
        }
        if !ident(w) {
            return false;
        }
        let name = self.xml_name();
        let end = if name.is_empty() { w.len() } else { name.len() };
        let next = trivia(&self.rest()[end..]);
        next.starts_with(['(', '['])
            || next.starts_with("++")
            || next.starts_with("--")
            || next.starts_with("?.")
            || super::expression::ASSIGN
                .iter()
                .any(|&op| next.starts_with(op))
            || next.strip_prefix('.').is_some_and(|s| {
                s.trim_start()
                    .starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '_' | '$'))
            })
            || self.rest()[w.len()..].starts_with("--")
            || name.ends_with("--")
    }

    pub(super) fn string(&mut self, quote: char, role: Role) -> Result<(ExprKind, bool)> {
        let (s, n, more) = chunk(self.rest(), self.at, quote, false)?;
        self.emit(n, role);
        Ok((s, more))
    }

    pub(super) fn raw_text(&mut self) -> Result<Option<Token>> {
        let at = self.skip()?;
        let input = self.rest();
        let Some(rest) = input.strip_prefix('{') else {
            return Ok(None);
        };
        let n = rest.bytes().take_while(|&b| b == b'=').count();
        if !rest[n..].starts_with('|') {
            return Ok(None);
        }
        let closing = format!("|{}}}", "=".repeat(n));
        let offset = n + 2;
        let payload = &input[offset..];
        let Some(end) = payload.find(&closing) else {
            return Err(parse_error(
                at,
                format!("Unterminated raw text block. Missing {closing}"),
            ));
        };
        self.emit(offset + end + closing.len(), Role::RawText);
        Ok(Some(Token {
            value: payload[..end].into(),
            at,
            quoted: true,
            units: None,
        }))
    }

    pub(super) fn xml(&mut self, role: Role, kind: Word) -> Result<Token> {
        let at = self.skip()?;
        let input = self.rest();
        let mut units = None;
        let (value, len, quoted) = if let Some(rest) = input.strip_prefix("\"\"\"") {
            let end = rest
                .find("\"\"\"")
                .ok_or_else(|| parse_error(at, "Unterminated triple-quoted string"))?;
            (rest[..end].into(), end + 6, true)
        } else if input.starts_with('"') {
            let (value, end, _) = chunk(input, at, '"', true)?;
            match value {
                ExprKind::Str(v) => (v, end, true),
                ExprKind::Units(v) => {
                    units = Some(v);
                    (String::new(), end, true)
                }
                _ => unreachable!(),
            }
        } else {
            let len = match kind {
                Word::Bare => input
                    .find([' ', '\t', '\r', '\n', '{', '}', ';', '=', '"'])
                    .unwrap_or(input.len()),
                Word::Tag => qname(input).len(),
                Word::Directive => {
                    1 + input[1..]
                        .find(|c: char| c != '-' && c != '_' && !c.is_alphanumeric())
                        .unwrap_or(input.len() - 1)
                }
            };
            if len == 0 {
                return Err(parse_error(at, "Missing name or value"));
            }
            (input[..len].into(), len, false)
        };
        self.emit(len, role);
        Ok(Token {
            value,
            at,
            quoted,
            units,
        })
    }

    // Scan groups once to distinguish parenthesized expressions from lambda
    // arguments and array/object literals from destructuring assignments.
    pub(super) fn after_group(&mut self) -> Result<&'s str> {
        let mut pos = self.pos;
        let mut stack = Vec::new();
        while !self.closers.contains_key(&self.pos) {
            let s = trivia(&self.source[pos..]);
            pos = self.source.len() - s.len();
            let Some(c) = s.chars().next() else {
                return Ok("");
            };
            if matches!(c, '"' | '\'' | '`') || (c == '}' && matches!(stack.last(), Some(None))) {
                let quote = if c == '}' {
                    stack.pop();
                    '`'
                } else {
                    c
                };
                let (_, n, more) = chunk(s, 0, quote, false).map_err(|mut e| {
                    e.at += self.at + self.source[self.pos..pos].chars().count();
                    e
                })?;
                pos += n;
                if more {
                    stack.push(None)
                }
                continue;
            }
            match c {
                '(' | '[' | '{' => stack.push(Some((c, pos))),
                ')' | ']' | '}' => {
                    let Some(Some((start, open))) = stack.pop() else {
                        return Ok("");
                    };
                    if !matches!((start, c), ('(', ')') | ('[', ']') | ('{', '}')) {
                        return Ok("");
                    }
                    self.closers.insert(open, pos + 1);
                }
                _ => {}
            }
            pos += c.len_utf8();
        }
        Ok(trivia(&self.source[self.closers[&self.pos]..]))
    }
}
