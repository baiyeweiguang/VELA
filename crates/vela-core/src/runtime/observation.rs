//! One immutable snapshot per observation. Host values never enter the source
//! namespace as mutable aliases, including values reached via destructuring.
use crate::{
    ir::{ExprKind, Field, Program, StmtKind},
    Error, Execution, Json, Result, Value,
};
use vela_stdlib::binding::Submission;

use std::{
    any::Any,
    collections::HashMap,
    rc::{Rc, Weak},
};

pub use vela_stdlib::host::Inputs;
#[derive(Default)]
pub(crate) struct Context {
    pub(crate) inspecting: bool,
    pub(crate) inspect_time: Option<f64>,
    pub(super) inspect_viewport: Option<Value>,
    pub(super) samples: HashMap<usize, crate::Env>,
    modified: HashMap<usize, Weak<dyn Any>>,
    pub(crate) stream: u64,
    pub(crate) rng_sites: std::sync::Arc<HashMap<(usize, usize), u64>>,
    // The same record can be submitted more than once. Associate context with
    // the receiving array and slot, and check the element after any edits.
    pub(super) pending_traces: Vec<(usize, Weak<dyn Any>, Submission)>,
    pub(super) child_traces:
        HashMap<usize, (Weak<dyn Any>, HashMap<usize, (Weak<dyn Any>, Submission)>)>,
    pub(super) field_keys: HashMap<(usize, usize), usize>,
    attribute_sites: HashMap<usize, (Weak<dyn Any>, HashMap<String, (usize, usize)>)>,
    frozen: HashMap<usize, Weak<dyn Any>>,
    namespaces: HashMap<usize, Weak<dyn Any>>,
}

fn address(v: &Value) -> Option<usize> {
    Some(match v {
        Value::Array(x) => Rc::as_ptr(x) as usize,
        Value::Object(x) => Rc::as_ptr(x) as usize,
        _ => return None,
    })
}

