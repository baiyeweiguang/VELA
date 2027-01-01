use super::*;
use std::f64::consts::{PI, TAU};
fn polyhedron<M: Model, const N: usize>(
    ctx: &mut M,
    points: &[V3],
    polygons: &[[usize; N]],
) -> Result<M::Row, M::Error> {
    ctx.reserve(points.len(), polygons.len())?;
    let vertices = points.iter().copied().map(M::vertex).collect();
    let faces = polygons.iter().map(|face| M::indices(*face)).collect();
    Ok(M::mesh(vertices, faces, None))
}

pub fn revolve<M: Model>(
    ctx: &mut M,
    profile: &[[f64; 2]],
    n: usize,
    closed: bool,
    caps: bool,
) -> Result<M::Row, M::Error> {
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
                M::indices([a[j], a[k], b[k]])
            } else if profile[k][0] == 0. {
                M::indices([a[j], a[k], b[j]])
            } else {
                M::indices([a[j], a[k], b[k], b[j]])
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
                vertices.push(M::vertex([r * c, y, r * s]));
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
        faces.push(M::indices(lower));
    }
    if top {
        upper.reverse();
        faces.push(M::indices(upper));
    }
    Ok(M::mesh(vertices, faces, None))
}

pub fn lathe<M: Model>(
    ctx: &mut M,
    mut profile: Vec<[f64; 2]>,
    n: usize,
) -> Result<M::Row, M::Error> {
    let closed = close_ring(ctx, &mut profile)?;
    let mut prev = profile[profile.len() - 1];
    for (i, &p) in profile.iter().enumerate() {
        if p[0] < 0. {
            return Err(ctx.invalid("lathe radius cannot be negative"));
        }
        if (i != 0 || closed) && (p == prev || (p[0] == 0. && prev[0] == 0.)) {
            return Err(ctx.invalid(
                "Adjacent lathe profile points cannot coincide or both lie on the rotation axis",
            ));
        }
        prev = p;
    }
    revolve(ctx, &profile, n, closed, false)
}

pub fn icosahedron<M: Model>(ctx: &mut M, s: f64) -> Result<M::Row, M::Error> {
    let t = s * ((1. + 5_f64.sqrt()) / 2.);
    polyhedron(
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
    )
}
pub fn cuboid<M: Model>(ctx: &mut M, x: f64, y: f64, z: f64) -> Result<M::Row, M::Error> {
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
pub fn sphere<M: Model>(ctx: &mut M, r: f64, n: usize, m: usize) -> Result<M::Row, M::Error> {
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
pub fn torus<M: Model>(
    ctx: &mut M,
    r: f64,
    tube: f64,
    n: usize,
    m: usize,
) -> Result<M::Row, M::Error> {
    ctx.charge(8 * m, 128 * m)?;
    let mut profile = Vec::with_capacity(m);
    for j in 0..m {
        let (s, c) = sincos(TAU * j as f64 / m as f64);
        profile.push([r + tube * c, tube * s]);
    }
    revolve(ctx, &profile, n, true, false)
}
