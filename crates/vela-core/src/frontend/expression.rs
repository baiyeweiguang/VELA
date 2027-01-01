//! Pratt parser for the closed VELA computation language.
use super::{
    lexer::{ident, is_number, number_base, reserved},
    *,
};
use num_traits::ToPrimitive;
use std::collections::HashSet;
use ExprKind as E;

pub(super) const ASSIGN: &[&str] = &[
    "=", "+=", "-=", "*=", "/=", "%=", "**=", "&=", "^=", "|=", "<<=", ">>=", ">>>=", "??=", "&&=",
    "||=",
];
const PREFIX: u8 = 14;
fn precedence(op: &str) -> u8 {
    match op {
        "?" => 2,
        "||" | "??" => 3,
        "&&" => 4,
        "|" => 5,
        "^" => 6,
        "&" => 7,
        "==" | "===" | "!==" | "!=" => 8,
        "<" | "<=" | ">" | ">=" => 9,
        "<<" | ">>" | ">>>" => 10,
        "+" | "-" => 11,
        "*" | "/" | "%" => 12,
        "**" => 13,
        _ if ASSIGN.contains(&op) => 1,
        _ => 0,
    }
}

pub(super) fn number(s: &str) -> f64 {
    let stripped;
    let raw = if s.contains('_') {
        stripped = s.replace('_', "");
        &stripped
    } else {
        s
    };
    let base = number_base(raw);
    if base == 10 {
        raw.parse().unwrap_or(f64::NAN)
    } else {
        // Convert the whole integer before rounding to a binary64 value.
        num_bigint::BigUint::parse_bytes(&raw.as_bytes()[2..], base)
            .and_then(|n| n.to_f64())
            .unwrap_or(f64::INFINITY)
    }
}

fn unit_value(n: f64, unit: &str) -> f64 {
    if unit == "ms" {
        n / 1000.
    } else if unit.eq_ignore_ascii_case("db") {
        10.0f64.powf(n / 20.)
    } else {
        n
    }
}

pub(crate) fn field_number(text: &str) -> Option<f64> {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let word = lexer::word(unsigned);
    if !is_number(word) {
        return None;
    }
    let unit = &unsigned[word.len()..];
    if !unit.is_empty()
        && !(number_base(word) == 10
            && (matches!(unit, "ms" | "s")
                || ["db", "hz", "amp"]
                    .iter()
                    .any(|u| unit.eq_ignore_ascii_case(u))))
    {
        return None;
    }
    let n = number(word) * if text.starts_with('-') { -1. } else { 1. };
    let value = unit_value(n, unit);
    value.is_finite().then_some(value)
}

fn target(expr: &Expr) -> Result<()> {
    if !matches!(expr.kind, E::Id(_) | E::Get(_, _, false)) {
        return Err(Error::new(
            expr.at,
            "E_UNSUPPORTED",
            "Invalid assignment target",
        ));
    }
    Ok(())
}
fn logical(op: &str) -> bool {
    matches!(op, "??" | "||" | "&&")
}