impl Execution {
    /// Forward each attribute's winning argument through **attrs, including
    /// multiple wrappers. Weak identities prevent address reuse from forging a site.
    pub(crate) fn attribute_site(&self, object: &Value, key: &str) -> Option<(usize, usize)> {
        let (owner, sites) = self.observation.attribute_sites.get(&address(object)?)?;
        owner.upgrade()?;
        sites.get(key).copied()
    }
    pub(crate) fn remember_attributes(
        &mut self,
        value: &Value,
        sites: HashMap<String, (usize, usize)>,
    ) {
        let Value::Object(map) = value else { return };
        if sites.is_empty() {
            return;
        }
        let table = &mut self.observation.attribute_sites;
        if table.len() >= 1024 && table.len().is_power_of_two() {
            table.retain(|_, (w, _)| w.strong_count() != 0);
        }
        let owner: Rc<dyn Any> = map.clone();
        table.insert(Rc::as_ptr(map) as usize, (Rc::downgrade(&owner), sites));
    }
    // Only the namespace itself is immutable. Exported arrays and objects
    // have exactly the identity and mutability they have via a named import.
    pub(crate) fn register_namespace(&mut self, value: &Value) {
        if let Value::Object(map) = value {
            let p: Rc<dyn Any> = map.clone();
            self.observation
                .namespaces
                .insert(Rc::as_ptr(map) as usize, Rc::downgrade(&p));
        }
    }
    pub(crate) fn is_namespace(&self, v: &Value) -> bool {
        address(v).is_some_and(|id| self.observation.namespaces.contains_key(&id))
    }
    pub(crate) fn freeze_input(&mut self, v: &Value) {
        let Some(id) = address(v) else { return };
        let p: Rc<dyn Any> = match v {
            Value::Array(x) => x.clone(),
            Value::Object(x) => x.clone(),
            _ => unreachable!(),
        };
        let table = &mut self.observation.frozen;
        if table.len() >= 1024 && table.len().is_power_of_two() {
            table.retain(|_, w| w.strong_count() != 0);
        }
        if table
            .insert(id, Rc::downgrade(&p))
            .is_some_and(|w| w.strong_count() > 0)
        {
            return;
        }
        match v {
            Value::Array(x) => {
                for child in x.borrow().iter() {
                    self.freeze_input(child);
                }
            }
            Value::Object(x) => {
                for child in x.borrow().values() {
                    self.freeze_input(child);
                }
            }
            _ => {}
        }
    }
    pub(crate) fn is_frozen(&self, v: &Value) -> bool {
        matches!(v,Value::Native(name) if name==vela_stdlib::binding::INPUT)
            || address(v).is_some_and(|id| {
                self.observation
                    .frozen
                    .get(&id)
                    .is_some_and(|w| w.strong_count() > 0)
            })
    }
    // A replayed initializer may recreate a whole container tree. Check
    // descendants before replay, including aliases reachable through cycles.
    pub(super) fn was_modified(&mut self, v: Value, at: usize) -> Result<bool> {
        if self.observation.modified.is_empty() || address(&v).is_none() {
            return Ok(false);
        }
        let mut pending = vec![v];
        let mut seen = std::collections::HashSet::new();
        while let Some(item) = pending.pop() {
            let Some(id) = address(&item) else { continue };
            if !seen.insert(id) {
                continue;
            }
            if self
                .observation
                .modified
                .get(&id)
                .is_some_and(|w| w.strong_count() > 0)
            {
                return Ok(true);
            }
            let mut extend = |len: usize, values: &mut dyn Iterator<Item = &Value>| -> Result<()> {
                self.budget
                    .charge(at, len + 1, 64 + len * std::mem::size_of::<Value>())?;
                pending.extend(values.filter(|v| address(v).is_some()).cloned());
                Ok(())
            };
            match item {
                Value::Array(a) => {
                    let a = a.borrow();
                    extend(a.len(), &mut a.iter())?;
                }
                Value::Object(o) => {
                    let o = o.borrow();
                    extend(o.len(), &mut o.values())?;
                }
                _ => unreachable!(),
            }
        }
        Ok(false)
    }
    pub(crate) fn require_mutable(&mut self, v: &Value, at: usize) -> Result<()> {
        self.external.check(v, at)?;
        if self.binding.facts.inspection {
            if let Some(id) = address(v) {
                let p: Rc<dyn Any> = match v {
                    Value::Object(o) => o.clone(),
                    Value::Array(a) => a.clone(),
                    _ => unreachable!(),
                };
                self.observation.modified.insert(id, Rc::downgrade(&p));
            }
        }
        if self.is_namespace(v) {
            return Err(Error::new(
                at,
                "E_READONLY",
                "Module namespaces are read-only",
            ));
        }
        if self.is_frozen(v) {
            return Err(Error::new(
                at,
                "E_READONLY",
                "Observation inputs and timeline values are read-only",
            ));
        }
        Ok(())
    }

    fn host_value(&mut self, value: &Json, depth: usize) -> Result<Value> {
        if depth > 64 {
            return Err(Error::new(
                0,
                "E_INPUT",
                "Observation inputs are nested more than 64 levels",
            ));
        }
        self.budget.charge(0, 0, 64)?;
        Ok(match value {
            Json::Null => Value::Null,
            Json::Bool(x) => Value::Bool(*x),
            Json::Number(n) => Value::Num(
                n.as_f64()
                    .filter(|x| x.is_finite())
                    .ok_or_else(|| Error::new(0, "E_INPUT", "Expected a finite number"))?,
            ),
            Json::String(s) => {
                if s.len() > self.budget.limits.string {
                    return Err(self.budget.exceeded(0, "string", s.len()));
                }
                self.budget.charge(0, 0, s.len())?;
                Value::Str(s.clone())
            }
            Json::Array(items) => {
                if items.len() > self.budget.limits.array {
                    return Err(self.budget.exceeded(0, "array", items.len()));
                }
                Value::array(
                    items
                        .iter()
                        .map(|x| self.host_value(x, depth + 1))
                        .collect::<Result<_>>()?,
                )
            }
            Json::Object(fields) => {
                if fields.len() > self.budget.limits.array {
                    return Err(self.budget.exceeded(0, "array", fields.len()));
                }
                Value::object(
                    fields
                        .iter()
                        .map(|(name, x)| {
                            if name == "__proto__" {
                                return Err(Error::new(
                                    0,
                                    "E_INPUT",
                                    "Invalid observation property __proto__",
                                ));
                            }
                            self.budget.charge(0, 0, name.len())?;
                            Ok((name.clone(), self.host_value(x, depth + 1)?))
                        })
                        .collect::<Result<_>>()?,
                )
            }
        })
    }

