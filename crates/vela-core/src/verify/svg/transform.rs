use super::*;
use crate::verify::{animation::Clock, trajectory};
use num_traits::Zero;
#[derive(Clone, Copy, PartialEq)]
pub(in crate::verify) enum Kind {
    Translate,
    Rotate,
    SkewX,
    SkewY,
    Scale,
    Matrix,
}
impl Kind {
    pub(in crate::verify) fn parse(name: &str) -> Check<Self> {
        match name {
            "translate" => Ok(Self::Translate),
            "rotate" => Ok(Self::Rotate),
            "skewX" => Ok(Self::SkewX),
            "skewY" => Ok(Self::SkewY),
            "scale" => Ok(Self::Scale),
            "matrix" => Ok(Self::Matrix),
            _ => Err(format!("Unsupported transform {name}")),
        }
    }
    pub(in crate::verify) fn identity(self) -> Vec<Q> {
        match self {
            Self::Scale => vec![int(1), int(1)],
            Self::Matrix => vec![int(1), int(0), int(0), int(1), int(0), int(0)],
            Self::Rotate => vec![int(0); 3],
            Self::Translate => vec![int(0); 2],
            Self::SkewX | Self::SkewY => vec![int(0)],
        }
    }
    pub(in crate::verify) fn args(self, text: &str) -> Check<Vec<Q>> {
        let mut v = numbers(text)?;
        match (self, v.len()) {
            (Self::Translate, 1) => v.push(Q::zero()),
            (Self::Scale, 1) => v.push(v[0].clone()),
            (Self::SkewX | Self::SkewY, 1) => (),
            (Self::Rotate, 1) => v.extend([Q::zero(), Q::zero()]),
            (Self::Translate | Self::Scale, 2) | (Self::Rotate, 3) | (Self::Matrix, 6) => (),
            _ => return Err("Invalid transform arity".into()),
        }
        Ok(v)
    }
}
// Tangent is monotone between successive poles. Reduce the whole interval
// by one multiple of 180 degrees so a crossing cannot disappear at a wrap.
pub(in crate::verify) fn skew_angle(angle: &Q) -> Check<Q> {
    let reduced = angle - ((angle + int(90)) / int(180)).floor() * int(180);
    if reduced == int(-90) {
        return Err("Skew angle at a tangent pole".into());
    }
    Ok(reduced)
}
pub(in crate::verify) fn tangent(angle: &Range) -> Check<Range> {
    fn endpoint(deg: Q) -> Check<Range> {
        if deg.is_zero() {
            return Ok(scalar(0));
        }
        if deg == int(45) {
            return Ok(scalar(1));
        }
        if deg == int(-45) {
            return Ok(scalar(-1));
        }
        let radians = Range::point(deg)
            .op("*", &trajectory::pi())?
            .op("/", &scalar(180))?;
        let (s, c) = trajectory::sincos(&radians)?;
        s.op("/", &c)
    }
    let lo = skew_angle(&angle.lo)?;
    let hi = &lo + (&angle.hi - &angle.lo);
    if hi >= int(90) {
        return Err("Skew interval crosses a tangent pole".into());
    }
    if lo == hi {
        return endpoint(lo);
    }
    Ok(Range {
        lo: endpoint(lo)?.lo,
        hi: endpoint(hi)?.hi,
    })
}

impl Track {
    pub(in crate::verify) fn apply(
        &self,
        p: Point,
        time: &Range,
        fuel: &mut usize,
    ) -> Check<Point> {
        // Transform each continuous piece before taking its hull. Merging
        // angles across a repeat first would turn a tiny arc into a full turn.
        let mut result: Option<Point> = None;
        self.segments(time, fuel, |start, end| {
            let v: Vec<_> = start
                .iter()
                .zip(end)
                .map(|(a, b)| Range {
                    lo: a.min(b).clone(),
                    hi: a.max(b).clone(),
                })
                .collect();
            let point = self.apply_piece(&p, &v)?;
            if let Some(bounds) = &mut result {
                for (r, x) in bounds.iter_mut().zip(point) {
                    include(r, &x.lo);
                    include(r, &x.hi);
                }
            } else {
                result = Some(point)
            }
            Ok(())
        })?;
        result.ok_or("Empty transform range".into())
    }
    pub(in crate::verify) fn apply_piece(&self, point: &Point, v: &[Range]) -> Check<Point> {
        map_point(self.kind, point, v, None)
    }
}

fn map_point(
    kind: Kind,
    [x, y]: &Point,
    v: &[Range],
    cached: Option<&(Range, Range)>,
) -> Check<Point> {
    if matches!(kind, Kind::SkewX | Kind::SkewY) {
        let k = tangent(&v[0])?;
        return Ok(if kind == Kind::SkewX {
            [x.op("+", &k.op("*", y)?)?, y.clone()]
        } else {
            [x.clone(), y.op("+", &k.op("*", x)?)?]
        });
    }
    let (a, b) = (&v[0], &v[1]);
    Ok(match kind {
        Kind::SkewX | Kind::SkewY => unreachable!(),
        Kind::Translate => [x.op("+", a)?, y.op("+", b)?],
        Kind::Scale => [x.op("*", a)?, y.op("*", b)?],
        Kind::Matrix => [
            a.op("*", x)?.op("+", &v[2].op("*", y)?)?.op("+", &v[4])?,
            b.op("*", x)?.op("+", &v[3].op("*", y)?)?.op("+", &v[5])?,
        ],
        Kind::Rotate => {
            let trig;
            let (s, c) = if let Some(precomputed) = cached {
                precomputed
            } else {
                trig = rotation(a)?;
                &trig
            };
            let x = x.op("-", b)?;
            let y = y.op("-", &v[2])?;
            [
                c.op("*", &x)?.op("-", &s.op("*", &y)?)?.op("+", b)?,
                s.op("*", &x)?.op("+", &c.op("*", &y)?)?.op("+", &v[2])?,
            ]
        }
    })
}
pub(in crate::verify) fn rotation(a: &Range) -> Check<(Range, Range)> {
    if a.lo == a.hi && (&a.lo / int(90)).is_integer() {
        let turn = &a.lo - (&a.lo / int(360)).floor() * int(360);
        return Ok(if turn.is_zero() {
            (scalar(0), scalar(1))
        } else if turn == int(90) {
            (scalar(1), scalar(0))
        } else if turn == int(180) {
            (scalar(0), scalar(-1))
        } else {
            (scalar(-1), scalar(0))
        });
    }
    trajectory::sincos(&a.op("*", &trajectory::pi())?.op("/", &scalar(180))?)
}

