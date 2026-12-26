//! Mathematical expressions are read-only. Only contract blocks use mathematical
//! precedence, equality, powers and chained comparisons. JS parsing stays intact.
use super::*;
mod objects;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Contracts {
    pub params: Vec<Parameter>,
    pub requires: Vec<Claim>,
    pub claims: Vec<Claim>,
    pub annotations: BTreeMap<usize, Domain>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Domain {
    pub kind: String,
    pub bounds: Option<(f64, bool, f64, bool)>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Parameter {
    pub name: String,
    pub at: usize,
    pub domain: Domain,
    pub default: f64,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Input,
    Instance,
    Ideal,
    Artifact,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claim {
    pub at: usize,
    pub source: String,
    pub scope: Scope,
    pub term: Term,
    // Character location in the file and byte bounds within the claim.
    // Kept out of the normalized term used for proof reuse.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) observations: Vec<(usize, usize, usize)>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Term {
    Guard(Domain, Box<Term>),
    Number(String),
    Name(String),
    String(String),
    Apply(String, Vec<Term>),
    Chain(Vec<String>, Vec<Term>),
    Quantify(bool, Vec<String>, Set, Box<Term>),
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Set {
    Fin(Box<Term>),
    Range(Box<Term>, bool, Box<Term>, bool),
    // Compiler-generated component domains bind the actual signed argument.
    Integers { first: i64, count: usize },
}

fn priority(op: &str) -> u8 {
    match op {
        "↔" => 1,
        "→" => 2,
        "∨" | "||" => 3,
        "∧" | "&&" => 4,
        "=" | "≠" | "==" | "!=" | "===" | "!==" | "<" | "≤" | "<=" | ">" | "≥" | ">=" | "∈"
        | "⊆" | "⊂" | "⊇" | "⊃" | "∉" | "≈" => 5,
        "+" | "-" | "−" | "∪" | "∖" => 6,
        "*" | "·" | "×" | "/" | "%" | "∩" => 7,
        "^" | "**" => 9,
        _ => 0,
    }
}
impl Parser<'_> {
    fn scalar_literal(&mut self) -> Result<f64> {
        let negative = self.accept("-")? || self.accept("−")?;
        let word = self.peek()?;
        if !lexer::is_number(word) {
            return Err(parse_error(self.at, "Expected a finite numeric literal"));
        }
        let v = if let Some(n) = self.unit_literal(self.at, word, None)? {
            n
        } else {
            self.take(word)?;
            expression::number(word)
        };
        if !v.is_finite() {
            return Err(parse_error(self.at, "Expected a finite number"));
        }
        Ok(if negative { -v } else { v })
    }
    fn domain(&mut self) -> Result<Domain> {
        let at = self.skip()?;
        let kind = self.take("")?;
        if !matches!(kind, "ℕ" | "ℤ" | "ℝ" | "ℝ²" | "ℝ³" | "ℝ⁴") {
            return Err(parse_error(at, "Expected ℕ, ℤ, ℝ, ℝ², ℝ³ or ℝ⁴"));
        }
        let bounds = if matches!(self.peek()?, "[" | "(") {
            let lc = self.take("")? == "[";
            let lo = self.scalar_literal()?;
            self.take(",")?;
            let hi = self.scalar_literal()?;
            let rc = self.end_interval()?;
            if lo > hi || (lo == hi && !(lc && rc)) {
                return Err(Error::new(at, "E_DOMAIN", "Empty interval"));
            }
            Some((lo, lc, hi, rc))
        } else {
            None
        };
        Ok(Domain {
            kind: kind.into(),
            bounds,
        })
    }
    fn end_interval(&mut self) -> Result<bool> {
        if self.accept("]")? {
            Ok(true)
        } else {
            self.take(")")?;
            Ok(false)
        }
    }
    pub(super) fn annotation(&mut self, at: usize) -> Result<()> {
        if self.accept(":")? {
            let d = self.domain()?;
            self.contracts.annotations.insert(at, d);
        }
        Ok(())
    }
    pub(super) fn file_params(&mut self, names: &mut HashSet<String>) -> Result<()> {
        self.emit("!params".len(), Role::Tag);
        self.take("(")?;
        loop {
            let at = self.skip()?;
            let name = self.identifier()?;
            if matches!(name.as_str(), "sampleRate" | "π" | "true" | "false")
                || !names.insert(name.clone())
            {
                return Err(Error::new(
                    at,
                    "E_NAME",
                    format!("Duplicate or reserved input {name}"),
                ));
            }
            let domain = if self.accept(":")? {
                self.domain()?
            } else {
                Domain {
                    kind: "ℝ".into(),
                    bounds: None,
                }
            };
            if domain.dim() != 0 {
                return Err(parse_error(at, "File parameters must be scalars"));
            }
            self.take("=")?;
            let default = self.scalar_literal()?;
            self.contracts.params.push(Parameter {
                name,
                at,
                default,
                domain,
            });
            if !self.accept(",")? || self.peek()? == ")" {
                break;
            }
        }
        self.take(")")?;
        if self.accept("where")? {
            self.claims(Scope::Input)?;
        } else if self.peek()? != ";" {
            if let Some(piece) = self.pieces.as_mut().and_then(|p| p.last_mut()) {
                piece.role = Role::End;
            }
        }
        self.accept_role(";", Role::End)?;
        Ok(())
    }
    pub(super) fn verification_block(&mut self) -> Result<()> {
        self.emit("!verify".len(), Role::Tag);
        let scope = if self.accept("ideal")? {
            Scope::Ideal
        } else if self.accept("artifact")? {
            Scope::Artifact
        } else {
            Scope::Instance
        };
        self.artifact_math = scope == Scope::Artifact;
        let result = self.claims(scope);
        self.artifact_math = false;
        result
    }
    fn claims(&mut self, scope: Scope) -> Result<()> {
        self.take_role("{", Role::Open)?;
        if self.peek()? == "}" {
            return Err(parse_error(self.at, "Expected a verification condition"));
        }
        while self.peek()? != "}" {
            let at = self.at;
            let start = self.pos;
            let term = self.formula(1, 0)?;
            let source = self.source[start..self.pos].trim_end().to_string();
            let mut observations = std::mem::take(&mut self.observation_spans);
            let mut body = &term;
            while let Term::Quantify(_, _, _, inner) = body {
                body = inner;
            }
            if matches!(body,Term::Apply(op,_) if op=="@all") {
                self.accept_role(";", Role::End)?;
            } else {
                self.take_role(";", Role::End)?;
            }
            if matches!(body,Term::Apply(op,items) if op=="@all" && items.len()==observations.len())
            {
                for (_, lo, hi) in &mut observations {
                    *lo -= start;
                    *hi -= start;
                }
            } else {
                observations.clear();
            }
            let claim = Claim {
                at,
                source,
                scope,
                term,
                observations,
            };
            if scope == Scope::Input {
                self.contracts.requires.push(claim)
            } else {
                self.contracts.claims.push(claim)
            }
        }
        self.take_role("}", Role::Close)?;
        Ok(())
    }
    fn quantified(&mut self, all: bool, depth: usize) -> Result<Term> {
        let mut vars = vec![self.identifier()?];
        while self.accept(",")? {
            vars.push(self.identifier()?);
        }
        let set = if self.accept(":")? {
            self.take("Fin")?;
            self.take("(")?;
            let n = self.formula(1, depth + 1)?;
            self.take(")")?;
            Set::Fin(Box::new(n))
        } else {
            self.take("∈")?;
            let lc = self.accept("[")?;
            if !lc {
                self.take("(")?;
            }
            let lo = self.formula(1, depth + 1)?;
            self.take(",")?;
            let hi = self.formula(1, depth + 1)?;
            let rc = self.end_interval()?;
            Set::Range(Box::new(lo), lc, Box::new(hi), rc)
        };
        let outer_names = self.quantified_names.len();
        self.quantified_names.extend(vars.iter().cloned());
        let outer = self.artifact_time;
        let clock = all && vars == ["t"] && matches!(set, Set::Range(..));
        self.artifact_time |= clock;
        let body = if all && self.peek()? == "{" {
            self.observations(depth)?
        } else {
            self.quantified_body(all, depth)?
        };
        self.artifact_time = outer;
        self.quantified_names.truncate(outer_names);
        Ok(Term::Quantify(all, vars, set, Box::new(body)))
    }
    fn quantified_body(&mut self, all: bool, depth: usize) -> Result<Term> {
        self.take(",")?;
        // A comma followed by another domain continues the same quantifier.
        let w = self.peek()?;
        let next = lexer::trivia(&self.rest()[w.len()..]);
        let body = if is_identifier(w)
            && (next
                .strip_prefix('∈')
                .is_some_and(|s| lexer::trivia(s).starts_with(['[', '(']))
                || next.starts_with(':'))
        {
            if depth >= 48 {
                return Err(parse_error(self.at, "Quantifier nesting limit exceeded"));
            }
            self.quantified(all, depth + 1)?
        } else {
            self.formula(1, depth + 1)?
        };
        Ok(body)
    }
    fn formula(&mut self, min: u8, depth: usize) -> Result<Term> {
        if depth >= 48 {
            return Err(parse_error(
                self.at,
                "Verification expression nesting limit exceeded",
            ));
        }
        self.nested(|p| p.math_expr(min, depth + 1))
    }
    fn math_expr(&mut self, min: u8, depth: usize) -> Result<Term> {
        use Term::*;
        let w = self.peek()?;
        let mut left = match w {
            "true" | "false" => {
                self.take(w)?;
                Name(w.into())
            }
            "∀" | "∃" => {
                self.take(w)?;
                self.quantified(w == "∀", depth)?
            }
            "(" => {
                self.take("(")?;
                let term = self.formula(1, depth)?;
                self.take(")")?;
                term
            }
            "∅" => {
                self.take(w)?;
                Apply("@empty".into(), vec![])
            }
            "@" => self.object_term(depth)?,
            "[" => {
                self.take("[")?;
                let mut items = vec![self.formula(1, depth)?];
                while self.accept(",")? {
                    items.push(self.formula(1, depth)?);
                }
                self.take("]")?;
                Apply("vector".into(), items)
            }
            "‖" | "|" => {
                self.take(w)?;
                let term = self.formula(1, depth)?;
                self.take(w)?;
                Apply(if w == "|" { "abs" } else { "norm" }.into(), vec![term])
            }
            "-" | "−" | "+" | "¬" | "!" => {
                self.take(w)?;
                Apply(
                    w.into(),
                    vec![self.formula(if matches!(w, "¬" | "!") { 5 } else { 8 }, depth)?],
                )
            }
            "\"" | "'" => {
                let (ExprKind::Str(s), _) = self.string(w.chars().next().unwrap(), Role::Js)?
                else {
                    return Err(parse_error(self.at, "Invalid string"));
                };
                String(s)
            }
            _ if lexer::is_number(w) => {
                let start = self.pos;
                if self.unit_literal(self.at, w, None)?.is_none() {
                    self.take(w)?;
                }
                Number(self.source[start..self.pos].into())
            }
            _ => {
                let mut name = self.identifier()?;
                while self.accept(".")? {
                    name.push('.');
                    name.push_str(&self.identifier()?);
                }
                if self.artifact_math && name == "svg" && self.accept("(")? {
                    let time = self.formula(1, depth)?;
                    let op = if self.accept("⁻")? {
                        "@leftFrame"
                    } else {
                        "@frame"
                    };
                    self.take(")")?;
                    Apply(op.into(), vec![time])
                } else if self.accept("(")? {
                    let mut args = vec![];
                    if self.peek()? != ")" {
                        loop {
                            args.push(self.formula(1, depth)?);
                            if !self.accept(",")? {
                                break;
                            }
                        }
                    }
                    self.take(")")?;
                    Apply(name, args)
                } else {
                    Name(if name == "audio.events.length" {
                        "audio.eventCount".into()
                    } else {
                        name
                    })
                }
            }
        };
        let mut length = 0;
        loop {
            length += 1;
            if length > 48 {
                return Err(parse_error(self.at, "Split this verification expression"));
            }
            if self.accept("[")? {
                let key = self.formula(1, depth)?;
                left = match &left {
                    Name(n) if n == "wav" && self.accept(",")? => {
                        Apply("wav.sample".into(), vec![key, self.formula(1, depth)?])
                    }
                    Name(n) if n == "audio.events" => Apply("event".into(), vec![key]),
                    _ => Apply("[]".into(), vec![left, key]),
                };
                self.take("]")?;
                continue;
            }
            if self.accept(".")? {
                left = Apply(format!(".{}", self.identifier()?), vec![left]);
                continue;
            }
            if self.accept("ᶜ")? {
                left = Apply("ᶜ".into(), vec![left]);
                continue;
            }
            let op = self.peek()?;
            let prec = priority(op);
            if prec < min {
                break;
            }
            if prec == 5 {
                let (mut ops, mut args) = (vec![], vec![left]);
                while priority(self.peek()?) == 5 {
                    ops.push(self.take("")?.into());
                    args.push(self.formula(6, depth)?);
                }
                left = Chain(ops, args);
            } else {
                self.take(op)?;
                let rhs = self.formula(prec + u8::from(!matches!(prec, 2 | 9)), depth)?;
                left = objects::binary(op, left, rhs);
            }
        }
        Ok(left)
    }
}
impl Domain {
    pub(crate) fn dim(&self) -> usize {
        match self.kind.as_str() {
            "ℝ²" => 2,
            "ℝ³" => 3,
            "ℝ⁴" => 4,
            _ => 0,
        }
    }
}
