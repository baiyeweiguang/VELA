//! Runtime entry points for std:3d modeling. Every returned mesh is an
//! ordinary object, whose vertex, face and edge arrays can be edited.
mod curves;
mod extrude;
mod path;
pub(crate) mod path_commands;
mod path_data;
pub use path_data::PathData;
mod queries;
mod solids;
mod surfaces;

use crate::math::{norm, sincos};
use crate::render::{add, cross, dot, lerp, mul, normalized, sub, V3};
use crate::{Error, Result, Value, Vm};
use indexmap::IndexMap;
use std::cell::Ref;

pub use curves::Curve;
pub use path::Path2D;
pub use path_commands::path_signature;

pub const EXPORTS: &[&str] = &[
    "box",
    "sphere",
    "cylinder",
    "cone",
    "torus",
    "icosahedron",
    "extrude",
    "lathe",
    "loft",
    "sweep",
    "surface",
    "bezier",
    "catmullRom",
    "project",
    "dot",
    "cross",
    "normalize",
];

const CURVE_METHODS: &[&str] = &[
    "getLength",
    "getPointAt",
    "getTangentAt",
    "getFrameAt",
    "getSpacedPoints",
];

pub fn property(value: &Value, key: &str) -> Option<Value> {
    (matches!(value, Value::Curve(_)) && CURVE_METHODS.contains(&key))
        .then(|| Value::Native(format!("std:3d.{key}")))
}

pub fn invoke(
    vm: &mut Vm,
    name: &str,
    args: Vec<Value>,
    receiver: Value,
    at: usize,
) -> Result<Value> {
    let ctx = &mut Context { vm, at };
    let name = name.strip_prefix("std:3d.").unwrap_or(name);
    match name {
        "bezier" | "catmullRom" => curves::curve(ctx, name, &args),
        "extrude" => extrude::extrude(ctx, &args),
        "sweep" => surfaces::sweep(ctx, &args),
        "surface" => surfaces::surface(ctx, &args),
        "loft" => surfaces::loft(ctx, &args),
        "project" => queries::project(ctx, &args),
        "dot" | "cross" | "normalize" => queries::vector(ctx, name, &args),
        "box" | "sphere" | "cylinder" | "cone" | "torus" | "icosahedron" | "lathe" => {
            solids::solid(ctx, name, &args)
        }
        _ if CURVE_METHODS.contains(&name) => match receiver {
            Value::Curve(curve) => curve.evaluate(ctx, name, &args),
            _ => Err(ctx.error(
                &format!("{name} requires a 3D curve as its receiver"),
                "E_TYPE",
            )),
        },
        _ => Err(ctx.error(&format!("Unknown std:3d function {name}"), "E_TYPE")),
    }
}

fn mesh(vertices: Vec<Value>, faces: Vec<Value>, edges: Option<Vec<Value>>) -> Value {
    let mut fields = IndexMap::with_capacity(3);
    fields.insert("vertices".to_string(), Value::array(vertices));
    fields.insert("faces".to_string(), Value::array(faces));
    if let Some(edges) = edges {
        fields.insert("edges".to_string(), Value::array(edges));
    }
    Value::object(fields)
}

fn xyz(point: V3) -> Value {
    Value::array(point.into_iter().map(Value::Num).collect())
}

fn indices(ids: &[usize]) -> Value {
    Value::array(ids.iter().map(|&i| Value::Num(i as f64)).collect())
}

fn array(value: &Value) -> Option<Ref<'_, Vec<Value>>> {
    match value {
        Value::Array(a) => Some(a.borrow()),
        _ => None,
    }
}

struct Context<'a> {
    vm: &'a mut Vm,
    at: usize,
}

const RANGE: &str = "3D parameters must be finite numbers with absolute value at most 1e24";

