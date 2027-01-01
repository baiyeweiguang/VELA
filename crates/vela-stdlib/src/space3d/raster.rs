//! Opaque, two-sided triangle pass. Matrices are row-major and multiply
//! column vectors. The camera looks down -Z, NDC depth runs from 0 to 1.
//! Sample pixel centers on a 1/256 device-pixel grid, top-left inclusive.
//! Exact depth ties keep the earlier instance and triangle in source order.
use crate::vector::{CancelToken, Color, Error, Frame, FrameSpec, Result, Stats};
use std::sync::Arc;

pub type Matrix = [[f64; 4]; 4];
pub const IDENTITY: Matrix = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];

#[derive(Clone, Debug)]
pub struct Mesh {
    pub vertices: Arc<[[f64; 3]]>,
    pub triangles: Arc<[[u32; 3]]>,
    /// One broadcast color, or one per triangle.
    pub colors: Arc<[Color]>,
}

#[derive(Clone, Debug)]
pub struct Instance {
    pub mesh: Arc<Mesh>,
    pub model: Matrix,
    pub origin: usize,
}

#[derive(Clone, Debug)]
pub struct MeshPass {
    pub instances: Arc<[Instance]>,
    pub view_projection: Matrix,
}

pub fn perspective(vertical_fov_radians: f64, aspect: f64, near: f64, far: f64) -> Result<Matrix> {
    if !(vertical_fov_radians > 0.
        && vertical_fov_radians < std::f64::consts::PI
        && aspect > 0.
        && near > 0.
        && near < far)
    {
        return Err(Error::new(
            "E_CAMERA",
            "Invalid field of view, aspect or depth range",
            0,
        ));
    }
    let f = 1. / libm::tan(vertical_fov_radians * 0.5);
    let z = -far / (far - near);
    let matrix = [
        [f / aspect, 0., 0., 0.],
        [0., f, 0., 0.],
        [0., 0., z, z * near],
        [0., 0., -1., 0.],
    ];
    if !aspect.is_finite() || !matrix.iter().flatten().all(|v| v.is_finite()) {
        return Err(Error::new(
            "E_CAMERA",
            "Projection exceeds numerical range",
            0,
        ));
    }
    Ok(matrix)
}

type Point = [f64; 4];

fn transform(m: &Matrix, [x, y, z, w]: Point) -> Point {
    m.map(|[a, b, c, d]| a * x + b * y + c * z + d * w)
}

fn distance([x, y, z, w]: Point, plane: usize) -> f64 {
    [w + x, w - x, w + y, w - y, z, w - z][plane]
}

// Clip in homogeneous coordinates, before perspective division. Both
// directions of a shared edge use exactly the same weighted intersection.
fn clip(poly: &mut Vec<Point>, scratch: &mut Vec<Point>) {
    for plane in 0..6 {
        let Some(mut a) = poly.last().copied() else {
            break;
        };
        let mut da = distance(a, plane);
        scratch.clear();
        for &b in poly.iter() {
            let db = distance(b, plane);
            if (da < 0. && db > 0.) || (da > 0. && db < 0.) {
                let sum = da.abs() + db.abs();
                let wa = db.abs() / sum;
                let wb = da.abs() / sum;
                scratch.push(std::array::from_fn(|i| a[i] * wa + b[i] * wb));
            }
            if db >= 0. {
                scratch.push(b);
            }
            da = db;
            a = b;
        }
        std::mem::swap(poly, scratch);
    }
}

const SCALE: i64 = 256;

#[derive(Clone, Copy)]
struct Sample {
    x: i64,
    y: i64,
    z: f64,
}

fn project([x, y, z, w]: Point, [width, height]: [u32; 2]) -> Sample {
    let device =
        |v: f64, n| ((v / w + 1.).clamp(0., 2.) * 0.5 * f64::from(n) * SCALE as f64).round() as i64;
    Sample {
        x: device(x, width),
        y: device(-y, height),
        z: (z / w).clamp(0., 1.),
    }
}

// FrameSpec bounds coordinates by 2^22. Scaling by 2^8 keeps both
// signed cross products and their difference within i64.
fn edge(a: Sample, b: Sample, p: Sample) -> i64 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}
fn inclusive(a: Sample, b: Sample) -> bool {
    b.y < a.y || (b.y == a.y && b.x > a.x)
}

struct Surface {
    region: [u32; 4],
    depth: Vec<f64>,
    rgba: Vec<u8>,
}

