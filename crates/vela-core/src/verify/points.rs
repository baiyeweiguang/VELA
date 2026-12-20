//! Interpret the transform chain of a named local anchor in the serialized SVG.
//! Nothing about paint, clipping or the shape's path is inferred here.
use super::{number::*, trajectory, Check};
use crate::{media, Node};
use num_traits::{One, Zero};
use regex::Regex;
use std::{cell::OnceCell, collections::HashMap, sync::LazyLock};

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
    Scale,
    Matrix,
}
impl Kind {
    fn parse(name: &str) -> Check<Self> {
        match name {
            "translate" => Ok(Self::Translate),
            "rotate" => Ok(Self::Rotate),
            "scale" => Ok(Self::Scale),
            "matrix" => Ok(Self::Matrix),
            _ => Err(format!("Unsupported transform {name}")),
        }
    }
    fn args(self, text: &str) -> Check<Vec<Q>> {
        let mut v = numbers(text)?;
        match (self, v.len()) {
            (Self::Translate, 1) => v.push(Q::zero()),
            (Self::Scale, 1) => v.push(v[0].clone()),
            (Self::Rotate, 1) => v.extend([Q::zero(), Q::zero()]),
            (Self::Translate | Self::Scale, 2) | (Self::Rotate, 3) | (Self::Matrix, 6) => (),
            _ => return Err("Invalid transform arity".into()),
        }
        Ok(v)
    }
}
struct Track {
    kind: Kind,
    keys: Vec<(Q, Vec<Q>)>,
    period: Option<Q>,
}
fn get<'a>(node: &'a Node, k: &str) -> &'a str {
    node.attrs.get(k).map_or("", String::as_str)
}
impl Track {
    fn animated(a: &Node) -> Check<Self> {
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
            return Err("Expected a linear repeating animateTransform starting at zero".into());
        }
        let kind = Kind::parse(get(a, "type"))?;
        if kind == Kind::Matrix {
            return Err("Unsupported animateTransform type".into());
        }
        let period = super::artifact::duration(a)?;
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
        let keys = times
            .into_iter()
            .zip(rows)
            .map(|(t, v)| Ok((t, kind.args(v)?)))
            .collect::<Check<_>>()?;
        Ok(Self {
            kind,
            keys,
            period: Some(period),
        })
    }
    // Clip each linear segment to the requested time range and include
    // both one-sided limits at repeat boundaries, without connecting them.
    fn segments(
        &self,
        time: &Range,
        fuel: &mut usize,
        mut visit: impl FnMut(&[Q], &[Q]),
    ) -> Check<()> {
        let Some(d) = &self.period else {
            let v = &self.keys[0].1;
            visit(v, v);
            return Ok(());
        };
        let a = &time.lo / d;
        let b = &time.hi / d;
        let start = &a - a.floor();
        let end = &b - b.floor();
        let mut span = |lo: Q, hi: Q| -> Check<()> {
            let first = self
                .keys
                .partition_point(|(t, _)| *t <= lo)
                .saturating_sub(1)
                .min(self.keys.len() - 2);
            for pair in self.keys[first..].windows(2) {
                let (t0, v0) = &pair[0];
                let (t1, v1) = &pair[1];
                if *t0 > hi {
                    break;
                }
                *fuel = fuel.checked_sub(5).ok_or("Verification budget exceeded")?;
                let row = |t: &Q| {
                    let k = (t - t0) / (t1 - t0);
                    v0.iter()
                        .zip(v1)
                        .map(|(x, y)| x + (y - x) * &k)
                        .collect::<Vec<_>>()
                };
                visit(&row(t0.max(&lo)), &row(t1.min(&hi)));
            }
            Ok(())
        };
        if &b - &a >= Q::one() {
            span(Q::zero(), Q::one())?
        } else if start > end {
            span(start, Q::one())?;
            span(Q::zero(), end)?
        } else {
            span(start, end)?
        }
        Ok(())
    }
    fn at(&self, time: &Range, fuel: &mut usize) -> Check<Vec<Range>> {
        let mut bounds: Option<Vec<Range>> = None;
        self.segments(time, fuel, |a, b| {
            let out = bounds.get_or_insert_with(|| a.iter().cloned().map(Range::point).collect());
            for (r, v) in out.iter_mut().zip(a) {
                include(r, v)
            }
            for (r, v) in out.iter_mut().zip(b) {
                include(r, v)
            }
        })?;
        bounds.ok_or("Empty transform range".into())
    }
    fn apply(&self, [x, y]: Point, time: &Range, fuel: &mut usize) -> Check<Point> {
        let v = self.at(time, fuel)?;
        let (a, b) = (&v[0], &v[1]);
        Ok(match self.kind {
            Kind::Translate => [x.op("+", a)?, y.op("+", b)?],
            Kind::Scale => [x.op("*", a)?, y.op("*", b)?],
            Kind::Matrix => [
                a.op("*", &x)?.op("+", &v[2].op("*", &y)?)?.op("+", &v[4])?,
                b.op("*", &x)?.op("+", &v[3].op("*", &y)?)?.op("+", &v[5])?,
            ],
            Kind::Rotate => {
                let (s, c) = if a.lo == a.hi && (&a.lo / int(90)).is_integer() {
                    let turn = &a.lo - (&a.lo / int(360)).floor() * int(360);
                    if turn.is_zero() {
                        (scalar(0), scalar(1))
                    } else if turn == int(90) {
                        (scalar(1), scalar(0))
                    } else if turn == int(180) {
                        (scalar(0), scalar(-1))
                    } else {
                        (scalar(-1), scalar(0))
                    }
                } else {
                    trajectory::sincos(&a.op("*", &trajectory::pi())?.op("/", &scalar(180))?)?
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
}
fn tracks(n: &Node, root: bool) -> Check<Vec<Track>> {
    if !(if root {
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
    let mut list = vec![];
    let mut s = get(n, "transform").trim();
    while !s.is_empty() {
        let (name, rest) = s.split_once('(').ok_or("Invalid transform")?;
        let (args, tail) = rest.split_once(')').ok_or("Invalid transform")?;
        let kind = Kind::parse(name.trim_end())?;
        list.push(Track {
            kind,
            keys: vec![(Q::zero(), kind.args(args)?)],
            period: None,
        });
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
    for a in &n.children {
        match a.name.as_str() {
            "animateTransform" => {
                if get(a, "additive") != "sum" {
                    list.clear()
                }
                list.push(Track::animated(a)?);
            }
            "animate"
                if matches!(
                    get(a, "attributeName"),
                    "d" | "x"
                        | "y"
                        | "cx"
                        | "cy"
                        | "r"
                        | "fill"
                        | "stroke"
                        | "opacity"
                        | "stroke-dashoffset"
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

struct Element {
    node: Node,
    parent: Option<usize>,
    tracks: OnceCell<Check<Vec<Track>>>,
}
#[derive(Default)]
pub(super) struct Scene {
    elements: Vec<Element>,
    ids: HashMap<String, usize>,
}
impl Scene {
    pub(super) fn read(bytes: &[u8]) -> Check<Self> {
        if bytes.len() > 4 << 20 || bytes.windows(2).any(|p| p == b"<?") {
            return Err("Expected an isolated SVG within the verification budget".into());
        }
        let mut roots = media::read_xml(bytes).map_err(|e| e.message)?;
        if roots.len() != 1 {
            return Err("Expected an isolated SVG".into());
        }
        let mut scene = Self::default();
        let mut stack = vec![(roots.pop().unwrap(), None)];
        let mut seen = std::collections::HashSet::new();
        while let Some((mut n, parent)) = stack.pop() {
            if !n.is_element() {
                continue;
            }
            if n.name.contains(':')
                || n.namespace != crate::svg::SVG
                || matches!(
                    n.name.as_str(),
                    "script" | "style" | "foreignObject" | "animateColor"
                )
                || n.attrs.keys().any(|k| k.starts_with("on") || k == "xml:id")
            {
                return Err("External transforms or styling cannot be verified".into());
            }
            let i = scene.elements.len();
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
            scene.elements.push(Element {
                node: n,
                parent,
                tracks: OnceCell::new(),
            });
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
    pub(super) fn point(&self, id: &str, time: &Range, p: Point, fuel: &mut usize) -> Check<Point> {
        transform(&self.chain(id, time, fuel)?, p, time, fuel)
    }
    pub(super) fn distance(
        &self,
        a: (&str, Point),
        b: (&str, Point),
        time: &Range,
        fuel: &mut usize,
    ) -> Check<Range> {
        let mut left = self.chain(a.0, time, fuel)?;
        let mut right = self.chain(b.0, time, fuel)?;
        // A shared outer isometry cancels under the norm, even when animated.
        while let (Some(x), Some(y)) = (left.last(), right.last()) {
            if !std::ptr::eq(*x, *y) || !matches!(x.kind, Kind::Translate | Kind::Rotate) {
                break;
            }
            left.pop();
            right.pop();
        }
        // Preserve correlation between X and Y for a moving anchor versus
        // a fixed one. Independent coordinate bounds can include the origin
        // even for a segment that never crosses it.
        for (moving, p, fixed, q) in [(&left, &a.1, &right, &b.1), (&right, &b.1, &left, &a.1)] {
            if let [translation] = moving.as_slice() {
                if translation.kind == Kind::Translate && fixed.iter().all(|t| t.period.is_none()) {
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
                            for (_, v) in super::artifact::segment(&offset(start), &offset(end)) {
                                include(bounds.get_or_insert_with(|| Range::point(v.clone())), &v);
                            }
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
    }
}
fn transform(chain: &[&Track], mut p: Point, time: &Range, fuel: &mut usize) -> Check<Point> {
    for track in chain {
        p = track.apply(p, time, fuel)?
    }
    Ok(p)
}