impl Parser<'_> {
    pub(super) fn parenthesized(&mut self) -> Result<Expr> {
        self.take("(")?;
        let value = self.expr()?;
        self.take(")")?;
        Ok(value)
    }

    pub(super) fn pattern(&mut self, default: bool, assign: bool) -> Result<Expr> {
        self.nested(|this| this.pattern_inner(default, assign))
    }

    fn pattern_inner(&mut self, default: bool, assign: bool) -> Result<Expr> {
        let word = self.peek()?;
        let at = self.at;
        let mut node = if matches!(word, "[" | "{") {
            self.take(word)?;
            let obj = word == "{";
            let mut array = Vec::new();
            let mut object = Vec::new();
            let end = if obj { "}" } else { "]" };
            while self.peek()? != end {
                if !obj && self.accept(",")? {
                    array.push(None);
                    continue;
                }
                let start = self.at;
                if self.accept("...")? {
                    let x = self.pattern(false, assign)?;
                    if obj && !matches!(x.kind, E::Id(_) | E::Get(..)) {
                        return Err(parse_error(
                            start,
                            "An object rest pattern requires a single target",
                        ));
                    }
                    let rest = Expr {
                        at: start,
                        kind: E::Rest(Box::new(x)),
                    };
                    if obj {
                        object.push((None, rest))
                    } else {
                        array.push(Some(rest))
                    }
                    if self.peek()? != end {
                        return Err(parse_error(
                            start,
                            "A rest element must come last and cannot have a default value",
                        ));
                    }
                    break;
                }
                if obj {
                    let (key, shorthand) = self.field_name()?;
                    let binding = if self.accept(":")? {
                        self.pattern(true, assign)?
                    } else if let Some(name) = shorthand {
                        let id = Expr {
                            at: start,
                            kind: E::Id(name),
                        };
                        if self.accept("=")? {
                            Expr {
                                at: start,
                                kind: E::Default(Box::new(id), Box::new(self.expr()?)),
                            }
                        } else {
                            id
                        }
                    } else {
                        return Err(parse_error(
                            start,
                            "Destructured fields require a binding target",
                        ));
                    };
                    object.push((Some(key), binding));
                } else {
                    array.push(Some(self.pattern(true, assign)?));
                }
                if !self.accept(",")? {
                    break;
                }
            }
            self.take(end)?;
            Expr {
                at,
                kind: if obj {
                    E::ObjectPattern(object)
                } else {
                    E::ArrayPattern(array)
                },
            }
        } else if assign {
            let x = self.pratt(PREFIX)?;
            target(&x)?;
            x
        } else {
            Expr {
                at,
                kind: E::Id(self.identifier()?),
            }
        };
        if default && self.accept("=")? {
            node = Expr {
                at,
                kind: E::Default(Box::new(node), Box::new(self.expr()?)),
            };
        }
        Ok(node)
    }

    pub(super) fn parameters(&mut self) -> Result<Vec<Expr>> {
        self.take("(")?;
        let mut params = Vec::new();
        let mut names = HashSet::new();
        while self.peek()? != ")" {
            let at = self.at;
            let param = if self.accept("**")? {
                let target = Expr {
                    at: self.skip()?,
                    kind: E::Id(self.identifier()?),
                };
                if self.peek()? != ")" {
                    return Err(parse_error(at, "**attrs must come last"));
                }
                Expr {
                    at,
                    kind: E::Attrs(Box::new(target)),
                }
            } else if self.accept("...")? {
                let rest = self.pattern(false, false)?;
                if self.peek()? != ")"
                    && !(self.rest().starts_with(',')
                        && lexer::trivia(&self.rest()[1..]).starts_with("**"))
                {
                    return Err(parse_error(
                        at,
                        "A rest parameter must come last and cannot have a default value",
                    ));
                }
                Expr {
                    at,
                    kind: E::Rest(Box::new(rest)),
                }
            } else {
                let target = self.pattern(false, false)?;
                if matches!(target.kind, E::Id(_)) {
                    self.annotation(target.at)?;
                }
                if self.accept("=")? {
                    Expr {
                        at,
                        kind: E::Default(Box::new(target), Box::new(self.expr()?)),
                    }
                } else {
                    target
                }
            };
            for name in param.binding_names() {
                if !names.insert(name.to_owned()) {
                    return Err(Error::new(
                        at,
                        "E_NAME",
                        format!("Duplicate parameter {name}"),
                    ));
                }
            }
            params.push(param);
            if !self.accept(",")? {
                break;
            }
        }
        self.take(")")?;
        Ok(params)
    }

    fn arrow(&mut self, params: Vec<Expr>) -> Result<E> {
        self.take("=>")?;
        let body = if self.peek()? == "{" {
            Body::Block(self.callable_body(&params, false)?)
        } else {
            Body::Expr(Box::new(self.expr()?))
        };
        Ok(E::Lambda(String::new(), params, body))
    }

    fn arguments(&mut self) -> Result<Vec<Expr>> {
        self.take("(")?;
        let mut args = Vec::new();
        let mut names = HashSet::new();
        while self.peek()? != ")" {
            let at = self.at;
            let word = self.peek()?;
            let arg = if is_identifier(word)
                && lexer::trivia(&self.rest()[word.len()..]).starts_with(':')
            {
                let key = self.identifier()?;
                if !names.insert(key.clone()) {
                    return Err(Error::new(at, "E_DUP_ATTR", "Duplicate named argument"));
                }
                self.take(":")?;
                Expr {
                    at,
                    kind: E::Named(key, Box::new(self.expr()?)),
                }
            } else if !names.is_empty() {
                return Err(parse_error(
                    at,
                    "Positional arguments must precede named arguments",
                ));
            } else if self.accept("...")? {
                if matches!(self.peek()?, ")" | "," | "") {
                    return Err(parse_error(
                        at,
                        "Expected an expression after the argument spread operator",
                    ));
                }
                Expr {
                    at,
                    kind: E::Spread(Box::new(self.expr()?)),
                }
            } else {
                self.expr()?
            };
            args.push(arg);
            if !self.accept(",")? {
                break;
            }
        }
        self.take(")")?;
        Ok(args)
    }

    pub(super) fn expr(&mut self) -> Result<Expr> {
        self.pratt(1)
    }

    fn pratt(&mut self, min: u8) -> Result<Expr> {
        self.nested(|this| this.pratt_inner(min))
    }
    fn pratt_inner(&mut self, min: u8) -> Result<Expr> {
        let mut left = self.prefix()?;
        let mut chain = false;
        loop {
            let mut op = self.peek()?;
            let at = self.at;
            let optional = op == "?.";
            if optional {
                chain = true;
                self.take(op)?;
                op = self.peek()?;
                if !matches!(op, "(" | "[") {
                    op = "."
                }
            } else if chain && !matches!(op, "." | "[" | "(") {
                left = Expr {
                    at: left.at,
                    kind: E::Chain(Box::new(left)),
                };
                chain = false;
            }
            let kind = match op {
                "(" => E::Call(Box::new(left), self.arguments()?, optional),
                "." | "[" => {
                    let key = if op == "[" {
                        self.subscript()?
                    } else {
                        if !optional {
                            self.take(".")?;
                        }
                        if !ident(self.peek()?) {
                            return Err(parse_error(self.at, "Expected a field name"));
                        }
                        Expr {
                            at: self.at,
                            kind: E::Str(self.take("")?.into()),
                        }
                    };
                    E::Get(Box::new(left), Box::new(key), optional)
                }
                "++" | "--" => {
                    self.take(op)?;
                    target(&left)?;
                    E::Update(op.into(), Box::new(left), false)
                }
                _ => {
                    let p = precedence(op);
                    if p < min {
                        return Ok(left);
                    }
                    self.take(op)?;
                    if op == "?" {
                        let yes = self.expr()?;
                        self.take(":")?;
                        E::Choose(Box::new(left), Box::new(yes), Box::new(self.expr()?))
                    } else {
                        let assign = p == 1;
                        if assign
                            && !(op == "="
                                && matches!(left.kind, E::ArrayPattern(_) | E::ObjectPattern(_)))
                        {
                            target(&left)?;
                        }
                        if op == "**" && matches!(left.kind, E::Unary(..)) {
                            return Err(parse_error(
                                at,
                                "Parenthesize a unary expression on the left of exponentiation",
                            ));
                        }
                        let right = self.pratt(p + u8::from(!assign && op != "**"))?;
                        if logical(op) {
                            for operand in [&left, &right] {
                                if let E::Binary(nested, ..) = &operand.kind {
                                    if logical(nested) && (nested == "??") != (op == "??") {
                                        return Err(parse_error(
                                            at,
                                            "Use parentheses when combining ?? with && or ||",
                                        ));
                                    }
                                }
                            }
                        }
                        if assign {
                            E::Assign(op.into(), Box::new(left), Box::new(right))
                        } else {
                            // Inequality has the same strict value semantics in both spellings.
                            let op = if op == "!=" { "!==" } else { op };
                            E::Binary(op.into(), Box::new(left), Box::new(right))
                        }
                    }
                }
            };
            left = Expr { at, kind };
        }
    }

    pub(super) fn subscript(&mut self) -> Result<Expr> {
        self.take("[")?;
        if self.peek()? == "]" {
            return Err(parse_error(
                self.at,
                "Expected an index or property name inside [...]",
            ));
        }
        let key = self.expr()?;
        self.take("]")?;
        Ok(key)
    }

    pub(super) fn unit_literal(
        &mut self,
        at: usize,
        word: &str,
        sign: Option<f64>,
    ) -> Result<Option<f64>> {
        if !is_number(word) || number_base(word) != 10 {
            return Ok(None);
        }
        let suffix = &self.rest()[word.len()..];
        let n = suffix.bytes().take_while(u8::is_ascii_alphabetic).count();
        let unit = &suffix[..n];
        let db = unit.eq_ignore_ascii_case("db");
        let time = matches!(unit, "s" | "ms");
        if !(db
            || sign.is_none()
                && (time || unit.eq_ignore_ascii_case("hz") || unit.eq_ignore_ascii_case("amp")))
            || suffix[n..].starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$'))
        {
            return Ok(None);
        }
        self.emit(word.len() + n, Role::Js);
        let value = number(word) * sign.unwrap_or(1.0);
        if !value.is_finite() {
            return Err(parse_error(
                at,
                if time {
                    "Time literals must be finite"
                } else {
                    "Audio literals must be finite"
                },
            ));
        }
        let value = unit_value(value, unit);
        if !value.is_finite() {
            return Err(parse_error(at, "Decibel gain exceeds the numeric range"));
        }
        Ok(Some(value))
    }

    fn prefix(&mut self) -> Result<Expr> {
        let word = self.peek()?;
        let at = self.at;
        let kind = match word {
            "new" => {
                self.take(word)?;
                let name = self.peek()?;
                if !matches!(name, "Map" | "Set" | "Path2D") {
                    return Err(Error::new(
                        at,
                        "E_UNSUPPORTED",
                        format!("Unsupported constructor {name}"),
                    ));
                }
                self.take(name)?;
                let args = if self.peek()? == "(" {
                    self.arguments()?
                } else {
                    vec![]
                };
                E::New(name.into(), args)
            }
            "+" | "-" | "!" | "~" | "++" | "--" | "&" | "typeof" => {
                self.take(word)?;
                if matches!(word, "+" | "-") {
                    let next = self.peek()?;
                    if let Some(n) =
                        self.unit_literal(at, next, Some(if word == "-" { -1.0 } else { 1.0 }))?
                    {
                        return Ok(Expr {
                            at,
                            kind: E::Num(n),
                        });
                    }
                }
                let arg = self.pratt(PREFIX)?;
                if word.len() == 2 {
                    target(&arg)?;
                    E::Update(word.into(), Box::new(arg), true)
                } else {
                    E::Unary(word.into(), Box::new(arg))
                }
            }
            "(" if self.after_group()?.starts_with("=>") => {
                let params = self.parameters()?;
                self.arrow(params)?
            }
            "(" => E::Group(Box::new(self.parenthesized()?)),
            "fragment" if super::lexer::trivia(&self.rest()[word.len()..]).starts_with('{') => {
                self.take(word)?;
                return self.fragment(at);
            }
            "function" => {
                self.take(word)?;
                let name = if self.peek()? == "(" {
                    String::new()
                } else {
                    self.identifier()?
                };
                let params = self.parameters()?;
                let body = Body::Block(self.callable_body(&params, false)?);
                E::Lambda(name, params, body)
            }
            "\"" | "'" | "`" => {
                let mut parts = Vec::new();
                loop {
                    let start = self.at;
                    let role = if parts.is_empty() {
                        Role::Js
                    } else {
                        Role::Chunk
                    };
                    let (kind, more) = self.string(word.chars().next().unwrap(), role)?;
                    if !more && parts.is_empty() {
                        return Ok(Expr { at, kind });
                    }
                    parts.push(Expr { at: start, kind });
                    if !more {
                        break;
                    }
                    parts.push(self.expr()?);
                    if self.peek()? != "}" {
                        return Err(parse_error(self.at, "Missing } in template interpolation"));
                    }
                }
                E::Template(parts)
            }
            "[" | "{" => {
                let next = self.after_group()?;
                if next.starts_with('=') && !next.starts_with("==") && !next.starts_with("=>") {
                    return self.pattern(false, true);
                }
                self.collection(word)?
            }
            _ if is_number(word) => {
                let n = if let Some(value) = self.unit_literal(at, word, None)? {
                    value
                } else {
                    self.take("")?;
                    number(word)
                };
                E::Num(n)
            }
            "null" | "true" | "false" => {
                self.take(word)?;
                if word == "null" {
                    E::Null
                } else {
                    E::Bool(word == "true")
                }
            }
            _ => {
                let name = self.identifier()?;
                if self.peek()? == "=>" {
                    self.arrow(vec![Expr {
                        at,
                        kind: E::Id(name),
                    }])?
                } else {
                    E::Id(name)
                }
            }
        };
        Ok(Expr { at, kind })
    }

    fn field_name(&mut self) -> Result<(Expr, Option<String>)> {
        let w = self.peek()?;
        let at = self.at;
        if w == "[" {
            let mut x = self.subscript()?;
            // Static keys do not execute instructions in the VM. A computed
            // literal is still evaluated and charged like any other expression.
            if matches!(x.kind, E::Str(_)) {
                x = Expr {
                    at,
                    kind: E::Group(Box::new(x)),
                }
            }
            return Ok((x, None));
        }
        let shorthand = ident(w);
        let key = if shorthand {
            self.take(w)?.to_owned()
        } else if matches!(w, "\"" | "'") || is_number(w) {
            match self.prefix()?.kind {
                E::Str(key) => key,
                E::Num(v) => crate::builtins::decimal(v).into(),
                E::Units(units) => {
                    return Ok((
                        Expr {
                            at,
                            kind: E::Units(units),
                        },
                        None,
                    ))
                }
                _ => unreachable!(),
            }
        } else {
            return Err(Error::new(
                at,
                "E_UNSUPPORTED",
                "Objects require data fields",
            ));
        };
        if key == "__proto__" {
            return Err(Error::new(
                at,
                "E_UNSUPPORTED",
                "Prototype operations are unsupported",
            ));
        }
        let name = (shorthand && !reserved(&key)).then(|| key.clone());
        Ok((
            Expr {
                at,
                kind: E::Str(key),
            },
            name,
        ))
    }

    fn collection(&mut self, word: &str) -> Result<E> {
        self.take(word)?;
        let obj = word == "{";
        let end = if obj { "}" } else { "]" };
        let mut array = Vec::new();
        let mut object = Vec::new();
        while self.peek()? != end {
            let at = self.at;
            if self.accept("...")? {
                let value = self.expr()?;
                if obj {
                    object.push((None, value))
                } else {
                    array.push(Expr {
                        at,
                        kind: E::Spread(Box::new(value)),
                    })
                }
            } else if obj {
                let (key, shorthand) = self.field_name()?;
                let value = if self.accept(":")? {
                    self.expr()?
                } else if let Some(name) = shorthand {
                    Expr {
                        at,
                        kind: E::Id(name),
                    }
                } else {
                    return Err(parse_error(self.at, "Missing object field value"));
                };
                object.push((Some(key), value))
            } else {
                if self.peek()? == "," {
                    return Err(Error::new(
                        self.at,
                        "E_UNSUPPORTED",
                        "Sparse arrays are unsupported",
                    ));
                }
                array.push(self.expr()?)
            }
            if !self.accept(",")? {
                break;
            }
        }
        self.take(end)?;
        Ok(if obj {
            E::Object(object)
        } else {
            E::Array(array)
        })
    }
}
