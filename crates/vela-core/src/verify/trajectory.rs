//! Enclose the second time derivative of a pure two-coordinate expression.
//! On every interval the error of a chord is <= h² sup ||p''|| / 8.
//! Add the *decoded* endpoint errors before accepting the interval.
use super::{
    artifact::{Circle, Point},
    ideal::{Definition, JS_ADD, JS_SUB},
    number::*,
    Check, State,
};
use crate::syntax::Term;
use num_traits::{One, Signed, ToPrimitive, Zero};
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;

fn point(x: Q) -> Range {
    Range::point(x)
}
fn c(i: i64) -> Range {
    point(int(i))
}
pub(super) fn pi() -> Range {
    // Truncation of pi at twenty decimal places.
    let d = int(10).pow(20);
    let a = int(314159265358979323846u128);
    Range {
        lo: &a / &d,
        hi: (a + Q::one()) / d,
    }
}
fn add(a: &Range, b: &Range) -> Check<Range> {
    a.op("+", b)
}
fn sub(a: &Range, b: &Range) -> Check<Range> {
    a.op("-", b)
}
fn mul(a: &Range, b: &Range) -> Check<Range> {
    a.op("*", b)
}
fn div(a: &Range, b: &Range) -> Check<Range> {
    a.op("/", b)
}
fn neg(a: &Range) -> Range {
    Range {
        lo: -&a.hi,
        hi: -&a.lo,
    }
}
fn square(a: &Range) -> Check<Range> {
    a.op("^", &c(2))
}
fn norm(x: &Range, y: &Range) -> Check<Range> {
    add(&square(x)?, &square(y)?)?.sqrt()
}

pub(super) fn sincos(input: &Range) -> Check<(Range, Range)> {
    let unit = Range {
        lo: int(-1),
        hi: Q::one(),
    };
    let half_pi = div(&pi(), &c(2))?;
    let middle = (&input.lo + &input.hi) / int(2);
    let Some(k) = (&middle / &half_pi.lo)
        .round()
        .to_integer()
        .to_i64()
        .filter(|k| k.unsigned_abs() <= 1_000_000)
    else {
        return Ok((unit.clone(), unit));
    };
    let reduced = sub(input, &mul(&c(k), &half_pi)?)?;
    let x = (&reduced.lo + &reduced.hi) / int(2);
    if x.abs() > Q::one() {
        return Ok((unit.clone(), unit));
    }
    // |x| <= 1. At scale 10^15 each truncated multiplication loses
    // <1 unit. At most 16 such errors per term, plus one for division.
    // Degree 16 has remainder <= 1/17! < 3 units. Widen by 1000 units,
    // plus the interval radius using the Lipschitz constant 1.
    const S: i128 = 1_000_000_000_000_000;
    let z = (&x * int(S))
        .to_integer()
        .to_i128()
        .ok_or("Angle outside proof range")?;
    let (mut power, mut fact) = (S, 1i128);
    let (mut sin, mut cos) = (0i128, 0i128);
    for i in 0..=16 {
        let term = if (i / 2) % 2 == 0 {
            power / fact
        } else {
            -power / fact
        };
        if i % 2 == 0 {
            cos += term
        } else {
            sin += term
        }
        power = power * z / S;
        fact *= i + 1;
    }
    let radius = (&reduced.hi - &reduced.lo) / int(2) + int(1000) / int(S);
    let widen = |v| {
        let y = int(v) / int(S);
        Range {
            lo: (&y - &radius).max(int(-1)),
            hi: (y + &radius).min(Q::one()),
        }
    };
    Ok(match k.rem_euclid(4) {
        0 => (widen(sin), widen(cos)),
        1 => (widen(cos), widen(-sin)),
        2 => (widen(-sin), widen(-cos)),
        _ => (widen(-cos), widen(sin)),
    })
}
#[derive(Clone)]
struct Jet {
    v: Range,
    d: Range,
    dd: Range,
}
impl Jet {
    fn fixed(v: Range) -> Self {
        Self {
            v,
            d: c(0),
            dd: c(0),
        }
    }
    fn minus(&self) -> Self {
        Self {
            v: neg(&self.v),
            d: neg(&self.d),
            dd: neg(&self.dd),
        }
    }
    fn sum(&self, r: &Self) -> Check<Self> {
        Ok(Self {
            v: add(&self.v, &r.v)?,
            d: add(&self.d, &r.d)?,
            dd: add(&self.dd, &r.dd)?,
        })
    }
    fn product(&self, r: &Self) -> Check<Self> {
        let dd = add(&mul(&self.dd, &r.v)?, &mul(&self.v, &r.dd)?)?;
        Ok(Self {
            v: mul(&self.v, &r.v)?,
            d: add(&mul(&self.d, &r.v)?, &mul(&self.v, &r.d)?)?,
            dd: add(&dd, &mul(&c(2), &mul(&self.d, &r.d)?)?)?,
        })
    }
    fn chain(&self, v: Range, f: Range, g: Range) -> Check<Self> {
        Ok(Self {
            v,
            d: mul(&f, &self.d)?,
            dd: add(&mul(&g, &square(&self.d)?)?, &mul(&f, &self.dd)?)?,
        })
    }
    fn inverse(&self) -> Check<Self> {
        let v = div(&c(1), &self.v)?;
        let sq = square(&v)?;
        let cube = mul(&v, &sq)?;
        self.chain(v, neg(&sq), mul(&c(2), &cube)?)
    }
    fn trig(&self, sine: bool) -> Check<Self> {
        let (s, c) = sincos(&self.v)?;
        if sine {
            self.chain(s.clone(), c, neg(&s))
        } else {
            self.chain(c.clone(), neg(&s), neg(&c))
        }
    }
}
// Keep scalar jets inline. Scalar arithmetic dominates this tree walk.
#[allow(clippy::large_enum_variant)]
#[derive(Clone)]
enum Data {
    Number(Jet),
    Vector(Vec<Jet>),
}
impl Data {
    fn number(self) -> Check<Jet> {
        match self {
            Self::Number(j) => Ok(j),
            _ => Err("Expected a scalar trajectory term".into()),
        }
    }
}
type Env = BTreeMap<String, Data>;

