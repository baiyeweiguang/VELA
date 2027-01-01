//! Collect immutable geometry and logical edges in first-appearance order.
use super::*;
use crate::ports::Ports;
use crate::space3d::projection::{mul, norm, Kind, Oval, Polygon, Shape, Strip};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub fn unpack<H: Host>(vm: &mut H, key: &str, value: &mut Value<H::T>, at: usize) -> Result<()> {
    let Value::Typed(a) = value else {
        return Ok(());
    };
    let width = match key {
        "faces" | "vertices" => 3,
        "uv" | "edges" => 2,
        _ => 1,
    };
    let floats = matches!(key, "vertices" | "uv");
    let (kinds, types) = if floats {
        ("fd", "Float32Array or Float64Array")
    } else {
        ("HI", "Uint16Array or Uint32Array")
    };
    if !kinds.contains(a.kind) {
        return Err(invalid(at, format!("Packed mesh {key} requires {types}")));
    }
    if a.len() % width != 0 {
        return Err(invalid(
            at,
            format!("Packed mesh {key} length must be a multiple of {width}"),
        ));
    }
    vm.budget().capacity(a.len(), at, a.len())?;
    if width == 1 {
        return Ok(());
    }
    let count = a.len() / width;
    vm.budget().charge(at, count, 96 * count)?;
    *value = Value::array(
        (0..count)
            .map(|i| {
                Value::array(
                    (0..width)
                        .map(|j| Value::Num(a.get(i * width + j).unwrap()))
                        .collect(),
                )
            })
            .collect(),
    );
    Ok(())
}

fn points<H: Host>(vm: &mut H, value: &Value<H::T>, at: usize) -> Result<Polygon> {
    const EMPTY: &str = "Expected a nonempty sequence of XYZ points";
    const MULTIPLE: &str = "XYZ coordinate count must be a multiple of 3";
    if let Value::Str(s) = value {
        let n = s.chars().count();
        vm.budget().charge(at, n, n * 32)?;
        let fields = split_xyz(s);
        vm.budget().charge(at, fields.len(), fields.len() * 112)?;
        if fields.len() % 3 != 0 {
            return Err(invalid(at, MULTIPLE));
        }
        return fields
            .chunks_exact(3)
            .map(|row| Ok(parse_components(row, at)?))
            .collect();
    }
    let Value::Array(values) = value else {
        return Err(invalid(at, EMPTY));
    };
    let values = values.borrow();
    if values.is_empty() {
        return Err(invalid(at, EMPTY));
    }
    vm.budget().charge(at, values.len(), values.len() * 112)?;
    if !matches!(values[0], Value::Array(_)) {
        if values.len() % 3 != 0 {
            return Err(invalid(at, MULTIPLE));
        }
        return values.chunks_exact(3).map(|row| numbers(row, at)).collect();
    }
    values.iter().map(|row| vector(row, at)).collect()
}

// Standalone document builds still reuse repeated meshes within a space.
// A resident scene uses its shared, bounded ports across revisions instead.
#[derive(Default)]
pub(super) struct Cache(Option<Ports>);

struct Topology {
    faces: Vec<Strip>,
    paths: Vec<Strip>,
    edge_count: usize,
}

impl Topology {
    fn bytes(&self) -> usize {
        self.faces
            .iter()
            .chain(&self.paths)
            .map(|row| size_of::<Strip>() + size_of_val(row.as_slice()))
            .sum()
    }
}

// Only replay an exact numeric snapshot. String conversions and malformed
// rows go through the ordinary validator with the current source location.
fn topology_key<T: Types>(
    n: usize,
    faces: &Value<T>,
    edges: Option<&Value<T>>,
) -> Option<[u8; 32]> {
    let mut h = Sha256::new();
    h.update(b"mesh-topology");
    h.update(n.to_le_bytes());
    h.update([edges.is_some() as u8]);
    for rows in std::iter::once(faces).chain(edges) {
        let Value::Array(list) = rows else {
            return None;
        };
        let list = list.borrow();
        h.update(list.len().to_le_bytes());
        for row in list.iter() {
            let Value::Array(row) = row else { return None };
            let row = row.borrow();
            h.update(row.len().to_le_bytes());
            for v in row.iter() {
                let Value::Num(x) = v else { return None };
                h.update(x.to_le_bytes());
            }
        }
    }
    Some(h.finalize().into())
}

