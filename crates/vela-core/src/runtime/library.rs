//! Evaluate library requests in the live lexical environment and commit
//! validated 2D output atomically. The library never re-enters the parser.
use crate::{
    ir::{Block, Field},
    model::Path2D,
    svg::{self},
    Attrs, Env, Execution, Json, Node, Options, Result, Value,
};
use vela_stdlib::vector::Stats;
use vela_stdlib::{
    binding::{Counters, Host, Origins, State},
    host::{Budget, RenderTimings, Resources},
    ports::Ports,
};
impl Resources for Execution {
    fn options(&self) -> &Options {
        &self.options
    }
    fn budget(&mut self) -> &mut Budget {
        &mut self.budget
    }
    fn cached(&self) -> bool {
        crate::cache::enabled(self)
    }
    fn product_get(&mut self, kind: &str, key: &[u8]) -> Option<Vec<u8>> {
        crate::cache::product_get(self, kind, key)
    }
    fn product_put(&mut self, kind: &str, key: &[u8], bytes: Vec<u8>) {
        crate::cache::product_put(self, kind, key, bytes)
    }
}

impl Host for Execution {
    fn defer(
        &mut self,
        name: &str,
        args: Vec<Value>,
        at: usize,
        emit: vela_stdlib::binding::Emitter<Self>,
    ) -> Result<Value> {
        self.deferred(name, args, at, emit)
    }
    type T = super::value::Runtime;
    type Env = Env;
    type Block = Block;
    type Field = Field;
    fn state(&self) -> &State {
        &self.extension
    }
    fn state_mut(&mut self) -> &mut State {
        &mut self.extension
    }
    fn input(&self) -> &Value {
        &self.library_input
    }
    fn counters(&mut self) -> &mut Counters {
        &mut self.render_stats
    }
    fn timings(&mut self) -> &mut RenderTimings {
        &mut self.render_timings
    }
    fn stats(&mut self) -> &mut Stats {
        &mut self.binding.stats
    }
    fn bound(&self) -> bool {
        self.binding.bound()
    }
    fn ports(&self) -> Option<&Ports> {
        self.binding.ports.as_ref()
    }
    fn cached_nodes(
        &mut self,
        key: String,
        offsets: Vec<usize>,
        build: impl FnOnce(&mut Self) -> Result<Vec<Node>>,
    ) -> Result<Vec<Node>> {
        crate::cache::nodes(self, key, offsets, build)
    }
    fn cached_value(
        &mut self,
        domain: (&[u8], &str, &str),
        key: &str,
        args: &[Value],
        at: usize,
        build: impl FnOnce(&mut Self) -> Result<Value>,
    ) -> Result<Value> {
        crate::cache::value(self, domain, key, args, at, build)
    }
    fn canvas(&self) -> &Attrs {
        &self.document.canvas
    }
    fn canvas_active(&self) -> bool {
        self.document.canvas_active
    }
    fn depth(&self) -> usize {
        self.document.parents.len()
    }
    fn needs_ns(&self) -> bool {
        self.document
            .actual_ns
            .last()
            .and_then(|a| a.get(""))
            .map(String::as_str)
            != Some(svg::SVG)
    }
    fn submission(
        &self,
        array: &Value,
        index: usize,
        record: &Value,
    ) -> vela_stdlib::binding::Submission {
        let mut trace = self.nesting();
        if let Some((owner, slots)) = array
            .identity()
            .and_then(|k| self.observation.child_traces.get(&k))
        {
            if let Some((object, submission)) = slots.get(&index) {
                if owner.strong_count() > 0
                    && object.strong_count() > 0
                    && record.identity() == Some(object.as_ptr() as *const () as usize)
                {
                    let ids = &submission.trace;
                    let common = trace.iter().zip(ids).take_while(|(a, b)| a == b).count();
                    trace.extend_from_slice(&ids[common..]);
                    return vela_stdlib::binding::Submission {
                        trace,
                        ..submission.clone()
                    };
                }
            }
        }
        vela_stdlib::binding::Submission {
            trace,
            ..Default::default()
        }
    }
    fn nesting(&self) -> Vec<usize> {
        self.trace
            .scope_ids
            .iter()
            .filter_map(|s| s["id"].as_u64().map(|v| v as usize))
            .collect()
    }
    fn file(&self) -> usize {
        self.file
    }
    fn stack(&self) -> &Vec<(String, usize)> {
        &self.stack
    }
    fn call_files(&self) -> &Vec<usize> {
        &self.call_files
    }
    fn position(&self, file: usize, at: usize) -> Json {
        self.sources[file].position(at)
    }
    fn fields(
        &mut self,
        fields: &[Field],
        env: &Env,
        origins: Option<&mut Origins>,
    ) -> Result<svg::Fields> {
        self.read_fields(fields, env, origins, None, false)
    }
    fn argument_field(&self, object: &Value, key: &str) -> Option<usize> {
        self.attribute_site(object, key).and_then(|(file, at)| {
            (file == self.file).then(|| {
                self.observation
                    .field_keys
                    .get(&(file, at))
                    .copied()
                    .unwrap_or(at)
            })
        })
    }
    fn key_offset(fields: &[Field], name: &str, value_at: usize) -> usize {
        fields
            .iter()
            .find_map(|f| match f {
                Field::Named(k, pos, v) if k == name && v.at == value_at => Some(*pos),
                _ => None,
            })
            .unwrap_or(value_at)
    }

