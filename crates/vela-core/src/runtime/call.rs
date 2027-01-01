//! Calls share the caller's budgets. A callee resolves identifiers and reports
//! offsets in the defining file, even when invoked through a module alias.
use crate::ir::{Body, ExprKind as E};
use crate::{Closure, Env, Error, Execution, Flow, Result, Value};

impl Execution {
    pub(crate) fn call(&mut self, function: Value, args: Vec<Value>, at: usize) -> Result<Value> {
        self.call_with(function, args, Value::Undefined, at, false, &[])
    }

    pub(crate) fn call_with(
        &mut self,
        function: Value,
        args: Vec<Value>,
        receiver: Value,
        at: usize,
        visual: bool,
        sites: &[(usize, usize)],
    ) -> Result<Value> {
        self.budget.charge(at, 1, 64)?;
        if matches!(&function,Value::Native(n) if n=="@identity.child") {
            return self.derive(&receiver, &args, at);
        }
        if self.observation.inspecting
            && !matches!(&function, Value::Function(_) | Value::Native(_))
        {
            return Err(Error::new(
                at,
                "E_READONLY",
                "Host callbacks are disabled during inspection",
            ));
        }
        let name = match &function {
            Value::Function(f) => f.name.as_str(),
            Value::Native(name) => name.as_str(),
            _ => function
                .library_name()
                .ok_or_else(|| Error::new(at, "E_TYPE", "Call target is not a function"))?,
        };
        if self.stack.len() >= self.budget.limits.depth {
            return Err(self.budget.exceeded(at, "depth", self.stack.len() + 1));
        }
        let mut probe = None;
        if let Value::Function(f) = &function {
            if let Some(value) = self.numeric_call(f, &args, &mut probe) {
                return Ok(value);
            }
        }
        let before = (self.budget.steps, self.budget.allocated);
        let caller = self.file;
        self.call_files.push(caller);
        let display_name = match &function {
            Value::Native(_) if !name.is_empty() => vela_stdlib::binding::display_name(name),
            _ if name.is_empty() => "<lambda>".into(),
            _ => name.into(),
        };
        self.stack.push((display_name, at));
        let mut result = stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || match &function {
            Value::Native(name) => self.native(name, args, receiver, at),

            Value::Function(f) => {
                self.file = f.file;
                let value = if sites.is_empty() {
                    self.invoke_closure(f, args, at, visual)
                } else {
                    self.invoke_with_origins(f, args, at, visual, sites)
                };
                value.and_then(|v| {
                    if !self.verification.types.is_empty() {
                        if let Some(d) = self.verification.types.get(&(f.file, f.at)) {
                            d.validate(&v, f.at, "return value")?;
                        }
                    }
                    Ok(v)
                })
            }
            _ => (self.provider(at)?.call)(&function, self, args, at),
        });
        if let Err(error) = &mut result {
            if error.stack.is_empty() {
                error.stack.clone_from(&self.stack);
                error.call_files.clone_from(&self.call_files);
            }
            error.file.get_or_insert(self.file);
        }
        if let Some(id) = probe.filter(|_| result.is_ok()) {
            self.numeric_engine.record(
                id,
                self.budget.steps - before.0,
                self.budget.allocated - before.1,
            );
        }
        self.stack.pop();
        self.call_files.pop();
        self.file = caller;
        result
    }

    pub(crate) fn invoke_closure_uncached(
        &mut self,
        f: &Closure,
        args: Vec<Value>,
        at: usize,
        visual: bool,
    ) -> Result<Value> {
        self.invoke_with_origins(f, args, at, visual, &[])
    }

    fn invoke_with_origins(
        &mut self,
        f: &Closure,
        args: Vec<Value>,
        at: usize,
        visual: bool,
        sites: &[(usize, usize)],
    ) -> Result<Value> {
        self.budget.charge(at, 1, 128)?;
        let local = Env::new(Some(f.env.clone()));
        // Declare all parameters first. Defaults may read preceding params,
        // while later ones must remain in their temporal dead zone.
        for param in &f.params {
            param.try_for_each_binding(&mut |name| -> Result<()> {
                self.budget.charge(param.at, 1, 80)?;
                local.define(name, Value::Unset, true);
                Ok(())
            })?;
        }
        let mut args = args.into_iter();
        if let Some(crate::ir::Expr {
            kind: E::Attrs(target),
            ..
        }) = f.params.last()
        {
            let attrs = if sites.is_empty() {
                Value::object(Default::default())
            } else {
                args.next_back().unwrap_or_default()
            };
            self.init(target, attrs, &local)?;
        }
        for (index, param) in f.params.iter().enumerate() {
            if matches!(param.kind, E::Attrs(_)) {
                break;
            }
            if let E::Rest(target) = &param.kind {
                let n = args.len();
                self.budget.capacity(n, param.at, n)?;
                self.init(target, Value::array(args.collect()), &local)?;
                break;
            }
            let value = args.next().unwrap_or_default();
            if !matches!(value, Value::Undefined) {
                if let (Some(name), Some(&site)) = (param.parameter(), sites.get(index)) {
                    local.set_origin(name, site);
                }
            }
            self.init(param, value, &local)?;
        }
        if let Some(slot) = f.external {
            return self.dispatch_extern(slot, &local, at);
        }
        if f.is_macro {
            if !visual {
                return Err(Error::new(
                    at,
                    "E_MACRO_CONTEXT",
                    "Macros can only be called inside visual blocks",
                ));
            }
            self.expand(f, &local, at)?;
            return Ok(Value::Undefined);
        }
        match &f.body {
            Body::Expr(expr) => self.eval(expr, &local).map_err(|mut error| {
                self.capture(&mut error, &local);
                error
            }),
            Body::Block(block) => match self.execute(block, &local, false)? {
                Flow::Return(v) => Ok(v),
                Flow::Next => Ok(Value::Undefined),
                _ => Err(Error::new(
                    at,
                    "E_CONTROL_FLOW",
                    "Control flow cannot cross a function boundary",
                )),
            },
        }
    }
}
