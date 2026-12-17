use super::{
    add, array, close_ring, cross, dot, first_axis, indices, length, mesh, missing, mul,
    read_points, sincos, sub, transport_axis, twist_axis, xyz, Context, V3,
};
use crate::{Result, Value};
use std::f64::consts::TAU;

enum Split {
    Quad,
    Ac,
    Bd,
}

// Keep planar convex quads. For concave cells only the interior diagonal
// gives aligned normals. Twisted cells use the better aligned pair.
fn diagonal(ctx: &Context<'_>, a: V3, b: V3, c: V3, d: V3) -> Result<Split> {
    let (ab, ac, ad) = (sub(b, a), sub(c, a), sub(d, a));
    let (bc, bd, cd) = (sub(c, b), sub(d, b), sub(d, c));
    let lengths = [ab, bc, cd, ad].map(|v| dot(v, v));
    let shortest = lengths.into_iter().fold(f64::INFINITY, f64::min);
    if shortest < 1e-30 {
        return Err(ctx.error("Adjacent surface vertices coincide", "E_TYPE"));
    }
    let longest = lengths.into_iter().fold(0., f64::max);
    let (abc, acd) = (cross(ab, ac), cross(ac, ad));
    let (abd, bcd) = (cross(ab, ad), cross(bc, bd));
    let along_ac = dot(abc, acd);
    let along_bd = dot(abd, bcd);
    let area2 = [abc, acd, abd, bcd]
        .into_iter()
        .map(|v| dot(v, v))
        .fold(0., f64::max);
    if area2 < 1e-60 {
        return Err(ctx.error("Degenerate surface mesh cell", "E_TYPE"));
    }
    let volume = dot(abc, ad);
    if volume * volume <= 1e-20 * area2 * longest {
        if along_ac.min(along_bd) > 0. {
            return Ok(Split::Quad);
        }
        if along_ac.max(along_bd) <= 0. {
            return Err(ctx.error(
                "Self-intersecting or degenerate surface mesh cell",
                "E_TYPE",
            ));
        }
    }
    Ok(if along_ac >= along_bd {
        Split::Ac
    } else {
        Split::Bd
    })
}

fn grid(
    ctx: &mut Context<'_>,
    points: &[V3],
    cols: usize,
    rows: usize,
    wrap_u: bool,
    wrap_v: bool,
    flip: bool,
) -> Result<Value> {
    let nu = cols - usize::from(!wrap_u);
    let nv = rows - usize::from(!wrap_v);
    let vertices = points.iter().copied().map(xyz).collect();
    let mut faces = Vec::with_capacity(nu * nv);
    let mut count = nu * nv; // reserve() already charged one face per cell.
    for j in 0..nv {
        ctx.charge(1, 0)?;
        let bottom = j * cols;
        let top = (j + 1) % rows * cols;
        for i in 0..nu {
            let k = (i + 1) % cols;
            let (a, mut b, c, mut d) = (bottom + i, bottom + k, top + k, top + i);
            if flip {
                std::mem::swap(&mut b, &mut d);
            }
            let split = diagonal(ctx, points[a], points[b], points[c], points[d])?;
            if matches!(split, Split::Quad) {
                faces.push(indices(&[a, b, c, d]));
            } else {
                count += 1;
                ctx.capacity(count, 0)?;
                ctx.charge(6, 256)?;
                let triangles = if matches!(split, Split::Ac) {
                    [[a, b, c], [a, c, d]]
                } else {
                    [[b, c, d], [b, d, a]]
                };
                for triangle in triangles {
                    faces.push(indices(&triangle));
                }
            }
        }
    }
    if count == nu * nv {
        return Ok(mesh(vertices, faces, None));
    }
    // A split changes the face topology. Preserve the authored grid edges
    // so the SVG renderer never strokes an artificial diagonal.
    let n = nu * rows + nv * cols;
    ctx.capacity(n, 0)?;
    ctx.charge(3 * n, 160 * n)?;
    let mut edges = Vec::with_capacity(n);
    for j in 0..rows {
        for i in 0..cols {
            let start = j * cols + i;
            if i < nu {
                edges.push(indices(&[start, j * cols + (i + 1) % cols]));
            }
            if j < nv {
                edges.push(indices(&[start, (j + 1) % rows * cols + i]));
            }
        }
    }
    Ok(mesh(vertices, faces, Some(edges)))
}

