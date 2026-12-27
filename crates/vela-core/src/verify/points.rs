//! Interpret the transform chain of a named local anchor in the serialized SVG.
//! Nothing about paint, clipping or the shape's path is inferred here.
use super::{diagnostic::Trace, number::*, trajectory, Check};
use crate::{media, Node};
use num_traits::{One, Zero};
use regex::Regex;
use std::{cell::OnceCell, collections::HashMap, sync::LazyLock};

mod events;
mod gradient;
mod motion;
mod observations;
mod pattern;
pub(super) mod regions;
mod spline;
pub(super) mod state;
use super::artifact::Clock;
use spline::Spline;

pub(super) type Point = [Range; 2];
fn include(r: &mut Range, v: &Q) {
    if v < &r.lo {
        r.lo = v.clone()
    } else if v > &r.hi {
        r.hi = v.clone()
    }
}
fn scalar(n: i32) -> Range {
    Range::point(int(n))
}

fn numbers(text: &str) -> Check<Vec<Q>> {
    static LIST: LazyLock<Regex> = LazyLock::new(|| {
        let n = r"[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?";
        Regex::new(&format!(r"^{n}(?:(?:\s*,\s*|\s+){n}){{0,5}}$")).unwrap()
    });
    if text.len() > 512 || !LIST.is_match(text.trim()) || !text.is_ascii() {
        return Err("Invalid SVG transform arguments".into());
    }
    text.split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .map(decimal)
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Translate,
    Rotate,
    SkewX,
    SkewY,
    Scale,
    Matrix,
}
impl Kind {
    fn parse(name: &str) -> Check<Self> {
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
    fn identity(self) -> Vec<Q> {
        match self {
            Self::Scale => vec![int(1), int(1)],
            Self::Matrix => vec![int(1), int(0), int(0), int(1), int(0), int(0)],
            Self::Rotate => vec![int(0); 3],
            Self::Translate => vec![int(0); 2],
            Self::SkewX | Self::SkewY => vec![int(0)],
        }
    }
    fn args(self, text: &str) -> Check<Vec<Q>> {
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
fn skew_angle(angle: &Q) -> Check<Q> {
    let reduced = angle - ((angle + int(90)) / int(180)).floor() * int(180);
    if reduced == int(-90) {
        return Err("Skew angle at a tangent pole".into());
    }
    Ok(reduced)
}
fn tangent(angle: &Range) -> Check<Range> {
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

#[derive(PartialEq)]
struct Track {
    kind: Kind,
    keys: Vec<(Q, Vec<Q>)>,
    clock: Option<Clock>,
    before: Vec<Q>,
    splines: Vec<Spline>,
}
fn get<'a>(node: &'a Node, k: &str) -> &'a str {
    node.attrs.get(k).map_or("", String::as_str)
}
fn reference(s: &str) -> Check<&str> {
    let url = s
        .trim()
        .strip_prefix("url(")
        .and_then(|v| v.strip_suffix(')'))
        .ok_or("Expected an internal SVG reference")?
        .trim();
    let url = match url.chars().next() {
        Some(q @ ('\'' | '"')) => url[1..].strip_suffix(q).ok_or("Unclosed SVG reference")?,
        _ => url,
    };
    url.strip_prefix('#')
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "Expected an internal SVG reference".into())
}
impl Track {
    // Only the decoded verifier representation is canonicalized. Preserve the
    // winding of each segment by subtracting one offset from the entire track.
    fn new(
        kind: Kind,
        mut rows: Vec<(Q, Vec<Q>)>,
        mut clock: Option<Clock>,
        splines: Vec<Spline>,
    ) -> Self {
        // A delayed track carries its underlying row separately. It must
        // never participate in key interpolation or angular normalization.
        let before = if clock.as_ref().is_some_and(|c| c.begin > Q::zero()) {
            rows.remove(0).1
        } else {
            vec![]
        };
        if kind == Kind::Rotate {
            let offset = (&rows[0].1[0] / int(360)).floor() * int(360);
            for (_, v) in &mut rows {
                v[0] -= &offset;
            }
        }
        // Equal chord slopes do not imply equal motion under easing.
        if !splines.is_empty() {
            return Self {
                kind,
                keys: rows,
                clock,
                before,
                splines,
            };
        }
        let mut keys: Vec<(Q, Vec<Q>)> = Vec::with_capacity(rows.len());
        for (t, v) in rows {
            while let [.., (a, x), (b, y)] = keys.as_slice() {
                // The slopes must agree for every component, including pivots.
                if !x
                    .iter()
                    .zip(y)
                    .zip(&v)
                    .all(|((i, j), k)| (j - i) * (&t - b) == (k - j) * (b - a))
                {
                    break;
                }
                keys.pop();
            }
            keys.push((t, v));
        }
        if before.is_empty() && keys.len() == 2 && keys[0].1 == keys[1].1 {
            keys.pop();
            clock = None;
        }
        Self {
            kind,
            keys,
            clock,
            before,
            splines,
        }
    }

