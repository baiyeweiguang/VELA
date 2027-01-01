//! Runtime entry points for std:3d modeling. Every returned mesh is an
//! ordinary object, whose vertex, face and edge arrays can be edited.
mod curves;
mod extrude;
mod queries;
mod solids;
mod surfaces;

use crate::{
    binding::Host,
    value::{Types, Value},
};
use crate::{Error, Result};
use indexmap::IndexMap;

use crate::geometry::{cross, dot, Model, V3};
pub use crate::geometry::{Curve, EXPORTS};

const CURVE_METHODS: &[&str] = &[
    "getLength",
    "getPointAt",
    "getTangentAt",
    "getFrameAt",
    "getSpacedPoints",
];

pub fn property<T: Types>(value: &Value<T>, key: &str) -> Option<Value<T>> {
    (matches!(value, Value::Curve(_)) && CURVE_METHODS.contains(&key))
        .then(|| Value::Native(format!("std:3d.{key}")))
}

pub fn invoke<H: Host>(
    vm: &mut H,
    name: &str,
    args: Vec<Value<H::T>>,
    receiver: Value<H::T>,
    at: usize,
) -> Result<Value<H::T>> {
    let ctx = &mut Context { vm, at };
    let name = name.strip_prefix("std:3d.").unwrap_or(name);
    match name {
        "bezier" | "catmullRom" => curves::curve(ctx, name, &args),
        // A parametric surface invokes a user callback, including any
        // effects, so it must execute before freezing the resulting mesh.
        "surface" => surfaces::surface(ctx, &args),
        "project" => queries::project(ctx, &args),
        "dot" | "cross" | "normalize" => queries::vector(ctx, name, &args),
        _ if EXPORTS.contains(&name) => {
            vm.cached_value(crate::binding::VALUE_DOMAIN, name, &args, at, |vm| {
                let ctx = &mut Context { vm, at };
                match name {
                    "extrude" => extrude::extrude(ctx, &args),
                    "sweep" => surfaces::sweep(ctx, &args),
                    "loft" => surfaces::loft(ctx, &args),
                    _ => solids::solid(ctx, name, &args),
                }
            })
        }
        _ if CURVE_METHODS.contains(&name) => match receiver {
            Value::Curve(curve) => curves::evaluate(&curve, ctx, name, &args),
            _ => Err(ctx.invalid(format!("{name} requires a 3D curve as its receiver"))),
        },
        _ => Err(ctx.invalid(format!("Unknown std:3d function {name}"))),
    }
}

struct Context<'a, H: Host> {
    vm: &'a mut H,
    at: usize,
}

use crate::geometry::PARAM_RANGE as RANGE;

impl<H: Host> Model for Context<'_, H> {
    type Error = Error;
    type Row = Value<H::T>;
    fn invalid(&self, msg: impl Into<String>) -> Error {
        Error::new(self.at, "E_TYPE", msg)
    }
    fn mesh(
        vertices: Vec<Value<H::T>>,
        faces: Vec<Value<H::T>>,
        edges: Option<Vec<Value<H::T>>>,
    ) -> Value<H::T> {
        let mut fields = IndexMap::with_capacity(3);
        fields.insert("vertices".to_string(), Value::array(vertices));
        fields.insert("faces".to_string(), Value::array(faces));
        if let Some(edges) = edges {
            fields.insert("edges".to_string(), Value::array(edges));
        }
        Value::object(fields)
    }

    fn vertex(point: V3) -> Value<H::T> {
        Value::array(point.into_iter().map(Value::Num).collect())
    }

    fn indices(ids: impl IntoIterator<Item = usize>) -> Value<H::T> {
        Value::array(ids.into_iter().map(|i| Value::Num(i as f64)).collect())
    }

    fn charge(&mut self, steps: usize, size: usize) -> Result<()> {
        self.vm.budget().charge(self.at, steps, size)
    }
    fn capacity(&mut self, n: usize, added: usize) -> Result<()> {
        self.vm.budget().capacity(n, self.at, added)
    }
}

impl<H: Host> Context<'_, H> {
    fn arity(&self, args: &[Value<H::T>], name: &str, lo: usize, hi: usize) -> Result<()> {
        let n = args.len();
        if (lo..=hi).contains(&n) {
            return Ok(());
        }
        let expected = if lo == hi {
            format!("{lo} argument{}", if lo == 1 { "" } else { "s" })
        } else {
            format!("{lo} to {hi} arguments")
        };
        Err(self.invalid(format!("{name} expects {expected}, got {n}")))
    }
    fn number(&self, value: &Value<H::T>) -> Result<f64> {
        value
            .as_num()
            .filter(|n| n.abs() <= 1e24)
            .ok_or_else(|| self.invalid(RANGE))
    }
    fn positive(&self, value: &Value<H::T>) -> Result<f64> {
        let n = self.number(value)?;
        if n <= 0. {
            return Err(self.invalid("Length or radius must be positive"));
        }
        Ok(n)
    }
    fn segments(&self, value: &Value<H::T>, minimum: usize) -> Result<usize> {
        let x = self.number(value)?;
        if x < minimum as f64 || x > 4096.0 || x != x.trunc() {
            return Err(self.invalid(format!(
                "Segment count must be an integer from {minimum} to 4096"
            )));
        }
        Ok(x as usize)
    }
    fn point<const N: usize>(&self, value: &Value<H::T>) -> Result<[f64; N]> {
        let row = value.as_array().filter(|r| r.len() == N).ok_or_else(|| {
            self.invalid(format!("Expected an array of {N} coordinate components"))
        })?;
        let mut result = [0.; N];
        for (v, x) in result.iter_mut().zip(row.iter()) {
            *v = self.number(x)?;
        }
        Ok(result)
    }
}

fn optional<T: Types>(args: &[Value<T>], i: usize) -> Option<&Value<T>> {
    args.get(i).filter(|v| !matches!(v, Value::Undefined))
}

fn read_points<const N: usize, H: Host>(
    ctx: &mut Context<'_, H>,
    values: &Value<H::T>,
    sectors: usize,
) -> Result<Vec<[f64; N]>> {
    let input = values
        .as_array()
        .filter(|list| list.len() >= 2)
        .ok_or_else(|| ctx.invalid(format!("Expected at least two {N}D points")))?;
    let n = input.len();
    if sectors != 0 {
        // A lathe knows its face count before copying the profile.
        ctx.capacity(sectors * (n - 1), 0)?;
    }
    ctx.charge(4 * n, 128 * n)?;
    input.iter().map(|p| ctx.point(p)).collect()
}
