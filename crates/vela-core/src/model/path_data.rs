//! Immutable authoring data. Building the arc-length index is optional:
//! paths emitted as keyframes never need quadrature.
use super::path_commands::{coordinates, Command, Commands};
use super::Path2D;
use crate::{builtins::decimal, Error, Execution, Result, Value};
use indexmap::IndexMap;
use std::cell::OnceCell;

#[derive(Debug)]
pub struct PathData {
    pub source: String,
    commands: Vec<Command>,
    metrics: OnceCell<Path2D>,
}

fn invalid(at: usize, msg: &str) -> Error {
    Error::new(at, "E_TYPE", msg)
}

fn append(vm: &mut Execution, out: &mut String, op: u8, args: &[f64], at: usize) -> Result<()> {
    let start = out.len();
    if start != 0 {
        out.push(' ');
    }
    out.push(op as char);
    for (i, &x) in args.iter().enumerate() {
        if i != 0 {
            out.push(' ');
        }
        out.push_str(&decimal(x));
    }
    if out.len() > vm.budget.limits.string {
        return Err(vm.budget.exceeded(at, "string", out.len()));
    }
    vm.budget.charge(at, 1, out.len() - start)
}

impl PathData {
    pub(crate) fn new(vm: &mut Execution, arg: &Value, at: usize) -> Result<Self> {
        let source = match arg {
            Value::Undefined => String::new(),
            Value::Str(s) => s.clone(),
            Value::Array(rows) => {
                let mut out = String::new();
                for (i, row) in rows.borrow().iter().enumerate() {
                    let err = || {
                        invalid(at,&format!("Invalid Path2D command {i}: expected {{type, values}} with the SVG command's finite numeric arguments"))
                    };
                    let Value::Object(obj) = row else {
                        return Err(err());
                    };
                    let obj = obj.borrow();
                    let &[op] = obj
                        .get("type")
                        .and_then(Value::as_str)
                        .ok_or_else(err)?
                        .as_bytes()
                    else {
                        return Err(err());
                    };
                    if !b"MmLlHhVvCcSsQqTtAaZz".contains(&op) {
                        return Err(err());
                    }
                    let values = obj
                        .get("values")
                        .and_then(Value::as_array)
                        .ok_or_else(err)?;
                    if values.len() != coordinates(op.to_ascii_uppercase()).len() {
                        return Err(err());
                    }
                    let mut args = [0.; 7];
                    for (dst, v) in args.iter_mut().zip(values.iter()) {
                        *dst = v.as_num().filter(|n| n.is_finite()).ok_or_else(err)?;
                    }
                    append(vm, &mut out, op, &args[..values.len()], at)?;
                }
                out
            }
            _ => {
                return Err(invalid(
                    at,
                    "Path2D expects an SVG path string or command array",
                ))
            }
        };
        Self::parse(vm, source, at)
    }
    fn parse(vm: &mut Execution, source: String, at: usize) -> Result<Self> {
        vm.budget
            .charge(at, 1 + source.len() / 8, source.len() + 128)?;
        let mut reader = Commands::new(&source, at);
        let mut commands = Vec::new();
        let mut state = super::path::Cursor::default();
        while let Some(cmd) = reader.next()? {
            vm.budget.capacity(commands.len() + 1, at, 0)?;
            vm.budget.charge(at, 1 + cmd.len, 128)?;
            state.expand(&cmd, at)?;
            commands.push(cmd);
        }
        Ok(Self {
            source,
            commands,
            metrics: OnceCell::new(),
        })
    }
    pub(crate) fn metrics(&self, vm: &mut Execution, at: usize) -> Result<&Path2D> {
        if let Some(m) = self.metrics.get() {
            return Ok(m);
        }
        let mut commands = self.commands.iter();
        let m = Path2D::build(vm, self.source.chars().count(), at, || {
            Ok(commands.next().cloned())
        })?;
        Ok(self.metrics.get_or_init(|| m))
    }
    pub(crate) fn data(&self, vm: &mut Execution, at: usize) -> Result<Value> {
        vm.budget
            .capacity(self.commands.len(), at, self.commands.len())?;
        let mut rows = Vec::with_capacity(self.commands.len());
        for cmd in &self.commands {
            vm.budget.capacity(cmd.len, at, cmd.len)?;
            vm.budget.capacity(2, at, 2)?;
            vm.budget.charge(at, 1, 256)?;
            let op = cmd.letter();
            let args = Value::array(
                cmd.args[..cmd.len]
                    .iter()
                    .copied()
                    .map(Value::Num)
                    .collect(),
            );
            rows.push(Value::object(IndexMap::from([
                ("type".into(), Value::Str((op as char).to_string())),
                ("values".into(), args),
            ])));
        }
        Ok(Value::array(rows))
    }
    /// Mismatched command streams and arc flags select discrete motion.
    /// Interpolating the original commands keeps H/V, arcs and subpaths intact.
    pub(crate) fn interpolate(
        &self,
        other: &Self,
        vm: &mut Execution,
        p: f64,
        at: usize,
    ) -> Result<Option<Self>> {
        if self.commands.len() != other.commands.len() {
            return Ok(None);
        }
        let pairs = self.commands.iter().zip(&other.commands);
        vm.budget.charge(at, self.commands.len(), 0)?;
        if pairs.clone().any(|(a, b)| {
            a.letter() != b.letter() || (a.op == b'A' && a.args[3..=4] != b.args[3..=4])
        }) {
            return Ok(None);
        }
        let mut out = String::new();
        for (a, b) in pairs {
            let mut coords = [0.; 7];
            for (i, x) in coords.iter_mut().enumerate().take(a.len) {
                *x = vela_stdlib::motion::lerp(a.args[i], b.args[i], p);
                if !x.is_finite() {
                    return Err(invalid(at, "Interpolated path coordinate must be finite"));
                }
            }
            let op = a.letter();
            append(vm, &mut out, op, &coords[..a.len], at)?;
        }
        Self::parse(vm, out, at).map(Some)
    }
    pub(crate) fn map_points(&self, vm: &mut Execution, f: &Value, at: usize) -> Result<Self> {
        if !f.callable() {
            return Err(invalid(at, "mapPoints expects a function"));
        }
        if self.commands.iter().any(|cmd| cmd.op == b'A') {
            return Err(invalid(
                at,
                "mapPoints cannot map arc radii or flags. Use getPathData() to edit A commands",
            ));
        }
        let mut state = super::path::Cursor::default();
        let mut out = String::new();
        for cmd in &self.commands {
            let mut expanded = state.expand(cmd, at)?;
            for pair in expanded.args[..expanded.len].chunks_exact_mut(2) {
                let v = vm.call(
                    f.clone(),
                    vec![Value::Num(pair[0]), Value::Num(pair[1])],
                    at,
                )?;
                let err = || {
                    invalid(
                        at,
                        "mapPoints callback must return two finite numbers [x,y]",
                    )
                };
                let Value::Array(xy) = v else {
                    return Err(err());
                };
                let xy = xy.borrow();
                if xy.len() != 2 {
                    return Err(err());
                }
                for (coord, v) in pair.iter_mut().zip(xy.iter()) {
                    *coord = v.as_num().filter(|n| n.is_finite()).ok_or_else(err)?;
                }
            }
            append(
                vm,
                &mut out,
                expanded.op,
                &expanded.args[..expanded.len],
                at,
            )?;
        }
        Self::parse(vm, out, at)
    }
}