    fn animated(a: &Node, clock: Clock) -> Check<Self> {
        if a.attrs.keys().any(|k| {
            !matches!(
                k.as_str(),
                "attributeName"
                    | "type"
                    | "values"
                    | "from"
                    | "to"
                    | "dur"
                    | "keyTimes"
                    | "keySplines"
                    | "calcMode"
                    | "begin"
                    | "repeatCount"
                    | "additive"
                    | "id"
            )
        }) || get(a, "attributeName") != "transform"
            || a.attrs
                .get("additive")
                .is_some_and(|v| !matches!(v.as_str(), "replace" | "sum"))
            || !a.children.is_empty()
        {
            return Err("Unsupported animateTransform attributes".into());
        }
        let kind = Kind::parse(get(a, "type"))?;
        if kind == Kind::Matrix {
            return Err("Unsupported animateTransform type".into());
        }
        let rows = match (
            a.attrs.get("values"),
            a.attrs.get("from"),
            a.attrs.get("to"),
        ) {
            (Some(v), None, None) => v.split(';').take(2050).collect::<Vec<_>>(),
            (None, Some(x), Some(y)) => vec![x.as_str(), y.as_str()],
            _ => return Err("Expected values or from/to".into()),
        };
        let times = super::artifact::key_times(a, rows.len())?;
        let splines = spline::read(a, rows.len())?;
        let mut keys: Vec<_> = times
            .into_iter()
            .zip(rows)
            .map(|(t, v)| Ok((t, kind.args(v)?)))
            .collect::<Check<_>>()?;
        if clock.begin > Q::zero() {
            keys.insert(0, (Q::zero(), kind.identity()));
        }
        Ok(Self::new(kind, keys, Some(clock), splines))
    }

    // At phase 1 return the left limit. A reset to phase 0 is a separate point.
    fn linear_row(&self, u: &Q) -> Vec<Q> {
        debug_assert!(self.splines.is_empty());
        let i = self.keys.partition_point(|(t, _)| t <= u) - 1;
        let (t0, v0) = &self.keys[i];
        if self.clock.is_none() || u == t0 {
            return v0.clone();
        }
        let (t1, v1) = &self.keys[i + 1];
        let f = (u - t0) / (t1 - t0);
        v0.iter().zip(v1).map(|(x, y)| x + (y - x) * &f).collect()
    }

    // The two bounds are ordered by progress, not per coordinate. A negative
    // component may decrease. This keeps both ends on the same spatial chord.
    fn edge(&self, u: &Q, upper: bool, fuel: &mut usize) -> Check<Vec<Q>> {
        if self.splines.is_empty() {
            return Ok(self.linear_row(u));
        }
        let i = self.keys.partition_point(|(t, _)| t <= u) - 1;
        let (a, x) = &self.keys[i];
        if u == a {
            return Ok(x.clone());
        }
        let (b, y) = &self.keys[i + 1];
        let (f, _) = spline::progress(self.splines.get(i), (u - a) / (b - a), false, fuel)?;
        let f = if upper { f.hi } else { f.lo };
        Ok(x.iter().zip(y).map(|(l, r)| l + (r - l) * &f).collect())
    }

