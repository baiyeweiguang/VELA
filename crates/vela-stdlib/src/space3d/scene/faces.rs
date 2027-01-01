use super::materials::{hex_color, illuminate, opaque, rgb, Material, Rig, Viewer};
use super::*;
use crate::space3d::projection::{add, cross, dot, mul, sub};
pub(super) use crate::space3d::projection::{face_normal, length, unit_normal};
use crate::space3d::projection::{Shape, Strip};

fn intern(c: &mut Collection, color: String) -> usize {
    if let Some(&id) = c.colors.get(&color) {
        return id;
    }
    let id = c.paints.len();
    c.colors.insert(color.clone(), id);
    c.paints.push(color);
    id
}

fn shade(c: &mut Collection, n: V3, fill: &str, at: usize) -> Result<usize> {
    opaque(fill, at)?;
    let Some((axis, ambient)) = c.lighting.simple else {
        return Ok(intern(c, fill.into()));
    };
    let color = rgb(
        fill,
        at,
        "Directional lighting requires a #rgb or #rrggbb fill",
    )?;
    let strength = ambient + (1. - ambient) * dot(n, axis).clamp(0., 1.);
    Ok(intern(c, hex_color(mul(color, strength))))
}

struct Surface {
    simple: Option<Rig>,
    viewer: Viewer,
}

impl Surface {
    fn new<H: Host>(
        vm: &mut H,
        c: &Collection,
        shape: &Shape,
        fill: &str,
        materials: &mut Vec<Material>,
    ) -> Result<Self> {
        let at = shape.at;
        let simple = c.lighting.simple.as_ref().map(Rig::single);
        if let Some(rig) = &c.lighting.rig {
            vm.budget().charge(at, 2 * rig.count, 96 * rig.count)?;
        }
        let rig = simple.as_ref().or(c.lighting.rig.as_ref());
        if materials.is_empty() {
            materials.push(Material::new(fill));
        } else {
            vm.budget()
                .charge(at, materials.len(), 128 * materials.len())?;
        }
        for m in materials.iter_mut() {
            m.prepare(rig.is_some(), at)?;
        }
        let groups = &shape.contours.groups;
        if !groups.is_empty() && materials.len() > 1 {
            vm.budget().charge(at, groups.len(), 8 * groups.len())?;
            if groups.iter().any(|&i| i >= materials.len()) {
                return Err(invalid(at, "Material index in groups is out of range"));
            }
        }
        let mut viewer = Viewer::default();
        if rig.is_some_and(Rig::direct) && materials.iter().any(|m| m.specular != [0.; 3]) {
            vm.budget().charge(at, 8, 64)?;
            let camera = c.scene.camera;
            let ortho = c.scene.lens.ortho;
            let eye = if ortho {
                sub(camera.eye, camera.target)
            } else {
                camera.eye
            };
            viewer = Viewer { eye, ortho };
        }
        Ok(Self { simple, viewer })
    }

    fn color<H: Host>(
        &self,
        vm: &mut H,
        c: &Collection,
        mat: &Material,
        n: V3,
        center: V3,
        at: usize,
    ) -> Result<String> {
        let Some(rig) = self.simple.as_ref().or(c.lighting.rig.as_ref()) else {
            return Ok(mat.unlit());
        };
        vm.budget().charge(at, rig.steps(), 96)?;
        Ok(illuminate(mat, rig, n, center, self.viewer))
    }
}

pub(super) fn paint<H: Host>(
    vm: &mut H,
    c: &mut Collection,
    shape: &mut Shape,
    faces: Vec<Strip>,
    fill: &str,
    mut materials: Vec<Material>,
) -> Result<()> {
    let at = shape.at;
    let oval = shape
        .oval
        .map(|o| unit_normal(at, cross(o.a, o.b)))
        .transpose()?;
    let extended = !materials.is_empty() || c.lighting.rig.is_some();
    let mut surface = None;
    let mut points = Vec::new();
    let mut edges = Vec::new();
    for face in faces {
        let n = if let Some(n) = oval {
            n
        } else {
            vm.budget().charge(at, face.len(), 128)?;
            points.clear();
            points.extend(face.iter().map(|&i| shape.vertices[i]));
            face_normal(&points, &mut edges, at)?
        };
        // Geometry errors on the first face take precedence over a bad fill.
        let mut paint = if fill == "none" {
            None
        } else if extended {
            if surface.is_none() {
                surface = Some(Surface::new(vm, c, shape, fill, &mut materials)?);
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
            let color = surface
                .as_ref()
                .unwrap()
                .color(vm, c, &materials[group], n, center, at)?;
            Some(intern(c, color))
        } else {
            Some(shade(c, n, fill, at)?)
        };
        if shape.contours.textured {
            if let Some(id) = paint {
                vm.budget().charge(at, 1, 8)?;
                // Every UV triangle needs a separate visibility channel.
                paint = Some(c.paints.len());
                c.paints.push(c.paints[id].clone());
            }
        }
        shape.faces.push((face, paint));
    }
    Ok(())
}
