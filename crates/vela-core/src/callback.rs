//! A callback borrows the active VM. It never starts a second execution.
use crate::{
    program::{instance::Roots, InstanceValue},
    *,
};
mod access;
mod buffer;
mod replay;
use access::Access;
pub(crate) use replay::Tape;
use InstanceValue as V;
pub type Callback = dyn Fn(&mut Context<'_>, &[InstanceValue]) -> Result<InstanceValue>;

#[derive(Default)]
pub(crate) struct State {
    pub(crate) roots: Roots,
    pub(crate) tape: Tape,
    access: Vec<Access>,
}

pub struct Context<'a> {
    vm: &'a mut Execution,
    local: Roots,
    reentered: bool,
    aliases: HashMap<usize, V>,
    at: usize,
}
impl Context<'_> {
    fn input(&mut self, v: &InstanceValue) -> Result<Value> {
        let V::Handle(h) = v else {
            return self.vm.host_input(v, self.at);
        };
        if let Ok(local) = self.local.resolve(h) {
            return Ok(local);
        }
        self.reentered = true;
        let value =
            self.vm.external.roots.resolve(h).map_err(|_| {
                Error::new(self.at, "E_HANDLE", "Foreign or expired callback handle")
            })?;
        self.protect(&value)?;
        Ok(value)
    }
    /// Pin a value in this execution until the last clone is dropped.
    pub fn retain(&mut self, v: &InstanceValue) -> Result<InstanceValue> {
        let value = self.input(v)?;
        self.vm.budget.charge(self.at, 1, 80)?;
        Ok(self.vm.external.roots.output(value))
    }
}

impl Execution {
    pub(crate) fn host_input(&mut self, v: &V, at: usize) -> Result<Value> {
        Ok(match v {
            InstanceValue::Null => Value::Null,
            InstanceValue::Undefined => Value::Undefined,
            InstanceValue::Number(n) if n.is_finite() => Value::Num(*n),
            InstanceValue::Number(_) => {
                return Err(Error::new(at, "E_INPUT", "Expected finite number"))
            }
            InstanceValue::String(s) => self.string(s.clone(), at)?,
            InstanceValue::Bool(b) => Value::Bool(*b),
            V::Handle(h) => self.external.roots.resolve(h)?,
        })
    }
    pub(crate) fn replaying_externals(&self) -> bool {
        self.external.tape.reading() || self.observation.inspecting
    }
    pub(crate) fn invoke_external(
        &mut self,
        slot: usize,
        callback: Option<&Callback>,
        writable: &[usize],
        args: Vec<Value>,
        at: usize,
    ) -> Result<Value> {
        if self.replaying_externals() {
            return self.replay_external(self.external_entry(slot, &args, at, writable));
        }
        let record = (!matches!(self.target, Target::Script) && self.external.access.is_empty())
            .then(|| self.external_entry(slot, &args, at, writable));
        let callback = callback.ok_or_else(|| Error::new(at, "E_BINDING", "Missing callback"))?;
        let access = Access::arguments(self, &args, writable, at)?;
        self.scoped(access, at, |cx| {
            let args = args
                .into_iter()
                .map(|v| cx.expose(v, false))
                .collect::<Result<Vec<_>>>()?;
            let result = callback(cx, &args)?;
            let value = cx.input(&result)?;
            if let Some(e) = record {
                cx.vm.record_external(e, &value, !cx.reentered);
            }
            Ok(value)
        })
    }

    pub(crate) fn value_scope(
        &mut self,
        run: impl FnOnce(&mut Context<'_>) -> Result<V>,
    ) -> Result<Value> {
        self.scoped(Default::default(), 0, |cx| {
            let result = run(cx)?;
            cx.input(&result)
        })
    }

    fn scoped(
        &mut self,
        access: Access,
        at: usize,
        run: impl FnOnce(&mut Context<'_>) -> Result<Value>,
    ) -> Result<Value> {
        self.budget.charge(at, 1, 0)?;
        if self.logical.is_none() {
            self.logical = Some(runtime::logical::Table::new(Default::default()));
        }
        self.external.access.push(access);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut cx = Context {
                vm: self,
                local: Roots::default(),
                reentered: false,
                aliases: HashMap::new(),
                at,
            };
            let value = run(&mut cx)?;
            cx.vm.budget.charge(at, 0, 0)?;
            Ok(value)
        }));
        self.external.access.pop();
        result.unwrap_or_else(|_| Err(Error::new(at, "E_HOST", "Host callback panicked")))
    }
}

pub use vela_stdlib::value::Kind;

impl Context<'_> {
    pub fn kind(&mut self, v: &V) -> Result<Kind> {
        self.input(v)?
            .runtime_kind()
            .ok_or_else(|| Error::new(self.at, "E_UNINITIALIZED", "Uninitialized external value"))
    }
    pub fn same(&mut self, a: &V, b: &V) -> Result<bool> {
        Ok(self.input(a)?.equal(&self.input(b)?))
    }
    pub fn get(&mut self, object: &V, key: &str) -> Result<V> {
        let o = self.input(object)?;
        self.vm.budget.charge(self.at, 1, 0)?;
        let v = self.vm.get(&o, key, self.at)?;
        self.expose(v, false)
    }
    pub fn set(&mut self, object: &V, key: &str, value: &V) -> Result<()> {
        let o = self.input(object)?;
        let v = self.input(value)?;
        self.vm.budget.charge(self.at, 1, key.len())?;
        self.vm.put(&o, key, v, self.at)
    }
    fn inputs(&mut self, args: &[V]) -> Result<Vec<Value>> {
        self.vm.budget.capacity(args.len(), self.at, args.len())?;
        args.iter().map(|v| self.input(v)).collect()
    }
    pub fn array(&mut self, args: &[V]) -> Result<V> {
        let values = self.inputs(args)?;
        self.expose(Value::array(values), true)
    }
    pub fn object(&mut self) -> Result<V> {
        self.vm.budget.charge(self.at, 1, 128)?;
        self.expose(Value::object(Default::default()), true)
    }
    pub fn construct(&mut self, name: &str, args: &[V]) -> Result<V> {
        let values = self.inputs(args)?;
        let v = self.vm.construct(name, values, self.at)?;
        self.expose(v, true)
    }
    pub fn call(&mut self, function: &V, args: &[V]) -> Result<V> {
        self.reentered = true;
        let f = self.input(function)?;
        let values = self.inputs(args)?;
        let v = self.vm.call(f, values, self.at)?;
        self.expose(v, false)
    }
    pub fn method(&mut self, object: &V, key: &str, args: &[V]) -> Result<V> {
        let o = self.input(object)?;
        self.reentered = true;
        let f = self.vm.get(&o, key, self.at)?;
        let values = self.inputs(args)?;
        let v = self.vm.call_with(f, values, o, self.at, false, &[])?;
        self.expose(v, false)
    }
    pub fn identity(&mut self, value: &V) -> Result<V> {
        let v = self.input(value)?;
        self.vm.observe_object(&v, self.at)?;
        let id = self.vm.identity_of(&v, self.at)?;
        self.expose(id, false)
    }
    pub fn inspect(&mut self, fragment: &V, options: &V) -> Result<V> {
        self.reentered = true;
        let f = self.input(fragment)?;
        self.vm.observe_object(&f, self.at)?;
        let options = self.input(options)?;
        let snapshot = self.vm.inspect_fragment(&f, &options, self.at)?;
        self.expose(snapshot, false)
    }
    pub fn error(&self, message: impl Into<String>) -> Error {
        Error::new(self.at, "E_HOST", message)
    }
}

#[cfg(test)]
mod tests;