fn world<H: Host>(
    vm: &mut H,
    vertices: &[V3],
    matrix: &Matrix,
    shape: &mut Shape,
    ports: Option<&Ports>,
) -> Result<()> {
    let at = shape.at;
    vm.budget()
        .charge(at, vertices.len(), vertices.len() * 112)?;
    let key = ports.map(|p| (p, projection::vertex_key(b"mesh-world", matrix, vertices)));
    shape.world_key = key.map(|(_, key)| key);
    if let Some(hit) = key.and_then(|(p, k)| p.spatial::<Polygon>(k)) {
        vm.counters().vertex_hits += 1;
        vm.stats().add("space3d_world_hits", 1);
        shape.vertices = hit;
        return Ok(());
    }
    shape.vertices = Arc::new(transform::transform_points(at, matrix, vertices)?);
    if let Some((p, k)) = key {
        vm.stats().add("space3d_world_builds", 1);
        p.put_spatial(
            k,
            shape.vertices.clone(),
            size_of_val(shape.vertices.as_slice()),
        );
    }
    Ok(())
}

fn mesh<H: Host>(
    vm: &mut H,
    shape: &mut Shape,
    values: &[Value<H::T>],
    f: &mut Fields<H::T>,
    matrix: &Matrix,
    cache: &mut Cache,
) -> Result<Vec<Strip>> {
    let at = shape.at;
    let vertices = points(vm, &values[0], at)?;
    let rows = &values[1];
    const EMPTY: &str = "mesh faces must be a nonempty array of vertex index lists";
    let Value::Array(polygons) = rows else {
        return Err(invalid(at, EMPTY));
    };
    let polygons = polygons.borrow();
    if polygons.is_empty() {
        return Err(invalid(at, EMPTY));
    }
    let logical = f.attrs.contains_key("edges");
    let ports = vm.ports().cloned().or_else(|| {
        (!vm.bound()).then(|| cache.0.get_or_insert_with(|| Ports::new(16384)).clone())
    });
    let key = ports
        .as_ref()
        .and_then(|p| topology_key(vertices.len(), rows, f.attrs.get("edges")).map(|k| (p, k)));
    // UV triangulation can replace the authored face lists.
    if !shape.contours.textured {
        shape.topology_key = key.map(|(_, key)| key);
    }
    if let Some(hit) = key.and_then(|(p, k)| p.spatial::<Topology>(k)) {
        vm.counters().topology_hits += 1;
        vm.stats().add("space3d_topology_hits", 1);
        for row in &hit.faces {
            vm.budget().charge(at, row.len(), 224 * row.len())?;
        }
        if logical {
            f.pop("edges");
            vm.budget()
                .charge(at, 2 * hit.edge_count, 160 * hit.edge_count)?;
        }
        world(vm, &vertices, matrix, shape, ports.as_ref())?;
        shape.paths = hit.paths.clone();
        return Ok(hit.faces.clone());
    }
    let mut edge_count = 0;
    let mut edges = HashMap::new();
    let mut seen = vec![0; vertices.len()];
    let mut faces = Vec::new();
    for (i, item) in polygons.iter().enumerate() {
        let malformed = || invalid(at, "Each mesh face needs at least three vertex indices");
        let Value::Array(row) = item else {
            return Err(malformed());
        };
        let row = row.borrow();
        if row.len() < 3 {
            return Err(malformed());
        }
        vm.budget().charge(at, row.len(), 224 * row.len())?;
        let mut face = Vec::with_capacity(row.len());
        let mut duplicate = false;
        for index in row.iter() {
            let v = count(index, 0, vertices.len() - 1, at)?;
            duplicate |= seen[v] == i + 1;
            seen[v] = i + 1;
            face.push(v);
        }
        if duplicate {
            return Err(invalid(at, "A mesh face cannot repeat a vertex index"));
        }
        for j in 0..face.len() {
            let a = face[j];
            let b = face[(j + 1) % face.len()];
            if edges.insert((a.min(b), a.max(b)), false).is_none() && !logical {
                shape.paths.push(vec![a, b]);
            }
        }
        faces.push(face);
    }
    if let Some(edges_value) = f.pop("edges") {
        let Value::Array(selected) = edges_value else {
            return Err(invalid(at, "mesh edges must be an array of index pairs"));
        };
        let selected = selected.borrow();
        edge_count = selected.len();
        vm.budget()
            .charge(at, 2 * selected.len(), 160 * selected.len())?;
        for pair in selected.iter() {
            let malformed = || invalid(at, "Each mesh edge needs two vertex indices");
            let Value::Array(row) = pair else {
                return Err(malformed());
            };
            let row = row.borrow();
            if row.len() != 2 {
                return Err(malformed());
            }
            let i = count(&row[0], 0, vertices.len() - 1, at)?;
            let j = count(&row[1], 0, vertices.len() - 1, at)?;
            let seen = edges
                .get_mut(&(i.min(j), i.max(j)))
                .ok_or_else(|| invalid(at, "Each mesh edge must belong to a face in faces"))?;
            if !*seen {
                shape.paths.push(vec![i, j]);
                *seen = true;
            }
        }
    }
    world(vm, &vertices, matrix, shape, ports.as_ref())?;
    if let Some((p, k)) = key {
        vm.stats().add("space3d_topology_builds", 1);
        let topology = Topology {
            faces: faces.clone(),
            paths: shape.paths.clone(),
            edge_count,
        };
        let bytes = topology.bytes();
        p.put_spatial(k, Arc::new(topology), bytes);
    }
    Ok(faces)
}

