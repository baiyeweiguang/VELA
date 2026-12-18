//! Build the incident-face lists in authored edge order, before clipping.
//! Even a face that disappears edge-on can define a fold.
use super::*;
use std::collections::HashMap;
use std::sync::Arc;

struct Side {
    face: usize,
    forward: bool,
}

#[derive(Clone)]
pub(super) struct ContourCache {
    neighbors: Arc<Vec<Vec<Side>>>,
    selected: Vec<u8>,
    normals: Vec<V3>,
    ready: bool,
}

impl ContourCache {
    pub fn prepare(shape: &Shape, budget: &mut Budget) -> Res<Self> {
        let n = shape.paths.len();
        let at = shape.at;
        budget.charge(at, n, n * 144)?;
        let mut neighbors: Vec<Vec<Side>> = (0..n).map(|_| Vec::new()).collect();

        // Static UV charts may split a vertex across texture seams. Restore
        // incidence for classification while keeping the render indices intact.
        let mut vertex_ids = Vec::new();
        if shape.contours.textured && shape.motion.is_none() {
            let count = shape.vertices.len();
            budget.charge(at, count * bit_width(count), count * 112)?;
            let mut positions = HashMap::with_capacity(count);
            vertex_ids.reserve(count);
            for (i, &v) in shape.vertices.iter().enumerate() {
                budget.poll(at)?;
                // The decoder rejects NaNs and signed zero denotes one vertex.
                let key = v.map(|x| if x == 0. { 0 } else { x.to_bits() });
                vertex_ids.push(*positions.entry(key).or_insert(i));
            }
        }
        let id = |i: usize| vertex_ids.get(i).copied().unwrap_or(i);
        let mut edges = HashMap::with_capacity(n);
        for (i, pair) in shape.paths.iter().enumerate() {
            budget.poll(at)?;
            let a = id(pair[0]);
            let b = id(pair[1]);
            edges.entry((a.min(b), a.max(b))).or_insert(i);
        }
        for (f, (face, _)) in shape.faces.iter().enumerate() {
            budget.charge(at, face.len(), face.len() * 32)?;
            for k in 0..face.len() {
                budget.poll(at)?;
                let i = id(face[k]);
                let j = id(face[(k + 1) % face.len()]);
                if let Some(&edge) = edges.get(&(i.min(j), i.max(j))) {
                    neighbors[edge].push(Side {
                        face: f,
                        forward: i < j,
                    });
                }
            }
        }
        let normals = if shape.contours.crease || shape.contours.silhouette {
            let count = shape.faces.len();
            budget.charge(at, count, count * size_of::<V3>())?;
            vec![[0.; 3]; count]
        } else {
            Vec::new()
        };
        Ok(Self {
            neighbors: Arc::new(neighbors),
            selected: vec![0; n],
            normals,
            ready: false,
        })
    }

    fn update_normals(&mut self, shape: &Shape, vertices: &[V3], budget: &mut Budget) -> Res<()> {
        for (normal, (face, _)) in self.normals.iter_mut().zip(&shape.faces) {
            let origin = vertices[face[0]];
            let mut best = [0.; 3];
            let mut length = 0.;
            budget.charge(shape.at, face.len(), 0)?;
            for pair in face[1..].windows(2) {
                budget.poll(shape.at)?;
                let v = cross(
                    sub(vertices[pair[0]], origin),
                    sub(vertices[pair[1]], origin),
                );
                let d = norm(v[0], v[1], v[2]);
                if d > length {
                    best = v;
                    length = d;
                }
            }
            *normal = if length > 1e-30 {
                mul(best, 1. / length)
            } else {
                [0.; 3]
            };
        }
        Ok(())
    }

    fn matches(
        &self,
        shape: &Shape,
        vertices: &[V3],
        view: &View,
        edge: usize,
        budget: &mut Budget,
    ) -> Res<bool> {
        let sides = &self.neighbors[edge];
        let c = &shape.contours;
        if sides.len() < 2 {
            return Ok(sides.len() == 1 && (c.border || c.silhouette));
        }
        let first = sides[0].face;
        if c.material {
            for side in sides {
                budget.poll(shape.at)?;
                let differs = if c.groups.is_empty() {
                    shape.faces[first].1 != shape.faces[side.face].1
                } else {
                    c.groups[first] != c.groups[side.face]
                };
                if differs {
                    return Ok(true);
                }
            }
        }
        // Orient normals with the shared edge. Adjacent faces may have
        // inconsistent winding, including faces on a non-manifold edge.
        if c.silhouette {
            let ray = if view.lens.ortho {
                view.axes[2]
            } else {
                sub(vertices[shape.paths[edge][0]], view.camera.eye)
            };
            let eps = 1e-12 * norm(ray[0], ray[1], ray[2]);
            let (mut left, mut right) = (false, false);
            for side in sides {
                budget.poll(shape.at)?;
                let d = dot(self.normals[side.face], ray) * if side.forward { 1. } else { -1. };
                left |= d < -eps;
                right |= d > eps;
            }
            if left != right {
                return Ok(true);
            }
        }
        if c.crease {
            for (i, a) in sides.iter().enumerate() {
                for b in &sides[i + 1..] {
                    if sides.len() > 2 {
                        budget.charge(shape.at, 1, 0)?;
                    }
                    let cosine = dot(self.normals[a.face], self.normals[b.face])
                        * if a.forward == b.forward { -1. } else { 1. };
                    if cosine < 1. - 1e-12 && cosine <= c.crease_cosine + 1e-12 {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    pub fn select(
        &mut self,
        shape: &Shape,
        vertices: &[V3],
        view: &View,
        budget: &mut Budget,
    ) -> Res<&[u8]> {
        let moving = shape.motion.is_some();
        if self.ready && !shape.contours.silhouette && !(moving && shape.contours.crease) {
            return Ok(&self.selected);
        }
        if !self.ready || moving {
            self.update_normals(shape, vertices, budget)?;
        }
        budget.charge(shape.at, self.selected.len(), 0)?;
        for i in 0..self.selected.len() {
            budget.poll(shape.at)?;
            self.selected[i] = self.matches(shape, vertices, view, i, budget)? as u8;
        }
        self.ready = true;
        Ok(&self.selected)
    }
}

pub(super) fn bit_width(n: usize) -> usize {
    (usize::BITS - n.leading_zeros()) as usize
}
