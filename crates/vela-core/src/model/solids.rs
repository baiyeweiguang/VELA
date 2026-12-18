use super::{close_ring, indices, mesh, missing, read_points, sincos, xyz, Context, V3};
use crate::{Result, Value};
use std::f64::consts::{PI, TAU};

fn polyhedron<const N: usize>(
    ctx: &mut Context<'_>,
    points: &[V3],
    polygons: &[[usize; N]],
) -> Result<Value> {
    ctx.reserve(points.len(), polygons.len())?;
    let vertices = points.iter().copied().map(xyz).collect();
    let faces = polygons.iter().map(|face| indices(face)).collect();
    Ok(mesh(vertices, faces, None))
}

fn revolve(
    ctx: &mut Context<'_>,
    profile: &[[f64; 2]],
    n: usize,
    closed: bool,
    caps: bool,
) -> Result<Value> {
    let m = profile.len();
    let poles = profile.iter().filter(|p| p[0] == 0.).count();
    let strips = if closed { m } else { m - 1 };
    let bottom = caps && profile[0][0] > 0.;
    let top = caps && profile[m - 1][0] > 0.;
    let cap_count = usize::from(bottom) + usize::from(top);
    ctx.reserve((m - poles) * n + poles, strips * n + cap_count)?;
    let extra = m + n * cap_count;
    ctx.charge(extra, 32 * extra)?;

    let mut vertices = Vec::with_capacity((m - poles) * n + poles);
    let mut faces = Vec::with_capacity(strips * n + cap_count);
    let mut lower = Vec::new();
    let mut upper = Vec::new();
    let mut connect = |a: &[usize], b: &[usize]| {
        for j in 0..strips {
            let k = (j + 1) % m;
            let face = if profile[j][0] == 0. {
                indices(&[a[j], a[k], b[k]])
            } else if profile[k][0] == 0. {
                indices(&[a[j], a[k], b[j]])
            } else {
                indices(&[a[j], a[k], b[k], b[j]])
            };
            faces.push(face);
        }
    };

    // Keep only the seam and two working rows. All sectors share each pole.
    let mut first = Vec::new();
    let mut previous = Vec::with_capacity(m);
    let mut row = Vec::with_capacity(m);
    for i in 0..n {
        ctx.charge(1, 0)?;
        let (s, c) = sincos(TAU * i as f64 / n as f64);
        row.clear();
        for (j, &[r, y]) in profile.iter().enumerate() {
            if i != 0 && r == 0. {
                row.push(first[j]);
            } else {
                row.push(vertices.len());
                vertices.push(xyz([r * c, y, r * s]));
            }
        }
        if i == 0 {
            first = row.clone();
        } else {
            connect(&previous, &row);
        }
        if bottom {
            lower.push(row[0]);
        }
        if top {
            upper.push(row[m - 1]);
        }
        std::mem::swap(&mut previous, &mut row);
    }
    connect(&previous, &first);
    if bottom {
        faces.push(indices(&lower));
    }
    if top {
        upper.reverse();
        faces.push(indices(&upper));
    }
    Ok(mesh(vertices, faces, None))
}

fn lathe(ctx: &mut Context<'_>, values: &Value, n: usize) -> Result<Value> {
    let mut profile = read_points::<2>(ctx, values, n)?;
    let closed = close_ring(ctx, &mut profile)?;
    let mut prev = profile[profile.len() - 1];
    for (i, &p) in profile.iter().enumerate() {
        if p[0] < 0. {
            return Err(ctx.error("lathe radius cannot be negative", "E_TYPE"));
        }
        if (i != 0 || closed) && (p == prev || (p[0] == 0. && prev[0] == 0.)) {
            return Err(ctx.error(
                "Adjacent lathe profile points cannot coincide or both lie on the rotation axis",
                "E_TYPE",
            ));
        }
        prev = p;
    }
    revolve(ctx, &profile, n, closed, false)
}

