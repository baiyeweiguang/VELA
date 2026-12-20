//! Immutable authoring data. Building the arc-length index is optional:
//! paths emitted as keyframes never need quadrature.
use super::path_commands::{coordinates, Command, Commands};
use super::Path2D;
use crate::{builtins::decimal, Error, Result, Value, Vm};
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

fn append(vm: &mut Vm, out: &mut String, op: u8, args: &[f64], at: usize) -> Result<()> {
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
    if out.len() > vm.limits.string {
        return Err(vm.exceeded(at, "string", out.len()));
    }
    vm.charge(at, 1, out.len() - start)
}

impl PathData {
    pub(crate) fn new(vm: &mut Vm, arg: &Value, at: usize) -> Result<Self> {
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
                    let Value::Array(values) = obj.get("values").ok_or_else(err)? else {
                        return Err(err());
                    };
                    let values = values.borrow();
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
    fn parse(vm: &mut Vm, source: String, at: usize) -> Result<Self> {
        vm.charge(at, 1 + source.len() / 8, source.len() + 128)?;
        let mut reader = Commands::new(&source, at);
        let mut commands = Vec::new();
        let mut state = super::path::Cursor::default();
        while let Some(cmd) = reader.next()? {
            vm.capacity(commands.len() + 1, at, 0)?;
            vm.charge(at, 1 + cmd.len, 128)?;
            state.expand(&cmd, at)?;
            commands.push(cmd);
        }
        Ok(Self {
            source,
            commands,
            metrics: OnceCell::new(),
        })
    }
    pub(crate) fn metrics(&self, vm: &mut Vm, at: usize) -> Result<&Path2D> {
        if let Some(m) = self.metrics.get() {
            return Ok(m);
        }
        let m = Path2D::parse(vm, &self.source, at)?;
        Ok(self.metrics.get_or_init(|| m))
    }
    pub(crate) fn data(&self, vm: &mut Vm, at: usize) -> Result<Value> {
        vm.capacity(self.commands.len(), at, self.commands.len())?;
        let mut rows = Vec::with_capacity(self.commands.len());
        for cmd in &self.commands {
            vm.capacity(cmd.len, at, cmd.len)?;
            vm.capacity(2, at, 2)?;
            vm.charge(at, 1, 256)?;
            let op = if cmd.relative {
                cmd.op.to_ascii_lowercase()
            } else {
                cmd.op
            };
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
    pub(crate) fn map_points(&self, vm: &mut Vm, f: &Value, at: usize) -> Result<Self> {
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