    // A conditional instance draws from a child stream, so taking a branch
    // never consumes the next sample of its caller. Structural ordinals,
    // rather than byte offsets, survive reformatting.
    pub(crate) fn choice<T>(
        &mut self,
        at: usize,
        instance: u64,
        run: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if self.observation.rng_sites.is_empty() || !self.binding.deps(self.file, at).dynamic() {
            return run(self);
        }
        let key = |file: usize, at: usize| {
            self.observation
                .rng_sites
                .get(&(file, at))
                .copied()
                .unwrap_or(0)
        };
        let mix = |a: u64, b: u64| {
            a.rotate_left(13)
                .wrapping_add(b)
                .wrapping_mul(0x9e3779b97f4a7c15)
        };
        let old = (self.observation.stream, self.random.random_position);
        let mut stream = mix(old.0, key(self.file, at));
        for (i, (_, pos)) in self.stack.iter().enumerate() {
            stream = mix(
                stream,
                key(self.call_files.get(i).copied().unwrap_or(self.file), *pos),
            );
        }
        self.observation.stream = mix(stream, instance.wrapping_add(1));
        self.random.random_position = 0;
        let result = run(self);
        (self.observation.stream, self.random.random_position) = old;
        result
    }

    pub(crate) fn register_sites(&mut self, file: usize, p: &Program) {
        use crate::ir::walk;
        let mut stack = Vec::new();
        walk::block(&mut stack, &p.block);
        let mut ordinal = (file as u64) << 32;
        walk::walk(stack, |item| {
            ordinal += 1;
            let at = match item {
                walk::Item::E(e) => e.at,
                walk::Item::S(s) => s.at,
            };
            std::sync::Arc::make_mut(&mut self.observation.rng_sites).insert((file, at), ordinal);
            true
        });
    }

    pub(crate) fn bind_inputs(&mut self, program: &Program) -> Result<()> {
        let inputs = &self.options.inputs;
        let size = inputs
            .viewport
            .or_else(|| intrinsic(program))
            .unwrap_or([300, 150]);
        if size.contains(&0) {
            return Err(Error::new(0, "E_INPUT", "Expected a positive viewport"));
        }
        let viewport = Value::object(
            [
                ("width".into(), Value::Num(size[0] as f64)),
                ("height".into(), Value::Num(size[1] as f64)),
            ]
            .into_iter()
            .collect(),
        );
        self.freeze_input(&viewport);
        self.globals.define("viewport", viewport, false);
        if let Some(value) = self
            .options
            .inputs
            .library_value(self.binding.facts.inputs.library())
        {
            let view = self.host_value(&value, 0)?;
            self.freeze_input(&view);
            self.library_input = view;
        }
        let state = match self.options.inputs.state.clone() {
            Some(map) => self.host_value(&Json::Object(map), 0)?,
            None => Value::object(Default::default()),
        };
        self.freeze_input(&state);
        self.globals.define("state", state, false);
        Ok(())
    }
}

// Top-level expressions before the root can see an explicitly supplied
// viewport or a literal intrinsic canvas without running the root twice.
fn intrinsic(program: &Program) -> Option<[u32; 2]> {
    let s = program
        .block
        .code
        .iter()
        .find(|s| matches!(&s.kind, StmtKind::Element(k,..) if k=="svg"))?;
    let StmtKind::Element(_, fields, _) = &s.kind else {
        return None;
    };
    let mut root = crate::Node::new("svg", s.at);
    for f in fields {
        let (key, v) = match f {
            Field::Arg(v) => ("viewBox", v),
            Field::Named(k, _, v) if matches!(k.as_str(), "viewBox" | "width" | "height") => {
                (k.as_str(), v)
            }
            _ => continue,
        };
        let s = match &v.kind {
            ExprKind::Str(x) | ExprKind::Bare(x, _) => x.to_string(),
            ExprKind::Num(n) => n.to_string(),
            _ => continue,
        };
        root.attrs.insert(key.into(), s);
    }
    crate::svg::viewport::viewport(&root, s.at)
        .ok()
        .map(|v| v.size.map(|x| x.ceil() as u32))
}

