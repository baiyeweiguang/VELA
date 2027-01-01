//! Container identity belongs to the allocation, not to the name used to
//! reach it. A shallow copy gets its own record but retains its children's
//! identities. A conditional reference can denote several allocations.
use super::*;

#[derive(Default, Clone)]
pub(super) struct Object<'a> {
    id: usize,
    pub members: BTreeMap<Cow<'a, str>, Fact<'a>>,
    pub unknown: Option<Fact<'a>>,
    pub targets: Vec<usize>,
    parents: Vec<usize>,
    writes: Deps,
    pub written: usize,
    grown: usize,
}

impl<'a> Object<'a> {
    pub(super) fn array(item: Fact<'a>) -> Self {
        Self {
            unknown: Some(item),
            ..Self::default()
        }
    }
}

impl<'a> Pass<'a> {
    fn object_mut(&mut self, id: usize) -> &mut Object<'a> {
        let object = &mut self.objects[id];
        if let Some(event) = self.audio.as_mut().filter(|e| id < e.objects) {
            event.saved.entry(id).or_insert_with(|| object.clone());
        }
        object
    }

    pub(super) fn current(&self, value: Fact<'a>) -> Fact<'a> {
        match value.fields {
            Some(i) => value.with(self.objects[i].writes),
            None => value,
        }
    }

    pub(super) fn allocate(&mut self, mut value: Fact<'a>, mut object: Object<'a>) -> Fact<'a> {
        let i = self.objects.len();
        for child in object
            .members
            .values()
            .chain(&object.unknown)
            .filter_map(|v| v.fields)
            .chain(object.targets.iter().copied())
        {
            self.object_mut(child).parents.push(i);
        }
        object.id = i;
        value.fields = Some(i);
        self.objects.push(object);
        value
    }

    pub(super) fn grew(&self, value: Fact<'a>, before: usize) -> bool {
        value.fields.is_some_and(|id| {
            self.targets(id)
                .iter()
                .any(|&i| self.objects[i].grown > before)
        })
    }
    fn targets(&self, i: usize) -> &[usize] {
        let object = &self.objects[i];
        if object.targets.is_empty() {
            std::slice::from_ref(&object.id)
        } else {
            &object.targets
        }
    }

    // Keep the callable and reference alternatives in addition to scalar
    // bounds. Losing either at a branch can hide a later observation.
    pub(super) fn merge(&mut self, values: &[Fact<'a>], at: usize) -> Result<Fact<'a>> {
        let Some((&first, rest)) = values.split_first() else {
            return Ok(Fact::default());
        };
        if rest.is_empty() {
            return Ok(self.current(first));
        }
        let mut result = self.current(first);
        for &v in rest {
            result = result.either(self.current(v));
        }
        if result.fields.is_none() {
            let mut targets = BTreeSet::new();
            for id in values.iter().filter_map(|v| v.fields) {
                self.work += self.targets(id).len();
                self.visit(at)?;
                targets.extend(self.targets(id).iter().copied());
            }
            match targets.len() {
                0 => (),
                1 => result.fields = targets.first().copied(),
                _ => {
                    result = self.allocate(
                        result,
                        Object {
                            targets: targets.into_iter().collect(),
                            ..Default::default()
                        },
                    )
                }
            }
        }
        if let Some(kind) = self.callback_set(values.iter().map(|v| v.kind), at)? {
            result.kind = kind;
        }
        Ok(result)
    }

    pub(super) fn member(
        &mut self,
        object: Fact<'a>,
        name: Option<&str>,
        at: usize,
    ) -> Result<Option<Fact<'a>>> {
        let Some(i) = object.fields else {
            return Ok(None);
        };
        let mut items = Vec::new();
        for &index in self.targets(i) {
            let o = &self.objects[index];
            if let Some(key) = name {
                items.extend(o.members.get(key).copied());
            } else {
                items.extend(o.members.values().copied());
            }
            items.extend(o.unknown);
        }
        self.work += items.len() + self.targets(i).len();
        self.visit(at)?;
        if items.is_empty() {
            Ok(None)
        } else {
            self.merge(&items, at).map(Some)
        }
    }

    pub(super) fn store(
        &mut self,
        receiver: Fact<'a>,
        key: Option<Cow<'a, str>>,
        value: Fact<'a>,
        grow: bool,
        at: usize,
    ) -> Result<()> {
        let Some(i) = receiver.fields else {
            return Ok(());
        };
        for id in self.targets(i).to_vec() {
            self.visit(at)?;
            if self.audio.is_none()
                && self
                    .active
                    .last()
                    .is_some_and(|call| call.dynamic && id < call.objects)
            {
                return Err(self.error(
                    at,
                    "E_STAGE_EFFECT",
                    "An observation function cannot modify an external object through an alias",
                ));
            }
            if self.audio.is_none() && self.fragment_boundary.is_some_and(|first| id < first) {
                return Err(self.error(
                    at,
                    "E_STAGE_EFFECT",
                    "Cannot modify an object captured by a fragment",
                ));
            }
            let old = match key.as_deref() {
                Some(k) => self.objects[id].members.get(k).copied(),
                None => self.objects[id].unknown,
            };
            let next = if let Some(old) = old {
                self.merge(&[old, value], at)?
            } else {
                value
            };
            if let Some(child) = next.fields {
                self.object_mut(child).parents.push(id);
            }
            let stamp = self.work;
            let o = self.object_mut(id);
            if let Some(k) = &key {
                o.members.insert(k.clone(), next);
            } else {
                o.unknown = Some(next);
            }
            if grow {
                o.grown = stamp;
            }
            // Container graphs can be cyclic. Visit each affected ancestor
            // once per write and charge the walk to the analysis budget.
            let mut stack = vec![id];
            while let Some(i) = stack.pop() {
                self.visit(at)?;
                let o = self.object_mut(i);
                if o.written == stamp {
                    continue;
                }
                o.written = stamp;
                o.writes |= value.deps.inputs() | Deps::LOCAL;
                stack.extend(o.parents.iter().copied());
            }
        }
        Ok(())
    }
}