impl Context<'_> {
    fn charge(&mut self, steps: usize, size: usize) -> Result<()> {
        self.vm.charge(self.at, steps, size)
    }
    fn capacity(&mut self, n: usize, added: usize) -> Result<()> {
        self.vm.capacity(n, self.at, added)
    }
    fn reserve(&mut self, vertices: usize, faces: usize) -> Result<()> {
        self.capacity(vertices.max(faces).max(3), 0)?;
        self.charge(8 * vertices + 6 * faces, 224 * vertices + 256 * faces)
    }
    fn error(&self, message: &str, code: &str) -> Error {
        Error::new(self.at, code, message)
    }
    fn arity(&self, args: &[Value], name: &str, lo: usize, hi: usize) -> Result<()> {
        let n = args.len();
        if (lo..=hi).contains(&n) {
            return Ok(());
        }
        let expected = if lo == hi {
            format!("{lo} argument{}", if lo == 1 { "" } else { "s" })
        } else {
            format!("{lo} to {hi} arguments")
        };
        Err(self.error(&format!("{name} expects {expected}, got {n}"), "E_TYPE"))
    }
    fn number(&self, value: &Value) -> Result<f64> {
        value
            .as_num()
            .filter(|n| n.abs() <= 1e24)
            .ok_or_else(|| self.error(RANGE, "E_TYPE"))
    }
    fn positive(&self, value: &Value) -> Result<f64> {
        let n = self.number(value)?;
        if n <= 0. {
            return Err(self.error("Length or radius must be positive", "E_TYPE"));
        }
        Ok(n)
    }
    fn segments(&self, value: &Value, minimum: usize) -> Result<usize> {
        let x = self.number(value)?;
        if x < minimum as f64 || x > 4096.0 || x != x.trunc() {
            return Err(self.error(
                &format!("Segment count must be an integer from {minimum} to 4096"),
                "E_TYPE",
            ));
        }
        Ok(x as usize)
    }
    fn point<const N: usize>(&self, value: &Value) -> Result<[f64; N]> {
        let row = array(value).filter(|r| r.len() == N).ok_or_else(|| {
            self.error(
                &format!("Expected an array of {N} coordinate components"),
                "E_TYPE",
            )
        })?;
        let mut result = [0.; N];
        for (v, x) in result.iter_mut().zip(row.iter()) {
            *v = self.number(x)?;
        }
        Ok(result)
    }
    fn unit(&self, v: V3) -> Result<V3> {
        normalized(v)
            .ok_or_else(|| self.error("Cannot normalize a zero or non-finite vector", "E_TYPE"))
    }
}

fn missing(args: &[Value], i: usize) -> bool {
    matches!(args.get(i), None | Some(Value::Undefined))
}

fn read_points<const N: usize>(
    ctx: &mut Context<'_>,
    values: &Value,
    sectors: usize,
) -> Result<Vec<[f64; N]>> {
    let input = array(values)
        .filter(|list| list.len() >= 2)
        .ok_or_else(|| ctx.error(&format!("Expected at least two {N}D points"), "E_TYPE"))?;
    let n = input.len();
    if sectors != 0 {
        // A lathe knows its face count before copying the profile.
        ctx.capacity(sectors * (n - 1), 0)?;
    }
    ctx.charge(4 * n, 128 * n)?;
    input.iter().map(|p| ctx.point(p)).collect()
}

fn close_ring<const N: usize>(ctx: &Context<'_>, points: &mut Vec<[f64; N]>) -> Result<bool> {
    if points.first() != points.last() {
        return Ok(false);
    }
    points.pop();
    if points.len() < 3 || points.iter().all(|p| *p == points[0] || *p == points[1]) {
        return Err(ctx.error(
            "A closed contour or path needs at least three points",
            "E_TYPE",
        ));
    }
    Ok(true)
}

fn length([x, y, z]: V3) -> f64 {
    norm(x, y, z)
}

// The local Z axis follows the tangent. Start with the least parallel
// world axis, then use the shortest rotation between successive tangents.
fn first_axis(ctx: &Context<'_>, t: V3) -> Result<V3> {
    let mut axis = [1., 0., 0.];
    for candidate in [[0., 1., 0.], [0., 0., 1.]] {
        if dot(candidate, t).abs() < dot(axis, t).abs() {
            axis = candidate;
        }
    }
    ctx.unit(cross(t, cross(axis, t)))
}

fn transport_axis(ctx: &Context<'_>, x: V3, a: V3, b: V3) -> Result<V3> {
    let denom = 1. + dot(a, b);
    if denom < 1e-12 {
        return Err(ctx.error(
            "Adjacent sweep path segments cannot point in opposite directions",
            "E_TYPE",
        ));
    }
    let x = sub(x, mul(add(a, b), dot(x, b) / denom));
    ctx.unit(cross(b, cross(x, b)))
}

fn twist_axis(x: V3, t: V3, angle: f64) -> V3 {
    if angle == 0. {
        return x;
    }
    let (s, c) = sincos(angle);
    add(mul(x, c), mul(cross(t, x), s))
}

#[cfg(test)]
mod tests;
