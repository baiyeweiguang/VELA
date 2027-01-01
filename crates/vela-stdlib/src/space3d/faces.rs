use super::*;
use std::f64::consts::{PI, TAU};

pub fn length([x, y, z]: V3) -> f64 {
    norm(x, y, z)
}

pub fn unit_normal(at: usize, n: V3) -> Res<V3> {
    unit_direction(n, at)
}

/// Choose the strongest corner, retaining the first on ties. A valid planar
/// polygon may have three or more collinear vertices in a row.
pub fn face_normal(points: &[V3], edges: &mut Polygon, at: usize) -> Res<V3> {
    let count = points.len();
    if count < 3 {
        return Err(Failure::geometry(
            at,
            "A face needs at least three vertices",
        ));
    }
    edges.clear();
    let mut size: f64 = 0.0;
    for i in 0..count {
        let edge = sub(points[(i + 1) % count], points[i]);
        let d = length(edge);
        if d < 1e-15 {
            return Err(Failure::geometry(at, "Adjacent face vertices coincide"));
        }
        edges.push(edge);
        size = size.max(d);
    }

    let mut n = [0.0; 3];
    let mut largest = -1.0;
    for i in 0..count {
        let corner = cross(edges[i], edges[(i + 1) % count]);
        let square = dot(corner, corner);
        if square > largest {
            largest = square;
            n = corner;
        }
    }
    let n = unit_normal(at, n)?;
    if count == 3 {
        return Ok(n);
    }

    for &point in points {
        if dot(n, sub(point, points[0])).abs() > size * 1e-8 {
            return Err(Failure::geometry(
                at,
                "Face vertices are not coplanar. Triangulate the face first",
            ));
        }
    }
    let mut turn = 0.0;
    for i in 0..count {
        let a = edges[i];
        let b = edges[(i + 1) % count];
        let angle = dot(n, cross(a, b)).atan2(dot(a, b));
        if angle < -1e-9 || angle.abs() >= PI - 1e-12 {
            return Err(Failure::geometry(
                at,
                "Expected a convex face. Split concave faces into triangles",
            ));
        }
        turn += angle;
    }
    if (turn - TAU).abs() > 1e-6 {
        return Err(Failure::geometry(
            at,
            "Face vertices form a self-intersecting boundary",
        ));
    }
    Ok(n)
}
