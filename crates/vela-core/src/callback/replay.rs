//! Only detached results travel to replay workers. Never put a callback,
//! lexical cell or VM handle in an immutable scene.
use super::*;
use std::sync::Arc;

#[derive(Clone, PartialEq)]
enum Atom {
    Undefined,
    Null,
    Bool(bool),
    Number(u64),
    String(String),
    Units(Vec<u16>),
    Typed(char, Vec<u8>),
    Bytes(Vec<u8>),
}
impl Atom {
    fn take(v: &Value) -> Option<Self> {
        Some(match v {
            Value::Undefined => Self::Undefined,
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(*b),
            Value::Num(n) => Self::Number(n.to_bits()),
            Value::Str(s) => Self::String(s.clone()),
            Value::Units(u) => Self::Units(u.to_vec()),
            Value::Bytes(b) => Self::Bytes(b.to_vec()),
            Value::Typed(a) => Self::Typed(a.kind, a.data.to_vec()),
            _ => return None,
        })
    }
    fn value(&self) -> Value {
        match self {
            Self::Undefined => Value::Undefined,
            Self::Null => Value::Null,
            Self::Bool(b) => Value::Bool(*b),
            Self::Number(n) => Value::Num(f64::from_bits(*n)),
            Self::String(s) => Value::Str(s.clone()),
            Self::Units(v) => Value::from_units(v.clone()),
            Self::Bytes(b) => Value::Bytes(Arc::new(b.clone()).into()),
            Self::Typed(kind, data) => Value::Typed(
                vela_stdlib::TypedArray {
                    kind: *kind,
                    data: data.clone().into(),
                }
                .into(),
            ),
        }
    }
}
#[derive(Clone)]
pub(super) struct Entry {
    site: (usize, usize, usize),
    path: Vec<(usize, usize)>,
    inputs: Option<Vec<Atom>>,
    output: Option<Atom>,
    cost: (usize, usize),
}
#[derive(Default, Clone)]
pub(crate) struct Tape {
    entries: Arc<Vec<Entry>>,
    cursor: Option<usize>,
}
impl Tape {
    pub(crate) fn reader(&self) -> Self {
        Self {
            entries: self.entries.clone(),
            cursor: Some(0),
        }
    }
    pub(super) fn reading(&self) -> bool {
        self.cursor.is_some()
    }
    pub(crate) fn finish(&self) -> Result<()> {
        if let Some(e) = self.cursor.and_then(|i| self.entries.get(i)) {
            let mut error = changed(e.site.2);
            error.file = Some(e.site.1);
            return Err(error);
        }
        Ok(())
    }
}
fn changed(at: usize) -> Error {
    Error::new(at,"E_STAGE_EFFECT","External replay requires the same call and scalar arguments, without writes or VM reentry, and a detached result")
}
impl Execution {
    pub(super) fn external_entry(
        &self,
        slot: usize,
        args: &[Value],
        at: usize,
        writable: &[usize],
    ) -> Entry {
        Entry {
            site: (
                slot,
                self.call_files.last().copied().unwrap_or(self.file),
                at,
            ),
            path: self
                .call_files
                .iter()
                .copied()
                .zip(self.stack.iter().map(|s| s.1))
                .collect(),
            // Reference arguments may be aliased or captured. Even byte equality
            // cannot prove that their identity and sharing pattern are unchanged.
            inputs: if writable.is_empty() && args.iter().all(|v| v.identity().is_none()) {
                args.iter().map(Atom::take).collect()
            } else {
                None
            },
            cost: (self.budget.steps, self.budget.allocated),
            output: None,
        }
    }
    pub(super) fn record_external(&mut self, mut entry: Entry, v: &Value, can_replay: bool) {
        entry.cost = (
            self.budget.steps.saturating_sub(entry.cost.0),
            self.budget.allocated.saturating_sub(entry.cost.1),
        );
        if can_replay && entry.inputs.is_some() {
            entry.output = Atom::take(v);
        }
        Arc::make_mut(&mut self.external.tape.entries).push(entry);
    }
    pub(super) fn replay_external(&mut self, request: Entry) -> Result<Value> {
        let fail = || changed(request.site.2);
        let tape = &mut self.external.tape;
        let e = if self.observation.inspecting {
            // Inspection starts at a fragment, outside the original stack.
            // Ambiguous sites must not choose an arbitrary earlier result.
            let mut matches = tape.entries.iter().filter(|e| e.site == request.site);
            let found = matches.next().ok_or_else(fail)?;
            if matches.next().is_some() {
                return Err(fail());
            }
            found
        } else {
            let cursor = tape.cursor.as_mut().ok_or_else(fail)?;
            let e = tape.entries.get(*cursor).ok_or_else(fail)?;
            if e.path != request.path || e.site != request.site {
                return Err(fail());
            }
            *cursor += 1;
            e
        };
        if e.inputs.is_none() || e.inputs != request.inputs {
            return Err(fail());
        }
        let output = e.output.as_ref().ok_or_else(fail)?;
        self.budget.charge(request.site.2, e.cost.0, e.cost.1)?;
        Ok(output.value())
    }
}
