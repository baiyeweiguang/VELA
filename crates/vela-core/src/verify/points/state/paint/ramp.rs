//! Corresponding local points sample a static gradient before the element's
//! transform. An interior sample can refute a claim. Only a bound can prove it.
use super::*;
use crate::verify::{artifact::coord, diagnostic::exact};

type XY = [Q; 2];

struct Box2 {
    center: XY,
    radius: XY,
}
impl Box2 {
    fn read(f: &Frame, i: usize) -> Check<Self> {
        let num = |k| f.num(k, i, false)?.singleton().cloned();
        let (center, radius) = match f.node.name.as_str() {
            "rect" => {
                let (w, h) = (num("width")? / int(2), num("height")? / int(2));
                ([num("x")? + &w, num("y")? + &h], [w, h])
            }
            "circle" | "ellipse" => {
                let radius = if f.node.name == "circle" {
                    [num("r")?, num("r")?]
                } else {
                    [num("rx")?, num("ry")?]
                };
                ([num("cx")?, num("cy")?], radius)
            }
            _ => {
                return Err(format!(
                    "Changing {} has no supported gradient correspondence",
                    f.node.name
                ))
            }
        };
        if radius.iter().any(|r| r <= &int(0)) {
            return Err("Degenerate gradient bounds".into());
        }
        Ok(Self { center, radius })
    }
    fn point(&self, u: i32, v: i32) -> XY {
        [
            &self.center[0] + &self.radius[0] * int(u) / int(2),
            &self.center[1] + &self.radius[1] * int(v) / int(2),
        ]
    }
}

fn fraction(s: &str) -> Check<Q> {
    let s = s.trim();
    if let Some(p) = s.strip_suffix('%') {
        Ok(decimal(p)? / int(100))
    } else {
        decimal(s)
    }
}

// Derive an affine parameter in local user space, including the inverse
// gradientTransform. A skewed ramp need not be perpendicular to its axis.
fn projection(ctx: &mut Comparison, attr: impl Fn(&str) -> Option<String>) -> Check<[Q; 3]> {
    let length = |k: &str, default: &str, axis: usize| -> Check<Q> {
        let value = attr(k).unwrap_or_else(|| default.into());
        if !value.ends_with('%') {
            return coord(&value);
        }
        let root = &ctx.scene.elements[0].node;
        let extent = if root.attrs.contains_key("viewBox") {
            let vb = numbers(get(root, "viewBox"))?;
            vb.get(2 + axis).ok_or("Expected SVG viewBox")?.clone()
        } else {
            coord(get(root, ["width", "height"][axis]))?
        };
        Ok(fraction(&value)? * extent)
    };
    let (x, y) = (length("x1", "0", 0)?, length("y1", "0", 1)?);
    let (dx, dy) = (length("x2", "100%", 0)? - &x, length("y2", "0", 1)? - &y);
    let norm = &dx * &dx + &dy * &dy;
    if norm.is_zero() {
        return Ok([int(0), int(0), int(1)]);
    }
    let mut basis = [
        [scalar(0), scalar(0)],
        [scalar(1), scalar(0)],
        [scalar(0), scalar(1)],
    ];
    for t in static_tracks(&attr("gradientTransform").unwrap_or_default())?
        .iter()
        .rev()
    {
        charge(ctx.fuel, 3)?;
        let args = t.keys[0]
            .1
            .iter()
            .cloned()
            .map(Range::point)
            .collect::<Vec<_>>();
        for p in &mut basis {
            *p = t.apply_piece(p, &args)?;
        }
    }
    let [o, a, b] = basis;
    let (ox, oy) = (o[0].singleton()?, o[1].singleton()?);
    let (a, c) = (a[0].singleton()? - ox, a[1].singleton()? - oy);
    let (b, d) = (b[0].singleton()? - ox, b[1].singleton()? - oy);
    let det = (&a * &d - &b * &c) * norm;
    if det.is_zero() {
        return Err("Singular gradient basis".into());
    }
    let px = (&d * &dx - &c * &dy) / &det;
    let py = (&a * &dy - &b * &dx) / &det;
    let k = -(&px * (ox + &a * &x + &b * &y) + &py * (oy + &c * &x + &d * &y));
    Ok([px, py, k])
}

fn sample(stops: &[(Q, Color)], t: &Q) -> Color {
    let i = stops.partition_point(|(offset, _)| offset <= t);
    if i == 0 {
        return stops[0].1.clone();
    }
    let (x, a) = &stops[i - 1];
    let Some((y, b)) = stops.get(i) else {
        return a.clone();
    };
    let u = (t - x) / (y - x);
    std::array::from_fn(|k| &a[k] + &u * (&b[k] - &a[k]))
}

