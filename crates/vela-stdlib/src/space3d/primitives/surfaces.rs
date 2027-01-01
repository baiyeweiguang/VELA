use super::*;
use std::f64::consts::TAU;
enum Split {
    Quad,
    Ac,
    Bd,
}

// Keep planar convex quads. For concave cells only the interior diagonal
// gives aligned normals. Twisted cells use the better aligned pair.
fn diagonal<M: Model>(ctx: &M, a: V3, b: V3, c: V3, d: V3) -> Result<Split, M::Error> {
    let (ab, ac, ad) = (sub(b, a), sub(c, a), sub(d, a));
    let (bc, bd, cd) = (sub(c, b), sub(d, b), sub(d, c));
    let lengths = [ab, bc, cd, ad].map(|v| dot(v, v));
    let shortest = lengths.into_iter().fold(f64::INFINITY, f64::min);
    if shortest < 1e-30 {
        return Err(ctx.invalid("Adjacent surface vertices coincide"));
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
        return Err(ctx.invalid("Degenerate surface mesh cell"));
    }
    let volume = dot(abc, ad);
    if volume * volume <= 1e-20 * area2 * longest {
        if along_ac.min(along_bd) > 0. {
            return Ok(Split::Quad);
        }
        if along_ac.max(along_bd) <= 0. {
            return Err(ctx.invalid("Self-intersecting or degenerate surface mesh cell"));
        }
    }
    Ok(if along_ac >= along_bd {
        Split::Ac
    } else {
        Split::Bd
    })
}

pub fn grid<M: Model>(
    ctx: &mut M,
    points: &[V3],
    cols: usize,
    rows: usize,
    wrap_u: bool,
    wrap_v: bool,
    flip: bool,
) -> Result<M::Row, M::Error> {
    let nu = cols - usize::from(!wrap_u);
    let nv = rows - usize::from(!wrap_v);
    let vertices = points.iter().copied().map(M::vertex).collect();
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
                faces.push(M::indices([a, b, c, d]));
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
                    faces.push(M::indices(triangle));
                }
            }
        }
    }
    if count == nu * nv {
        return Ok(M::mesh(vertices, faces, None));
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
                edges.push(M::indices([start, j * cols + (i + 1) % cols]));
            }
            if j < nv {
                edges.push(M::indices([start, (j + 1) % rows * cols + i]));
            }
        }
    }
    Ok(M::mesh(vertices, faces, Some(edges)))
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
fn sweep_points<M: Model>(
    ctx: &M,
    path: &[V3],
    closed: bool,
    profile: &[[f64; 2]],
) -> Result<Vec<V3>, M::Error> {
    let n = path.len();
    let count = n - usize::from(!closed);
    let mut dirs = Vec::with_capacity(count);
    let mut lengths = Vec::with_capacity(count);
    let mut total = Sum::default();
    for i in 0..count {
        let part = sub(path[(i + 1) % n], path[i]);
        let len = length(part);
        if len < 1e-15 {
            return Err(ctx.invalid("Adjacent sweep path points cannot coincide"));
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
                return Err(ctx.invalid("The sweep path cannot double back on itself"));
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
                return Err(ctx.invalid(PARAM_RANGE));
            }
            points.push(point);
        }
    }
    Ok(points)
}

pub fn circle<M: Model>(ctx: &mut M, radius: f64, n: usize) -> Result<Vec<[f64; 2]>, M::Error> {
    ctx.charge(4 * n, 128 * n)?;
    Ok((0..n)
        .map(|i| {
            let (s, c) = sincos(TAU * i as f64 / n as f64);
            [radius * c, radius * s]
        })
        .collect())
}

pub fn sweep<M: Model>(
    ctx: &mut M,
    path: &[V3],
    closed: bool,
    profile: &[[f64; 2]],
    circular: bool,
) -> Result<M::Row, M::Error> {
    let mut flip = false;
    if !circular {
        let [x0, y0] = profile[0];
        let mut prev = profile[profile.len() - 1];
        let mut area = Sum::default();
        for &[x, y] in profile {
            area.push((y - y0) * (prev[0] - x0) - (x - x0) * (prev[1] - y0));
            prev = [x, y];
        }
        let winding = area.value();
        if profile.len() < 3 || winding == 0. {
            return Err(ctx.invalid("A sweep profile needs at least three points and nonzero area"));
        }
        flip = winding < 0.;
    }
    let cols = profile.len();
    let rows = path.len();
    ctx.reserve(cols * rows, cols * (rows - usize::from(!closed)))?;
    ctx.charge(32 * rows, 640 * rows)?;
    let points = sweep_points(ctx, path, closed, profile)?;
    grid(ctx, &points, cols, rows, true, closed, flip)
}
