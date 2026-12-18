//! Collect immutable geometry and logical edges in first-appearance order.
use super::*;
use crate::render::{mul, norm, Kind, Oval, Polygon, Shape, Strip};
use std::collections::VecDeque;

pub(crate) fn unpack(vm: &mut Vm, key: &str, value: &mut Value, at: usize) -> Result<()> {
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
    vm.capacity(a.len(), at, a.len())?;
    if width == 1 {
        return Ok(());
    }
    let count = a.len() / width;
    vm.charge(at, count, 96 * count)?;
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

fn points(vm: &mut Vm, value: &Value, at: usize) -> Result<Polygon> {
    const EMPTY: &str = "Expected a nonempty sequence of XYZ points";
    const MULTIPLE: &str = "XYZ coordinate count must be a multiple of 3";
    if let Value::Str(s) = value {
        let n = s.chars().count();
        vm.charge(at, n, n * 32)?;
        let fields = split_xyz(s);
        vm.charge(at, fields.len(), fields.len() * 112)?;
        if fields.len() % 3 != 0 {
            return Err(invalid(at, MULTIPLE));
        }
        return fields
            .chunks_exact(3)
            .map(|row| parse_components(row, at))
            .collect();
    }
    let Value::Array(values) = value else {
        return Err(invalid(at, EMPTY));
    };
    let values = values.borrow();
    if values.is_empty() {
        return Err(invalid(at, EMPTY));
    }
    vm.charge(at, values.len(), values.len() * 112)?;
    if !matches!(values[0], Value::Array(_)) {
        if values.len() % 3 != 0 {
            return Err(invalid(at, MULTIPLE));
        }
        return values.chunks_exact(3).map(|row| numbers(row, at)).collect();
    }
    values.iter().map(|row| vector(row, at)).collect()
}

#[derive(Default)]
pub(super) struct Cache {
    entries: VecDeque<Instance>,
}

struct Instance {
    local: Polygon,
    matrix: Matrix,
    world: Polygon,
    faces: Vec<Strip>,
    paths: Vec<Strip>,
    logical: bool,
}

fn same_rows(value: &Value, rows: &[Strip]) -> bool {
    let Value::Array(data) = value else {
        return false;
    };
    let data = data.borrow();
    rows.len() == data.len()
        && rows.iter().zip(data.iter()).all(|(row, input)| {
            let Value::Array(list) = input else {
                return false;
            };
            let list = list.borrow();
            list.len() == row.len()
                && list
                    .iter()
                    .zip(row)
                    .all(|(x, &y)| x.as_num() == Some(y as f64))
        })
}

fn transformed(vm: &mut Vm, vertices: &[V3], matrix: &Matrix, at: usize) -> Result<Polygon> {
    vm.charge(at, vertices.len(), vertices.len() * 112)?;
    vertices
        .iter()
        .map(|&p| transform::transform_point(at, matrix, p))
        .collect()
}

fn mesh(
    vm: &mut Vm,
    shape: &mut Shape,
    values: &[Value],
    f: &mut Fields,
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
    // VELA arrays may have changed since the previous call. Compare their
    // numeric contents to the frozen snapshots before replaying the charges.
    if let Some(hit) = cache.entries.iter_mut().find(|entry| {
        entry.local.len() == vertices.len()
            && logical == entry.logical
            && same_rows(rows, &entry.faces)
            && (!logical || same_rows(&f.attrs["edges"], &entry.paths))
    }) {
        vm.render_stats.topology_hits += 1;
        for face in &hit.faces {
            vm.charge(at, face.len(), 224 * face.len())?;
        }
        if logical {
            f.pop("edges");
            vm.charge(at, 2 * hit.paths.len(), 160 * hit.paths.len())?;
        }
        if vertices == hit.local && *matrix == hit.matrix {
            vm.render_stats.vertex_hits += 1;
            vm.charge(at, vertices.len(), 112 * vertices.len())?;
        } else {
            hit.world = transformed(vm, &vertices, matrix, at)?;
            hit.local = vertices;
            hit.matrix = *matrix;
        }
        shape.vertices = hit.world.clone();
        shape.paths = hit.paths.clone();
        return Ok(hit.faces.clone());
    }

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
        vm.charge(at, row.len(), 224 * row.len())?;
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
        vm.charge(at, 2 * selected.len(), 160 * selected.len())?;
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
    shape.vertices = transformed(vm, &vertices, matrix, at)?;
    if cache.entries.len() == 16 {
        cache.entries.pop_back();
    }
    cache.entries.push_front(Instance {
        local: vertices,
        matrix: *matrix,
        world: shape.vertices.clone(),
        faces: faces.clone(),
        paths: shape.paths.clone(),
        logical,
    });
    Ok(faces)
}

pub(super) fn geometry(
    vm: &mut Vm,
    shape: &mut Shape,
    values: &[Value],
    f: &mut Fields,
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
                vm.charge(at, n, n * 128)?;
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
        shape.vertices = transformed(vm, &vertices, matrix, at)?;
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