pub(super) fn compare(
    ctx: &mut Comparison,
    frame: &Frame,
    chain: &Chain,
    gradient: &gradient::Gradient,
    key: &str,
    alpha: &Q,
) -> Check<()> {
    let definitions = gradient
        .chain
        .iter()
        .map(|&i| &ctx.scene.elements[i])
        .collect::<Vec<_>>();
    let attr = |k: &str| {
        definitions
            .iter()
            .find_map(|e| e.node.attrs.get(k))
            .cloned()
    };
    let [l, r] = [Box2::read(frame, 0)?, Box2::read(frame, 1)?];
    let simple = frame.node.name != "rect" || !(frame.has("rx") || frame.has("ry"));
    if key != "fill" {
        return Err("Changing stroke gradient coordinates".into());
    }
    // Normalized points of these shapes keep their box coordinates.
    if gradient.object_box && simple {
        return Ok(());
    }
    if gradient.object_box
        || definitions[0].node.name != "linearGradient"
        || !matches!(attr("spreadMethod").as_deref(), None | Some("pad"))
    {
        return Err("Cannot bound this gradient's changing local coordinates".into());
    }
    let [x, y, k] = projection(ctx, attr)?;
    let parameter = |p: &XY| &x * &p[0] + &y * &p[1] + &k;
    let shift = (parameter(&l.center) - parameter(&r.center)).abs()
        + (&x * (&l.radius[0] - &r.radius[0])).abs()
        + (&y * (&l.radius[1] - &r.radius[1])).abs();
    if simple && shift.is_zero() {
        return Ok(());
    }
    let source = definitions
        .iter()
        .find(|e| !e.children.is_empty())
        .ok_or("Missing gradient stops")?;
    // The declaration may be inherited from a definition ancestor. Never
    // compare encoded sRGB values as if they were linear-light intensities.
    for definition in &definitions {
        let mut ancestor = Some(*definition);
        while let Some(e) = ancestor {
            charge(ctx.fuel, 1)?;
            if !matches!(get(&e.node, "color-interpolation"), "" | "sRGB")
                || e.node.attrs.contains_key("style")
                || e.node.attrs.contains_key("class")
            {
                return Err(format!(
                    "Cannot establish sRGB interpolation at {}",
                    e.node.name
                ));
            }
            ancestor = e.parent.map(|i| &ctx.scene.elements[i]);
        }
    }
    let mut stops = vec![];
    let mut prev = int(0);
    for &i in &source.children {
        charge(ctx.fuel, 6)?;
        let n = &ctx.scene.elements[i].node;
        if !matches!(get(n, "color-interpolation"), "" | "sRGB") {
            return Err("Expected sRGB gradient stops".into());
        }
        let read =
            |k: &str, default: &str| n.attrs.get(k).cloned().unwrap_or_else(|| default.into());
        let offset = fraction(&read("offset", "0"))?.clamp(prev, int(1));
        let c = color(&read("stop-color", "black"))?;
        if !c[3].is_one() || !fraction(&read("stop-opacity", "1"))?.is_one() {
            return Err("Changing gradient with translucent stops".into());
        }
        prev = offset.clone();
        stops.push((offset, c));
    }
    // Linear interpolation in sRGB. A bound on every segment's slope also
    // bounds the padded ramp. Equal offsets can introduce a discontinuity.
    if simple
        && stops.windows(2).all(|s| {
            let span = &s[1].0 - &s[0].0;
            (0..3).all(|j| {
                (&s[1].1[j] - &s[0].1[j]).abs() * &shift * alpha <= &ctx.color_limit * &span
            })
        })
    {
        return Ok(());
    }
    for (u, v) in [
        (0, 0),
        (-1, 0),
        (1, 0),
        (0, -1),
        (0, 1),
        (-1, -1),
        (1, 1),
        (-1, 1),
        (1, -1),
    ] {
        let local = [l.point(u, v), r.point(u, v)];
        let t = local.each_ref().map(parameter);
        let [a, b] = t.each_ref().map(|p| sample(&stops, p));
        for j in 0..3 {
            let delta = (&a[j] - &b[j]).abs() * alpha;
            if delta <= ctx.color_limit {
                continue;
            }
            let mut points = vec![];
            for (i, p) in local.iter().enumerate() {
                let motion = shape::Motion {
                    position: p.clone().map(Range::point),
                    rate: [scalar(0), scalar(0)],
                };
                points.push(
                    chain
                        .map_point(&motion, i, 0)?
                        .each_ref()
                        .map(crate::verify::diagnostic::compact),
                );
            }
            ctx.fail(key, &delta, &ctx.color_limit.clone(), "channel");
            if let Some(info) = &mut ctx.failure {
                info["channel"] = json!(["r", "g", "b"][j]);
                info["values"] = json!([exact(&(&a[j] * alpha)), exact(&(&b[j] * alpha))]);
                info["gradient_chain"] = json!(definitions
                    .iter()
                    .map(|e| get(&e.node, "id"))
                    .collect::<Vec<_>>());
                info["gradient_parameters"] = json!(t.each_ref().map(exact));
                info["points"] = json!(points);
            }
            return Ok(());
        }
    }
    Err("No violating gradient sample and no uniform colour bound".into())
}