    fn origins(fields: &[Field], signature: &[&str]) -> Origins {
        svg::field_origins(fields, signature)
    }
    fn svg_value(&mut self, value: &Value, at: usize) -> Result<String> {
        self.svg_value(value, at)
    }
    fn array_value(kind: &str, name: &str, items: &[Value], at: usize) -> Result<String> {
        svg::array_value(kind, name, items, at)
    }
    fn capture_fragment(&mut self, fragment: Value, at: usize) -> Result<Vec<Node>> {
        let saved = std::mem::take(&mut self.document.nodes);
        let mut ns = self.document.actual_ns.last().cloned().unwrap_or_default();
        ns.insert(String::new(), crate::svg::SVG.into());
        self.document.actual_ns.push(ns);
        let parents = std::mem::replace(&mut self.document.parents, vec![Node::new("g", at)]);
        let preceding = std::mem::replace(&mut self.document.preceding, vec![vec![]]);
        let result = self.emit_fragment(fragment, at);
        self.document.parents = parents;
        self.document.preceding = preceding;
        self.document.actual_ns.pop();
        let content = std::mem::replace(&mut self.document.nodes, saved);

        result?;
        Ok(content)
    }
    fn call(&mut self, f: Value, args: Vec<Value>, at: usize) -> Result<Value> {
        self.call(f, args, at)
    }
    fn call_method(
        &mut self,
        f: Value,
        receiver: Value,
        args: Vec<Value>,
        at: usize,
    ) -> Result<Value> {
        self.call_with(f, args, receiver, at, false, &[])
    }
    fn reserve(&mut self, node: &Node) -> Result<()> {
        self.count_node(node.at)?;
        self.reserve_head(node)
    }
    fn publish(&mut self, nodes: Vec<Node>, label: &str, at: usize) -> Result<()> {
        if self.options.strict_svg {
            validate_tree(&nodes, self.document.parents.last())?;
        }
        let start = self.document.nodes.len();
        self.document.nodes.extend(nodes);
        if self.document.nodes.len() > start && self.trace.scope_ids.is_empty() {
            self.step_references(start, false);
            self.event("node", label, at);
        }
        Ok(())
    }
    fn event_count(&self) -> usize {
        self.audio.events.len()
    }
    fn rollback(&mut self, start: usize) {
        self.audio.events.truncate(start)
    }
    fn rings(
        &mut self,
        value: &Value,
        at: usize,
        emit: impl FnMut(&mut Self, Vec<[f64; 2]>) -> Result<()>,
    ) -> Result<bool> {
        let parsed;
        let path = match value {
            Value::Str(data) => {
                parsed = Path2D::parse(self, data, at)?;
                &parsed
            }
            Value::Path2D(path) => path.metrics(self, at)?,
            _ => return Ok(false),
        };
        path.rings(self, at, emit)?;
        Ok(true)
    }
}
fn validate_tree(nodes: &[Node], parent: Option<&Node>) -> Result<()> {
    for node in nodes {
        if node.is_element() {
            crate::svg::validation::validate(node, parent, true).map_err(|mut e| {
                e.stack.clone_from(&node.calls);
                e.call_files.clone_from(&node.call_files);
                e.file = Some(node.file);
                e
            })?;
            validate_tree(&node.children, Some(node))?;
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "media"))]
mod library_tests;
#[cfg(all(test, feature = "media"))]
mod projection_tests;
