//! Convex face validation, normals and paint selection.
use super::*;
use crate::render::{add, cross, dot, mul, norm, sub, unit_direction, Matrix, Polygon, V3};
use std::f64::consts::{PI, TAU};

pub(super) fn length([x, y, z]: V3) -> f64 {
    norm(x, y, z)
}

pub(super) fn unit_normal(at: usize, n: V3) -> Result<V3> {
    unit_direction(n, at).map_err(|e| invalid(at, &e.message))
}

/// Choose the strongest corner, retaining the first on ties. A valid planar
/// polygon may have three or more collinear vertices in a row.
pub(crate) fn face_normal(points: &[V3], edges: &mut Polygon, at: usize) -> Result<V3> {
    let count = points.len();
    if count < 3 {
        return Err(invalid(at, "A face needs at least three vertices"));
    }
    edges.clear();
    let mut size: f64 = 0.0;
    for i in 0..count {
        let edge = sub(points[(i + 1) % count], points[i]);
        let d = length(edge);
        if d < 1e-15 {
            return Err(invalid(at, "Adjacent face vertices coincide"));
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
            return Err(invalid(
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
            return Err(invalid(
                at,
                "Expected a convex face. Split concave faces into triangles",
            ));
        }
        turn += angle;
    }
    if (turn - TAU).abs() > 1e-6 {
        return Err(invalid(
            at,
            "Face vertices form a self-intersecting boundary",
        ));
    }
    Ok(n)
}

use super::materials::{hex_color, illuminate, opaque, rgb, Material, Rig, Viewer};
use crate::render::{linear, Shape, Strip};

fn cofactor(m: &Matrix, n: V3, at: usize) -> Result<V3> {
    let x = mul(cross(m[1], m[2]), n[0]);
    let y = mul(cross(m[2], m[0]), n[1]);
    let z = mul(cross(m[0], m[1]), n[2]);
    unit_normal(at, add(add(x, y), z))
}

fn intern(c: &mut Collection, mut colors: Vec<String>) -> usize {
    if colors.iter().all(|s| s == &colors[0]) {
        colors.truncate(1);
    }
    if let Some(&id) = c.colors.get(&colors) {
        return id;
    }
    let id = c.paints.len();
    c.colors.insert(colors.clone(), id);
    c.paints.push(colors);
    id
}

fn shade(
    vm: &mut Vm,
    c: &mut Collection,
    n: V3,
    fill: &str,
    track: Option<usize>,
    at: usize,
) -> Result<usize> {
    let lights = &c.lighting.simple;
    if lights.is_empty() {
        opaque(fill, at)?;
        return Ok(intern(c, vec![fill.into()]));
    }
    let moving = track.is_some() || lights.len() > 1;
    let key = (
        track,
        n.map(|x| if x == 0. { 0 } else { x.to_bits() }),
        fill.to_owned(),
    );
    let count = if moving {
        if let Some(&id) = c.palette.get(&key) {
            return Ok(id);
        }
        let count = c.clock.as_ref().map_or(1, |clock| clock.samples + 1);
        vm.charge(at, 4 * count, 96 * count)?;
        count
    } else {
        1
    };
    let mut colors = Vec::with_capacity(count);
    let mut channels = None;
    for i in 0..count {
        let mut sample = || -> Result<String> {
            let normal = if let Some(t) = track {
                cofactor(&c.scene.transforms[t][i], n, at)?
            } else {
                n
            };
            let (axis, ambient) = lights[if lights.len() > 1 { i } else { 0 }];
            let color = match channels {
                Some(color) => color,
                None => {
                    opaque(fill, at)?;
                    *channels.insert(rgb(
                        fill,
                        at,
                        "Directional lighting requires a #rgb or #rrggbb fill",
                    )?)
                }
            };
            let strength = ambient + (1. - ambient) * dot(normal, axis).clamp(0., 1.);
            Ok(hex_color(mul(color, strength)))
        };
        colors.push(sample().map_err(|mut e| {
            if moving {
                e.frame = Some(i);
            }
            e
        })?);
    }
    let id = intern(c, colors);
    if moving {
        c.palette.insert(key, id);
    }
    Ok(id)
}

struct Surface {
    simple: Vec<Rig>,
    viewers: Vec<Viewer>,
    steps: usize,
    frames: usize,
    motion: Option<usize>,
}

impl Surface {
    fn new(
        vm: &mut Vm,
        c: &Collection,
        shape: &Shape,
        fill: &str,
        materials: &mut Vec<Material>,
        motion: Option<usize>,
    ) -> Result<Self> {
        let at = shape.at;
        let simple: Vec<_> = c.lighting.simple.iter().map(Rig::single).collect();
        let rigs = if simple.is_empty() {
            &c.lighting.rigs
        } else {
            &simple
        };
        for rig in rigs {
            if !c.lighting.rigs.is_empty() {
                vm.charge(at, 2 * rig.count, 96 * rig.count)?;
            }
        }
        if materials.is_empty() {
            materials.push(Material::new(fill));
        } else {
            vm.charge(at, materials.len(), 128 * materials.len())?;
        }
        for m in materials.iter_mut() {
            m.prepare(!rigs.is_empty(), at)?;
        }
        let groups = &shape.contours.groups;
        if !groups.is_empty() && materials.len() > 1 {
            vm.charge(at, groups.len(), 8 * groups.len())?;
            if groups.iter().any(|&i| i >= materials.len()) {
                return Err(invalid(at, "Material index in groups is out of range"));
            }
        }
        let direct = rigs.iter().any(Rig::direct);
        let glossy = direct && materials.iter().any(|m| m.specular != [0.; 3]);
        let moving_eye = glossy
            && c.clock.as_ref().is_some_and(|clock| {
                !c.scene.cameras.is_empty() || !c.scene.lenses.is_empty() || clock.angle != 0.
            });
        let motion = motion.filter(|_| direct);
        let frames = if rigs.len() > 1 || motion.is_some() || moving_eye {
            c.clock.as_ref().map_or(1, |o| o.samples + 1)
        } else {
            1
        };
        let mut steps = rigs.iter().map(Rig::steps).sum();
        if rigs.len() == 1 {
            steps *= frames;
        }
        let mut viewers = Vec::new();
        if glossy {
            let count = if moving_eye { frames } else { 1 };
            vm.charge(at, 8 * count, 64 * count)?;
            for i in 0..count {
                let (camera, lens) = c.pose(i);
                let eye = if lens.ortho {
                    sub(camera.eye, camera.target)
                } else {
                    camera.eye
                };
                viewers.push(Viewer {
                    eye,
                    ortho: lens.ortho,
                });
            }
        }
        Ok(Self {
            simple,
            viewers,
            steps,
            frames,
            motion,
        })
    }

    fn colors(
        &self,
        vm: &mut Vm,
        c: &Collection,
        mat: &Material,
        n: V3,
        center: V3,
        at: usize,
    ) -> Result<Vec<String>> {
        let rigs = if self.simple.is_empty() {
            &c.lighting.rigs
        } else {
            &self.simple
        };
        if rigs.is_empty() {
            return Ok(vec![mat.unlit()]);
        }
        vm.charge(at, self.steps, 96 * self.frames)?;
        let mut colors = Vec::with_capacity(self.frames);
        for i in 0..self.frames {
            let (normal, point) = if let Some(t) = self.motion {
                let m = &c.scene.transforms[t][i];
                let normal = cofactor(m, n, at).map_err(|mut e| {
                    if self.frames > 1 {
                        e.frame = Some(i);
                    }
                    e
                })?;
                (normal, add(linear(m, center), m[3]))
            } else {
                (n, center)
            };
            let rig = &rigs[if rigs.len() > 1 { i } else { 0 }];
            let viewer = self
                .viewers
                .get(if self.viewers.len() > 1 { i } else { 0 })
                .copied()
                .unwrap_or_default();
            colors.push(illuminate(mat, rig, normal, point, viewer));
        }
        Ok(colors)
    }
}

pub(super) fn paint(
    vm: &mut Vm,
    c: &mut Collection,
    shape: &mut Shape,
    faces: Vec<Strip>,
    fill: &str,
    mut materials: Vec<Material>,
    track: Option<usize>,
) -> Result<()> {
    let at = shape.at;
    let oval = shape
        .oval
        .map(|o| unit_normal(at, cross(o.a, o.b)))
        .transpose()?;
    let extended = !materials.is_empty() || !c.lighting.rigs.is_empty();
    let mut surface = None;
    let mut points = Vec::new();
    let mut edges = Vec::new();
    let mut constants = HashSet::new();
    for face in faces {
        let n = if let Some(n) = oval {
            n
        } else {
            vm.charge(at, face.len(), 128)?;
            points.clear();
            points.extend(face.iter().map(|&i| shape.vertices[i]));
            face_normal(&points, &mut edges, at)?
        };
        // Geometry errors on the first face take precedence over a bad fill.
        let mut paint = if fill == "none" {
            None
        } else if extended {
            if surface.is_none() {
                surface = Some(Surface::new(vm, c, shape, fill, &mut materials, track)?);
            }
            let center = shape.oval.map(|o| o.center).unwrap_or_else(|| {
                mul(
                    points.iter().copied().fold([0.; 3], add),
                    1. / points.len() as f64,
                )
            });
            let group = if materials.len() > 1 {
                shape.contours.groups[shape.faces.len()]
            } else {
                0
            };
            let colors =
                surface
                    .as_ref()
                    .unwrap()
                    .colors(vm, c, &materials[group], n, center, at)?;
            Some(intern(c, colors))
        } else {
            Some(shade(vm, c, n, fill, track, at)?)
        };
        if shape.contours.textured {
            if let Some(id) = paint {
                let mut values = c.paints[id].clone();
                if values.len() == 1 {
                    let count = c.clock.as_ref().map_or(1, |o| o.samples + 1);
                    if constants.insert(id) {
                        vm.charge(at, count, 8 * count)?;
                    }
                    values.resize(count, values[0].clone());
                }
                // Every UV triangle needs a separate visibility channel.
                paint = Some(c.paints.len());
                c.paints.push(values);
            }
        }
        shape.faces.push((face, paint));
    }
    Ok(())
}
