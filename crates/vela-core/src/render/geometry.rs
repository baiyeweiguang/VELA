use super::*;

pub(crate) fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub(crate) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn mul(a: V3, k: f64) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
pub(crate) fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub(crate) fn lerp(a: V3, b: V3, t: f64) -> V3 {
    add(mul(a, 1. - t), mul(b, t))
}

// Both an orientation basis and an affine matrix start with three columns.
pub(crate) fn linear<const N: usize>(m: &[V3; N], p: V3) -> V3 {
    add(add(mul(m[0], p[0]), mul(m[1], p[1])), mul(m[2], p[2]))
}
pub(crate) fn transformed_point(m: &Matrix, p: V3) -> Option<V3> {
    let v = add(linear(m, p), m[3]);
    v.iter().all(|x| x.abs() <= 1e24).then_some(v)
}

pub(crate) fn positive_mod(x: f64, modulus: f64) -> f64 {
    let value = x % modulus;
    if value < 0. {
        value + modulus
    } else if value == 0. {
        0.
    } else {
        value
    }
}

pub(crate) fn normalized(v: V3) -> Option<V3> {
    let scale = v[0].abs().max(v[1].abs()).max(v[2].abs());
    if scale == 0. || !scale.is_finite() {
        return None;
    }
    let scaled = v.map(|x| x / scale);
    let length = norm(scaled[0], scaled[1], scaled[2]);
    Some(scaled.map(|x| x / length))
}

pub(crate) fn unit_direction(v: V3, at: SourceId) -> Res<V3> {
    let length = norm(v[0], v[1], v[2]);
    if length < 1e-30 || !length.is_finite() {
        return Err(Failure::geometry(at, "Degenerate direction vector. Check the view direction, up vector, light direction or face vertices"));
    }
    Ok(mul(v, 1. / length))
}

pub(crate) fn orbit(camera: &Camera, (s, c): Rotation) -> Camera {
    let v = sub(camera.eye, camera.target);
    let axis = camera.up;
    let relative = add(
        add(mul(v, c), mul(cross(axis, v), s)),
        mul(axis, dot(axis, v) * (1. - c)),
    );
    Camera {
        eye: add(camera.target, relative),
        ..*camera
    }
}

fn clip_interval(
    a: V3,
    b: V3,
    planes: &[Plane],
    mut poll: impl FnMut() -> Res<()>,
) -> Res<Option<Interval>> {
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    for &(n, k) in planes {
        poll()?;
        let u = dot(n, a) + k;
        let v = dot(n, b) + k;
        if u < 0. && v < 0. {
            return Ok(None);
        }
        if u < 0. {
            lo = lo.max(u / (u - v));
        }
        if v < 0. {
            hi = hi.min(u / (u - v));
        }
        if lo >= hi {
            return Ok(None);
        }
    }
    Ok(Some((lo, hi)))
}

pub(crate) fn interval(
    a: V3,
    b: V3,
    planes: &[Plane],
    budget: &mut Budget,
    at: SourceId,
) -> Res<Option<Interval>> {
    clip_interval(a, b, planes, || budget.poll(at))
}

pub(crate) fn split(
    points: &[V3],
    distances: &[f64],
    budget: &mut Budget,
    at: SourceId,
) -> Res<(Polygon, Polygon)> {
    if points.is_empty() || distances.len() != points.len() {
        return Err(Failure::internal(at, "invalid polygon split"));
    }
    let mut inside = Vec::with_capacity(points.len());
    let mut outside = Vec::new();
    let mut a = points[points.len() - 1];
    let mut u = distances[points.len() - 1];
    for (&b, &v) in points.iter().zip(distances) {
        budget.poll(at)?;
        if u < 0. && v > 0. || v < 0. && u > 0. {
            // Compute the shared vertex once to avoid cracks.
            let cut = lerp(a, b, u / (u - v));
            inside.push(cut);
            outside.push(cut);
        }
        if v >= 0. {
            inside.push(b);
        }
        if v <= 0. {
            outside.push(b);
        }
        a = b;
        u = v;
    }
    Ok((inside, outside))
}