pub(super) fn loft(ctx: &mut Context<'_>, args: &[Value]) -> Result<Value> {
    ctx.arity(args, "loft", 1, 1)?;
    let invalid = || ctx.error("loft requires at least two cross-section rings", "E_TYPE");
    let rings = array(&args[0])
        .filter(|r| r.len() >= 2)
        .ok_or_else(invalid)?;
    let rows = rings.len();
    let cols = array(&rings[0]).ok_or_else(invalid)?.len();
    ctx.charge(rows, 0)?;
    for ring in rings.iter() {
        if cols < 3 || !array(ring).is_some_and(|r| r.len() == cols) {
            return Err(ctx.error(
                "All loft rings must have the same vertex count and at least three vertices each",
                "E_TYPE",
            ));
        }
    }
    ctx.reserve(cols * rows, cols * (rows - 1))?;
    let mut points = Vec::with_capacity(cols * rows);
    for ring in rings.iter() {
        for p in array(ring).expect("validated ring").iter() {
            points.push(ctx.point(p)?);
        }
    }
    grid(ctx, &points, cols, rows, true, false, true)
}

pub(super) fn surface(ctx: &mut Context<'_>, args: &[Value]) -> Result<Value> {
    ctx.arity(args, "surface", 3, 4)?;
    let callback = &args[0];
    if !callback.callable() {
        return Err(ctx.error("Expected a compile-time function as the callback", "E_TYPE"));
    }
    let (mut u, mut v) = (false, false);
    if !missing(args, 3) {
        let invalid = || {
            ctx.error(
                "surface accepts only the boolean options closedU and closedV",
                "E_TYPE",
            )
        };
        let Value::Object(options) = &args[3] else {
            return Err(invalid());
        };
        let options = options.borrow();
        if options.len() > 2 {
            return Err(invalid());
        }
        for (key, value) in options.iter() {
            match (key.as_str(), value) {
                ("closedU", Value::Bool(flag)) => u = *flag,
                ("closedV", Value::Bool(flag)) => v = *flag,
                _ => return Err(invalid()),
            }
        }
    }
    let nu = ctx.segments(&args[1], if u { 3 } else { 1 })?;
    let nv = ctx.segments(&args[2], if v { 3 } else { 1 })?;
    let cols = nu + usize::from(!u);
    let rows = nv + usize::from(!v);
    ctx.reserve(cols * rows, nu * nv)?;
    let mut points = Vec::with_capacity(cols * rows);
    for j in 0..rows {
        for i in 0..cols {
            let uv = vec![
                Value::Num(i as f64 / nu as f64),
                Value::Num(j as f64 / nv as f64),
            ];
            let point = ctx.vm.call(callback.clone(), uv, ctx.at)?;
            // The callback may reuse a mutable array on the next invocation.
            points.push(ctx.point(&point)?);
        }
    }
    grid(ctx, &points, cols, rows, u, v, false)
}
// Store the low parts of the sum to preserve winding under cancellation.
// This also keeps the closed loop length independent of host precision.
#[derive(Default)]
struct Sum {
    parts: Vec<f64>,
}

impl Sum {
    fn push(&mut self, mut x: f64) {
        let mut used = 0;
        for i in 0..self.parts.len() {
            let mut y = self.parts[i];
            if x.abs() < y.abs() {
                std::mem::swap(&mut x, &mut y);
            }
            let s = x + y;
            let tail = y - (s - x);
            if tail != 0. {
                self.parts[used] = tail;
                used += 1;
            }
            x = s;
        }
        self.parts.truncate(used);
        if x != 0. {
            self.parts.push(x);
        }
    }

    fn value(&self) -> f64 {
        let mut high = 0.;
        for (i, &x) in self.parts.iter().enumerate().rev() {
            let sum = high + x;
            let residual = x - (sum - high);
            high = sum;
            if residual == 0. {
                continue;
            }
            // At a halfway tie the sign of the remaining tail decides rounding.
            if i != 0 && residual.is_sign_negative() == self.parts[i - 1].is_sign_negative() {
                let step = residual * 2.;
                let next = high + step;
                if next - high == step {
                    high = next;
                }
            }
            break;
        }
        high
    }
}

