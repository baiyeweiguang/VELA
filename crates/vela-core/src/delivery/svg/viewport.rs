//! Resolve the document's intrinsic canvas once. A device viewport or crop
//! belongs to the later observation and must not change viewBox alignment.
use crate::Node;
use svgtypes::{Length, LengthUnit};
use vela_stdlib::vector::{Error, Result, Transform, IDENTITY};

pub(crate) fn unsupported(at: usize, reason: impl Into<String>) -> Error {
    Error::new("E_UNSUPPORTED", reason, at)
}
pub(crate) fn get<'a>(n: &'a Node, key: &str, default: &'a str) -> &'a str {
    n.attrs.get(key).map_or(default, |v| v.trim())
}
pub(crate) fn numbers(s: &str, at: usize) -> Result<Vec<f64>> {
    svgtypes::NumberListParser::from(s)
        .map(|x| x.map_err(|_| unsupported(at, "Invalid numeric list")))
        .collect()
}
fn extent(root: &Node, key: &str, at: usize) -> Result<Option<f64>> {
    let text = get(root, key, "auto");
    if text == "auto" {
        return Ok(None);
    }
    let invalid = || unsupported(at, format!("Expected a positive absolute SVG {key}"));
    let value = text.parse::<Length>().map_err(|_| invalid())?;
    let pixels = value.number
        * match value.unit {
            LengthUnit::None | LengthUnit::Px => 1.,
            LengthUnit::In => 96.,
            LengthUnit::Cm => 96. / 2.54,
            LengthUnit::Mm => 96. / 25.4,
            LengthUnit::Pt => 96. / 72.,
            LengthUnit::Pc => 16.,
            LengthUnit::Em | LengthUnit::Ex | LengthUnit::Percent => return Err(invalid()),
        };
    if !pixels.is_finite() || pixels <= 0. {
        return Err(invalid());
    }
    Ok(Some(pixels))
}

pub(crate) struct Viewport {
    pub size: [f64; 2],
    pub transform: Transform,
    /// SVG percentages use the current viewBox dimensions in user units.
    /// The root transform applies the intrinsic scale and alignment later.
    pub user_size: [f64; 2],
}

impl Viewport {
    pub fn extent(&self, attribute: &str) -> f64 {
        let [w, h] = self.user_size;
        match attribute {
            "x" | "x1" | "x2" | "cx" | "fx" | "width" | "rx" => w,
            "r" | "stroke-width" | "stroke-dashoffset" => {
                libm::hypot(w, h) / std::f64::consts::SQRT_2
            }
            _ => h,
        }
    }
}