    fn sample(
        &self,
        u: &Q,
        left: bool,
        moving: bool,
        fuel: &mut usize,
    ) -> Check<(Vec<Range>, Vec<Range>)> {
        let Some(Clock { period: d, .. }) = self.clock.as_ref() else {
            let v = &self.keys[0].1;
            return Ok((
                v.iter().cloned().map(Range::point).collect(),
                if moving {
                    vec![scalar(0); v.len()]
                } else {
                    vec![]
                },
            ));
        };
        let i = self
            .keys
            .partition_point(|(t, _)| t < u || (!left && t == u))
            .clamp(1, self.keys.len() - 1)
            - 1;
        let (a, x) = &self.keys[i];
        let (b, y) = &self.keys[i + 1];
        let span = b - a;
        let (f, rate) =
            spline::progress(self.splines.get(i), (u - a) / &span, moving && x != y, fuel)?;
        let mut row = Vec::with_capacity(x.len());
        let mut slopes = vec![];
        for (l, r) in x.iter().zip(y) {
            let diff = r - l;
            row.push(interpolate(l, &diff, &f)?);
            if moving {
                slopes.push(interpolate(&Q::zero(), &(diff / (&span * d)), &rate)?);
            }
        }
        Ok((row, slopes))
    }

    fn phase(&self, t: &Q, left: bool) -> Option<Q> {
        self.clock
            .as_ref()
            .map_or_else(|| Some(int(0)), |c| c.phase(t, left))
    }
    fn at(
        &self,
        phase: &Option<Q>,
        left: bool,
        moving: bool,
        fuel: &mut usize,
    ) -> Check<(Vec<Range>, Vec<Range>)> {
        if let Some(u) = phase {
            return self.sample(u, left, moving, fuel);
        }
        Ok((
            self.before.iter().cloned().map(Range::point).collect(),
            if moving {
                vec![scalar(0); self.before.len()]
            } else {
                vec![]
            },
        ))
    }
    fn row(&self, u: &Option<Q>, fuel: &mut usize) -> Check<Vec<Range>> {
        Ok(self.at(u, false, false, fuel)?.0)
    }

