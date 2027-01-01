//! SVG non-scaling strokes are constructed in the outer viewport's user
//! space. Bake the current transforms into the centreline, then cancel the
//! parent transform so the ordinary stroker can keep a constant width.
use super::*;
use std::fmt::Write;

pub(super) fn normalize(root: &mut Element, indices: &[usize], at: usize) -> Result<()> {
    let viewport = crate::scene::viewport::viewport(root, at)?;
    let mut parent = IDENTITY;
    let mut shape = root;
    for (i, &index) in indices.iter().enumerate() {
        parent = compose(parent, transform(get(shape, "transform", ""), at)?);
        if i == 0 {
            parent = compose(parent, viewport.transform);
        } else if shape.local() == "svg" || shape.local() == "defs" {
            return Err(unsupported(
                at,
                "Non-scaling strokes require a direct graphics subtree",
            ));
        }
        shape = &mut shape.children[index];
    }
    let xf = compose(parent, transform(get(shape, "transform", ""), at)?);
    let [a, b, c, d, e, f] = parent;
    let det = a * d - b * c;
    if det == 0. || xf[0] * xf[3] == xf[1] * xf[2] {
        shape.attrs.insert("display".into(), "none".into());
        return Ok(());
    }
    let inverse = [
        d / det,
        -b / det,
        -c / det,
        a / det,
        (c * f - d * e) / det,
        (b * e - a * f) / det,
    ];
    let [a, b, c, d, e, f] = xf;
    let point = |x, y| (a * x + c * y + e, b * x + d * y + f);
    let oval = |x: f64, y: f64, r: f64, s: f64| {
        path(
            &format!(
                "M{} {y} A{r} {s} 0 0 1 {} {y} A{r} {s} 0 0 1 {} {y}Z",
                x - r,
                x + r,
                x - r
            ),
            at,
        )
    };
    use Verb::*;
    let verbs = match geometry(shape, at, &viewport)? {
        Geometry::Path(v) => v,
        Geometry::Rect(x, y, w, h) => Arc::from([
            Move(x, y),
            Line(x + w, y),
            Line(x + w, y + h),
            Line(x, y + h),
            Close,
        ]),
        Geometry::Ellipse(x, y, r, s) => oval(x, y, r, s)?,
        Geometry::Circle(x, y, r) => oval(x, y, r, r)?,
    };
    let mut data = String::new();
    for verb in verbs.iter() {
        verb.visit(|cmd, points| {
            data.push(cmd);
            for &[x, y] in points {
                let (x, y) = point(x, y);
                write!(data, " {x} {y}").unwrap();
            }
        });
    }
    shape.name = "path".into();
    shape.attrs.retain(|key, _| {
        !matches!(
            key.as_str(),
            "x" | "y"
                | "width"
                | "height"
                | "cx"
                | "cy"
                | "r"
                | "rx"
                | "ry"
                | "x1"
                | "x2"
                | "y1"
                | "y2"
                | "points"
        )
    });
    shape.attrs.insert("d".into(), data);
    shape
        .attrs
        .insert("transform".into(), output::matrix(inverse));
    Ok(())
}