pub(in crate::verify) fn tracks(n: &Node, root: bool) -> Check<Vec<Track>> {
    read_tracks(n, root, false)
}
pub(in crate::verify) fn static_tracks(transform: &str) -> Check<Vec<Track>> {
    let mut list = vec![];
    let mut s = transform.trim();
    while !s.is_empty() {
        let (name, rest) = s.split_once('(').ok_or("Invalid transform")?;
        let (args, tail) = rest.split_once(')').ok_or("Invalid transform")?;
        let kind = Kind::parse(name.trim_end())?;
        list.push(Track::new(
            kind,
            vec![(Q::zero(), kind.args(args)?)],
            None,
            vec![],
        ));
        s = tail.trim_start();
        if let Some(next) = s.strip_prefix(',') {
            s = next.trim_start();
            if s.is_empty() {
                return Err("Trailing transform separator".into());
            }
        }
        if list.len() > 128 {
            return Err("Too many transforms".into());
        }
    }
    Ok(list)
}

pub(in crate::verify) fn read_tracks(n: &Node, root: bool, state: bool) -> Check<Vec<Track>> {
    if !(if state && matches!(n.name.as_str(), "clipPath" | "use") {
        true
    } else if root {
        n.name == "svg"
    } else {
        matches!(
            n.name.as_str(),
            "g" | "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "text"
        )
    }) || ["style", "transform-origin", "transform-box"]
        .iter()
        .any(|k| n.attrs.contains_key(*k))
    {
        return Err(format!("Unsupported coordinate system on {}", n.name));
    }
    let mut list = static_tracks(get(n, "transform"))?;
    let mut last_begin = None;
    for a in &n.children {
        match a.name.as_str() {
            "animateTransform" => {
                let clock = Clock::repeating(a)?;
                // Later starts have higher SMIL priority. Document order
                // alone is sufficient only for nondecreasing start times.
                if last_begin.as_ref().is_some_and(|last| last > &clock.begin) {
                    return Err("Unsupported transform priority across begin times".into());
                }
                last_begin = Some(clock.begin.clone());
                let next = Track::animated(a, clock)?;
                if get(a, "additive") != "sum" {
                    if let Some(c) = next.clock.as_ref().filter(|c| c.begin > int(0)) {
                        // A delayed replacement suppresses the base transform
                        // only during its active interval.
                        for base in &mut list {
                            if base.clock.is_some() {
                                return Err("Overlapping delayed transforms".into());
                            }
                            let identity = base.kind.identity();
                            base.before = base.keys[0].1.clone();
                            base.keys = vec![(int(0), identity.clone()), (int(1), identity)];
                            base.clock = Some(c.clone());
                        }
                    } else {
                        list.clear()
                    }
                }
                list.push(next);
            }
            "animate" if state => (),
            "animate"
                if matches!(
                    get(a, "attributeName"),
                    "d" | "x"
                        | "x1"
                        | "x2"
                        | "y1"
                        | "y2"
                        | "width"
                        | "height"
                        | "points"
                        | "y"
                        | "cx"
                        | "cy"
                        | "r"
                        | "fill"
                        | "stroke"
                        | "opacity"
                        | "stroke-width"
                        | "stroke-dashoffset"
                        | "stroke-dasharray"
                ) =>
            {
                ()
            }
            "animate" | "set" | "animateMotion" => {
                return Err("Unsupported animation on transform chain".into())
            }
            _ => (),
        }
    }
    if root && !list.is_empty() {
        return Err("Unsupported root transform".into());
    }
    Ok(list)
}

// Cache the expensive trigonometric bounds across vertices in one time slice.
pub(in crate::verify) struct Transform {
    pub(in crate::verify) args: Vec<Range>,
    trig: Option<(Range, Range)>,
}
impl Transform {
    pub(in crate::verify) fn singular(&self, kind: Kind) -> Check<bool> {
        let v = &self.args;
        match kind {
            Kind::Scale => {
                for r in v {
                    if r.lo <= int(0) && r.hi >= int(0) {
                        if r.lo == r.hi {
                            return Ok(true);
                        }
                        return Err("Bounds overlap".into());
                    }
                }
                Ok(false)
            }
            Kind::Matrix => Ok(&v[0].lo * &v[3].lo == &v[1].lo * &v[2].lo),
            _ => Ok(false),
        }
    }

    pub(in crate::verify) fn new(kind: Kind, args: Vec<Range>) -> Check<Self> {
        let trig = if kind == Kind::Rotate {
            Some(rotation(&args[0])?)
        } else {
            None
        };
        Ok(Self { args, trig })
    }
    pub(in crate::verify) fn map(&self, kind: Kind, p: &Point) -> Check<Point> {
        map_point(kind, p, &self.args, self.trig.as_ref())
    }
}