    fn segments(
        &self,
        time: &Range,
        fuel: &mut usize,
        mut visit: impl FnMut(&[Q], &[Q]) -> Check<()>,
    ) -> Check<()> {
        let Some(clock) = &self.clock else {
            let v = &self.keys[0].1;
            return visit(v, v);
        };
        if time.lo < clock.begin {
            visit(&self.before, &self.before)?;
            if time.hi < clock.begin {
                return Ok(());
            }
        }
        let shifted = Range {
            lo: (&time.lo - &clock.begin).max(int(0)),
            hi: &time.hi - &clock.begin,
        };
        phases(&shifted, &clock.period, |lo, hi| {
            let first = self.keys.partition_point(|(t, _)| *t <= lo);
            let mut prev = self.edge(&lo, false, fuel)?;
            for (t, v) in &self.keys[first..] {
                if *t >= hi {
                    break;
                }
                charge(fuel, 5)?;
                visit(&prev, v)?;
                prev.clone_from(v);
            }
            charge(fuel, 5)?;
            visit(&prev, &self.edge(&hi, true, fuel)?)
        })
    }
    fn apply(&self, p: Point, time: &Range, fuel: &mut usize) -> Check<Point> {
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
    fn apply_piece(&self, [x, y]: &Point, v: &[Range]) -> Check<Point> {
        if matches!(self.kind, Kind::SkewX | Kind::SkewY) {
            let k = tangent(&v[0])?;
            return Ok(if self.kind == Kind::SkewX {
                [x.op("+", &k.op("*", y)?)?, y.clone()]
            } else {
                [x.clone(), y.op("+", &k.op("*", x)?)?]
            });
        }
        let (a, b) = (&v[0], &v[1]);
        Ok(match self.kind {
            Kind::SkewX | Kind::SkewY => unreachable!(),
            Kind::Translate => [x.op("+", a)?, y.op("+", b)?],
            Kind::Scale => [x.op("*", a)?, y.op("*", b)?],
            Kind::Matrix => [
                a.op("*", x)?.op("+", &v[2].op("*", y)?)?.op("+", &v[4])?,
                b.op("*", x)?.op("+", &v[3].op("*", y)?)?.op("+", &v[5])?,
            ],
            Kind::Rotate => {
                let (s, c) = rotation(a)?;
                let x = x.op("-", b)?;
                let y = y.op("-", &v[2])?;
                [
                    c.op("*", &x)?.op("-", &s.op("*", &y)?)?.op("+", b)?,
                    s.op("*", &x)?.op("+", &c.op("*", &y)?)?.op("+", &v[2])?,
                ]
            }
        })
    }
}
fn interpolate(a: &Q, d: &Q, f: &Range) -> Check<Range> {
    let l = a + d * &f.lo;
    if f.lo == f.hi {
        return Range::point(l).bounded();
    }
    let r = a + d * &f.hi;
    if l <= r {
        Range { lo: l, hi: r }
    } else {
        Range { lo: r, hi: l }
    }
    .bounded()
}
fn rotation(a: &Range) -> Check<(Range, Range)> {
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

fn charge(fuel: &mut usize, n: usize) -> Check<()> {
    *fuel = fuel.checked_sub(n).ok_or("Verification budget exceeded")?;
    Ok(())
}

fn phases(time: &Range, d: &Q, mut visit: impl FnMut(Q, Q) -> Check<()>) -> Check<()> {
    let a = &time.lo / d;
    let b = &time.hi / d;
    let start = &a - a.floor();
    let end = &b - b.floor();
    if &b - &a >= Q::one() {
        visit(Q::zero(), Q::one())
    } else if start > end {
        visit(start, Q::one())?;
        visit(Q::zero(), end)
    } else {
        visit(start, end)
    }
}

fn tracks(n: &Node, root: bool) -> Check<Vec<Track>> {
    read_tracks(n, root, false)
}
fn static_tracks(transform: &str) -> Check<Vec<Track>> {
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

fn read_tracks(n: &Node, root: bool, state: bool) -> Check<Vec<Track>> {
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

// The SVG optimizer can pool presentation attributes in simple class
// rules. This grammar cannot select transforms, geometry or animation.
// A paint query on a styled element still needs a real cascade.
fn paint_only(n: &Node) -> bool {
    static RULES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?:\s*\.[a-zA-Z_][a-zA-Z_0-9-]*\s*\{",
            r"(?:\s*(?:fill|stroke|opacity|stroke-(?:width|opacity|linejoin|linecap|miterlimit|dasharray))",
            r"\s*:\s*[a-zA-Z0-9.#% -]+;?)+\})+\s*$"
        )).unwrap()
    });
    let [text] = n.children.as_slice() else {
        return false;
    };
    n.attrs.is_empty()
        && matches!(text.name.as_str(), "!text" | "!cdata")
        && RULES.is_match(&text.value)
}

struct Element {
    node: Node,
    parent: Option<usize>,
    children: Vec<usize>,
    tracks: OnceCell<Check<Vec<Track>>>,
    circle: OnceCell<Check<super::artifact::Circle>>,
    endpoints: OnceCell<Check<[Track; 2]>>,
    contours: OnceCell<Check<regions::Contours>>,
}
#[derive(Default)]
pub(super) struct Scene {
    elements: Vec<Element>,
    ids: HashMap<String, usize>,
    cover_boxes: std::cell::RefCell<HashMap<usize, (Range, Point)>>,
    patterns: std::cell::RefCell<HashMap<usize, pattern::Tile>>,
    gradients: std::cell::RefCell<HashMap<usize, gradient::Gradient>>,
}
impl Scene {
    pub(super) fn read(bytes: &[u8]) -> Check<Self> {
        if bytes.len() > 64 << 20 {
            return Err("SVG exceeds the 64 MiB verification budget".into());
        }
        if bytes.windows(2).any(|p| p == b"<?") {
            return Err("Expected an isolated SVG within the verification budget".into());
        }
        let mut roots = media::read_xml(bytes).map_err(|e| e.message)?;
        if roots.len() != 1 {
            return Err("Expected an isolated SVG".into());
        }
        let mut scene = Self::default();
        let mut stack = vec![(roots.pop().unwrap(), None::<usize>)];
        let mut seen = std::collections::HashSet::new();
        while let Some((mut n, parent)) = stack.pop() {
            if !n.is_element() {
                continue;
            }
            if n.name.contains(':')
                || n.namespace != crate::svg::SVG
                || matches!(
                    n.name.as_str(),
                    "script" | "link" | "foreignObject" | "animateColor"
                )
                || n.attrs.keys().any(|k| k.starts_with("on") || k == "xml:id")
            {
                return Err("External transforms or styling cannot be verified".into());
            }
            if n.name == "style" {
                if !paint_only(&n) {
                    return Err("External transforms or styling cannot be verified".into());
                }
                continue;
            }
            let i = scene.elements.len();
            if i >= 262144 {
                return Err("SVG element verification budget exceeded".into());
            }
            if let Some(id) = n.attrs.get("id") {
                if !seen.insert(id.clone()) {
                    return Err("Ambiguous SVG id".into());
                }
                scene.ids.insert(id.clone(), i);
            }
            for child in std::mem::take(&mut n.children) {
                if matches!(
                    child.name.as_str(),
                    "animate" | "animateTransform" | "animateMotion" | "set"
                ) {
                    if child
                        .attrs
                        .get("id")
                        .is_some_and(|id| !seen.insert(id.clone()))
                        || child.attrs.contains_key("xml:id")
                        || child
                            .attrs
                            .keys()
                            .any(|k| k == "href" || k.ends_with(":href") || k.starts_with("on"))
                        || !child.children.is_empty()
                        || child.namespace != crate::svg::SVG
                    {
                        return Err("Expected a direct, isolated animation".into());
                    }
                    n.children.push(child);
                } else {
                    stack.push((child, Some(i)))
                }
            }
            if let Some(parent_index) = parent {
                scene.elements[parent_index].children.push(i);
            }
            scene.elements.push(Element {
                children: vec![],
                node: n,
                parent,
                tracks: OnceCell::new(),
                circle: OnceCell::new(),
                endpoints: OnceCell::new(),
                contours: OnceCell::new(),
            });
        }
        if scene.elements.first().is_none_or(|e| e.node.name != "svg") {
            return Err("Expected an SVG root".into());
        }
        for e in &mut scene.elements {
            e.children.reverse();
        }
        Ok(scene)
    }
    fn chain(&self, id: &str, time: &Range, fuel: &mut usize) -> Check<Vec<&Track>> {
        if time.lo < Q::zero() {
            return Err("Expected nonnegative SVG time".into());
        }
        let mut current = Some(
            *self
                .ids
                .get(id)
                .ok_or_else(|| format!("Unknown SVG id {id}"))?,
        );
        let mut result = vec![];
        while let Some(index) = current {
            let e = &self.elements[index];
            if e.node.name == "use" {
                return Err("Use a containing group for an instance anchor".into());
            }
            let frames = e
                .tracks
                .get_or_init(|| tracks(&e.node, e.parent.is_none()))
                .as_ref()
                .map_err(Clone::clone)?;
            *fuel = fuel
                .checked_sub(1 + frames.len() * 8)
                .ok_or("Verification budget exceeded")?;
            result.extend(frames.iter().rev());
            current = e.parent;
        }
        Ok(result)
    }
    pub(super) fn point(
        &self,
        id: &str,
        time: &Range,
        p: Point,
        fuel: &mut usize,
        trace: &mut Trace,
    ) -> Check<Point> {
        let tracks = meter(&mut trace.chain, fuel, |f| self.chain(id, time, f))?;
        meter(&mut trace.bounds, fuel, |f| transform(&tracks, p, time, f))
    }
    pub(super) fn left_point(
        &self,
        id: &str,
        time: &Range,
        mut p: Point,
        fuel: &mut usize,
        trace: &mut Trace,
    ) -> Check<Point> {
        let t = time.singleton()?;
        if t <= &Q::zero() {
            return Err("Expected a positive time for a left limit".into());
        }
        let tracks = meter(&mut trace.chain, fuel, |f| self.chain(id, time, f))?;
        meter(&mut trace.bounds, fuel, |f| {
            for track in tracks {
                charge(f, 5)?;
                let phase = track.phase(t, true);
                let v = track.row(&phase, f)?;
                p = track.apply_piece(&p, &v)?;
            }
            Ok(p)
        })
    }
    pub(super) fn distance(
        &self,
        a: (&str, Point, &str),
        b: (&str, Point, &str),
        time: &Range,
        fuel: &mut usize,
        trace: &mut Trace,
    ) -> Check<Range> {
        let mut left = meter(&mut trace.chain, fuel, |f| self.chain(a.0, time, f))?;
        let mut right = meter(&mut trace.chain, fuel, |f| self.chain(b.0, time, f))?;
        for (chain, (id, _, op)) in [(&mut left, &a), (&mut right, &b)] {
            if *op != "svg.point" {
                chain.insert(0, self.endpoint(id, op, fuel)?);
            }
        }
        // A shared outer isometry cancels under the norm, even when animated.
        while let (Some(x), Some(y)) = (left.last(), right.last()) {
            if !matches!(x.kind, Kind::Translate | Kind::Rotate) {
                break;
            }
            if !std::ptr::eq(*x, *y) && x != y {
                break;
            }
            left.pop();
            right.pop();
        }
        if let Some(distance) = meter(&mut trace.symbolic, fuel, |f| {
            motion::distance((&left, &a.1), (&right, &b.1), time, f, &mut trace.peak_time)
        })? {
            return Ok(distance);
        }
        meter(&mut trace.bounds, fuel, |fuel| {
            // Preserve correlation between X and Y for a moving anchor versus
            // a fixed one. Independent coordinate bounds can include the origin
            // even for a segment that never crosses it.
            for (moving, p, fixed, q) in [(&left, &a.1, &right, &b.1), (&right, &b.1, &left, &a.1)]
            {
                if let [translation] = moving.as_slice() {
                    if translation.kind == Kind::Translate
                        && fixed.iter().all(|t| t.clock.is_none())
                    {
                        let origin = transform(fixed, q.clone(), time, fuel)?;
                        if p.iter().chain(&origin).all(|r| r.lo == r.hi) {
                            let offset = |row: &[Q]| {
                                [
                                    &row[0] + &p[0].lo - &origin[0].lo,
                                    &row[1] + &p[1].lo - &origin[1].lo,
                                ]
                            };
                            let mut bounds = None;
                            translation.segments(time, fuel, |start, end| {
                                for (_, v) in super::artifact::segment(&offset(start), &offset(end))
                                {
                                    include(
                                        bounds.get_or_insert_with(|| Range::point(v.clone())),
                                        &v,
                                    );
                                }
                                Ok(())
                            })?;
                            return bounds.ok_or("Empty translation")?.bounded()?.sqrt();
                        }
                    }
                }
            }
            let [x, y] = transform(&left, a.1, time, fuel)?;
            let [u, v] = transform(&right, b.1, time, fuel)?;
            let dx = x.op("-", &u)?.op("^", &scalar(2))?;
            let dy = y.op("-", &v)?.op("^", &scalar(2))?;
            dx.op("+", &dy)?.sqrt()
        })
    }
}
fn meter<T>(
    count: &mut usize,
    fuel: &mut usize,
    work: impl FnOnce(&mut usize) -> Check<T>,
) -> Check<T> {
    let before = *fuel;
    let result = work(fuel);
    *count += before - *fuel;
    result
}
fn transform(chain: &[&Track], mut p: Point, time: &Range, fuel: &mut usize) -> Check<Point> {
    for track in chain {
        p = track.apply(p, time, fuel)?
    }
    Ok(p)
}

#[cfg(test)]
mod index_tests {
    use super::*;

    #[test]
    fn large_unrelated_geometry_does_not_change_local_evidence() {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 60" width="100" height="60"><path d="M0 0{}"/><circle id="c" cx="4" cy="4" r="3"/></svg>"#,
            "l1 0".repeat(1 << 20)
        );
        let scene = Scene::read(svg.as_bytes()).unwrap();
        assert_eq!(scene.circle("c").unwrap().r, int(3));
        assert!(scene.elements.iter().all(|e| e.endpoints.get().is_none()));
        assert!(crate::verify::artifact::Scene::read(svg.as_bytes()).is_err());
    }
}