impl Execution {
    /// Emit into an isolated document with the caller's budget. Reject operations
    /// which could escape the snapshot through captured state or the host.
    pub(crate) fn inspect_fragment(
        &mut self,
        fragment: &Value,
        options: &Value,
        at: usize,
    ) -> Result<Value> {
        if !matches!(fragment, Value::Fragment(_)) {
            return Err(Error::new(at, "E_FRAGMENT", "inspect expects a fragment"));
        }
        let time = match options {
            Value::Undefined => None,
            Value::Object(map) => match map.borrow().get("time") {
                Some(Value::Num(t)) if t.is_finite() => Some(*t),
                None => None,
                _ => return Err(Error::new(at, "E_INPUT", "Expected finite inspection time")),
            },
            _ => return Err(Error::new(at, "E_INPUT", "Expected inspection options")),
        };
        let mut vm = Execution::new(self.options.clone());
        vm.options.numeric = false;
        if let Value::Object(options) = options {
            if let Some(v) = options.borrow().get("viewport") {
                let dimensions = match v {
                    Value::Array(a) if a.borrow().len() == 2 => {
                        let a = a.borrow();
                        [a[0].as_num(), a[1].as_num()]
                    }
                    Value::Object(o) => {
                        ["width", "height"].map(|key| o.borrow().get(key).and_then(Value::as_num))
                    }
                    _ => [None, None],
                };
                let [Some(w), Some(h)] = dimensions.map(|v| {
                    v.filter(|x| {
                        x.is_finite() && *x > 0. && *x <= u32::MAX as f64 && x.fract() == 0.
                    })
                }) else {
                    return Err(Error::new(
                        at,
                        "E_INPUT",
                        "Expected positive integer viewport width and height",
                    ));
                };
                vm.options.inputs.viewport = Some([w as u32, h as u32]);
                let view = Value::object(
                    [
                        ("width".into(), Value::Num(w)),
                        ("height".into(), Value::Num(h)),
                    ]
                    .into(),
                );
                vm.freeze_input(&view);
                vm.observation.inspect_viewport = Some(view);
            }
        }
        // Host properties are read through the bound input, not the lexical
        // environment. Share its frozen value just as we share captured state.
        vm.library_input = self.library_input.clone();
        vm.providers = self.providers;
        vm.file = self.file;
        vm.logical = self.logical.clone();
        vm.inspect_root(fragment, at)?;
        vm.binding.facts = self.binding.facts.clone();
        vm.external.tape = self.external.tape.reader();
        vm.observation.inspecting = true;
        vm.observation.modified = self.observation.modified.clone();
        vm.observation.inspect_time = time;
        vm.observation.namespaces = self.observation.namespaces.clone();
        vm.document.parents.push(crate::Node::new("g", at));
        vm.document.preceding.push(vec![]);
        vm.document
            .actual_ns
            .push([(String::new(), crate::svg::SVG.to_owned())].into());
        vm.document.canvas_active = true;
        vm.document.canvas = self.document.canvas.clone();
        vm.document
            .canvas
            .insert("xmlns".into(), crate::svg::SVG.into());
        vm.options.steps = false;
        vm.options.observe = false;
        std::mem::swap(&mut vm.sources, &mut self.sources);
        std::mem::swap(&mut vm.budget, &mut self.budget);
        let result = (|| {
            let Value::Fragment(f) = fragment else {
                unreachable!()
            };
            let value = if let Some((file, expression, scope)) = f.recipe.borrow().as_deref() {
                vm.file = *file;
                vm.eval(expression, scope)?
            } else {
                fragment.clone()
            };
            vm.emit_fragment(value, at)
        })();
        std::mem::swap(&mut vm.budget, &mut self.budget);
        std::mem::swap(&mut vm.sources, &mut self.sources);
        result?;
        use crate::builtins::Matrix;
        fn snapshot(
            vm: &mut Execution,
            nodes: &[crate::Node],
            depth: usize,
            parent: &Matrix,
        ) -> Result<Vec<Json>> {
            use svgtypes::{SimplePathSegment as P, SimplifyingPathParser};
            let mut output = Vec::new();
            for n in nodes {
                if depth > 30 {
                    return Err(Error::new(
                        n.at,
                        "E_INPUT",
                        "Snapshot exceeds nesting limit",
                    ));
                }
                let chars = n.attrs.values().map(String::len).sum::<usize>();
                vm.budget.charge(n.at, 1 + chars, 256 + chars)?;
                let mut geometry = crate::svg::signature(n.local())
                    .iter()
                    .filter_map(|&key| {
                        let v = n.attrs.get(key)?;
                        Some((
                            key.to_owned(),
                            v.parse::<f64>()
                                .map(Json::from)
                                .unwrap_or_else(|_| Json::from(v.clone())),
                        ))
                    })
                    .collect::<serde_json::Map<_, _>>();
                if n.local() == "path" {
                    if let Some(d) = n.attrs.get("d") {
                        let mut segments = vec![];
                        for part in SimplifyingPathParser::from(d.as_str()) {
                            vm.budget.charge(n.at, 1, 192)?;
                            let part = part.map_err(|_| {
                                Error::new(n.at, "E_SVG_VALUE", "Invalid path in fragment")
                            })?;
                            segments.push(match part {
                                P::MoveTo { x, y } => serde_json::json!(["M", x, y]),
                                P::LineTo { x, y } => serde_json::json!(["L", x, y]),
                                P::CurveTo {
                                    x1,
                                    y1,
                                    x2,
                                    y2,
                                    x,
                                    y,
                                } => serde_json::json!(["C", x1, y1, x2, y2, x, y]),
                                P::Quadratic { x1, y1, x, y } => {
                                    serde_json::json!(["Q", x1, y1, x, y])
                                }
                                P::ClosePath => serde_json::json!(["Z"]),
                            });
                        }
                        geometry.insert("segments".into(), Json::Array(segments));
                    }
                }
                if let Some(points) = n
                    .attrs
                    .get("points")
                    .filter(|_| matches!(n.local(), "polygon" | "polyline"))
                {
                    let mut vertices = vec![];
                    for (x, y) in svgtypes::PointsParser::from(points.as_str()) {
                        vm.budget.charge(n.at, 1, 64)?;
                        vertices.push(serde_json::json!([x, y]));
                    }
                    geometry.insert("vertices".into(), Json::Array(vertices));
                }
                let matrix = if let Some(t) = n.attrs.get("transform") {
                    parent.mul(&Matrix::parse(t, n.at)?, n.at)?
                } else {
                    parent.clone()
                };
                let children = snapshot(vm, &n.children, depth + 1, &matrix)?;
                output.push(
                    serde_json::json!({"kind":n.name,"attributes":n.attrs,"geometry":geometry,
                    "transform":n.attrs.get("transform"),"matrix":matrix.affine2d(n.at)?,
                    "source":{"file":n.file,"offset":n.at,"calls":n.calls,"callFiles":n.call_files},
                    "children":children}),
                );
            }
            Ok(output)
        }
        let tree =
            serde_json::json!({"children":snapshot(self,&vm.document.nodes,0,&Matrix::default())?});
        let value = self.host_value(&tree, 0)?;
        // Insert typed names after conversion. JSON and XML carry no logical handles.
        fn attach(v: &Value, nodes: &[crate::Node]) {
            if let Value::Array(items) = v.field("children") {
                for (item, n) in items.borrow().iter().zip(nodes) {
                    if let (Value::Object(o), Some(p)) = (item, &n.placement) {
                        if let Value::Object(m) = super::logical::metadata(p) {
                            o.borrow_mut().extend(m.borrow().clone());
                        }
                    }
                    attach(item, &n.children);
                }
            }
        }
        attach(&value, &vm.document.nodes);
        if let (Value::Object(o), Ok(id)) = (&value, self.identity_of(fragment, at)) {
            o.borrow_mut().insert("sourceIdentity".into(), id);
        }
        self.freeze_input(&value);
        Ok(value)
    }
}