enum Interval {
    Proved,
    Witness(Json),
    Unresolved,
}

struct Analyzer<'a> {
    state: &'a State,
    rate: usize,
    fuel: &'a mut usize,
    name: &'a str,
    args: Vec<Data>,
    limit: Q,
    period: &'a Q,
    max: Q,
    leaves: usize,
}
impl Analyzer<'_> {
    fn call(&mut self, key: &str, args: Vec<Data>, depth: usize) -> Check<Data> {
        let Some(Definition::Function {
            params,
            locals,
            body,
        }) = self.state.definitions.get(key)
        else {
            return Err(format!("No pure trajectory function {key}"));
        };
        if params.len() != args.len() {
            return Err(format!("Wrong trajectory arity for {key}"));
        }
        let mut vars: Env = params.iter().cloned().zip(args).collect();
        for (k, x) in locals {
            let v = self.value(x, &vars, depth)?;
            vars.insert(k.clone(), v);
        }
        self.value(body, &vars, depth)
    }
    fn value(&mut self, t: &Term, vars: &Env, depth: usize) -> Check<Data> {
        *self.fuel = self
            .fuel
            .checked_sub(4)
            .ok_or("Trajectory proof budget exceeded")?;
        if depth >= 40 {
            return Err("Trajectory depth limit".into());
        }
        stacker::maybe_grow(256 * 1024, 2 * 1024 * 1024, || {
            self.inner(t, vars, depth + 1)
        })
    }
    fn inner(&mut self, t: &Term, vars: &Env, depth: usize) -> Check<Data> {
        Ok(Data::Number(match t {
            Term::Guard(domain, x) => {
                let value = self.value(x, vars, depth)?;
                match &value {
                    Data::Number(j) if domain.dim() == 0 && j.v.fits(domain, false) => (),
                    Data::Vector(v)
                        if domain.dim() == v.len() && v.iter().all(|j| j.v.fits(domain, false)) => {
                    }
                    _ => return Err("Unproved trajectory domain".into()),
                }
                return Ok(value);
            }
            Term::Number(v) => Jet::fixed(point(decimal(&v.replace('_', ""))?)),
            Term::Name(k) => {
                if let Some(v) = vars.get(k) {
                    return Ok(v.clone());
                }
                if let Some(v) = self.state.inputs.get(k) {
                    return Ok(Data::Number(Jet::fixed(point(crate::svg::seconds(*v)))));
                }
                match k.as_str() {
                    "π" => Jet::fixed(pi()),
                    "sampleRate" => Jet::fixed(point(int(self.rate))),
                    _ => {
                        let Some(Definition::Const { value, scalar_only }) =
                            self.state.definitions.get(k)
                        else {
                            return Err(format!("No pure trajectory constant {k}"));
                        };
                        let result = self.value(value, &Env::new(), depth)?;
                        if *scalar_only && matches!(result, Data::Vector(_)) {
                            return Err(format!("Cannot rule out writes to array {k}"));
                        }
                        return Ok(result);
                    }
                }
            }
            Term::Apply(op, terms) => {
                let mut args = terms
                    .iter()
                    .map(|t| self.value(t, vars, depth))
                    .collect::<Check<Vec<_>>>()?;
                if op == "vector" {
                    return Ok(Data::Vector(
                        args.into_iter().map(Data::number).collect::<Check<_>>()?,
                    ));
                }
                if self.state.definitions.contains_key(op) {
                    return self.call(op, args, depth);
                }
                let b = if args.len() == 2 {
                    Some(args.pop().unwrap().number()?)
                } else {
                    None
                };
                if args.len() != 1 {
                    return Err("Trajectory arity".into());
                }
                let a = args.pop().unwrap().number()?;
                match (op.as_str(), b) {
                    ("+", None) => a,
                    ("-", None) => a.minus(),
                    (JS_ADD, Some(v)) => a.sum(&v)?,
                    (JS_SUB, Some(v)) => a.sum(&v.minus())?,
                    ("*", Some(v)) => a.product(&v)?,
                    ("/", Some(v)) => a.product(&v.inverse()?)?,
                    ("sin" | "cos", None) => a.trig(op == "sin")?,
                    ("**", Some(v))
                        if v.d.singleton()?.is_zero() && v.dd.singleton()?.is_zero() =>
                    {
                        let q = v.v.singleton()?;
                        let n = q
                            .to_integer()
                            .to_usize()
                            .filter(|n| *n <= 8 && q.is_integer())
                            .ok_or("Power outside trajectory subset")?;
                        let mut result = Jet::fixed(c(1));
                        for _ in 0..n {
                            result = result.product(&a)?
                        }
                        result
                    }
                    _ => return Err(format!("Unsupported smooth operation {op}")),
                }
            }
            _ => return Err("Expected a smooth trajectory".into()),
        }))
    }
    fn curve(&mut self, time: Range) -> Check<[Jet; 2]> {
        let mut args = self.args.clone();
        args.push(Data::Number(Jet {
            v: time,
            d: c(1),
            dd: c(0),
        }));
        let Data::Vector(v) = self.call(self.name, args, 0)? else {
            return Err("Expected a two-coordinate trajectory".into());
        };
        v.try_into()
            .map_err(|_| "Expected exactly two coordinates".into())
    }
    fn endpoint(&mut self, t: &Q, p: &Point) -> Check<Range> {
        let [x, y] = self.curve(point(t.clone()))?;
        norm(
            &sub(&x.v, &point(p[0].clone()))?,
            &sub(&y.v, &point(p[1].clone()))?,
        )
    }
    fn midpoint(&mut self, a: &Knot, b: &Knot) -> Check<Knot> {
        let time = (&a.time + &b.time) / int(2);
        let p = [(&a.p[0] + &b.p[0]) / int(2), (&a.p[1] + &b.p[1]) / int(2)];
        let error = self.endpoint(&time, &p)?;
        Ok(Knot { time, p, error })
    }
    fn interval(&mut self, a: &Knot, b: &Knot, depth: usize) -> Check<Interval> {
        if a.error.lo > self.limit {
            return Ok(Interval::Witness(a.witness()));
        }
        if b.error.lo > self.limit {
            if b.time < *self.period {
                return Ok(Interval::Witness(b.witness()));
            }
            // The last knot is a left limit. Try nearby times once, then
            // search the interior as usual if the boundary probes miss.
            if depth == 0 {
                let mut previous = None;
                for _ in 0..32 {
                    let probe = self.midpoint(previous.as_ref().unwrap_or(a), b)?;
                    if probe.error.lo > self.limit {
                        return Ok(Interval::Witness(probe.witness()));
                    }
                    previous = Some(probe);
                }
            }
        }
        let range = Range {
            lo: a.time.clone(),
            hi: b.time.clone(),
        };
        match self.curve(range) {
            Ok([x, y]) => {
                let m = norm(&x.dd, &y.dd)?.hi;
                let e = (&b.time - &a.time).pow(2) * m / int(8) + (&a.error.hi).max(&b.error.hi);
                if e <= self.limit {
                    self.max = self.max.clone().max(e);
                    self.leaves += 1;
                    return Ok(Interval::Proved);
                }
            }
            Err(reason) if reason == "Divisor may be zero" => (),
            Err(reason) => return Err(reason),
        }
        let mid = self.midpoint(a, b)?;
        if mid.error.lo > self.limit {
            return Ok(Interval::Witness(mid.witness()));
        }
        if depth == 7 {
            return Ok(Interval::Unresolved);
        }
        // An inconclusive half cannot prove the segment, but the other
        // half may still contain a concrete counterexample.
        let left = self.interval(a, &mid, depth + 1)?;
        if matches!(left, Interval::Witness(_)) {
            return Ok(left);
        }
        match self.interval(&mid, b, depth + 1)? {
            Interval::Proved => Ok(left),
            other => Ok(other),
        }
    }
}
struct Knot {
    time: Q,
    p: Point,
    error: Range,
}
impl Knot {
    fn witness(&self) -> Json {
        json!({"time":self.time.to_string(),"time_seconds":self.time.to_f64(),"lower_user_units":self.error.lo.to_string()})
    }
}
#[derive(Debug, Clone)]
pub struct Reference {
    pub id: String,
    pub function: String,
    pub args: Vec<Q>,
}
pub fn check(
    vm: &crate::Vm,
    r: &Reference,
    circle: &Circle,
    scale: &Q,
    epsilon: &Q,
    fuel: &mut usize,
) -> Check<(Option<Json>, Json)> {
    let state = &vm.verification;
    if state.shadowed.is_some() || epsilon.is_negative() {
        return Err("Invalid reference or tolerance".into());
    }
    let period = circle
        .duration
        .as_ref()
        .ok_or("Reference needs an animated center")?;
    let mut a = Analyzer {
        state,
        rate: vm.options.sample_rate,
        fuel,
        name: &r.function,
        args: r
            .args
            .iter()
            .cloned()
            .map(|x| Data::Number(Jet::fixed(point(x))))
            .collect(),
        limit: epsilon / scale,
        period,
        max: Q::zero(),
        leaves: 0,
    };
    let mut unresolved = false;
    let mut last = None;
    for (i, p) in circle.pts.iter().enumerate() {
        let time = &circle.times[i] * period;
        let error = a.endpoint(&time, p)?;
        let next = Knot {
            time,
            p: p.clone(),
            error,
        };
        if let Some(k) = &last {
            match a.interval(k, &next, 0)? {
                Interval::Proved => (),
                Interval::Unresolved => unresolved = true,
                Interval::Witness(mut w) => {
                    w["segment"] = json!(i - 1);
                    w["object"] = json!(r.id);
                    w["limit_px"] = json!(show(epsilon));
                    w["scale"] = json!(scale.to_string());
                    return Ok((Some(w), Json::Null));
                }
            }
        }
        last = Some(next);
    }
    // Search later segments for a witness, but never certify partial bounds.
    if unresolved {
        return Err("Inconclusive interpolation bound".into());
    }
    let bound = a.max * scale;
    Ok((
        None,
        json!({"object":r.id,"method":"endpoint_error_plus_Mh2_over_8","intervals":a.leaves,"bound_px":bound.to_string(),"bound_px_approx":bound.to_f64()}),
    ))
}
