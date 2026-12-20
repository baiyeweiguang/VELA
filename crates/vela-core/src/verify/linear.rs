//! Exact affine path conditions. Eliminate a variable by pairing each lower
//! with each upper bound (Fourier–Motzkin). A strict endpoint stays strict.
//! A witness is reconstructed in reverse order, then replayed by evaluate.rs.
use super::{number::*, Check};
use num_traits::{One, Signed, Zero};
use std::collections::BTreeMap;
type Model = BTreeMap<String, Q>;
#[derive(Clone, Debug, Default)]
pub struct Aff {
    pub offset: Q,
    terms: Model,
}
impl Aff {
    pub fn scalar(q: Q) -> Self {
        Self {
            offset: q,
            terms: Model::new(),
        }
    }
    pub fn variable(name: &str) -> Self {
        Self {
            offset: Q::zero(),
            terms: Model::from([(name.into(), Q::one())]),
        }
    }
    pub fn constant(&self) -> Option<&Q> {
        self.terms.is_empty().then_some(&self.offset)
    }
    fn bounded(mut self) -> Check<Self> {
        self.terms.retain(|_, c| !c.is_zero());
        if self.terms.len() > 16
            || self
                .terms
                .values()
                .chain([&self.offset])
                .any(|q| q.numer().bits() > 2048 || q.denom().bits() > 2048)
        {
            return Err("Affine coefficient budget exceeded".into());
        }
        Ok(self)
    }
    pub fn scale(&self, k: &Q) -> Check<Self> {
        let mut r = self.clone();
        r.offset *= k;
        for a in r.terms.values_mut() {
            *a *= k
        }
        r.bounded()
    }
    fn add(&self, r: &Self) -> Check<Self> {
        let mut result = self.clone();
        result.offset += &r.offset;
        for (key, v) in &r.terms {
            *result.terms.entry(key.clone()).or_default() += v
        }
        result.bounded()
    }
    pub fn op(&self, op: &str, b: &Self) -> Check<Self> {
        match op {
            "+" => self.add(b),
            "-" | "−" => self.add(&b.scale(&int(-1))?),
            "*" | "×" | "·" if b.terms.is_empty() => self.scale(&b.offset),
            "*" | "×" | "·" if self.terms.is_empty() => b.scale(&self.offset),
            "/" if b.terms.is_empty() && !b.offset.is_zero() => self.scale(&b.offset.recip()),
            _ => Err("Non-affine path".into()),
        }
    }
    fn at(&self, point: &Model) -> Q {
        self.terms.iter().fold(self.offset.clone(), |v, (k, c)| {
            v + c * point.get(k).cloned().unwrap_or_default()
        })
    }
}
#[derive(Clone)]
struct Row {
    lhs: Aff,
    strict: bool,
}
fn solve(rows: &[Row], fuel: &mut usize) -> Check<Option<Model>> {
    *fuel = fuel
        .checked_sub(rows.len() + 1)
        .ok_or("Linear proof budget exceeded")?;
    let mut vars = BTreeMap::<&str, [usize; 2]>::new();
    for row in rows {
        if let Some(v) = row.lhs.constant() {
            if v.is_positive() || row.strict && v.is_zero() {
                return Ok(None);
            }
        }
        for (k, v) in &row.lhs.terms {
            vars.entry(k).or_default()[usize::from(v.is_positive())] += 1;
        }
    }
    if vars.len() > 16 || rows.len() > 256 {
        return Err("Linear path too large".into());
    }
    let Some((name, [a, b])) = vars.into_iter().min_by_key(|(_, p)| p[0] * p[1]) else {
        return Ok(Some(Model::new()));
    };
    if a * b > 256 {
        return Err("Linear elimination budget exceeded".into());
    }
    let mut next = vec![];
    let (mut lows, mut highs) = (vec![], vec![]);
    for row in rows {
        let mut other = row.lhs.clone();
        if let Some(c) = other.terms.remove(name) {
            let side = if c.is_positive() {
                &mut highs
            } else {
                &mut lows
            };
            side.push((other.scale(&-c.recip())?, row.strict));
        } else if !other.terms.is_empty() {
            next.push(row.clone())
        }
    }
    for (l, ls) in &lows {
        for (h, hs) in &highs {
            next.push(Row {
                lhs: l.op("-", h)?,
                strict: *ls || *hs,
            });
        }
    }
    let Some(mut x) = solve(&next, fuel)? else {
        return Ok(None);
    };
    let lo = lows.iter().map(|(v, _)| v.at(&x)).max();
    let hi = highs.iter().map(|(v, _)| v.at(&x)).min();
    let value = match (lo, hi) {
        (Some(l), Some(_)) if !lows.iter().any(|(v, s)| *s && v.at(&x) == l) => l,
        (Some(l), Some(h)) => (l + h) / int(2),
        (Some(l), None) => l + Q::one(),
        (None, Some(h)) => h - Q::one(),
        _ => Q::zero(),
    };
    Range::point(value.clone()).bounded()?;
    x.insert(name.into(), value);
    if rows.iter().any(|r| {
        let y = r.lhs.at(&x);
        y.is_positive() || r.strict && y.is_zero()
    }) {
        return Err("Linear model failed replay".into());
    }
    Ok(Some(x))
}
#[derive(Default)]
pub struct Solver {
    rows: Vec<Row>,
    pub choices: Vec<bool>,
    pub pending: Vec<Vec<bool>>,
    path: Vec<bool>,
}
impl Solver {
    pub fn bound(&mut self, x: &Aff, lo: &Aff, l: bool, hi: &Aff, h: bool) -> Check<()> {
        self.rows.push(Row {
            lhs: lo.op("-", x)?,
            strict: !l,
        });
        self.rows.push(Row {
            lhs: x.op("-", hi)?,
            strict: !h,
        });
        Ok(())
    }
    pub fn model(&self, fuel: &mut usize) -> Check<Option<Model>> {
        solve(&self.rows, fuel)
    }
    fn branch(&mut self, d: Aff, strict: bool, fuel: &mut usize) -> Check<bool> {
        if let Some(v) = d.constant() {
            return Ok(v.is_negative() || !strict && v.is_zero());
        }
        let yes = Row {
            lhs: d.clone(),
            strict,
        };
        let no = Row {
            lhs: d.scale(&int(-1))?,
            strict: !strict,
        };
        self.rows.push(yes.clone());
        let can_yes = self.model(fuel)?.is_some();
        self.rows.pop();
        self.rows.push(no);
        let can_no = self.model(fuel)?.is_some();
        let decision = match (can_yes, can_no) {
            (true, true) => {
                if self.path.len() >= 48 {
                    return Err("Too many conditional branches".into());
                }
                let selected = if let Some(v) = self.choices.get(self.path.len()) {
                    *v
                } else {
                    let mut alternate = self.path.clone();
                    alternate.push(false);
                    self.pending.push(alternate);
                    true
                };
                self.path.push(selected);
                selected
            }
            (false, false) => return Err("Inconsistent proof path".into()),
            _ => can_yes,
        };
        if decision {
            self.rows.pop();
            self.rows.push(yes)
        }
        Ok(decision)
    }
    pub fn compare(&mut self, a: &Aff, op: &str, b: &Aff, fuel: &mut usize) -> Check<bool> {
        match op {
            "<" | "≤" | "<=" => self.branch(a.op("-", b)?, op == "<", fuel),
            ">" | "≥" | ">=" => self.branch(b.op("-", a)?, op == ">", fuel),
            "=" | "==" | "===" | "!=" | "!==" | "≠" => {
                let same = self.branch(a.op("-", b)?, false, fuel)?
                    && self.branch(b.op("-", a)?, false, fuel)?;
                Ok(same == matches!(op, "=" | "==" | "==="))
            }
            _ => Err("Invalid affine comparison".into()),
        }
    }
}
