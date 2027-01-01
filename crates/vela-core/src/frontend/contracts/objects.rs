//! Keep artifact selectors out of the JS grammar. A dynamic selector binds
//! its ID in the surrounding verification scope, including Fin indices.
use super::*;

impl Parser<'_> {
    pub(super) fn object_term(&mut self, depth: usize) -> Result<Term> {
        self.take("@")?;
        let mut field = String::new();
        let id = if self.accept("(")? {
            let key = self.formula(1, depth)?;
            self.take(")")?;
            key
        } else {
            // Only the last segment can denote a measurement. The explicit
            // @("rear.x") selector also handles a child named like a property.
            let mut id = self.identifier()?;
            while self.accept(".")? {
                let part = self.identifier()?;
                if matches!(
                    part.as_str(),
                    "r" | "center" | "point" | "x" | "y" | "start" | "end" | "painted" | "visible"
                ) && !matches!(self.peek()?, "." | "′")
                {
                    field = part;
                    break;
                }
                id.push_str("--");
                id.push_str(&part);
            }
            Term::String(id)
        };
        let velocity = self.accept("′")?;
        let mut explicit = field.is_empty() && self.accept("(")?;
        let mut left = false;
        let mut time = Term::Name("t".into());
        if explicit {
            time = self.formula(1, depth)?;
            left = self.accept("⁻")?;
            self.take(")")?;
        }
        if field.is_empty() && self.accept(".")? {
            field = self.identifier()?;
        }
        if velocity && !matches!(field.as_str(), "" | "center" | "x" | "y") {
            return Err(parse_error(
                self.at,
                "Use @id′(t) for shape velocity or @id′(t).center for circle velocity",
            ));
        }
        if field == "r" {
            let mut args = vec![id];
            if explicit {
                args.push(time);
            }
            let op = if left { "@leftRadius" } else { "@radius" };
            return Ok(Term::Apply(op.into(), args));
        }
        if !matches!(
            field.as_str(),
            "" | "center" | "point" | "x" | "y" | "start" | "end" | "painted" | "visible"
        ) {
            return Err(parse_error(
                self.at,
                "Expected r, center, x, y, start, end, painted or visible on an SVG object",
            ));
        }
        // Older field calls carry their own time. Never accept two clocks.
        let call = !field.is_empty() && !explicit && self.accept("(")?;
        if call {
            explicit = true;
            time = self.formula(1, depth)?;
            left = self.accept("⁻")?;
        }
        if !explicit && !self.artifact_time {
            return Err(parse_error(
                self.at,
                "Specify @id(time) or use ∀ t ∈ [0,T) for an implicit time",
            ));
        }
        let mut args = vec![id, time];
        if call {
            if field == "point" && self.accept(",")? {
                args.push(self.formula(1, depth)?);
                self.take(",")?;
                args.push(self.formula(1, depth)?);
            }
            self.take(")")?;
        } else if field == "point" {
            return Err(parse_error(
                self.at,
                "Map a local point with @id(time) * [x,y]",
            ));
        }
        let op = match (field.as_str(), left) {
            ("", false) if velocity => "@velocity",
            ("", true) if velocity => "@leftVelocity",
            (_, false) if velocity => "@speedCenter",
            (_, true) if velocity => "@leftSpeedCenter",
            ("start", false) => "@start",
            ("end", false) => "@end",
            ("start", true) => "@leftStart",
            ("end", true) => "@leftEnd",
            ("painted", false) => "@painted",
            ("painted", true) => "@leftPainted",
            ("visible", false) => "@visible",
            ("visible", true) => "@leftVisible",
            ("", false) => "@disk",
            ("", true) => "@leftDisk",
            ("point", false) => "svg.point",
            ("point", true) => "@leftPoint",
            (_, true) => "@leftCenter",
            _ => "@center",
        };
        let p = Term::Apply(op.into(), args);
        Ok(if matches!(field.as_str(), "x" | "y") {
            Term::Apply(
                "[]".into(),
                vec![p, Term::Number(if field == "x" { "0" } else { "1" }.into())],
            )
        } else {
            p
        })
    }

    // Local aliases bind one observation. Expand once before proof hashing,
    // with no nested binders or chained expansion that could capture names.
    pub(super) fn observations(&mut self, depth: usize) -> Result<Term> {
        self.take_role("{", Role::Open)?;
        let mut aliases = BTreeMap::new();
        while self.accept("let")? {
            let name = self.identifier()?;
            if self.quantified_names.contains(&name) || aliases.contains_key(&name) {
                return Err(parse_error(self.at, "Expected a fresh observation name"));
            }
            self.take("=")?;
            let start = self.pos;
            if self.peek()? != "@" {
                return Err(parse_error(self.at, "Expected an @object observation"));
            }
            let mut value = self.formula(1, depth + 1)?;
            if !substitute(&mut value, &aliases, &mut 0, 0) {
                return Err(parse_error(
                    self.at,
                    "Use independent observations in let bindings",
                ));
            }
            if self.pos - start > 1024 || aliases.len() >= 32 {
                return Err(parse_error(self.at, "Split this observation block"));
            }
            aliases.insert(name, value);
            self.take_role(";", Role::End)?;
        }
        let mut claims = vec![];
        let mut remaining = 256;
        while self.peek()? != "}" {
            let (at, start) = (self.at, self.pos);
            let mut item = self.formula(1, depth)?;
            self.observation_spans.push((at, start, self.pos));
            if !aliases.is_empty() && !substitute(&mut item, &aliases, &mut remaining, 0) {
                return Err(parse_error(
                    self.at,
                    "Split nested or repeated observations",
                ));
            }
            claims.push(item);
            self.take_role(";", Role::End)?;
        }
        if claims.is_empty() {
            return Err(parse_error(self.at, "Expected a verification condition"));
        }
        self.take_role("}", Role::Close)?;
        Ok(Term::Apply("@all".into(), claims))
    }
}

fn substitute(
    t: &mut Term,
    aliases: &BTreeMap<String, Term>,
    remaining: &mut usize,
    depth: usize,
) -> bool {
    if depth > 48 {
        return false;
    }
    match t {
        Term::Name(n) => {
            if let Some(value) = aliases.get(n) {
                if *remaining == 0 {
                    return false;
                }
                *remaining -= 1;
                *t = value.clone();
            }
        }
        Term::Apply(_, args) | Term::Chain(_, args) => {
            return args
                .iter_mut()
                .all(|a| substitute(a, aliases, remaining, depth + 1))
        }
        Term::Quantify(..) | Term::Guard(..) => return false,
        _ => (),
    }
    true
}

// Normalize before proof hashing so equivalent spellings share a proof.
pub(super) fn binary(op: &str, lhs: Term, rhs: Term) -> Term {
    if matches!(op, "*" | "·") {
        if let Term::Apply(ref name, ref args) = lhs {
            if matches!(name.as_str(), "@disk" | "@leftDisk") {
                let mut point = args.clone();
                match rhs {
                    Term::Apply(v, xy) if v == "vector" && xy.len() == 2 => point.extend(xy),
                    v => point.push(v),
                }
                return Term::Apply(
                    if name == "@disk" {
                        "svg.point"
                    } else {
                        "@leftPoint"
                    }
                    .into(),
                    point,
                );
            }
        }
    }
    Term::Apply(op.into(), vec![lhs, rhs])
}
