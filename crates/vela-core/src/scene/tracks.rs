//! Freeze animation rows once. Random frame access interpolates numeric
//! operands, including path control points, without creating markup.
use super::{
    lower::{get, numbers, path, unsupported},
    *,
};

mod smil;
use num_rational::BigRational as Q;
use num_traits::{ToPrimitive, Zero};
use vela_stdlib::motion::{ease, lerp};

enum Rows {
    Set(String, String),
    Discrete(String, Vec<String>),
    Motion(Box<smil::Motion>),
    Points(Vec<Arc<[Verb]>>),
    Colors(String, Vec<Color>),
    Numeric(String, Vec<Vec<f64>>),
}
enum Sample<'a> {
    Attribute(&'a str, &'a str),
    Transform(String),
    Path(Arc<[Verb]>),
    Color(&'a str, Color),
    Numeric(&'a str, Vec<f64>),
}
pub(super) struct Track {
    pub child: usize,
    rows: Rows,
    begin: Q,
    dur: Q,
    repeat: Option<Q>,
    freeze: bool,
    sum: bool,
    discrete: bool,
    times: Vec<f64>,
    splines: Vec<[f64; 4]>,
}
fn mix(a: &Verb, b: &Verb, t: f64, at: usize) -> Result<Verb> {
    use Verb::*;
    let m = |x, y| lerp(x, y, t);
    Ok(match (*a, *b) {
        (Move(x, y), Move(u, v)) => Move(m(x, u), m(y, v)),
        (Line(x, y), Line(u, v)) => Line(m(x, u), m(y, v)),
        (Quad(x, y, a, b), Quad(u, v, c, d)) => Quad(m(x, u), m(y, v), m(a, c), m(b, d)),
        (Cubic(x, y, a, b, e, f), Cubic(u, v, c, d, g, h)) => {
            Cubic(m(x, u), m(y, v), m(a, c), m(b, d), m(e, g), m(f, h))
        }
        (Close, Close) => Close,
        _ => return Err(unsupported(at, "Path keyframes have different topology")),
    })
}
impl Track {
    pub(super) fn new(n: &crate::Node, at: usize, child: usize) -> Result<Self> {
        let begin = crate::svg::clock_seconds(get(n, "begin", "0"), true)
            .filter(|t| t.is_finite())
            .ok_or_else(|| unsupported(at, "Expected a fixed animation begin time"))?;
        Self::build(n, at, child, begin, None)
    }

    pub(super) fn is_motion(&self) -> bool {
        matches!(self.rows, Rows::Motion(_))
    }

    fn build(
        n: &crate::Node,
        at: usize,
        child: usize,
        begin: f64,
        effect: Option<Rows>,
    ) -> Result<Self> {
        let fail = || unsupported(at, "Unsupported animation timing, value shape or target");
        if let Some(key) = n.attrs.keys().find(|k| {
            if n.local() == "animateMotion" && matches!(k.as_str(), "path" | "rotate" | "keyPoints")
            {
                return false;
            }
            !matches!(
                k.as_str(),
                "id" | "type"
                    | "attributeName"
                    | "begin"
                    | "dur"
                    | "repeatCount"
                    | "fill"
                    | "values"
                    | "from"
                    | "to"
                    | "keyTimes"
                    | "keySplines"
                    | "calcMode"
                    | "additive"
            )
        }) {
            return Err(unsupported(
                at,
                format!("Unsupported attribute {key} on <{}>", n.local()),
            ));
        }
        let permanent_set =
            matches!(effect, Some(Rows::Set(_, _))) && get(n, "dur", "indefinite") == "indefinite";
        let dur = if permanent_set {
            1.
        } else {
            crate::svg::clock_seconds(get(n, "dur", ""), false)
                .filter(|t| t.is_finite() && *t > 0.)
                .ok_or_else(fail)?
        };
        let repeat = match if permanent_set {
            "indefinite"
        } else {
            get(n, "repeatCount", "1")
        } {
            "indefinite" => f64::INFINITY,
            s => s
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0. && v.fract() == 0.)
                .ok_or_else(fail)?,
        };
        let values: Vec<_> = if let Some(s) = n.attrs.get("values") {
            s.split(';').map(str::trim).collect()
        } else {
            vec![get(n, "from", ""), get(n, "to", "")]
        };
        let len = match &effect {
            Some(Rows::Motion(m)) => m.fractions.len(),
            Some(Rows::Set(_, _)) => 2,
            _ => values.len(),
        };
        if len < 2 || effect.is_none() && values.contains(&"") {
            return Err(fail());
        }
        let mode = get(n, "calcMode", "linear");
        let discrete = mode == "discrete";
        let times = if let Some(keys) = n.attrs.get("keyTimes") {
            keys.split(';')
                .map(|v| v.trim().parse().map_err(|_| fail()))
                .collect::<Result<Vec<f64>>>()?
        } else {
            (0..len)
                .map(|i| i as f64 / (if discrete { len } else { len - 1 }) as f64)
                .collect()
        };
        if times.len() != len
            || times[0] != 0.
            || !discrete && times[len - 1] != 1.
            || times.iter().any(|t| !(0.0..=1.0).contains(t))
            || times.windows(2).any(|p| p[0] > p[1])
        {
            return Err(fail());
        }
        let mut splines = vec![];
        if mode == "spline" {
            for s in get(n, "keySplines", "").split(';') {
                let v = numbers(s, at)?;
                if v.iter().any(|v| !(0.0..=1.0).contains(v)) {
                    return Err(fail());
                }
                splines.push(v.try_into().map_err(|_| fail())?);
            }
            if splines.len() != len - 1 {
                return Err(fail());
            }
        } else if !(matches!(mode, "linear" | "discrete")
            || mode == "paced" && n.local() == "animateMotion")
        {
            return Err(fail());
        }
        let target = get(n, "attributeName", "");
        let rows = if let Some(effect) = effect {
            effect
        } else if matches!(target, "display" | "visibility") {
            if !discrete {
                return Err(unsupported(
                    at,
                    "Display and visibility require calcMode=discrete",
                ));
            }
            Rows::Discrete(
                target.into(),
                values.into_iter().map(String::from).collect(),
            )
        } else if target == "d" {
            Rows::Points(values.iter().map(|v| path(v, at)).collect::<Result<_>>()?)
        } else if matches!(
            target,
            "fill" | "stroke" | "color" | "stop-color" | "flood-color"
        ) {
            Rows::Colors(
                target.into(),
                values
                    .iter()
                    .map(|v| lower::color(v, 1., at))
                    .collect::<Result<_>>()?,
            )
        } else {
            let kind = if n.local() == "animateTransform" && target == "transform" {
                get(n, "type", "")
            } else {
                target
            };
            let rows = values
                .iter()
                .map(|v| numbers(v, at))
                .collect::<Result<Vec<_>>>()?;
            if rows.iter().any(|v| v.len() != rows[0].len())
                || !matches!(
                    (kind, rows[0].len()),
                    ("translate" | "scale", 1 | 2)
                        | ("rotate", 1 | 3)
                        | (
                            "opacity"
                                | "stroke-width"
                                | "stroke-dashoffset"
                                | "font-size"
                                | "fill-opacity"
                                | "stroke-opacity"
                                | "stop-opacity"
                                | "flood-opacity"
                                | "x1"
                                | "y1"
                                | "x2"
                                | "y2"
                                | "dx"
                                | "dy"
                                | "x"
                                | "y"
                                | "cx"
                                | "cy"
                                | "r"
                                | "width"
                                | "height"
                                | "rx"
                                | "ry",
                            1
                        )
                )
            {
                return Err(unsupported(
                    at,
                    format!("Unsupported native track {target}"),
                ));
            }
            Rows::Numeric(kind.to_owned(), rows)
        };
        let sum = get(n, "additive", "replace") == "sum";
        if sum && target != "transform" {
            return Err(fail());
        }
        Ok(Self {
            child,
            rows,
            begin: crate::time::seconds(begin),
            dur: crate::time::seconds(dur),
            repeat: repeat.is_finite().then(|| crate::time::seconds(repeat)),
            freeze: get(n, "fill", "") == "freeze",
            sum,
            discrete,
            times,
            splines,
        })
    }
    fn sample(&self, time: &Q, at: usize) -> Result<Option<Sample<'_>>> {
        let cycles = (time - &self.begin) / &self.dur;
        let ended = self.repeat.as_ref().is_some_and(|n| &cycles >= n);
        if cycles < Q::zero() || ended && !self.freeze {
            return Ok(None);
        }
        let phase = if ended {
            1.
        } else {
            cycles
                .fract()
                .to_f64()
                .ok_or_else(|| unsupported(at, "Unrepresentable phase"))?
        };
        let i = self
            .times
            .partition_point(|&t| t <= phase)
            .saturating_sub(1);
        let j = (i + 1).min(self.times.len() - 1);
        let mut p = if i == j || self.discrete {
            0.
        } else {
            (phase - self.times[i]) / (self.times[j] - self.times[i])
        };
        if let Some(spline) = self.splines.get(i) {
            p = ease(*spline, p)
        }
        Ok(Some(match &self.rows {
            Rows::Set(key, value) => Sample::Attribute(key, value),
            Rows::Discrete(key, values) => Sample::Attribute(key, &values[i]),
            Rows::Motion(m) => {
                Sample::Transform(m.transform(lerp(m.fractions[i], m.fractions[j], p), at)?)
            }
            Rows::Colors(kind, rows) => {
                let color = vela_stdlib::motion::mix_color(rows[i], rows[j], p);
                Sample::Color(kind, color)
            }
            Rows::Points(rows) => {
                let a = &rows[i];
                let b = &rows[j];
                let values = if p == 0. {
                    a.clone()
                } else {
                    if a.len() != b.len() {
                        return Err(unsupported(at, "Path keyframes have different topology"));
                    }
                    a.iter()
                        .zip(b.iter())
                        .map(|(a, b)| mix(a, b, p, at))
                        .collect::<Result<_>>()?
                };
                Sample::Path(values)
            }
            Rows::Numeric(kind, rows) => {
                let v = rows[i]
                    .iter()
                    .zip(&rows[j])
                    .map(|(&a, &b)| lerp(a, b, p))
                    .collect::<Vec<_>>();
                Sample::Numeric(kind, v)
            }
        }))
    }

    /// Resolve mixed SVG content before style cascading and text shaping.
    /// Both forms of scene storage use the same clock and interpolator.
    pub(super) fn apply_element(&self, node: &mut crate::Node, time: &Q, at: usize) -> Result<()> {
        let Some(sample) = self.sample(time, at)? else {
            return Ok(());
        };
        let (key, value) = match sample {
            Sample::Attribute(key, value) => (key, value.to_owned()),
            Sample::Transform(xf) => (
                "transform",
                format!("{} {xf}", get(node, "transform", ""))
                    .trim_start()
                    .to_owned(),
            ),
            Sample::Path(path) => {
                let mut d = String::new();
                output::path_data(&mut d, &path);
                ("d", d)
            }
            Sample::Color(key, [r, g, b, a]) => (key, format!("#{r:02x}{g:02x}{b:02x}{a:02x}")),
            Sample::Numeric(kind, values) if matches!(kind, "translate" | "rotate" | "scale") => {
                let args = values
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
                let value = format!("{kind}({args})");
                let value = if self.sum {
                    format!("{} {value}", get(node, "transform", ""))
                } else {
                    value
                };
                ("transform", value)
            }
            Sample::Numeric(key, values) => (key, values[0].to_string()),
        };
        node.attrs.insert(key.to_owned(), value);
        Ok(())
    }

    pub(super) fn apply(&self, node: &mut Node, time: &Q) -> Result<()> {
        let at = node.origin;
        let fail = || unsupported(at, "Animation is incompatible with its target");
        let (kind, values) = match self.sample(time, at)? {
            None => return Ok(()),
            Some(Sample::Path(path)) => {
                let NodeKind::Draw { geometry, .. } = &mut node.kind else {
                    return Err(fail());
                };
                if !matches!(**geometry, Geometry::Path(_)) {
                    return Err(fail());
                }
                *geometry = Arc::new(Geometry::Path(path));
                return Ok(());
            }
            Some(Sample::Color(_, _) | Sample::Attribute(_, _) | Sample::Transform(_)) => {
                return Err(fail())
            }
            Some(Sample::Numeric(kind, values)) => (kind, values),
        };
        let x = values[0];
        let xf = match kind {
            "opacity" => {
                node.opacity = x.clamp(0., 1.);
                return Ok(());
            }
            "translate" => [1., 0., 0., 1., x, *values.get(1).unwrap_or(&0.)],
            "scale" => [x, 0., 0., *values.get(1).unwrap_or(&x), 0., 0.],
            "rotate" => {
                let (a, b) = if values.len() == 3 {
                    (values[1], values[2])
                } else {
                    (0., 0.)
                };
                let (s, c) = libm::sincos(x.to_radians());
                [c, s, -s, c, a - c * a + s * b, b - s * a - c * b]
            }
            _ => {
                use Geometry::*;
                let NodeKind::Draw { geometry, .. } = &mut node.kind else {
                    return Err(fail());
                };
                let dest = match (kind, Arc::make_mut(geometry)) {
                    ("x", Rect(k, ..))
                    | ("y", Rect(_, k, ..))
                    | ("width", Rect(_, _, k, _))
                    | ("height", Rect(_, _, _, k))
                    | ("cx", Circle(k, ..))
                    | ("cy", Circle(_, k, _))
                    | ("r", Circle(_, _, k))
                    | ("cx", Ellipse(k, ..))
                    | ("cy", Ellipse(_, k, ..))
                    | ("rx", Ellipse(_, _, k, _))
                    | ("ry", Ellipse(_, _, _, k)) => k,
                    _ => return Err(fail()),
                };
                *dest = x;
                return Ok(());
            }
        };
        node.transform = if self.sum {
            compose(node.transform, xf)
        } else {
            xf
        };
        Ok(())
    }
}
