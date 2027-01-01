//! Only declaration data travels with the program. Resolution happens once
//! per execution, before module initializers, including unused declarations.
use super::*;
use crate::callback::{Callback, Context};
use std::rc::Rc;

pub(crate) struct Declaration {
    pub file: usize,
    pub at: usize,
    pub name: String,
    pub names: Vec<String>,
}

struct Registration {
    callback: Rc<Callback>,
    arity: usize,
    writable: Vec<String>,
}

/// Host-owned registrations. Each execution snapshots the registry and
/// resolves its own slots. No global callback table or borrowed engine lock.
#[derive(Clone, Default)]
pub struct ExternRegistry(HashMap<(String, String), Rc<Registration>>);

impl ExternRegistry {
    /// Register a read-only callback for an entry declaration.
    pub fn register(
        &mut self,
        name: &str,
        arity: usize,
        callback: impl Fn(&mut Context<'_>, &[InstanceValue]) -> Result<InstanceValue> + 'static,
    ) -> Result<()> {
        self.register_in("", name, arity, &[], callback)
    }

    /// Use the defining project-relative path, or "" for the entry. The
    /// callback receives lexical bindings in parameter order after defaults
    /// and destructuring. Rest is one array. Only named grants permit writes.
    pub fn register_in(
        &mut self,
        module: &str,
        name: &str,
        arity: usize,
        writable: &[&str],
        callback: impl Fn(&mut Context<'_>, &[InstanceValue]) -> Result<InstanceValue> + 'static,
    ) -> Result<()> {
        let key = (module.to_owned(), name.to_owned());
        if self.0.contains_key(&key) {
            return Err(Error::new(
                0,
                "E_BINDING",
                format!("Duplicate extern registration {module}::{name}"),
            ));
        }
        self.0.insert(
            key,
            Rc::new(Registration {
                callback: Rc::new(callback),
                arity,
                writable: writable.iter().map(|s| s.to_string()).collect(),
            }),
        );
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Bindings {
    pub(super) registry: ExternRegistry,
    slots: Vec<(Rc<Callback>, Rc<[usize]>)>,
}

impl Execution {
    pub fn set_externs(&mut self, registry: &ExternRegistry) {
        self.host.externs.registry = registry.clone();
    }

    pub(super) fn resolve_externs(&mut self) -> Result<()> {
        if self.replaying_externals() {
            return Ok(());
        }
        let bindings = &mut self.host.externs;
        for decl in &self.binding.facts.externs {
            let fail = |code, reason: &str| {
                let mut e = Error::new(
                    decl.at,
                    code,
                    format!("{}::{}: {reason}", self.sources[decl.file].name, decl.name),
                );
                e.file = Some(decl.file);
                e
            };
            let module = if decl.file == 0 {
                String::new()
            } else {
                self.binding.facts.module_names[decl.file].clone()
            };
            let key = (module, decl.name.clone());
            let reg = bindings
                .registry
                .0
                .get(&key)
                .ok_or_else(|| fail("E_BINDING", "Missing extern registration"))?;
            if reg.arity != decl.names.len() {
                return Err(fail(
                    "E_SIGNATURE",
                    &format!(
                        "Expected {} bindings, host registered {}",
                        decl.names.len(),
                        reg.arity
                    ),
                ));
            }
            let mut writable = Vec::new();
            for name in &reg.writable {
                let index = decl.names.iter().position(|n| n == name).ok_or_else(|| {
                    fail("E_SIGNATURE", &format!("Unknown writable parameter {name}"))
                })?;
                writable.push(index);
            }
            bindings.slots.push((reg.callback.clone(), writable.into()));
        }
        Ok(())
    }

    pub(crate) fn dispatch_extern(&mut self, slot: usize, local: &Env, at: usize) -> Result<Value> {
        let facts = self.binding.facts.clone();
        let decl = facts
            .externs
            .get(slot)
            .ok_or_else(|| Error::new(at, "E_BINDING", "Missing extern slot"))?;
        let args = decl
            .names
            .iter()
            .map(|name| local.get(name, decl.at))
            .collect::<Result<_>>()?;
        let binding = self.host.externs.slots.get(slot).cloned();
        let (callback, writable) = match &binding {
            Some((cb, grants)) if !self.replaying_externals() => {
                (Some(cb.as_ref()), grants.as_ref())
            }
            _ => (None, &[][..]),
        };
        self.invoke_external(slot, callback, writable, args, at)
            .map_err(|mut e| {
                if e.stack.is_empty() {
                    e.file = self.call_files.last().copied();
                    e.at = at;
                }
                e.message = format!(
                    "{}::{} (declaration {}): {}",
                    self.sources[decl.file].name, decl.name, decl.at, e.message
                );
                e
            })
    }
}
