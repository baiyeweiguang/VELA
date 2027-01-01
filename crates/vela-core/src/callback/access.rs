//! Pin every protected allocation until the callback unwinds. Walking only
//! data edges preserves the ability to call a closure with private state.
use super::*;

#[derive(Default)]
pub(super) struct Access {
    entries: HashMap<usize, (bool, Value)>,
}
impl Access {
    fn visit(&mut self, vm: &mut Execution, root: &Value, write: bool, at: usize) -> Result<()> {
        let mut stack = vec![root.clone()];
        while let Some(v) = stack.pop() {
            let Some(id) = v.identity() else { continue };
            if let Some((old, _)) = self.entries.get(&id) {
                if *old != write {
                    return Err(Error::new(
                        at,
                        "E_READONLY",
                        "Conflicting writable and read-only aliases",
                    ));
                }
                continue;
            }
            if write {
                vm.external.check(&v, at)?;
            }
            vm.budget.charge(at, 1, 96)?;
            let mut add = |child: &Value| -> Result<()> {
                vm.budget.charge(at, 1, 0)?;
                if child.identity().is_some() {
                    stack.push(child.clone());
                }
                Ok(())
            };
            let busy = |_| Error::new(at, "E_READONLY", "Borrowed external argument");
            match &v {
                Value::Array(a) => a
                    .try_borrow()
                    .map_err(busy)?
                    .iter()
                    .try_for_each(&mut add)?,
                Value::Object(o) => o
                    .try_borrow()
                    .map_err(busy)?
                    .values()
                    .try_for_each(&mut add)?,
                Value::Collection(c) => c
                    .try_borrow()
                    .map_err(busy)?
                    .references()
                    .try_for_each(&mut add)?,
                Value::Cursor(c) => add(&c.try_borrow().map_err(busy)?.source)?,
                _ => {}
            }
            self.entries.insert(id, (write, v));
        }
        Ok(())
    }
    pub(super) fn arguments(
        vm: &mut Execution,
        args: &[Value],
        writes: &[usize],
        at: usize,
    ) -> Result<Self> {
        let mut access = Self::default();
        for (i, v) in args.iter().enumerate() {
            access.visit(vm, v, writes.contains(&i), at)?;
        }
        // Keep object identity independent of byte overlap. Sort half-open
        // intervals by owner and start. Only earlier opposite grants matter.
        if !writes.is_empty()
            && access
                .entries
                .values()
                .any(|(write, v)| *write && buffer::window(v).is_some())
        {
            let mut ranges = Vec::new();
            let outer = vm
                .external
                .access
                .iter()
                .flat_map(|a| a.entries.values())
                .filter(|(write, _)| !write);
            for (write, v) in access.entries.values().chain(outer) {
                let Some((owner, start, len)) = buffer::window(v) else {
                    continue;
                };
                if len == 0 {
                    continue;
                }
                vm.budget.charge(at, 1, 32)?;
                ranges.push((
                    std::sync::Arc::as_ptr(owner) as usize,
                    start,
                    start + len,
                    *write as usize,
                ));
            }
            ranges.sort_unstable();
            let mut last = None;
            let mut ends = [0; 2];
            for (owner, start, end, mode) in ranges {
                if last != Some(owner) {
                    ends = [0; 2];
                    last = Some(owner);
                }
                if start < ends[1 - mode] {
                    return Err(Error::new(
                        at,
                        "E_READONLY",
                        "Conflicting overlapping binary arguments",
                    ));
                }
                ends[mode] = ends[mode].max(end);
            }
        }
        Ok(access)
    }
}
impl State {
    pub(crate) fn check(&self, v: &Value, at: usize) -> Result<()> {
        if let Some(id) = v.identity() {
            if self
                .access
                .iter()
                .any(|a| matches!(a.entries.get(&id), Some((false, _))))
            {
                return Err(Error::new(at, "E_READONLY", "Read-only external argument"));
            }
        }
        Ok(())
    }
}
impl Context<'_> {
    pub(super) fn protect(&mut self, v: &Value) -> Result<()> {
        let Some(id) = v.identity() else {
            return Ok(());
        };
        if !self
            .vm
            .external
            .access
            .last()
            .unwrap()
            .entries
            .contains_key(&id)
        {
            let read = Access::arguments(self.vm, std::slice::from_ref(v), &[], self.at)?;
            let current = self.vm.external.access.last_mut().unwrap();
            for (id, entry) in read.entries {
                current.entries.entry(id).or_insert(entry);
            }
        }
        Ok(())
    }
    pub(super) fn expose(&mut self, v: Value, owned: bool) -> Result<InstanceValue> {
        if let Some(id) = v.identity() {
            if !owned {
                self.protect(&v)?;
            }
            self.vm.observe_object(&v, self.at)?;
            let access = self.vm.external.access.last_mut().unwrap();
            access
                .entries
                .entry(id)
                .or_insert_with(|| (owned, v.clone()));
            if let Some(handle) = self.aliases.get(&id) {
                return Ok(handle.clone());
            }
            let handle = self.local.output(v);
            self.aliases.insert(id, handle.clone());
            return Ok(handle);
        }
        if matches!(v, Value::Unset) {
            return Err(Error::new(
                self.at,
                "E_UNINITIALIZED",
                "Uninitialized external value",
            ));
        }
        Ok(self.local.output(v))
    }
}