pub(super) fn geometry<H: Host>(
    vm: &mut H,
    shape: &mut Shape,
    values: &[Value<H::T>],
    f: &mut Fields<H::T>,
    matrix: &Matrix,
    cache: &mut Cache,
) -> Result<Vec<Strip>> {
    if shape.kind == Kind::Mesh {
        return mesh(vm, shape, values, f, matrix, cache);
    }
    let at = f.pos("points", shape.at);
    let vertices = match shape.kind {
        Kind::Mesh => unreachable!(),
        Kind::Polygon | Kind::Polyline => {
            let mut vertices = points(vm, &values[0], at)?;
            if shape.kind == Kind::Polyline {
                if vertices.len() < 2 {
                    return Err(invalid(at, "A polyline needs at least two vertices"));
                }
            } else {
                vertices.dedup();
                if vertices.first() == vertices.last() {
                    vertices.pop();
                }
                if vertices.len() < 3 {
                    return Err(invalid(at, "A face needs at least three vertices"));
                }
            }
            vertices
        }
        Kind::Text | Kind::Point => vec![numbers(values, at)?],
        Kind::Line => vec![numbers(&values[..3], at)?, numbers(&values[3..], at)?],
        Kind::Rect => {
            let [x, y, z, w, h] = numbers(values, at)?;
            if w.min(h) <= 0. {
                return Err(invalid(at, "Rectangle width and height must be positive"));
            }
            vec![[x, y, z], [x + w, y, z], [x + w, y + h, z], [x, y + h, z]]
        }
        Kind::Circle | Kind::Ellipse => {
            let n = f
                .pop("segments")
                .map(|v| count(&v, 3, 4096, f.pos("segments", at)))
                .transpose()?;
            let [x, y, z] = numbers(&values[..3], at)?;
            let rx = scalar(&values[3], at)?;
            let ry = if values.len() == 4 {
                rx
            } else {
                scalar(&values[4], at)?
            };
            if rx.min(ry) <= 0. {
                return Err(invalid(at, "Radius must be positive"));
            }
            if let Some(n) = n {
                vm.budget().charge(at, n, n * 128)?;
                (0..n)
                    .map(|i| {
                        let (s, c) =
                            crate::math::sincos(std::f64::consts::TAU * i as f64 / n as f64);
                        [x + rx * c, y + ry * s, z]
                    })
                    .collect()
            } else {
                let center = transform::transform_point(at, matrix, [x, y, z])?;
                let a = mul(matrix[0], rx);
                let b = mul(matrix[1], ry);
                if !(0..3).all(|i| center[i].abs() + norm(a[i], b[i], 0.) <= 1e24) {
                    return Err(invalid(
                        at,
                        "Transformed coordinates exceed the 3D coordinate range",
                    ));
                }
                shape.oval = Some(Oval { center, a, b });
                vec![]
            }
        }
    };
    if shape.oval.is_none() {
        world(vm, &vertices, matrix, shape, vm.ports().cloned().as_ref())?;
    }
    let n = if shape.oval.is_some() {
        64
    } else {
        vertices.len()
    };
    let mut faces = vec![];
    if n > 1 {
        let mut path: Strip = (0..n).collect();
        if !matches!(shape.kind, Kind::Line | Kind::Polyline) {
            faces.push(path.clone());
            path.push(0);
        }
        shape.paths.push(path);
    }
    Ok(faces)
}
