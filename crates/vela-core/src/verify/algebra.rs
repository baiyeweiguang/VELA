//! Sufficient lemmas for identities involving a common scale, a complete
//! rotation, or the chord between two distinct equally spaced directions.
//! No approximate trigonometric evaluation or matching by author names.
use super::{
    ideal::{Definition, Definitions, JS_ADD, JS_SUB},
    number::*,
};
use crate::syntax::{Set, Term};
use num_traits::{One, Signed, ToPrimitive, Zero};
use std::collections::BTreeMap;

type Powers = BTreeMap<String, i16>;
#[derive(Clone, Debug, PartialEq, Default)]
struct Poly(BTreeMap<Powers, Q>);
impl Poly {
    fn add(&mut self, k: Powers, c: Q) -> Option<()> {
        let coeff = self.0.entry(k.clone()).or_default();
        *coeff += c;
        if coeff.numer().bits() > 1024 || coeff.denom().bits() > 1024 {
            return None;
        }
        if coeff.is_zero() {
            self.0.remove(&k);
        }
        (self.0.len() <= 16).then_some(())
    }
    fn constant(v: Q) -> Self {
        if v.is_zero() {
            Self::default()
        } else {
            Self(BTreeMap::from([(Powers::new(), v)]))
        }
    }
    fn symbol(s: &str) -> Self {
        Self(BTreeMap::from([(
            Powers::from([(s.to_owned(), 1)]),
            Q::one(),
        )]))
    }
    fn scalar(&self) -> Option<Q> {
        if self.0.is_empty() {
            Some(Q::zero())
        } else if self.0.len() == 1 {
            self.0.get(&Powers::new()).cloned()
        } else {
            None
        }
    }
    fn plus(&self, r: &Self, neg: bool) -> Option<Self> {
        let mut z = self.clone();
        for (k, c) in &r.0 {
            z.add(k.clone(), if neg { -c } else { c.clone() })?;
        }
        Some(z)
    }
    fn times(&self, r: &Self) -> Option<Self> {
        let mut out = Self::default();
        for (x, a) in &self.0 {
            for (y, b) in &r.0 {
                let mut k = x.clone();
                for (var, e) in y {
                    let t = k.entry(var.to_owned()).or_default();
                    *t += e;
                    if t.abs() > 8 {
                        return None;
                    }
                    if *t == 0 {
                        k.remove(var);
                    }
                }
                if k.len() > 8 {
                    return None;
                }
                out.add(k, a * b)?;
            }
        }
        Some(out)
    }
    fn bounds(&self, vars: &BoxDomain) -> Option<Range> {
        let mut total = Range::point(Q::zero());
        for (k, c) in &self.0 {
            let mut v = Range::point(c.clone());
            for (key, pow) in k {
                let r = vars.get(key)?;
                for _ in 0..pow.unsigned_abs() {
                    v = v.op(if *pow > 0 { "*" } else { "/" }, r).ok()?;
                }
            }
            total = total.op("+", &v).ok()?;
        }
        Some(total)
    }
    fn reciprocal(&self, vars: &BoxDomain) -> Option<Self> {
        let bound = self.bounds(vars)?;
        if self.0.len() != 1 || bound.lo <= Q::zero() && bound.hi >= Q::zero() {
            return None;
        }
        let (k, v) = self.0.first_key_value()?;
        Some(Self(BTreeMap::from([(
            k.iter().map(|(n, e)| (n.clone(), -*e)).collect(),
            v.recip(),
        )])))
    }
}
type BoxDomain = BTreeMap<String, Range>;
type Bindings = BTreeMap<String, Expr>;
#[derive(Clone)]
enum Expr {
    Scalar(Poly),
    Trig(bool, Poly, Poly),
    Orbit(Poly, Poly, usize),
    Chord(Poly, Poly),
}
impl Expr {
    fn poly(self) -> Option<Poly> {
        if let Self::Scalar(p) = self {
            Some(p)
        } else {
            None
        }
    }
}
struct Proof<'a> {
    defs: &'a Definitions,
    bounds: BoxDomain,
    finite: BTreeMap<String, usize>,
    fuel: &'a mut usize,
}
impl Proof<'_> {
    fn expr(&mut self, t: &Term, env: &Bindings, depth: usize) -> Option<Expr> {
        *self.fuel = self.fuel.checked_sub(1)?;
        if depth > 36 {
            return None;
        }
        stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || {
            self.lower(t, env, depth + 1)
        })
    }
    fn lower(&mut self, t: &Term, env: &Bindings, d: usize) -> Option<Expr> {
        use Expr::*;
        let one = || Poly::constant(Q::one());
        let (op, terms) = match t {
            Term::Guard(domain, x) => {
                let e = self.expr(x, env, d)?;
                match &e {
                    Expr::Scalar(p) if domain.dim() == 0 => {
                        let integer = p.0.iter().all(|(k, c)| {
                            c.is_integer()
                                && k.iter().all(|(key, n)| {
                                    *n >= 0
                                        && key
                                            .strip_prefix('#')
                                            .is_some_and(|v| self.finite.contains_key(v))
                                })
                        });
                        if !p.bounds(&self.bounds)?.fits(domain, integer) {
                            return None;
                        }
                    }
                    Expr::Orbit(_, _, dim) if domain.dim() == *dim && domain.bounds.is_none() => (),
                    _ => return None,
                }
                return Some(e);
            }
            Term::Number(s) => {
                return Some(Scalar(Poly::constant(decimal(&s.replace('_', "")).ok()?)))
            }
            Term::Name(name) => {
                if let Some(v) = env.get(name) {
                    return Some(v.clone());
                }
                if let Some(range) = self.bounds.get(name) {
                    return Some(Scalar(if let Ok(q) = range.singleton() {
                        Poly::constant(q.clone())
                    } else {
                        Poly::symbol(name)
                    }));
                }
                let Definition::Const { value, scalar_only } = self.defs.get(name)? else {
                    return None;
                };
                let result = self.expr(value, &Bindings::new(), d)?;
                if *scalar_only && matches!(result, Orbit(..) | Chord(..)) {
                    return None;
                }
                return Some(result);
            }
            Term::Apply(op, args) => (op.as_str(), args),
            _ => return None,
        };
        let args = terms
            .iter()
            .map(|x| self.expr(x, env, d))
            .collect::<Option<Vec<_>>>()?;
        match (op, &args[..]) {
            ("+" | JS_ADD, [Scalar(a), Scalar(b)]) => Some(Scalar(a.plus(b, false)?)),
            ("-" | "−" | JS_SUB, [Scalar(a), Scalar(b)]) => Some(Scalar(a.plus(b, true)?)),
            ("-" | "−", [Scalar(a)]) => Some(Scalar(Poly::default().plus(a, true)?)),
            ("*" | "·" | "×", [Scalar(a), Scalar(b)]) => Some(Scalar(a.times(b)?)),
            ("/", [Scalar(a), Scalar(b)]) => Some(Scalar(a.times(&b.reciprocal(&self.bounds)?)?)),
            ("sin" | "cos", [Scalar(a)]) => Some(Trig(op == "sin", one(), a.clone())),
            ("*", [Scalar(s), Trig(k, r, a)] | [Trig(k, r, a), Scalar(s)]) => {
                Some(Trig(*k, r.times(s)?, a.clone()))
            }
            ("vector", [Trig(false, r, a), Trig(true, s, b), rest @ ..])
                if a == b
                    && r == s
                    && (rest.is_empty() || matches!(rest,[Scalar(z)] if z.0.is_empty())) =>
            {
                Some(Orbit(r.clone(), a.clone(), args.len()))
            }
            ("-" | "−", [Orbit(r, a, i), Orbit(s, b, j)]) if r == s && i == j => {
                Some(Chord(r.clone(), a.plus(b, true)?))
            }
            ("norm", [Orbit(r, _, _)]) if !r.bounds(&self.bounds)?.lo.is_negative() => {
                Some(Scalar(r.clone()))
            }
            ("norm", [Chord(r, a)]) => Some(Chord(r.clone(), a.clone())),
            _ => {
                let Definition::Function {
                    params,
                    locals,
                    body,
                } = self.defs.get(op)?
                else {
                    return None;
                };
                if params.len() != args.len() {
                    return None;
                }
                let mut local: Bindings = params.iter().cloned().zip(args).collect();
                for (k, x) in locals {
                    let v = self.expr(x, &local, d)?;
                    local.insert(k.clone(), v);
                }
                self.expr(body, &local, d)
            }
        }
    }
    fn prove(&mut self, mut t: &Term) -> Option<()> {
        let mut locals = Bindings::new();
        while let Term::Quantify(true, names, set, body) = t {
            let bound = match set {
                // Component domains are enumerated, never used as cyclic indices.
                Set::Integers { .. } => return None,
                Set::Fin(size) => {
                    let q = self.expr(size, &locals, 0)?.poly()?.scalar()?;
                    if !q.is_integer() || !q.is_positive() {
                        return None;
                    }
                    let n = q.to_integer().to_usize()?;
                    for k in names {
                        self.finite.insert(k.clone(), n);
                    }
                    Range {
                        lo: Q::zero(),
                        hi: q - Q::one(),
                    }
                }
                Set::Range(l, _, r, _) => {
                    let a = self.expr(l, &locals, 0)?.poly()?.bounds(&self.bounds)?;
                    let b = self.expr(r, &locals, 0)?.poly()?.bounds(&self.bounds)?;
                    if a.hi > b.lo {
                        return None;
                    }
                    Range { lo: a.lo, hi: b.hi }
                }
            };
            for k in names {
                if locals.len() >= 8
                    || locals.contains_key(k)
                    || self.defs.contains_key(k)
                    || self.bounds.contains_key(k)
                {
                    return None;
                }
                // Bound variables cannot leak into a function's lexical scope.
                let symbol = format!("#{k}");
                self.bounds.insert(symbol.clone(), bound.clone());
                locals.insert(k.clone(), Expr::Scalar(Poly::symbol(&symbol)));
            }
            t = body;
        }
        let mut lower = None;
        if let Term::Apply(arrow, parts) = t {
            if arrow != "→" {
                return None;
            }
            let [Term::Chain(ops, pair), goal] = parts.as_slice() else {
                return None;
            };
            let [Term::Name(i), Term::Name(j)] = pair.as_slice() else {
                return None;
            };
            if !matches!(ops.as_slice(),[op] if op=="≠"||op=="!="||op=="!==") || i == j {
                return None;
            }
            let n = *self.finite.get(i)?;
            if self.finite.get(j) != Some(&n) {
                return None;
            }
            let diff =
                Poly::symbol(&format!("#{i}")).plus(&Poly::symbol(&format!("#{j}")), true)?;
            lower = Some((
                n,
                diff.times(&Poly::symbol("π"))?
                    .times(&Poly::constant(int(2) / int(n)))?,
            ));
            t = goal;
        }
        let Term::Chain(ops, terms) = t else {
            return None;
        };
        let [left, right] = terms.as_slice() else {
            return None;
        };
        let op = ops.first()?.as_str();
        let a = self.expr(left, &locals, 0)?;
        let b = self.expr(right, &locals, 0)?;
        let delta = match (a, b) {
            (Expr::Scalar(a), Expr::Scalar(b)) => a.plus(&b, true)?,
            (Expr::Orbit(r, a, i), Expr::Orbit(s, b, j)) if r == s && i == j && op == "=" => {
                let turns = a
                    .plus(&b, true)?
                    .times(&Poly::symbol("π").reciprocal(&self.bounds)?)?
                    .scalar()?
                    / int(2);
                return turns.is_integer().then_some(());
            }
            (Expr::Chord(r, phase), Expr::Scalar(rhs))
                if matches!(op, ">" | "≥" | ">=")
                    && matches!(left,Term::Apply(f,_) if f=="norm") =>
            {
                // For a nonzero cyclic index distance d <= n/2,
                // 2 r sin(pi d/n) >= 4 r d/n >= 4 r/n by concavity.
                let (n, expected) = lower?;
                if n < 2 || phase != expected || r.bounds(&self.bounds)?.lo.is_negative() {
                    return None;
                }
                r.times(&Poly::constant(int(4) / int(n)))?
                    .plus(&rhs, true)?
            }
            _ => return None,
        };
        delta
            .bounds(&self.bounds)?
            .compare(op, &Range::point(Q::zero()))
            .ok()?
            .then_some(())
    }
}
// A failed sufficient condition supplies no counterexample.
pub fn proves(t: &Term, defs: &Definitions, mut bounds: BoxDomain, fuel: &mut usize) -> bool {
    if bounds.contains_key("π") || defs.contains_key("π") {
        return false;
    }
    bounds.insert(
        "π".into(),
        Range {
            lo: int(3),
            hi: int(4),
        },
    );
    Proof {
        defs,
        bounds,
        finite: Default::default(),
        fuel,
    }
    .prove(t)
    .is_some()
}

