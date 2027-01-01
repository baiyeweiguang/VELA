//! One definition file, before graph numbering. Imports in the IR are the
//! relocation records (module, external name, local alias, source position).
//! No dependency is read, specialized or initialized by the unit compiler.
use super::*;
use crate::ir::{walk, Block, Body, ExprKind as E, StmtKind as S};
use std::collections::{BTreeMap, HashSet};
mod symbols;
use symbols::{check_calls, interface, Signature};
#[cfg(test)]
mod tests;

pub(super) const MAGIC: &str = concat!("VELA/", env!("CARGO_PKG_VERSION"), "/unit-2 ");

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Object {
    name: String,
    source: Arc<str>,
    program: ir::Program,
    exports: BTreeMap<String, Signature>,
}

fn check_name(name: &str) -> Result<()> {
    if !name.ends_with(".vela")
        || name.contains(['\\', ':'])
        || name.chars().any(char::is_control)
        || name.split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return Err(Error::new(
            0,
            "E_IMPORT_PATH",
            "A unit needs a project-relative .vela filename",
        ));
    }
    Ok(())
}

// Check the allocation plan before the abstract interpreter indexes a block.
fn valid_block(b: &Block) -> bool {
    b.code
        .iter()
        .enumerate()
        .filter(|(_, s)| matches!(s.kind, S::Declare { .. } | S::Function { .. }))
        .map(|(i, _)| i)
        .eq(b.declarations.iter().copied())
}

fn valid_ir(p: &ir::Program, chars: usize) -> bool {
    let digits = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
    if !p
        .version
        .split_once('.')
        .is_some_and(|(a, b)| digits(a) && digits(b))
        || p.imports
            .iter()
            .any(|i| i.at >= chars || i.names.iter().any(|(_, _, at)| *at >= chars))
        || !valid_block(&p.block)
    {
        return false;
    }
    let mut stack = vec![];
    walk::block(&mut stack, &p.block);
    walk::walk(stack, |item| match item {
        walk::Item::E(e) => {
            e.at <= chars
                && e.byte == p.byte(e.at)
                && match &e.kind {
                    E::Lambda(_, _, Body::Block(b)) | E::Fragment(b) => valid_block(b),
                    E::Bare(text, n) => {
                        frontend::field_number(text).map(f64::to_bits) == Some(n.to_bits())
                    }
                    _ => true,
                }
        }
        walk::Item::S(s) => {
            if s.at > chars || s.byte != p.byte(s.at) {
                return false;
            }
            match &s.kind {
                S::Declare { bindings, .. } => bindings
                    .iter()
                    .flat_map(|(t, _)| t.binding_names())
                    .eq(s.names.iter().map(String::as_str)),
                S::Function { name, body, .. } => {
                    s.names.len() == 1 && &s.names[0] == name && valid_block(body)
                }
                S::Setting(ir::Directive::Emit, fields, body) => {
                    body.is_none()
                        && (matches!(fields.as_slice(), [ir::Field::Arg(_)])
                            || matches!(fields.as_slice(),[ir::Field::Arg(_),key] if key.placement().is_some()))
                }
                S::Block(b)
                | S::Loop { body: b, .. }
                | S::Element(_, _, Some(b))
                | S::Setting(_, _, Some(b)) => valid_block(b),
                S::If(_, yes, no) => valid_block(yes) && no.as_ref().is_none_or(valid_block),
                S::Switch(_, cases, b) => {
                    valid_block(b) && cases.iter().all(|(_, i)| *i <= b.code.len())
                }
                _ => true,
            }
        }
    })
}

impl Execution {
    /// Lower one named file. All local imports remain symbolic until link.
    pub fn compile_unit(&mut self, text: &str) -> Result<Vec<u8>> {
        self.start_source(text.into())?;
        let name = self.project_path(0)?;
        check_name(&name)?;
        let source = self.sources[0].text.clone();
        let program = SourceCache::default().lower(&self.sources[0], &mut self.binding.stats)?;
        for imp in &program.imports {
            if !imp.path.starts_with("std:") {
                let path = modules::normalize(&name, &imp.path, imp.at)?;
                if !imp.path.ends_with(".vela") || !path.ends_with(".vela") {
                    return Err(Error::new(
                        imp.at,
                        "E_IMPORT_PATH",
                        "Expected a relative .vela module",
                    ));
                }
            }
        }
        let exports = interface(&program)?;
        self.encode(
            MAGIC,
            &Object {
                name,
                source,
                program,
                exports,
            },
        )
    }

    /// Resolve trusted units using only their logical project-relative names.
    /// The first unit is the entry. Dependency argument order has no effect.
    pub fn link_units(&mut self, data: &[impl AsRef<str>]) -> Result<Program> {
        let limits = &self.budget.limits;
        if data.is_empty() {
            return Err(Error::new(0, "E_MODULE", "Missing entry unit"));
        }
        if data.len() - 1 > limits.modules {
            return Err(self.budget.exceeded(0, "modules", data.len() - 1));
        }
        let mut packed = 0usize;
        let mut raw = 0usize;
        let mut source_bytes = 0usize;
        let mut objects = BTreeMap::new();
        let mut entry = String::new();
        for bytes in data {
            let bytes = bytes.as_ref();
            packed = packed.saturating_add(bytes.len());
            if packed > limits.export_bytes {
                return Err(self.budget.exceeded(0, "export_bytes", packed));
            }
            let (mut object, size) = decode::<Object>(bytes, MAGIC, limits.export_bytes - raw)?;
            raw += size;
            source_bytes = source_bytes.saturating_add(object.source.len());
            if source_bytes > limits.source_bytes {
                return Err(self.budget.exceeded(0, "source_bytes", source_bytes));
            }
            check_name(&object.name)?;
            object.program.restore_positions(&object.source);
            if !valid_ir(&object.program, object.source.chars().count())
                || interface(&object.program)? != object.exports
            {
                return Err(invalid());
            }
            if objects.is_empty() {
                entry.clone_from(&object.name);
            }
            if objects
                .insert(object.name.clone(), (object.source, object.program))
                .is_some()
            {
                return Err(Error::new(
                    0,
                    "E_MODULE",
                    format!("Duplicate unit '{}'", object.name),
                ));
            }
        }
        let (text, program) = objects.remove(&entry).ok_or_else(invalid)?;
        self.options.filename = entry;
        let chars = self.start_source(text)?;
        // Linking produces a reusable program, including declaration-only
        // libraries. Only run_script requires an executable main.
        self.resolve_program(program, chars, modules::Inputs::Compiled(objects))
    }
}

// Source builds, offline links and archive loads validate the same graph.
// Checking only reachable branches would silently accept incompatible imports.
pub(in crate::program) fn validate_imports(linked: &Program) -> Result<()> {
    let units = &linked.graph().units;
    if units.iter().all(|u| u.imports.is_empty()) {
        return Ok(());
    }
    let interfaces = units
        .iter()
        .map(|u| interface(&u.program))
        .collect::<Result<Vec<_>>>()?;
    for (file, unit) in linked.graph().units.iter().enumerate() {
        let imports = unit
            .imports
            .iter()
            .map(|(alias, dep, name)| {
                let signature = interfaces[*dep].get(name).ok_or_else(invalid)?;
                Ok((alias.as_str(), signature))
            })
            .collect::<Result<_>>()?;
        check_calls(&unit.program, imports, |at| {
            linked.0.facts.child_calls.contains(&(file, at))
        })
        .map_err(|mut e| {
            e.file = Some(file);
            e
        })?;
    }
    Ok(())
}