pub(crate) fn camera_axes(camera: &Camera) -> Res<[V3; 3]> {
    let forward = unit_direction(sub(camera.target, camera.eye), camera.at)?;
    let side = cross(forward, camera.up);
    if norm(side[0], side[1], side[2]) < 1e-12 {
        return Err(Failure::geometry(
            camera.at,
            "Camera up vector cannot be parallel to the view direction",
        ));
    }
    let right = unit_direction(side, camera.at)?;
    Ok([right, cross(right, forward), forward])
}

pub(crate) struct View {
    pub camera: Camera,
    pub lens: Lens,
    pub viewport: Option<Bounds>,
    pub axes: [V3; 3],
    pub planes: Vec<Plane>,
}

impl View {
    pub fn new(camera: Camera, lens: Lens, viewport: Option<Bounds>) -> Res<Self> {
        const X: V3 = [1., 0., 0.];
        const Y: V3 = [0., 1., 0.];
        const Z: V3 = [0., 0., 1.];
        let axes = camera_axes(&camera)?;
        let mut planes = Vec::with_capacity(if viewport.is_some() { 6 } else { 2 });
        planes.push((Z, -camera.near));
        planes.push((mul(Z, -1.), camera.far));
        if let Some([x, y, w, h]) = viewport {
            let mut clip = |axis, margin| {
                planes.push(if lens.ortho {
                    (axis, margin)
                } else {
                    (add(axis, mul(Z, margin)), 0.)
                });
            };
            clip(mul(X, lens.fx), lens.cx - x);
            clip(mul(X, -lens.fx), x + w - lens.cx);
            clip(mul(Y, -lens.fy), lens.cy - y);
            clip(mul(Y, lens.fy), y + h - lens.cy);
        }
        Ok(Self {
            camera,
            lens,
            viewport,
            axes,
            planes,
        })
    }

    pub fn direction(&self, v: V3) -> V3 {
        self.axes.map(|a| dot(a, v))
    }

    pub fn local(&self, p: V3) -> V3 {
        self.direction(sub(p, self.camera.eye))
    }

    pub fn project(&self, [x, y, z]: V3) -> Res<V3> {
        if z <= 0. {
            return Err(Failure::geometry(
                self.camera.at,
                "Insufficient precision at the near clipping plane. Rescale the coordinates",
            ));
        }
        let lens = self.lens;
        let k = if lens.ortho { 1. } else { 1. / z };
        Ok([
            lens.cx + lens.fx * x * k,
            lens.cy - lens.fy * y * k,
            if lens.ortho { -z } else { k },
        ])
    }

    pub fn polygon(&self, mut points: Polygon, budget: &mut Budget, at: SourceId) -> Res<Polygon> {
        // Reuse the input perimeter unless a plane actually cuts it.
        let mut distances = Vec::new();
        for &(n, k) in &self.planes {
            let mut needs_clip = false;
            for &p in &points {
                budget.poll(at)?;
                if dot(n, p) + k < 0. {
                    needs_clip = true;
                    break;
                }
            }
            if !needs_clip {
                continue;
            }
            distances.clear();
            distances.reserve(points.len());
            for &p in &points {
                budget.poll(at)?;
                distances.push(dot(n, p) + k);
            }
            points = split(&points, &distances, budget, at)?.0;
            if points.len() < 3 {
                return Ok(Vec::new());
            }
        }
        for p in &mut points {
            budget.poll(at)?;
            *p = self.project(*p)?;
        }
        Ok(points)
    }

    pub fn segment(&self, a: V3, b: V3) -> Res<Option<(V3, V3)>> {
        let Some((lo, hi)) = clip_interval(a, b, &self.planes, || Ok(()))? else {
            return Ok(None);
        };
        Ok(Some((
            self.project(lerp(a, b, lo))?,
            self.project(lerp(a, b, hi))?,
        )))
    }

    pub fn contains(&self, p: V3) -> bool {
        self.planes.iter().all(|&(n, k)| dot(n, p) + k >= 0.)
    }
}