// Induction for a pure scalar recurrence f(0)=b, f(n+1)=c+a*f(n).
// Prove the supplied invariant U=P/Q by checking b Q <= P and
// c Q + a P <= P. Q must be positive and a nonnegative. Unknown or
// dynamic control flow, another recursive call or a different decrement
// cannot discharge this rule.
pub fn induction(
    goal: &Term,
    defs: &Definitions,
    bounds: &BoxDomain,
    spec: &crate::syntax::Contracts,
    fuel: &mut usize,
) -> Option<serde_json::Value> {
    use Term::*;
    let Chain(ops, terms) = goal else { return None };
    if !matches!(ops.as_slice(),[op] if op=="≤"||op=="<=") {
        return None;
    }
    let [Apply(function, args), upper] = terms.as_slice() else {
        return None;
    };
    let [Name(input)] = args.as_slice() else {
        return None;
    };
    if !spec
        .params
        .iter()
        .any(|p| p.name == *input && p.domain.kind == "ℕ" && p.domain.bounds.is_none())
    {
        return None;
    }
    let Definition::Function {
        params,
        locals,
        body,
    } = defs.get(function)?
    else {
        return None;
    };
    let [n] = params.as_slice() else { return None };
    if !locals.is_empty()
        && !matches!(locals.as_slice(),[(k,Guard(d,x))] if k==n && d.kind=="ℕ" && d.bounds.is_none() && matches!(&**x,Name(a) if a==n))
    {
        return None;
    }
    let body = match body {
        Guard(d, x) if d.kind == "ℝ" && d.bounds.is_none() => &**x,
        t => t,
    };
    let Apply(op, branches) = body else {
        return None;
    };
    let [Chain(test, operands), base, Apply(plus, step)] = branches.as_slice() else {
        return None;
    };
    if op != "?"
        || plus != JS_ADD
        || !matches!(test.as_slice(),[cmp] if cmp=="===" || cmp=="<=")
        || !matches!(operands.as_slice(),[Name(v),Number(z)] if v==n&&z=="0")
    {
        return None;
    }
    let [offset, Apply(times, product)] = step.as_slice() else {
        return None;
    };
    let [scale, Apply(call, recursive_args)] = product.as_slice() else {
        return None;
    };
    if times != "*" || call != function {
        return None;
    }
    let [Apply(minus, decrement)] = recursive_args.as_slice() else {
        return None;
    };
    if minus != JS_SUB || !matches!(decrement.as_slice(),[Name(i),Number(one)] if i==n&&one=="1") {
        return None;
    }
    let mut proof = Proof {
        defs,
        bounds: bounds.clone(),
        finite: BTreeMap::new(),
        fuel,
    };
    let local = Bindings::from([(n.clone(), Expr::Scalar(Poly::symbol("#induction")))]);
    let b = proof.expr(base, &local, 0)?.poly()?;
    let c = proof.expr(offset, &local, 0)?.poly()?;
    let a = proof.expr(scale, &local, 0)?.poly()?;
    let (p, q) = match upper {
        Apply(div, x) if div == "/" && x.len() == 2 => (
            proof.expr(&x[0], &Bindings::new(), 0)?.poly()?,
            proof.expr(&x[1], &Bindings::new(), 0)?.poly()?,
        ),
        _ => (
            proof.expr(upper, &Bindings::new(), 0)?.poly()?,
            Poly::constant(Q::one()),
        ),
    };
    let denominator = q.bounds(bounds)?.lo;
    let multiplier = a.bounds(bounds)?.lo;
    if !denominator.is_positive() || multiplier.is_negative() {
        return None;
    }
    let start = p.plus(&b.times(&q)?, true)?.bounds(bounds)?.lo;
    let step = p
        .plus(&c.times(&q)?, true)?
        .plus(&a.times(&p)?, true)?
        .bounds(bounds)?
        .lo;
    if start.is_negative() || step.is_negative() {
        return None;
    }
    Some(
        serde_json::json!({"function":function,"parameter":input,"decrement":1,
        "denominator_lower":denominator.to_string(),"multiplier_lower":multiplier.to_string(),
        "base_margin_lower":start.to_string(),"step_margin_lower":step.to_string()}),
    )
}
