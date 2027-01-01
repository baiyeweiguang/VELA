//! File headers, scoped statements and XML fields.
use super::{
    lexer::{reserved, Role, Word},
    *,
};
use std::collections::HashSet;
use ExprKind as E;
use StmtKind as S;

const XML_CLOSE_HINT: &str = "Use { to start child elements or ; to end the element instead of >";
pub(crate) const CONCAT_HINT: &str =
    r#"Wrap the entire concatenation in $(...), e.g. $("M" + x + " 0")"#;

fn invalid_field(token: &lexer::Token, fallback: &str) -> Error {
    let value = &token.value;
    if value.ends_with('>') {
        return parse_error(token.at + value.chars().count() - 1, XML_CLOSE_HINT);
    }
    if value.starts_with("url(") {
        if value.len() <= 96
            && value
                .strip_prefix("url(#")
                .and_then(|s| s.strip_suffix(')'))
                .is_some_and(is_xml_name)
        {
            return parse_error(token.at, format!(r#"Quote the SVG reference as "{value}""#));
        }
        return parse_error(token.at, r#"Quote the SVG reference, e.g. "url(#water)""#);
    }
    parse_error(
        token.at,
        if value.starts_with('+') {
            CONCAT_HINT
        } else {
            fallback
        },
    )
}

fn append(block: &mut Block, names: &mut HashSet<String>, stmt: Stmt) -> Result<()> {
    for name in stmt.binding_names() {
        if !names.insert(name.to_owned()) {
            return Err(Error::new(
                stmt.at,
                "E_NAME",
                format!("Duplicate declaration of {name}"),
            ));
        }
    }
    block.code.push(stmt);
    Ok(())
}

impl Parser<'_> {
    fn import(&mut self, locals: &mut HashSet<String>) -> Result<()> {
        self.take("import")?;
        let namespace = self.accept("*")?;
        if namespace && !self.accept("as")? {
            return Err(Error::new(
                self.at,
                "E_IMPORT",
                "Expected import * as name from a module",
            ));
        } else if !namespace && !self.accept("{")? {
            return Err(Error::new(
                self.at,
                "E_IMPORT",
                "Expected import { name } or import * as name from a module",
            ));
        }
        let mut names = Vec::new();
        while namespace || self.peek()? != "}" {
            let at = self.at;
            let remote = if namespace {
                "*".to_owned()
            } else {
                self.identifier()?
            };
            let local = if namespace || self.accept("as")? {
                self.identifier()?
            } else {
                remote.clone()
            };
            if !locals.insert(local.clone()) {
                return Err(Error::new(
                    at,
                    "E_NAME",
                    format!("Duplicate import binding {local}"),
                ));
            }
            names.push((remote, local, at));
            if namespace || !self.accept(",")? {
                break;
            }
        }
        if !namespace {
            self.take("}")?;
        }
        self.take("from")?;
        let spec = self.peek()?;
        let at = self.at;
        let path = if matches!(spec, "'" | "\"") {
            let pos = self.pos;
            let (path, _) = self.string(spec.chars().next().unwrap(), Role::Field)?;
            if self.source[pos..self.pos].contains('\\') {
                return Err(Error::new(
                    at,
                    "E_IMPORT",
                    "Separate module path components with /. Escape sequences are unsupported",
                ));
            }
            let E::Str(path) = path else { unreachable!() };
            path
        } else if is_identifier(spec) {
            let path = format!("./{}.vela", self.take_role("", Role::Field)?);
            if self.peek()? != ";" {
                return Err(Error::new(
                    self.at,
                    "E_IMPORT",
                    r#"Expected a semicolon after the module name. Quote paths as "./audio/music.vela""#,
                ));
            }
            path
        } else {
            return Err(Error::new(
                at,
                "E_IMPORT",
                r#"Expected a module name or relative path such as music or "./music.vela""#,
            ));
        };
        self.take_role(";", Role::End)?;
        if names.is_empty() && !path.starts_with("std:") {
            return Err(Error::new(
                at,
                "E_IMPORT",
                "File imports must specify at least one name",
            ));
        }
        self.imports.push(Import { names, path, at });
        Ok(())
    }

    pub(super) fn block(&mut self, top: bool, params: &[Expr]) -> Result<Block> {
        self.block_inner(top, params, false)
    }
    fn block_inner(&mut self, top: bool, params: &[Expr], tail: bool) -> Result<Block> {
        if !top && !self.accept_role("{", Role::Open)? {
            return Err(parse_error(self.at, "Expected { to start the body"));
        }
        let mut names: HashSet<String> = params
            .iter()
            .flat_map(Expr::binding_names)
            .map(str::to_string)
            .collect();
        let mut block = Block::default();
        let mut has_duration = false;
        loop {
            let word = self.peek()?;
            if word.is_empty() || (!top && word == "}") {
                break;
            }
            if top {
                if self.rest().starts_with("params!") {
                    if !block.code.is_empty()
                        || !self.contracts.params.is_empty()
                        || !self.contracts.claims.is_empty()
                    {
                        return Err(parse_error(
                            self.at,
                            "Place one params! declaration before executable code",
                        ));
                    }
                    self.file_params(&mut names)?;
                    continue;
                }
                if self.rest().starts_with("verify!") {
                    self.verification_block()?;
                    continue;
                }
            }
            let mut exporting = false;
            if matches!(word, "import" | "export") && self.xml_name() == word {
                if !top {
                    return Err(Error::new(
                        self.at,
                        "E_IMPORT",
                        format!("{word} is only allowed at file scope"),
                    ));
                }
                if word == "import" {
                    if !block.code.is_empty()
                        || !self.contracts.params.is_empty()
                        || !self.contracts.claims.is_empty()
                    {
                        return Err(Error::new(
                            self.at,
                            "E_IMPORT",
                            "Place imports before declarations and executable statements",
                        ));
                    }
                    self.import(&mut names)?;
                    continue;
                }
                self.take("export")?;
                if !matches!(self.peek()?, "const" | "function" | "macro" | "extern") {
                    return Err(Error::new(
                        self.at,
                        "E_EXPORT",
                        "Only const, function, extern function and macro declarations can be exported",
                    ));
                }
                exporting = true;
            }
            let stmt = self.statement_at(tail)?;
            if matches!(&stmt.kind, S::Setting(k, _, None) if k == "duration!") {
                if has_duration {
                    return Err(Error::new(
                        stmt.at,
                        "E_DURATION",
                        "Declare the work duration only once",
                    ));
                }
                has_duration = true;
            }
            if exporting {
                if !matches!(
                    stmt.kind,
                    S::Declare { mutable: false, .. } | S::Function { .. }
                ) {
                    return Err(Error::new(
                        stmt.at,
                        "E_EXPORT",
                        "Invalid export declaration",
                    ));
                }
                self.exports
                    .extend(stmt.binding_names().into_iter().map(str::to_owned));
            }
            append(&mut block, &mut names, stmt)?;
        }
        if !top {
            self.take_role("}", Role::Close)?;
        }
        Ok(block)
    }

    pub(super) fn statement(&mut self) -> Result<Stmt> {
        self.statement_at(false)
    }
    fn statement_at(&mut self, tail: bool) -> Result<Stmt> {
        self.nested(|parser| {
            let at = parser.skip()?;
            parser.memoize(|p| {
                Ok(Stmt {
                    at,
                    kind: p.statement_kind(tail)?,
                })
            })
        })
    }

    fn statement_kind(&mut self, tail: bool) -> Result<StmtKind> {
        let w = self.peek()?;
        let at = self.at;
        let visual = self.context != Context::Function;
        if visual && reserved(w) && !self.xml_name().is_empty() && w != self.xml_name() {
            return self.element();
        }
        // Keep extern contextual so existing identifiers and SVG tags still work.
        let external =
            w == "extern" && lexer::word(lexer::trivia(&self.rest()[w.len()..])) == "function";
        let w = if external {
            self.take("extern")?;
            self.peek()?
        } else {
            w
        };
        let stmt = match w {
            "function" | "macro" => {
                let is_macro = w == "macro";
                if is_macro && !visual {
                    return Err(Error::new(
                        at,
                        "E_MACRO_CONTEXT",
                        "Cannot declare a macro inside a computation function",
                    ));
                }
                self.take(w)?;
                let name = self.identifier()?;
                let params = self.parameters()?;
                if !is_macro {
                    self.annotation(at)?;
                }
                let body = if external {
                    self.take_role(";", Role::End)?;
                    Block::default()
                } else {
                    let block = self.callable_body(&params, is_macro)?;
                    self.accept_role(";", Role::End)?;
                    block
                };
                return Ok(S::Function {
                    name,
                    params,
                    body,
                    is_macro,
                    external,
                });
            }
            "let" | "const" => self.variable(false)?.kind,
            "seed"
                if self.rest().strip_prefix("seed!").is_some_and(|s| {
                    s.is_empty()
                        || s.starts_with(char::is_whitespace)
                        || s.starts_with(';')
                        || s.starts_with("//")
                        || s.starts_with("/*")
                }) =>
            {
                self.emit(5, Role::Tag);
                let token = self.peek()?;
                let value = if token == ";" {
                    None
                } else if token.starts_with('$') {
                    Some(self.insert(Role::Field, "$")?)
                } else if lexer::is_number(token) {
                    let at = self.at;
                    let n = expression::number(self.take_role("", Role::Field)?);
                    Some(Expr {
                        at,
                        kind: E::Num(n),
                    })
                } else {
                    return Err(parse_error(
                        self.at,
                        "Expected a nonnegative integer, $name, $(expr) or a semicolon after seed!",
                    ));
                };
                S::Seed(value)
            }
            "{" => return Ok(S::Block(self.block(false, &[])?)),
            "if" => {
                self.take(w)?;
                let cond = self.parenthesized()?;
                let yes = self.control_body()?;
                let no = if self.accept("else")? {
                    Some(self.control_body()?)
                } else {
                    None
                };
                return Ok(S::If(cond, yes, no));
            }
            "for" | "while" | "do" => return self.loop_statement(),
            "switch" => return self.switch(),
            "return" | "continue" | "break" => {
                if w == "return" && self.context == Context::Top
                    || w == "continue" && self.loops == 0
                    || w == "break" && self.loops + self.switches == 0
                {
                    return Err(Error::new(
                        at,
                        "E_CONTROL_FLOW",
                        format!("{w} is outside a valid control flow context"),
                    ));
                }
                self.take(w)?;
                let end = self.pos;
                match w {
                    "break" => S::Break,
                    "continue" => S::Continue,
                    _ if self.peek()? == ";" => S::Return(None),
                    _ => {
                        if self.context == Context::Macro {
                            return Err(Error::new(
                                at,
                                "E_MACRO_CONTEXT",
                                "Macros cannot return values",
                            ));
                        }
                        if self.source[end..self.pos].contains(['\r', '\n']) {
                            return Err(parse_error(
                                at,
                                "A return expression must start on the same line as return",
                            ));
                        }
                        S::Return(Some(self.expr()?))
                    }
                }
            }
            kind @ ("emit" | "duration" | "sound" | "characters" | "comment" | "cdata" | "pi")
                if visual
                    && self.rest()[kind.len()..].starts_with('!')
                    && !self.rest()[kind.len()..].starts_with("!=") =>
            {
                self.emit(kind.len() + 1, Role::Tag);
                let directive = format!("{kind}!");
                match kind {
                    "emit" => {
                        let fields = self.fields(true)?;
                        if !matches!(fields.as_slice(), [Field::Arg(_)])
                            && !matches!(fields.as_slice(),[Field::Arg(_),Field::Named(k,..)] if k=="key")
                        {
                            return Err(Error::new(
                                at,
                                "E_FRAGMENT",
                                "Expected emit! $fragment [key=value];",
                            ));
                        }
                        S::Setting(directive, fields, None)
                    }
                    _ if vela_stdlib::binding::Directive::parse(&directive).is_some() => {
                        let fields = self.fields(true)?;
                        if kind == "duration" {
                            if self.depth != 1 {
                                return Err(Error::new(
                                    at,
                                    "E_DURATION",
                                    "Declare duration! 4s; at file scope",
                                ));
                            }
                            let valid = match &fields[..] {
                                [Field::Arg(_)] => true,
                                [Field::Arg(_), Field::Named(
                                    k,
                                    _,
                                    Expr {
                                        kind: E::Str(v) | E::Bare(v),
                                        ..
                                    },
                                )] => k == "repeatCount" && v == "indefinite",
                                _ => false,
                            };
                            if !valid || self.peek()? != ";" {
                                return Err(Error::new(at, "E_DURATION", "Expected duration! 4s; or duration! 4s repeatCount=indefinite;"));
                            }
                        }
                        S::Setting(directive, fields, None)
                    }
                    "characters" | "comment" | "cdata" | "pi" => {
                        let target = if kind == "pi" {
                            let t = self.xml(Role::Field, Word::Bare)?;
                            if !is_xml_name(&t.value) || t.value.eq_ignore_ascii_case("xml") {
                                return Err(Error::new(
                                    t.at,
                                    "E_XML",
                                    "Invalid processing instruction target",
                                ));
                            }
                            t.value
                        } else {
                            String::new()
                        };
                        S::Literal(
                            if kind == "characters" { "text" } else { kind }.into(),
                            target,
                            self.value(Role::Field)?,
                        )
                    }
                    _ => {
                        return Err(parse_error(
                            at,
                            format!("Unknown or misplaced directive {directive}"),
                        ))
                    }
                }
            }
            _ if visual
                && (self.rest()[self.xml_name().len()..].starts_with('!')
                    && !self.xml_name().is_empty()
                    && !self.rest()[self.xml_name().len()..].starts_with("!=")
                    || !self.computation(w)
                        && !self.rest()[w.len()..].trim_start().starts_with("!=")) =>
            {
                return self.element()
            }
            _ => {
                let expr = self.expr()?;
                if tail && self.peek()? == "}" {
                    return Ok(S::Return(Some(expr)));
                }
                S::Expr(expr)
            }
        };
        self.take_role(";", Role::End)?;
        Ok(stmt)
    }

    pub(super) fn fragment(&mut self, at: usize) -> Result<Expr> {
        // A deferred visual body has its own control-flow boundary, just like
        // a macro. In particular break/continue cannot target an outer loop.
        let body = self.callable_body(&[], true)?;
        Ok(Expr {
            at,
            kind: E::Fragment(body),
        })
    }

    fn variable(&mut self, allow_of: bool) -> Result<Stmt> {
        let at = self.skip()?;
        let mutable = self.take("")? == "let";
        let mut bindings = Vec::new();
        loop {
            let target = self.pattern(false, false)?;
            if matches!(target.kind, E::Id(_)) {
                self.annotation(target.at)?;
            }
            let init = if self.accept("=")? {
                Some(self.expr()?)
            } else {
                if !(mutable && matches!(target.kind, E::Id(_)) || allow_of && self.peek()? == "of")
                {
                    return Err(parse_error(
                        target.at,
                        "const and destructuring declarations require initializers",
                    ));
                }
                None
            };
            bindings.push((target, init));
            if !self.accept(",")? {
                break;
            }
            if matches!(self.peek()?, ";" | ")" | "") {
                return Err(parse_error(self.at, "Expected a binding after the comma"));
            }
        }
        let stmt = Stmt {
            at,
            kind: S::Declare { mutable, bindings },
        };
        if allow_of {
            let mut names = HashSet::new();
            if stmt
                .binding_names()
                .into_iter()
                .any(|name| !names.insert(name))
            {
                return Err(Error::new(at, "E_NAME", "Duplicate declaration in loop"));
            }
        }
        Ok(stmt)
    }

    fn switch(&mut self) -> Result<StmtKind> {
        self.take("switch")?;
        let value = self.parenthesized()?;
        self.take_role("{", Role::Open)?;
        let mut body = Block::default();
        let mut names = HashSet::new();
        let mut cases = Vec::new();
        let mut default = false;
        self.switches += 1;
        while self.peek()? != "}" {
            let test = if self.accept_role("case", Role::Label)? {
                Some(self.expr()?)
            } else if self.accept_role("default", Role::Label)? {
                if default {
                    return Err(parse_error(
                        self.at,
                        "A switch can have only one default clause",
                    ));
                }
                default = true;
                None
            } else {
                return Err(parse_error(self.at, "Expected case or default in switch"));
            };
            self.take_role(":", Role::LabelEnd)?;
            cases.push((test, body.code.len()));
            while !matches!(self.peek()?, "case" | "default" | "}" | "") {
                append(&mut body, &mut names, self.statement()?)?;
            }
        }
        self.take_role("}", Role::Close)?;
        self.switches -= 1;
        Ok(S::Switch(value, cases, body))
    }

    // A single statement has the same scope as a braced body. Parsing the
    // entire statement first binds an else to the nearest unmatched if.
    fn control_body(&mut self) -> Result<Block> {
        if self.peek()? == "{" {
            return self.block(false, &[]);
        }
        let stmt = self.statement()?;
        if matches!(stmt.kind, S::Declare { .. } | S::Function { .. }) {
            return Err(parse_error(
                stmt.at,
                "Wrap a declaration in a block with braces",
            ));
        }
        Ok(Block { code: vec![stmt] })
    }

    fn loop_statement(&mut self) -> Result<StmtKind> {
        let at = self.at;
        let mut kind = self.take("")?;
        let mut init = None;
        let mut update = Vec::new();
        let mut cond = None;
        let body;
        if kind == "do" {
            self.loops += 1;
            body = self.control_body()?;
            self.loops -= 1;
            self.take_role("while", Role::DoWhile)?;
            cond = Some(self.parenthesized()?);
            self.take_role(";", Role::End)?;
        } else {
            self.take("(")?;
            if kind == "while" {
                cond = Some(self.expr()?)
            } else {
                init = match self.peek()? {
                    "let" | "const" => Some(Box::new(self.variable(true)?)),
                    ";" => None,
                    _ => Some(Box::new(Stmt {
                        at: self.at,
                        kind: S::Expr(self.expr()?),
                    })),
                };
                if self.accept("of")? {
                    if !matches!(init.as_deref().map(|s| &s.kind),Some(S::Declare{bindings,..}) if bindings.len()==1 && bindings[0].1.is_none())
                    {
                        return Err(parse_error(at,"A for...of loop requires a single let or const binding without an initializer"));
                    }
                    kind = "of";
                    cond = Some(self.expr()?);
                } else {
                    self.take(";")?;
                    if self.peek()? != ";" {
                        cond = Some(self.expr()?)
                    }
                    self.take(";")?;
                    if self.peek()? != ")" {
                        update.push(self.expr()?);
                        while self.accept(",")? {
                            update.push(self.expr()?)
                        }
                    }
                }
            }
            self.take(")")?;
            self.loops += 1;
            body = self.control_body()?;
            self.loops -= 1;
        }
        Ok(S::Loop {
            kind: kind.into(),
            init,
            cond,
            update,
            body,
        })
    }

    pub(super) fn callable_body(&mut self, params: &[Expr], is_macro: bool) -> Result<Block> {
        let saved = (self.context, self.loops, self.switches);
        self.context = if is_macro {
            Context::Macro
        } else {
            Context::Function
        };
        self.loops = 0;
        self.switches = 0;
        let block = self.block_inner(false, params, !is_macro)?;
        (self.context, self.loops, self.switches) = saved;
        Ok(block)
    }

    fn insert(&mut self, role: Role, sigil: &str) -> Result<Expr> {
        self.emit(sigil.len(), role);
        if self.rest().starts_with(char::is_whitespace) {
            return Err(parse_error(
                self.at,
                "A name or opening parenthesis must immediately follow the insertion marker",
            ));
        }
        let result = if self.rest().starts_with('(') {
            self.parenthesized()?
        } else {
            if sigil == "$" && self.rest().starts_with(['"', '\'', '`']) {
                return Err(Error::new(
                    self.at,
                    "E_UNSUPPORTED",
                    "Use a template inside $(...), e.g. $(`M${x} 0`)",
                ));
            }
            let mut base = Expr {
                at: self.at,
                kind: E::Id(self.identifier()?),
            };
            // Unlike JS expressions, adjacent reads stop before trivia:
            // in "$point.x .5" the decimal starts a new SVG field.
            while self.rest().starts_with(['.', '[']) {
                let at = self.at;
                let key = if let Some(rest) = self.rest().strip_prefix('.') {
                    let name = lexer::word(rest);
                    if !lexer::ident(name) {
                        return Err(parse_error(
                            at + 1,
                            "Expected a field name immediately after .",
                        ));
                    }
                    self.emit(1 + name.len(), Role::Member);
                    Expr {
                        at: at + 1,
                        kind: E::Str(name.into()),
                    }
                } else {
                    self.subscript()?
                };
                base = Expr {
                    at,
                    kind: E::Get(Box::new(base), Box::new(key), false),
                };
            }
            base
        };
        let rest = self.rest();
        if !(rest.is_empty()
            || rest.starts_with([' ', '\t', '\r', '\n', ';', '{', '}'])
            || rest.starts_with("//")
            || rest.starts_with("/*"))
        {
            if rest
                .strip_prefix('>')
                .is_some_and(|s| s.is_empty() || s.starts_with([' ', '\t', '\r', '\n', ';', '}']))
            {
                return Err(parse_error(self.at, XML_CLOSE_HINT));
            }
            return Err(parse_error(self.at, format!("An inserted expression must occupy the entire value. Use {sigil}(...) for calculations")));
        }
        Ok(result)
    }

    fn value(&mut self, role: Role) -> Result<Expr> {
        self.skip()?;
        if self.rest().starts_with('$') {
            return self.insert(role, "$");
        }
        let token = self.xml(role, Word::Bare)?;
        if !token.atom() {
            return Err(invalid_field(
                &token,
                "Enclose values containing special characters in double quotes",
            ));
        }
        Ok(token.into_expr())
    }

    fn element(&mut self) -> Result<StmtKind> {
        let tag = self.xml(Role::Tag, Word::Tag)?;
        tag.check_name()?;
        if !tag.quoted && reserved(&tag.value) {
            return Err(Error::new(
                tag.at,
                "E_UNSUPPORTED",
                format!(
                    "Unsupported statement {}. Quote the name to use it as an XML element",
                    tag.value
                ),
            ));
        }
        if !self.rest().starts_with('!') {
            return Err(parse_error(
                self.at,
                "Expected ! immediately after the element name",
            ));
        }
        self.emit(1, Role::Member);
        if matches!(
            tag.value.rsplit(':').next(),
            Some("animateColor" | "animateMotion" | "animateTransform" | "discard" | "mpath")
        ) {
            return Err(Error::new(
                tag.at,
                "E_UNSUPPORTED",
                format!("{} is an SVG animation element. Express the current value using time or keyframes(time, …)", tag.value),
            ));
        }
        let mut fields = self.fields(!tag.value.contains('.'))?;
        let body = if self.accept_role(";", Role::End)? {
            None
        } else if let Some(raw) = self.raw_text()? {
            let value = Expr {
                at: raw.at,
                kind: E::Str(raw.value),
            };
            Some(Block {
                code: vec![Stmt {
                    at: raw.at,
                    kind: S::Literal("text".into(), String::new(), value),
                }],
            })
        } else {
            Some(self.block(false, &[])?)
        };
        // Browser clicks have no observation time. Allow only local,
        // literal paint or numeric transitions, never event handlers.
        if matches!(tag.value.rsplit(':').next(), Some("set" | "animate")) {
            let animate = tag.value == "animate";
            if animate {
                if let Some(Field::Arg(e)) = fields.first() {
                    fields[0] = Field::Named("attributeName".into(), e.at, e.clone());
                }
            }
            let mut seen = HashSet::new();
            let valid = fields.iter().all(|f| {
                let Field::Named(
                    name,
                    _,
                    Expr {
                        kind: E::Bare(v) | E::Str(v),
                        ..
                    },
                ) = f
                else {
                    return false;
                };
                if !seen.insert(name.as_str()) {
                    return false;
                }
                match name.as_str() {
                    "begin" => v == "click" || v.strip_suffix(".click").is_some_and(is_identifier),
                    "attributeName" if animate => matches!(
                        v.as_str(),
                        "x" | "y"
                            | "cx"
                            | "cy"
                            | "r"
                            | "rx"
                            | "ry"
                            | "x1"
                            | "y1"
                            | "x2"
                            | "y2"
                            | "width"
                            | "height"
                            | "opacity"
                            | "fill-opacity"
                            | "stroke-opacity"
                            | "stroke-width"
                            | "stroke-dashoffset"
                    ),
                    "attributeName" => matches!(v.as_str(), "fill" | "stroke"),
                    "from" | "to" if animate => v.parse::<f64>().is_ok_and(f64::is_finite),
                    "fill" if animate => matches!(v.as_str(), "freeze" | "remove"),
                    "to" => v.parse::<svgtypes::Color>().is_ok(),
                    "dur" => {
                        crate::svg::clock_seconds(v, false).is_some_and(|s| s > 0. && s.is_finite())
                    }
                    _ => false,
                }
            });
            if !matches!(tag.value.as_str(), "set" | "animate")
                || body.is_some()
                || !valid
                || !["attributeName", "begin", "dur", "to"]
                    .iter()
                    .all(|k| seen.contains(k))
                || animate && !seen.contains("from")
            {
                return Err(Error::new(
                    tag.at,
                    "E_UNSUPPORTED",
                    "Expected animate! cx from=1 to=9 dur=2s begin=click; or set! attributeName=fill to=red begin=button.click dur=1s;",
                ));
            }
        }
        Ok(S::Element(tag.value, fields, body))
    }

    fn fields(&mut self, check_duplicates: bool) -> Result<Vec<Field>> {
        let mut fields = vec![];
        let mut named = false;
        let mut explicit = HashSet::new();
        loop {
            // The visual grammar only needs a delimiter or spread here.
            // Avoid scanning each bare field as a JS token before reading it.
            self.skip()?;
            match self.rest().as_bytes() {
                [b';' | b'{', ..] => break,
                [] | [b'}', ..] => {
                    return Err(parse_error(
                        self.at,
                        "Expected ; or { after the element header",
                    ))
                }
                [b'.', b'.', b'.', ..] => {
                    fields.push(Field::Spread({
                        self.emit(3, Role::Field);
                        if !self.rest().starts_with('$') {
                            return Err(parse_error(self.at, "Expected ...$attrs"));
                        }
                        self.insert(Role::Member, "$")?
                    }));
                    named = true;
                    continue;
                }
                _ => {}
            }
            let value = if self.rest().starts_with('$') {
                self.value(Role::Field)?
            } else {
                let t = self.xml(Role::Field, Word::Bare)?;
                self.skip()?;
                if self.rest().starts_with('=') && self.accept_role("=", Role::Eq)? {
                    t.check_name()?;
                    if check_duplicates && !explicit.insert(t.value.clone()) {
                        return Err(Error::new(
                            t.at,
                            "E_DUP_ATTR",
                            format!("Duplicate attribute {}", t.value),
                        ));
                    }
                    fields.push(Field::Named(t.value, t.at, self.value(Role::Value)?));
                    named = true;
                    continue;
                }
                if !t.atom() {
                    return Err(invalid_field(
                        &t,
                        "Positional arguments must be bare values or strings",
                    ));
                }
                if named
                    && !t.quoted
                    && t.value
                        .strip_prefix('+')
                        .is_some_and(|s| !lexer::is_number(s))
                {
                    return Err(parse_error(t.at, CONCAT_HINT));
                }
                t.into_expr()
            };
            if named {
                return Err(parse_error(
                    value.at,
                    "Positional arguments must precede named attributes and spreads",
                ));
            }
            fields.push(Field::Arg(value))
        }
        Ok(fields)
    }
}