pub(super) fn solid(ctx: &mut Context<'_>, name: &str, args: &[Value]) -> Result<Value> {
    let length = |i, fallback| {
        if missing(args, i) {
            Ok(fallback)
        } else {
            ctx.positive(&args[i])
        }
    };
    let segments = |i, fallback, minimum| {
        if missing(args, i) {
            Ok(fallback)
        } else {
            ctx.segments(&args[i], minimum)
        }
    };
    if name == "lathe" {
        ctx.arity(args, name, 1, 2)?;
        let n = segments(1, 32, 3)?;
        return lathe(ctx, &args[0], n);
    }
    if name == "icosahedron" {
        ctx.arity(args, name, 0, 1)?;
        let s = length(0, 2.)? / 2.;
        let t = s * ((1. + 5_f64.sqrt()) / 2.);
        return polyhedron(
            ctx,
            &[
                [-s, t, 0.],
                [s, t, 0.],
                [-s, -t, 0.],
                [s, -t, 0.],
                [0., -s, t],
                [0., s, t],
                [0., -s, -t],
                [0., s, -t],
                [t, 0., -s],
                [t, 0., s],
                [-t, 0., -s],
                [-t, 0., s],
            ],
            &[
                [0, 11, 5],
                [0, 5, 1],
                [0, 1, 7],
                [0, 7, 10],
                [0, 10, 11],
                [1, 5, 9],
                [5, 11, 4],
                [11, 10, 2],
                [10, 7, 6],
                [7, 1, 8],
                [3, 9, 4],
                [3, 4, 2],
                [3, 2, 6],
                [3, 6, 8],
                [3, 8, 9],
                [4, 9, 5],
                [2, 4, 11],
                [6, 2, 10],
                [8, 6, 7],
                [9, 8, 1],
            ],
        );
    }
    ctx.arity(args, name, 0, if name == "torus" { 4 } else { 3 })?;
    let r = length(0, 1.)?;
    match name {
        "box" => {
            let x = r / 2.;
            let y = length(1, r)? / 2.;
            let z = length(2, r)? / 2.;
            polyhedron(
                ctx,
                &[
                    [-x, -y, -z],
                    [x, -y, -z],
                    [x, y, -z],
                    [-x, y, -z],
                    [-x, -y, z],
                    [x, -y, z],
                    [x, y, z],
                    [-x, y, z],
                ],
                &[
                    [0, 3, 2, 1],
                    [4, 5, 6, 7],
                    [0, 1, 5, 4],
                    [1, 2, 6, 5],
                    [2, 3, 7, 6],
                    [3, 0, 4, 7],
                ],
            )
        }
        "cone" | "cylinder" => {
            let y = length(1, 1.)? / 2.;
            let n = segments(2, 24, 3)?;
            let top = if name == "cone" { 0. } else { r };
            revolve(ctx, &[[r, -y], [top, y]], n, false, true)
        }
        "sphere" => {
            let n = segments(1, 24, 3)?;
            let m = segments(2, 12, 2)?;
            ctx.charge(8 * m, 128 * m)?;
            let mut profile = Vec::with_capacity(m + 1);
            profile.push([0., -r]);
            for j in 1..m {
                let (s, c) = sincos(PI * j as f64 / m as f64 - PI / 2.);
                profile.push([r * c, r * s]);
            }
            profile.push([0., r]);
            revolve(ctx, &profile, n, false, false)
        }
        "torus" => {
            let tube = length(1, 0.25)?;
            let n = segments(2, 36, 3)?;
            let m = segments(3, 16, 3)?;
            if tube >= r {
                return Err(ctx.error(
                    "The torus tube radius must be smaller than the major radius",
                    "E_TYPE",
                ));
            }
            ctx.number(&Value::Num(r + tube))?;
            ctx.charge(8 * m, 128 * m)?;
            let mut profile = Vec::with_capacity(m);
            for j in 0..m {
                let (s, c) = sincos(TAU * j as f64 / m as f64);
                profile.push([r + tube * c, tube * s]);
            }
            revolve(ctx, &profile, n, true, false)
        }
        _ => unreachable!(),
    }
}
