//! Single-threaded host calls into a linked library. Only the immutable
//! program is shared. Sampling a scene never goes through this interface.
use super::*;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

type Table = RefCell<HashMap<usize, Value>>;
#[derive(Default)]
pub(crate) struct Roots(std::cell::OnceCell<Rc<Table>>);

/// Last clone releases the root. A weak table reference cannot keep a retired
/// execution alive. Its allocation cannot be reused while any handle exists.
#[derive(Clone, Debug)]
pub struct Handle(Rc<Key>);
#[derive(Debug)]
struct Key {
    table: Weak<Table>,
}
impl Drop for Key {
    fn drop(&mut self) {
        if let Some(table) = self.table.upgrade() {
            table.borrow_mut().remove(&(self as *const _ as usize));
        }
    }
}

#[derive(Clone, Debug)]
pub enum InstanceValue {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Handle(Handle),
}

impl Roots {
    pub(crate) fn resolve(&self, handle: &Handle) -> Result<Value> {
        if let Some(table) = self
            .0
            .get()
            .filter(|t| handle.0.table.ptr_eq(&Rc::downgrade(t)))
        {
            if let Some(value) = table.borrow().get(&(Rc::as_ptr(&handle.0) as usize)) {
                return Ok(value.clone());
            }
        }
        Err(Error::new(
            0,
            "E_TYPE",
            "Foreign or expired instance handle",
        ))
    }

    pub(crate) fn output(&self, value: Value) -> InstanceValue {
        match value {
            Value::Undefined => InstanceValue::Undefined,
            Value::Null => InstanceValue::Null,
            Value::Bool(b) => InstanceValue::Bool(b),
            Value::Num(n) => InstanceValue::Number(n),
            Value::Str(s) => InstanceValue::String(s),
            value => {
                let table = self.0.get_or_init(Default::default);
                let key = Rc::new(Key {
                    table: Rc::downgrade(table),
                });
                table.borrow_mut().insert(Rc::as_ptr(&key) as usize, value);
                InstanceValue::Handle(Handle(key))
            }
        }
    }
}
/// Writes and random draws survive failed calls. Stdout is staged for the
/// latest successful boundary only. Drop (or close) invalidates all handles.
pub struct ProgramInstance {
    program: Program,
    vm: Execution,
    exports: HashMap<String, Value>,
    allowance: usize,
    remaining: usize,
    last_collection: Option<(usize, usize, usize)>,
}

impl ProgramInstance {
    /// Each initialization and call has its own Options.limits. Additionally,
    /// allocation_allowance caps cumulative VM allocation charges until reset.
    /// This conservative circuit breaker does not estimate live bytes or RSS.
    pub fn new(program: &Program, options: Options, allocation_allowance: usize) -> Result<Self> {
        Self::with_externs(
            program,
            options,
            allocation_allowance,
            &ExternRegistry::default(),
        )
    }

    pub fn with_externs(
        program: &Program,
        mut options: Options,
        allocation_allowance: usize,
        registry: &ExternRegistry,
    ) -> Result<Self> {
        if !program.is_library() {
            return Err(Error::new(
                0,
                "E_MODULE",
                "An instance requires a library entry",
            ));
        }
        if options.limits.steps == usize::MAX {
            if let Some(error) = &program.0.facts.metered_loop {
                return Err(error.clone());
            }
        }
        options.steps = false;
        options.snapshots = false;
        options.observe = false;
        // Library callbacks may exchange domain values. Providers use lazy,
        // instance-local state; the CLI script host stays unchanged.
        let mut vm = if program.0.facts.externs.is_empty() {
            Execution::script(options)
        } else {
            Execution::new(options)
        };
        vm.set_externs(registry);
        vm.budget.limits.allocation = vm.budget.limits.allocation.min(allocation_allowance);
        vm.start_program(Target::Script, program)?;
        let entry = vm.initialize_script(program)?;
        let mut exports = HashMap::new();
        for name in &program.entry().exports {
            let value = entry.get(name, 0)?;
            if Self::callable(&value) {
                exports.insert(name.clone(), value);
            }
        }
        drop(entry);
        let remaining = allocation_allowance.saturating_sub(vm.budget.allocated);
        let mut instance = Self {
            program: program.clone(),
            vm,
            exports,
            allowance: allocation_allowance,
            remaining,
            last_collection: None,
        };
        instance.boundary();
        Ok(instance)
    }

    fn callable(v: &Value) -> bool {
        matches!(v,Value::Function(f) if !f.is_macro)
    }

    /// Reinitialize atomically. On failure the previous generation survives.
    pub fn reset(&mut self) -> Result<()> {
        *self = Self::with_externs(
            &self.program,
            self.vm.options.clone(),
            self.allowance,
            &self.vm.host.externs.registry,
        )?;
        Ok(())
    }

    pub fn close(self) {}

