//! Intersect receiver polygons with convex shadow volumes. Clipping in
//! world space keeps footprints bounded across a point light's horizon.
use super::{
    paths::{round_decimal, xy},
    *,
};
use crate::path::Verb;
#[derive(Debug, Clone, Copy)]
pub enum ShadowLight {
    Point(V3),
    Direction(V3),
}

use std::collections::{HashMap, HashSet};

// Clip a convex loop with its original winding. Intersect only strict
// crossings so vertices and edges on the clipping plane survive exactly once.
fn clip<T: Copy>(
    poly: &mut Vec<T>,
    scratch: &mut Vec<T>,
    distance: impl Fn(T) -> f64,
    interpolate: impl Fn(T, T, f64) -> T,
) {
    let Some(mut prev) = poly.last().copied() else {
        return;
    };
    let mut dp = distance(prev);
    scratch.clear();
    for &cur in poly.iter() {
        let dc = distance(cur);
        if (dp < 0.0 && dc > 0.0) || (dp > 0.0 && dc < 0.0) {
            scratch.push(interpolate(prev, cur, dp / (dp - dc)));
        }
        if dc >= 0.0 {
            scratch.push(cur);
        }
        prev = cur;
        dp = dc;
    }
    std::mem::swap(poly, scratch);
}

impl ShadowLight {
    fn towards(&self, point: V3) -> V3 {
        match *self {
            Self::Point(position) => sub(position, point),
            Self::Direction(direction) => direction,
        }
    }
}

struct Face {
    index: usize,
    at: usize,
    points: Polygon,
    normal: V3,
}

fn vertices<M: Meter>(vm: &mut M, shape: &Shape) -> Result<std::sync::Arc<Polygon>, M::Error> {
    let points = if let Some(oval) = shape.oval {
        const N: usize = 64;
        vm.charge(shape.at, N, N * 128)?;
        std::sync::Arc::new(
            (0..N)
                .map(|i| {
                    let t = std::f64::consts::TAU * i as f64 / N as f64;
                    let (s, c) = crate::math::sincos(t);
                    add(oval.center, add(mul(oval.a, c), mul(oval.b, s)))
                })
                .collect(),
        )
    } else {
        let n = shape.vertices.len();
        vm.charge(shape.at, n, n * 96)?;
        shape.vertices.clone()
    };
    Ok(points)
}

fn grazing(normal: V3, direction: V3) -> bool {
    let [x, y, z] = direction;
    dot(normal, direction).abs() <= 1e-13 * norm(x, y, z)
}

fn shadow<M: Meter>(
    vm: &mut M,
    receiver: &Face,
    caster: &Face,
    light: &ShadowLight,
    view: &View,
) -> Result<Polygon, M::Error> {
    let origin = caster.points[0];
    let direction = light.towards(origin);
    if grazing(caster.normal, direction)
        || grazing(receiver.normal, light.towards(receiver.points[0]))
    {
        return Ok(Vec::new());
    }
    let side = if dot(caster.normal, direction) < 0.0 {
        -1.0
    } else {
        1.0
    };
    // A convex polygon grows by at most one vertex per cut.
    let cuts = caster.points.len() + 1 + view.planes.len();
    let capacity = receiver.points.len() + cuts;
    vm.charge(receiver.at, cuts * capacity, 128 * capacity)?;

    // Keep the boundary of a cast shadow, but do not shadow a coplanar face.
    let away = mul(caster.normal, -side);
    if !receiver.points.iter().any(|&p| {
        let d = sub(p, origin);
        dot(away, d) > 1e-13 * norm(d[0], d[1], d[2])
    }) {
        return Ok(Vec::new());
    }
    let mut poly = receiver.points.clone();
    let mut scratch = Vec::new();
    clip(&mut poly, &mut scratch, |p| dot(away, sub(p, origin)), lerp);
    if poly.len() < 3 {
        return Ok(Vec::new());
    }
    let mut a = *caster.points.last().unwrap();
    for &b in &caster.points {
        // Each plane contains the edge and the lamp or light direction.
        // Reverse the entire volume for a back-facing caster.
        let inward = mul(cross(light.towards(a), sub(b, a)), side);
        clip(&mut poly, &mut scratch, |p| dot(inward, sub(p, a)), lerp);
        if poly.len() < 3 {
            return Ok(Vec::new());
        }
        a = b;
    }
    for p in &mut poly {
        *p = view.local(*p);
    }
    for &(normal, offset) in &view.planes {
        clip(&mut poly, &mut scratch, |p| dot(normal, p) + offset, lerp);
        if poly.len() < 3 {
            return Ok(Vec::new());
        }
    }
    for p in &mut poly {
        *p = view.project(*p)?;
    }
    Ok(poly)
}