impl Surface {
    fn draw(
        &mut self,
        [a, mut b, mut c]: [Sample; 3],
        color: Color,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Result<()> {
        let area = edge(a, b, c);
        if area == 0 {
            return Ok(());
        }
        if area < 0 {
            std::mem::swap(&mut b, &mut c);
        }
        let [x, y, w, h] = self.region;
        let left = x.max((a.x.min(b.x).min(c.x) / SCALE) as u32);
        let top = y.max((a.y.min(b.y).min(c.y) / SCALE) as u32);
        let right = (x + w).min((a.x.max(b.x).max(c.x) / SCALE) as u32 + 1);
        let bottom = (y + h).min((a.y.max(b.y).max(c.y) / SCALE) as u32 + 1);
        if left >= right || top >= bottom {
            return Ok(());
        }
        stats.add("mesh_triangles_drawn", 1);
        let accept = [inclusive(b, c), inclusive(c, a), inclusive(a, b)];
        for row in top..bottom {
            if row % 32 == 0 {
                cancel.check()?;
            }
            for col in left..right {
                let p = Sample {
                    x: col as i64 * SCALE + SCALE / 2,
                    y: row as i64 * SCALE + SCALE / 2,
                    z: 0.,
                };
                let weights = [edge(b, c, p), edge(c, a, p), edge(a, b, p)];
                if (0..3).any(|i| weights[i] < 0 || (weights[i] == 0 && !accept[i])) {
                    continue;
                }
                let depth = a.z
                    + ((b.z - a.z) * weights[1] as f64 + (c.z - a.z) * weights[2] as f64)
                        / area.abs() as f64;
                let i = ((row - y) * w + col - x) as usize;
                if depth < self.depth[i] {
                    self.depth[i] = depth;
                    self.rgba[i * 4..i * 4 + 4].copy_from_slice(&color);
                }
            }
        }
        Ok(())
    }
}

pub fn render(
    pass: &MeshPass,
    spec: &FrameSpec,
    cancel: &CancelToken,
    stats: &mut Stats,
) -> Result<Frame> {
    cancel.check()?;
    let region = spec.region()?;
    let [_, _, w, h] = region;
    let count = (w * h) as usize;
    let peak_vertices = pass
        .instances
        .iter()
        .map(|i| i.mesh.vertices.len())
        .max()
        .unwrap_or(0);
    let budget = 256usize << 20;
    if count
        .saturating_mul(16)
        .saturating_add(peak_vertices.saturating_mul(size_of::<Point>()))
        > budget
    {
        return Err(Error::new(
            "E_MEMORY_BUDGET",
            "Mesh pass exceeds CPU surface budget",
            0,
        ));
    }
    if !pass.view_projection.iter().flatten().all(|x| x.is_finite()) {
        return Err(Error::new(
            "E_CAMERA",
            "Expected a finite projection matrix",
            0,
        ));
    }
    let mut surface = Surface {
        region,
        depth: vec![f64::INFINITY; count],
        rgba: vec![0; count * 4],
    };
    let mut vertices = Vec::with_capacity(peak_vertices);
    let mut poly = Vec::with_capacity(10);
    let mut scratch = Vec::with_capacity(10);
    for instance in pass.instances.iter() {
        cancel.check()?;
        let mesh = &instance.mesh;
        let at = instance.origin;
        if !instance.model.iter().flatten().all(|x| x.is_finite())
            || (mesh.colors.len() != 1 && mesh.colors.len() != mesh.triangles.len())
        {
            return Err(Error::new(
                "E_MESH",
                "Invalid model transform or face color count",
                at,
            ));
        }
        vertices.clear();
        for (i, &[a, b, c]) in mesh.vertices.iter().enumerate() {
            if i % 256 == 0 {
                cancel.check()?;
            }
            let p = transform(
                &pass.view_projection,
                transform(&instance.model, [a, b, c, 1.]),
            );
            if p.iter().any(|x| !x.is_finite() || x.abs() > f64::MAX / 8.) {
                return Err(Error::new(
                    "E_MESH",
                    "Vertex or transform exceeds finite clip range",
                    at,
                ));
            }
            vertices.push(p);
        }
        stats.add("mesh_vertices_projected", vertices.len() as u64);
        for (face, &indices) in mesh.triangles.iter().enumerate() {
            if face % 64 == 0 {
                cancel.check()?;
            }
            if indices.iter().any(|&i| i as usize >= vertices.len()) {
                return Err(Error::new(
                    "E_MESH",
                    format!("Face {face} references an absent vertex"),
                    at,
                ));
            }
            let color = mesh.colors[if mesh.colors.len() == 1 { 0 } else { face }];
            if color[3] != 255 {
                return Err(Error::new(
                    "E_UNSUPPORTED",
                    "Mesh pass requires opaque colors",
                    at,
                ));
            }
            poly.clear();
            poly.extend(indices.map(|i| vertices[i as usize]));
            clip(&mut poly, &mut scratch);
            poly.retain(|p| p[3] > 0.);
            for i in 2..poly.len() {
                let points = [poly[0], poly[i - 1], poly[i]].map(|p| project(p, spec.viewport_px));
                surface.draw(points, color, cancel, stats)?;
            }
        }
    }
    cancel.check()?;
    stats.add("requested_pixels", count as u64);
    stats.add("computed_pixels", count as u64);
    Ok(Frame::from_region(region, surface.rgba))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::space3d::raster as mesh;
    use crate::vector::Time;
    const RED: Color = [255, 0, 0, 255];
    const BLUE: Color = [0, 0, 255, 255];
    const CLEAR: Color = [0; 4];

    fn pixel(frame: &Frame, x: u32, y: u32) -> Color {
        let i = 4 * ((y - frame.origin_px[1]) * frame.size[0] + x - frame.origin_px[0]) as usize;
        frame.pixels[i..i + 4].try_into().unwrap()
    }
    fn compare_crop(frame: &Frame, full: &Frame) {
        for row in 0..frame.size[1] {
            let y = frame.origin_px[1] + row;
            for col in 0..frame.size[0] {
                let x = frame.origin_px[0] + col;
                assert_eq!(pixel(frame, x, y), pixel(full, x, y), "pixel ({x},{y})");
            }
        }
    }

    fn mesh_frame(
        instances: Vec<mesh::Instance>,
        projection: mesh::Matrix,
        roi_px: Option<[u32; 4]>,
    ) -> Result<Frame> {
        let pass = mesh::MeshPass {
            instances: instances.into(),
            view_projection: projection,
        };
        let spec = FrameSpec {
            viewport_px: [32, 32],
            roi_px,
            at: Time::default(),
        };
        mesh::render(&pass, &spec, &CancelToken::default(), &mut Stats::default())
    }

    fn triangle(vertices: [[f64; 3]; 3], color: Color) -> mesh::Instance {
        mesh::Instance {
            mesh: Arc::new(mesh::Mesh {
                vertices: Arc::from(vertices),
                triangles: Arc::from([[0, 1, 2]]),
                colors: Arc::from([color]),
            }),
            model: mesh::IDENTITY,
            origin: 77,
        }
    }

    #[test]
    fn mesh_shared_edge_no_cracks_and_depth_tie() {
        let a = [-1., 1., 0.5];
        let b = [1., 1., 0.5];
        let c = [1., -1., 0.5];
        let d = [-1., -1., 0.5];
        let front = triangle([a, b, c], RED);
        let lower = triangle([a, c, d], BLUE);
        let mut nearer = lower.clone();
        nearer.model[2][3] = -0.25;
        nearer.model[0][3] = 0.5;
        let xy = mesh::IDENTITY;
        let fill = mesh_frame(vec![front.clone(), lower.clone()], xy, None).unwrap();
        let reversed = mesh_frame(vec![lower.clone(), front.clone()], xy, None).unwrap();
        assert_eq!(fill, reversed);
        assert!(fill.pixels.chunks_exact(4).all(|p| p[3] == 255));
        for i in 0..32 {
            assert_eq!(pixel(&fill, i, i), RED);
        }
        let equal = triangle([a, c, b], BLUE);
        let layers = mesh_frame(vec![front, equal, lower, nearer], xy, None).unwrap();
        assert_eq!(pixel(&layers, 30, 2), RED);
        assert_eq!(pixel(&layers, 15, 12), BLUE);
    }

    #[test]
    fn mesh_near_clip_and_perspective_roi() {
        let model = triangle([[-0.5, -0.5, -0.5], [2., -2., -2.], [-2., 2., -2.]], RED);
        let projection = mesh::perspective(std::f64::consts::FRAC_PI_2, 1., 1., 8.).unwrap();
        let full = mesh_frame(vec![model.clone()], projection, None).unwrap();
        assert_eq!(pixel(&full, 1, 30), CLEAR);
        assert_eq!(pixel(&full, 14, 18), RED);
        let part = mesh_frame(vec![model.clone()], projection, Some([5, 10, 24, 18])).unwrap();
        compare_crop(&part, &full);
        let mut shifted = projection;
        shifted[0][3] = 10.;
        let away = mesh_frame(vec![model], shifted, None).unwrap();
        assert!(away.pixels.iter().all(|b| *b == 0));
    }

    #[test]
    fn invalid_mesh_data_is_located() {
        let mut instance = triangle([[0.; 3]; 3], CLEAR);
        let err = mesh_frame(vec![instance.clone()], mesh::IDENTITY, None).unwrap_err();
        assert_eq!((err.code.as_str(), err.origin), ("E_UNSUPPORTED", 77));
        Arc::make_mut(&mut instance.mesh).triangles = Arc::from([[0, 1, 3]]);
        let err = mesh_frame(vec![instance], mesh::IDENTITY, None).unwrap_err();
        assert_eq!((err.code.as_str(), err.origin), ("E_MESH", 77));
    }
}