    pub fn take_stdout(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.vm.host.stdout)
    }

    pub fn remaining_allocation(&self) -> usize {
        self.remaining
    }

    /// Replace the cancellation check for subsequent calls. Reset removes it.
    pub fn set_cancel(&mut self, cancel: Option<Box<dyn FnMut() -> Result<bool>>>) {
        self.vm.budget.cancel = cancel;
    }

    /// Time in seconds is supplied explicitly on every call, including callbacks.
    pub fn call(&mut self, name: &str, args: &[InstanceValue], time: f64) -> Result<InstanceValue> {
        let function = self
            .exports
            .get(name)
            .cloned()
            .ok_or_else(|| Error::new(0, "E_MODULE", "Expected an exported function"));
        self.invoke(function, args, time)
    }

    pub fn call_handle(
        &mut self,
        handle: &Handle,
        args: &[InstanceValue],
        time: f64,
    ) -> Result<InstanceValue> {
        self.invoke(self.vm.external.roots.resolve(handle), args, time)
    }

    fn invoke(
        &mut self,
        function: Result<Value>,
        args: &[InstanceValue],
        time: f64,
    ) -> Result<InstanceValue> {
        self.outer(time, |vm| {
            let f = function?;
            if !Self::callable(&f) {
                return Err(Error::new(0, "E_TYPE", "Expected a function handle"));
            }
            vm.budget.capacity(args.len(), 0, args.len())?;
            let values = args
                .iter()
                .map(|arg| vm.host_input(arg, 0))
                .collect::<Result<_>>()?;
            vm.call(f, values, 0)
        })
    }

    /// Open a fresh top-level scope to inspect retained values or build an
    /// argument. Only the returned value and explicit retains outlive it.
    pub fn with_values(
        &mut self,
        time: f64,
        run: impl FnOnce(&mut crate::callback::Context<'_>) -> Result<InstanceValue>,
    ) -> Result<InstanceValue> {
        self.outer(time, |vm| vm.value_scope(run))
    }

    fn outer(
        &mut self,
        time: f64,
        run: impl FnOnce(&mut Execution) -> Result<Value>,
    ) -> Result<InstanceValue> {
        self.vm.host.stdout.clear();
        let mut limits = self.vm.options.limits.clone();
        limits.allocation = limits.allocation.min(self.remaining);
        self.vm.budget = runtime::Budget {
            limits,
            cancel: self.vm.budget.cancel.take(),
            ..Default::default()
        };
        let result = (|| {
            if !time.is_finite() {
                return Err(Error::new(0, "E_INPUT", "Expected finite time"));
            }
            self.vm.globals.set("time", Value::Num(time), 0, true)?;
            run(&mut self.vm)
        })();
        let result = self.vm.budget.callback_error.take().map_or(result, Err);
        self.remaining = self.remaining.saturating_sub(self.vm.budget.allocated);
        if result.is_err() {
            self.vm.host.stdout.clear();
        }
        self.boundary();
        result.map(|value| self.vm.external.roots.output(value))
    }

    fn boundary(&mut self) {
        debug_assert!(self.vm.stack.is_empty() && self.vm.call_files.is_empty());
        self.last_collection = self.vm.maybe_collect();
    }

    /// Candidates, retained candidates and disconnected destinations at the
    /// latest boundary. None means no completed collection there.
    pub fn last_collection(&self) -> Option<(usize, usize, usize)> {
        self.last_collection
    }

    /// Request an idle collection, e.g. after dropping a batch of handles.
    pub fn collect(&mut self) -> Option<(usize, usize, usize)> {
        self.last_collection = self.vm.force_collect();
        self.last_collection
    }
}

#[cfg(test)]
#[test]
fn cached_reads_follow_alias_writes() {
    let path = std::env::temp_dir().join(format!("vela-r2-cache-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let program = Execution::script(Options::default())
        .prepare(
            r#"vela! 0.9;
        const state={color:"red"}; const alias=state;
        export function read(){return state.color;}
        export function paint(c){alias.color=c;}"#,
        )
        .unwrap();
    let opts = Options {
        cache: Some(path.clone()),
        ..Default::default()
    };
    let mut a = ProgramInstance::new(&program, opts.clone(), usize::MAX).unwrap();
    let mut b = ProgramInstance::new(&program, opts, usize::MAX).unwrap();
    let read = |m: &mut ProgramInstance, color: &str| {
        assert!(matches!(m.call("read",&[],0.).unwrap(),InstanceValue::String(s) if s==color))
    };
    for color in ["red", "blue"] {
        read(&mut a, color);
        read(&mut a, color);
        a.call("paint", &[InstanceValue::String("blue".into())], 0.)
            .unwrap();
    }
    assert_eq!(a.vm.cache_stats["function_hits"], 2);
    read(&mut b, "red");
    std::fs::remove_dir_all(path).unwrap();
}