// Give silhouettes a common winding and starting vertex so nonzero fill
// paints overlaps once and coincident contours can be discarded.
fn contour(mut poly: Polygon, digits: i32, at: usize) -> Res<Polygon> {
    for p in &mut poly {
        if !(0..=10).contains(&digits) || !p[0].is_finite() || !p[1].is_finite() {
            return Err(Failure::geometry(
                at,
                "invalid coordinate or decimal precision",
            ));
        }
        *p = [
            round_decimal(p[0], digits),
            round_decimal(p[1], digits),
            0.0,
        ];
    }
    poly.dedup();
    if poly.len() < 3 {
        return Ok(vec![]);
    }
    if poly.first() == poly.last() {
        poly.pop();
    }
    let mut area = 0.0;
    for edge in poly[1..].windows(2) {
        area += cross(sub(edge[0], poly[0]), sub(edge[1], poly[0]))[2];
    }
    if area == 0.0 {
        return Ok(vec![]);
    }
    if area < 0.0 {
        poly.reverse();
    }
    let mut first = 0;
    for i in 1..poly.len() {
        if poly[i] < poly[first] {
            first = i;
        }
    }
    poly.rotate_left(first);
    Ok(poly)
}

#[derive(Default)]
pub struct Shadow {
    pub data: String,
    pub verbs: Vec<Verb>,
}

pub trait Meter {
    type Error: From<Failure>;
    fn charge(&mut self, at: usize, steps: usize, bytes: usize) -> Result<(), Self::Error>;
    fn check_length(&self, at: usize, len: usize) -> Result<(), Self::Error>;
}
pub fn paths<M: Meter>(
    vm: &mut M,
    scene: &Scene,
    styles: impl Iterator<Item = (bool, bool)>,
    lights: &[ShadowLight],
) -> Result<HashMap<usize, Shadow>, M::Error> {
    if lights.is_empty() {
        return Ok(HashMap::new());
    }
    let mut faces = Vec::new();
    let mut receivers = Vec::new();
    let mut casters = Vec::new();
    let mut edges = Vec::new();
    for (index, (shape, (casts, receives))) in scene.shapes.iter().zip(styles).enumerate() {
        if !casts && !receives {
            continue;
        }
        let vertices = vertices(vm, shape)?;
        for (indices, _) in &shape.faces {
            vm.charge(shape.at, 4 * indices.len(), 192 + 96 * indices.len())?;
            let points: Polygon = indices.iter().map(|&i| vertices[i]).collect();
            let normal = face_normal(&points, &mut edges, shape.at)?;
            if casts {
                casters.push(faces.len())
            }
            if receives {
                receivers.push(faces.len())
            }
            faces.push(Face {
                index,
                at: shape.at,
                points,
                normal,
            });
        }
    }
    let view = View::new(scene.camera, scene.lens, scene.viewport)?;
    let mut result = HashMap::new();
    for i in receivers {
        let receiver = &faces[i];
        vm.charge(receiver.at, casters.len() * lights.len(), 0)?;
        let mut seen = HashSet::new();
        let mut path = Shadow::default();
        for &j in &casters {
            let caster = &faces[j];
            if receiver.index == caster.index {
                continue;
            }
            for light in lights {
                let area = shadow(vm, receiver, caster, light, &view)?;
                let piece = contour(area, scene.digits, receiver.at)?;
                if piece.is_empty()
                    || !seen.insert(
                        piece
                            .iter()
                            .map(|p| [p[0], p[1]].map(|x| (x + 0.).to_bits()))
                            .collect::<Vec<_>>(),
                    )
                {
                    continue;
                }
                for (i, p) in piece.into_iter().enumerate() {
                    path.data.push(if i == 0 { 'M' } else { 'L' });
                    path.data.push_str(&xy(p, scene.digits));
                    path.verbs.push(if i == 0 {
                        Verb::Move(p[0], p[1])
                    } else {
                        Verb::Line(p[0], p[1])
                    });
                }
                path.data.push('Z');
                path.verbs.push(Verb::Close);
                vm.check_length(receiver.at, path.data.len())?;
            }
        }
        if !path.verbs.is_empty() {
            vm.charge(receiver.at, 1 + path.data.len() / 64, 4 * path.data.len())?;
            result.insert(receiver.index, path);
        }
    }
    Ok(result)
}