pub(crate) fn viewport(root: &Node, at: usize) -> Result<Viewport> {
    let w = extent(root, "width", at)?;
    let h = extent(root, "height", at)?;
    let Some(view) = root.attrs.get("viewBox") else {
        let size = [w.unwrap_or(300.), h.unwrap_or(150.)];
        return Ok(Viewport {
            size,
            transform: IDENTITY,
            user_size: size,
        });
    };
    let [x, y, vw, vh]: [f64; 4] = numbers(view, at)?
        .try_into()
        .map_err(|_| unsupported(at, "Expected four viewBox coordinates"))?;
    if vw <= 0. || vh <= 0. || ![x, y, vw, vh].iter().all(|v| v.is_finite()) {
        return Err(unsupported(
            at,
            "Expected finite viewBox coordinates and positive dimensions",
        ));
    }
    let size = match (w, h) {
        (Some(w), Some(h)) => [w, h],
        (Some(w), None) => [w, w / vw * vh],
        (None, Some(h)) => [h / vh * vw, h],
        (None, None) => [vw, vh],
    };
    let [width, height] = size;
    let (mut sx, mut sy) = (width / vw, height / vh);
    let mut words = get(root, "preserveAspectRatio", "xMidYMid meet").split_ascii_whitespace();
    let align = match words.next() {
        Some("defer") => words.next(),
        other => other,
    };
    let invalid = || unsupported(at, "Invalid SVG preserveAspectRatio");
    let slice = match (words.next(), words.next()) {
        (None | Some("meet"), None) => false,
        (Some("slice"), None) => true,
        _ => return Err(invalid()),
    };
    let (ax, ay) = match align.ok_or_else(invalid)? {
        "none" => (0., 0.),
        align => {
            let scale = if slice { sx.max(sy) } else { sx.min(sy) };
            (sx, sy) = (scale, scale);
            let offset = |part| match part {
                "Min" => Ok(0.),
                "Mid" => Ok(0.5),
                "Max" => Ok(1.),
                _ => Err(invalid()),
            };
            let (u, v) = align
                .strip_prefix('x')
                .and_then(|s| s.split_once('Y'))
                .ok_or_else(invalid)?;
            (offset(u)?, offset(v)?)
        }
    };
    let tx = (width - vw * sx) * ax - x * sx;
    let ty = (height - vh * sy) * ay - y * sy;
    let transform = [sx, 0., 0., sy, tx, ty];
    if sx <= 0. || sy <= 0. || !transform.iter().chain(&size).all(|v| v.is_finite()) {
        return Err(unsupported(
            at,
            "SVG viewport transform exceeds numeric range",
        ));
    }
    Ok(Viewport {
        size,
        transform,
        user_size: [vw, vh],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dimensions(root: &Node, at: usize) -> Result<([f64; 2], Transform)> {
        viewport(root, at).map(|v| (v.size, v.transform))
    }

    fn svg(attrs: &[(&str, &str)]) -> Node {
        Node {
            name: "svg".into(),
            attrs: attrs.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn intrinsic_dimensions_and_missing_axes() {
        assert_eq!(dimensions(&svg(&[]), 0).unwrap(), ([300., 150.], IDENTITY));
        let mut root = svg(&[("viewBox", "10 -5 50 100")]);
        assert_eq!(
            dimensions(&root, 0).unwrap(),
            ([50., 100.], [1., 0., 0., 1., -10., 5.])
        );
        root.attrs.insert("width".into(), "75px".into());
        assert_eq!(
            dimensions(&root, 0).unwrap(),
            ([75., 150.], [1.5, 0., 0., 1.5, -15., 7.5])
        );
        assert_eq!(
            dimensions(&svg(&[("viewBox", "0 0 1 2"), ("height", "1in")]), 0)
                .unwrap()
                .0,
            [48., 96.]
        );
    }

    #[test]
    fn alignment_with_nonzero_origin_and_overflow() {
        let mut root = svg(&[
            ("viewBox", "10,-5,50,100"),
            ("width", "200"),
            ("height", "200"),
        ]);
        assert_eq!(
            dimensions(&root, 0).unwrap(),
            ([200.; 2], [2., 0., 0., 2., 30., 10.])
        );
        for (align, xf) in [
            ("none", [4., 0., 0., 2., -40., 10.]),
            ("xMaxYMin meet", [2., 0., 0., 2., 80., 10.]),
            ("xMinYMax slice", [4., 0., 0., 4., -40., -180.]),
            ("xMidYMid slice", [4., 0., 0., 4., -40., -80.]),
        ] {
            root.attrs
                .insert("preserveAspectRatio".into(), align.into());
            assert_eq!(dimensions(&root, 0).unwrap().1, xf);
        }
    }

    #[test]
    fn percentage_axes_are_independent_of_letterboxing() {
        let root = svg(&[
            ("viewBox", "12 -7 30 40"),
            ("width", "90"),
            ("height", "100"),
        ]);
        let view = viewport(&root, 0).unwrap();
        assert_eq!(view.extent("x2"), 30.);
        assert_eq!(view.extent("fy"), 40.);
        assert!((view.extent("r") - 50. / std::f64::consts::SQRT_2).abs() < 1e-12);
    }

    #[test]
    fn malformed_or_host_relative_viewport_is_located() {
        for (key, value) in [
            ("viewBox", "0 0 0 1"),
            ("viewBox", "0 0 1 2 3"),
            ("width", "100%"),
            ("height", "-1"),
            ("preserveAspectRatio", "xMidYMid meet extra"),
            ("preserveAspectRatio", "xLowYHigh"),
        ] {
            let root = svg(&[("viewBox", "0 0 50 100"), (key, value)]);
            let err = dimensions(&root, 42).unwrap_err();
            assert_eq!((err.code.as_str(), err.origin), ("E_UNSUPPORTED", 42));
        }
    }
}