// Transport the profile axes along the path and distribute residual
// twist over its length so the final closed ring joins without a seam.
fn sweep_points(
    ctx: &Context<'_>,
    path: &[V3],
    closed: bool,
    profile: &[[f64; 2]],
) -> Result<Vec<V3>> {
    let n = path.len();
    let count = n - usize::from(!closed);
    let mut dirs = Vec::with_capacity(count);
    let mut lengths = Vec::with_capacity(count);
    let mut total = Sum::default();
    for i in 0..count {
        let part = sub(path[(i + 1) % n], path[i]);
        let len = length(part);
        if len < 1e-15 {
            return Err(ctx.error("Adjacent sweep path points cannot coincide", "E_TYPE"));
        }
        lengths.push(len);
        dirs.push(mul(part, 1. / len));
        if closed {
            total.push(len);
        }
    }
    let mut tangents = Vec::with_capacity(n);
    for i in 0..n {
        if !closed && (i == 0 || i + 1 == n) {
            tangents.push(if i == 0 { dirs[0] } else { dirs[count - 1] });
        } else {
            let t = add(dirs[(i + n - 1) % n], dirs[i]);
            if length(t) < 1e-12 {
                return Err(ctx.error("The sweep path cannot double back on itself", "E_TYPE"));
            }
            tangents.push(ctx.unit(t)?);
        }
    }
    let first = tangents[0];
    let mut axes = Vec::with_capacity(n);
    axes.push(first_axis(ctx, first)?);
    for i in 1..n {
        axes.push(transport_axis(
            ctx,
            axes[i - 1],
            tangents[i - 1],
            tangents[i],
        )?);
    }
    let mut twist = 0.;
    if closed {
        let end = transport_axis(ctx, axes[n - 1], tangents[n - 1], first)?;
        twist = dot(first, cross(end, axes[0])).atan2(dot(end, axes[0])) / total.value();
    }
    let mut distance = 0.;
    let mut points = Vec::with_capacity(n * profile.len());
    for i in 0..n {
        if i != 0 {
            distance += lengths[i - 1];
        }
        let x = twist_axis(axes[i], tangents[i], twist * distance);
        let y = cross(tangents[i], x);
        for &[u, v] in profile {
            let point = add(path[i], add(mul(x, u), mul(y, v)));
            if !point.iter().all(|p| p.abs() <= 1e24) {
                return Err(ctx.error(
                    "3D parameters must be finite numbers with absolute value at most 1e24",
                    "E_TYPE",
                ));
            }
            points.push(point);
        }
    }
    Ok(points)
}

pub(super) fn sweep(ctx: &mut Context<'_>, args: &[Value]) -> Result<Value> {
    ctx.arity(args, "sweep", 2, 3)?;
    let raw_path = &args[1];
    let mut path = if let Value::Curve(curve) = raw_path {
        curve.spaced(ctx, 64)?
    } else {
        read_points::<3>(ctx, raw_path, 0)?
    };
    let closed = close_ring(ctx, &mut path)?;
    let raw = &args[0];
    let mut flip = false;
    let profile = if matches!(raw, Value::Array(_)) {
        if args.len() != 2 {
            return Err(ctx.error(
                "sweep accepts a segment count only with a circular tube radius",
                "E_TYPE",
            ));
        }
        let mut profile = read_points::<2>(ctx, raw, 0)?;
        close_ring(ctx, &mut profile)?;
        let [x0, y0] = profile[0];
        let mut prev = profile[profile.len() - 1];
        let mut area = Sum::default();
        for &[x, y] in &profile {
            area.push((y - y0) * (prev[0] - x0) - (x - x0) * (prev[1] - y0));
            prev = [x, y];
        }
        let winding = area.value();
        if profile.len() < 3 || winding == 0. {
            return Err(ctx.error(
                "A sweep profile needs at least three points and nonzero area",
                "E_TYPE",
            ));
        }
        flip = winding < 0.;
        profile
    } else {
        let radius = ctx.positive(raw)?;
        let n = if missing(args, 2) {
            16
        } else {
            ctx.segments(&args[2], 3)?
        };
        ctx.charge(4 * n, 128 * n)?;
        (0..n)
            .map(|i| {
                let (s, c) = sincos(TAU * i as f64 / n as f64);
                [radius * c, radius * s]
            })
            .collect()
    };
    let cols = profile.len();
    let rows = path.len();
    ctx.reserve(cols * rows, cols * (rows - usize::from(!closed)))?;
    ctx.charge(32 * rows, 640 * rows)?;
    let points = sweep_points(ctx, &path, closed, &profile)?;
    grid(ctx, &points, cols, rows, true, closed, flip)
}
