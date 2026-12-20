//! Structured SVG nodes, attribute resolution and visual execution.
mod markup;
mod motion;
mod transform;
pub(crate) mod validation;
pub use validation::{clock_seconds, encode_xml};
pub(crate) mod optimize;
use crate::{
    builtins::decimal,
    syntax::{self, Block, Body, Field, Stmt, StmtKind},
    Closure, Env, Error, Flow, Result, Value, Vm,
};
use indexmap::IndexMap;
pub use markup::serialize;
pub(crate) use motion::array as array_value;
pub use motion::{seconds, Clock};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

pub type Attrs = IndexMap<String, String>;
pub const SVG: &str = "http://www.w3.org/2000/svg";
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS: &str = "http://www.w3.org/2000/xmlns/";
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Node {
    pub name: String,
    pub attrs: Attrs,
    pub children: Vec<Node>,
    pub value: String,
    pub at: usize,
    pub xlinks: Vec<String>,
    pub fields: IndexMap<String, FieldOrigin>,
    /// Values produced by callback sampling on a uniform clock.
    pub sampled_values: bool,
    pub projected: bool,
    pub projection_order: usize,
    pub kernel_shape: Option<(usize, usize)>,
    pub target: String,
    pub file: usize,
    pub namespace: String,
    pub offsets: IndexMap<String, usize>,
    pub call_files: Vec<usize>,
    pub calls: Vec<(String, usize)>,
    pub trace: Vec<usize>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct FieldOrigin {
    pub kind: String,
    pub at: usize,
    pub value: usize,
    pub binding: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub overrides: usize,
}

fn ungroup(mut expr: &syntax::Expr) -> &syntax::ExprKind {
    while let syntax::ExprKind::Group(inner) = &expr.kind {
        expr = inner;
    }
    &expr.kind
}

// Read only syntax. Evaluating an index here could repeat side effects or
// add dependencies to an incremental query. Omit partial and oversized paths.
fn static_path(mut expr: &syntax::ExprKind) -> Option<String> {
    use syntax::ExprKind as E;
    let mut parts = Vec::new();
    let mut remaining = 96usize;
    while let E::Get(base, key, false) = expr {
        let part = match ungroup(key) {
            E::Str(s) if s.len() <= 4 * remaining && syntax::identifier_name(s) => format!(".{s}"),
            E::Num(n) if n.fract() == 0. && (0.0..9007199254740992.0).contains(n) => {
                format!("[{}]", *n as u64)
            }
            _ => return None,
        };
        remaining = remaining.checked_sub(part.chars().count())?;
        parts.push(part);
        expr = ungroup(base);
    }
    let E::Id(name) = expr else { return None };
    if parts.is_empty() || name.chars().count() > remaining {
        return None;
    }
    let mut path = name.clone();
    for part in parts.iter().rev() {
        path.push_str(part);
    }
    Some(path)
}

fn record(
    dst: &mut IndexMap<String, FieldOrigin>,
    k: &str,
    kind: &str,
    at: usize,
    expr: &syntax::Expr,
) {
    let (binding, path) = match ungroup(expr) {
        syntax::ExprKind::Id(name) => (Some(name.clone()), None),
        kind => (None, static_path(kind)),
    };
    let overrides = dst.get(k).map_or(0, |prev| prev.overrides + 1);
    dst.insert(
        k.into(),
        FieldOrigin {
            kind: kind.into(),
            at,
            value: expr.at,
            binding,
            path,
            overrides,
        },
    );
}
pub fn field_origins(fields: &[Field], signature: &[&str]) -> IndexMap<String, FieldOrigin> {
    let mut map = IndexMap::new();
    for (f, key) in fields.iter().zip(signature) {
        if let Field::Arg(expr) = f {
            record(&mut map, key, "positional", expr.at, expr)
        }
    }
    for f in fields {
        if let Field::Named(k, at, expr) = f {
            record(&mut map, k, "named", *at, expr)
        }
    }
    map
}
impl Node {
    pub fn new(name: &str, at: usize) -> Self {
        Self {
            name: name.into(),
            at,
            namespace: SVG.into(),
            ..Self::default()
        }
    }
    pub fn local(&self) -> &str {
        self.name.rsplit(':').next().unwrap()
    }
    pub fn is_element(&self) -> bool {
        !self.name.starts_with('!')
    }
}
type Fields = Vec<(Option<String>, Value, usize)>;
fn declaration(k: &str) -> bool {
    k == "xmlns" || k.starts_with("xmlns:")
}
pub fn signature(tag: &str) -> &'static [&'static str] {
    match tag {
        "svg" => &["viewBox"],
        "rect" => &["x", "y", "width", "height"],
        "circle" => &["cx", "cy", "r"],
        "ellipse" => &["cx", "cy", "rx", "ry"],
        "line" => &["x1", "y1", "x2", "y2"],
        "polygon" => &["points"],
        "polyline" => &["points"],
        "path" => &["d"],
        "text" => &["x", "y"],
        "tspan" => &["x", "y"],
        "image" => &["x", "y", "width", "height"],
        "foreignObject" => &["x", "y", "width", "height"],
        "use" => &["href"],
        "mpath" => &["href"],
        "textPath" => &["href"],
        "stop" => &["offset", "stop-color"],
        "linearGradient" => &["x1", "y1", "x2", "y2"],
        "radialGradient" => &["cx", "cy", "r"],
        "animate" => &["attributeName"],
        "set" => &["attributeName"],
        "animateTransform" => &["attributeName", "type"],
        "animateMotion" => &["path"],
        _ => &[],
    }
}
fn base_ns() -> Attrs {
    Attrs::from([("xml".into(), XML.into()), ("".into(), SVG.into())])
}
fn attr_error(at: usize, k: &str, msg: &str) -> Error {
    let mut e = Error::new(at, "E_SVG_VALUE", msg);
    e.details.insert("attribute".into(), k.into());
    e
}
impl Vm {
    pub fn svg_value(&mut self, v: &Value, at: usize) -> Result<String> {
        let text = match v {
            Value::Num(n) if n.is_finite() => decimal(*n),
            Value::Str(s) => s.clone(),
            Value::Units(_) => return Err(Error::new(at, "E_XML", "Unpaired surrogate in XML")),
            _ => {
                return Err(Error::new(
                    at,
                    "E_SVG_VALUE",
                    "SVG values must be strings or finite numbers",
                ))
            }
        };
        let units = text.encode_utf16().count();
        if units > self.limits.string {
            return Err(self.exceeded(at, "string", units));
        }
        self.charge(at, 1 + text.chars().count() / 64, 96)?;
        syntax::check_xml(&text, at)?;
        Ok(text)
    }
    // Snapshot arrays and objects at insertion time, including aliases. A later
    // expression in this same header can still mutate the original object.
    fn freeze(&mut self, v: Value, at: usize) -> Result<Value> {
        fn copy(
            vm: &mut Vm,
            v: Value,
            at: usize,
            seen: &mut HashMap<usize, Value>,
        ) -> Result<Value> {
            stacker::maybe_grow(65536, 1024 * 1024, || match v {
                Value::Array(a) => {
                    let id = Rc::as_ptr(&a) as usize;
                    if let Some(known) = seen.get(&id) {
                        return Ok(known.clone());
                    }
                    let a = a.borrow();
                    vm.charge(at, 1 + a.len(), 96 + 8 * a.len())?;
                    let out = Value::array(Vec::with_capacity(a.len()));
                    seen.insert(id, out.clone());
                    if let Value::Array(dst) = &out {
                        for x in a.iter() {
                            dst.borrow_mut().push(copy(vm, x.clone(), at, seen)?);
                        }
                    }
                    Ok(out)
                }
                Value::Object(o) => {
                    let id = Rc::as_ptr(&o) as usize;
                    if let Some(known) = seen.get(&id) {
                        return Ok(known.clone());
                    }
                    let o = o.borrow();
                    vm.charge(at, 1 + o.len(), 96 + 48 * o.len())?;
                    let out = Value::object(IndexMap::with_capacity(o.len()));
                    seen.insert(id, out.clone());
                    if let Value::Object(dst) = &out {
                        for (k, x) in o.iter() {
                            dst.borrow_mut()
                                .insert(k.clone(), copy(vm, x.clone(), at, seen)?);
                        }
                    }
                    Ok(out)
                }
                _ => Ok(v),
            })
        }
        copy(self, v, at, &mut HashMap::new())
    }
    pub fn fields(&mut self, fields: &[Field], env: &Env) -> Result<Fields> {
        self.read_fields(fields, env, None, None)
    }
    pub(crate) fn collect_fields(
        &mut self,
        fields: &[Field],
        env: &Env,
        origins: &mut IndexMap<String, FieldOrigin>,
    ) -> Result<Fields> {
        self.read_fields(fields, env, Some(origins), None)
    }
    fn read_fields(
        &mut self,
        fields: &[Field],
        env: &Env,
        mut origins: Option<&mut IndexMap<String, FieldOrigin>>,
        tag: Option<&str>,
    ) -> Result<Fields> {
        let mut args = vec![];
        let mut named = IndexMap::new();
        for f in fields {
            let expr = match f {
                Field::Arg(e) | Field::Named(_, _, e) | Field::Spread(e) => e,
            };
            let at = expr.at;
            let v = self.eval(expr, env)?;
            let entries = match f {
                Field::Arg(_) => {
                    args.push((None, self.freeze(v, at)?, at));
                    continue;
                }
                Field::Named(k, k_at, _) => vec![(k.clone(), v, *k_at)],
                Field::Spread(_) => {
                    let Value::Object(o) = v else {
                        return Err(Error::new(
                            at,
                            "E_TYPE",
                            "Attribute spread requires a plain object",
                        ));
                    };
                    let o = o.borrow();
                    self.charge(at, o.len(), 96 * o.len())?;
                    o.iter().map(|(k, v)| (k.clone(), v.clone(), at)).collect()
                }
            };
            for (k, value, k_at) in entries {
                if !syntax::is_qname(&k) {
                    return Err(Error::new(k_at, "E_XML", format!("Invalid XML name '{k}'")));
                }
                if declaration(&k) && named.contains_key(&k) {
                    return Err(Error::new(
                        k_at,
                        "E_NAMESPACE",
                        format!("Duplicate declaration of {k}"),
                    ));
                }
                if let Some(map) = origins.as_deref_mut() {
                    record(
                        map,
                        &k,
                        if matches!(f, Field::Spread(_)) {
                            "spread"
                        } else {
                            "named"
                        },
                        k_at,
                        expr,
                    )
                }
                let value = if let Some(tag) = tag {
                    match value {
                        Value::Array(_) if motion::accepts_array(tag, &k) => value,
                        Value::Path2D(_) => value,
                        Value::Matrix(_)
                            if matches!(
                                k.as_str(),
                                "transform" | "gradientTransform" | "patternTransform"
                            ) =>
                        {
                            value
                        }
                        Value::Bytes(_)
                            if matches!(tag, "image" | "feImage")
                                && k.rsplit(':').next() == Some("href") =>
                        {
                            value
                        }
                        _ if value.callable()
                            && (k == "transform" || k == "values" && motion::animation(tag)) =>
                        {
                            value
                        }
                        _ => Value::Str(self.svg_value(&value, at)?),
                    }
                } else {
                    value
                };
                named.insert(k, (self.freeze(value, at)?, at));
            }
        }
        args.extend(named.into_iter().map(|(k, (v, at))| (Some(k), v, at)));
        Ok(args)
    }
    fn element(
        &mut self,
        name: &str,
        fields: &[Field],
        env: &Env,
        at: usize,
    ) -> Result<(Node, Attrs)> {
        let root = self.parents.is_empty();
        let mut ns = self.namespaces.last().cloned().unwrap_or_else(base_ns);
        let mut node = Node::new(name, at);
        let values = self.read_fields(
            fields,
            env,
            Some(&mut node.fields),
            Some(name.rsplit(':').next().unwrap()),
        )?;
        if root && name.contains(':') {
            ns.insert(String::new(), String::new());
        }
        let mut declarations = HashSet::new();
        for (k, v, pos) in &values {
            if let Some(k) = k.as_deref().filter(|k| declaration(k)) {
                let uri = self.svg_value(v, *pos)?;
                let prefix = k.strip_prefix("xmlns:").unwrap_or("");
                if prefix == "xmlns"
                    || uri == XMLNS
                    || (prefix == "xml") != (uri == XML)
                    || (!prefix.is_empty() && uri.is_empty())
                {
                    return Err(Error::new(
                        *pos,
                        "E_NAMESPACE",
                        format!("Invalid namespace binding {k}='{uri}'"),
                    ));
                }
                ns.insert(prefix.to_owned(), uri);
                declarations.insert(prefix.to_owned());
            }
        }
        if root && name == "svg" && !declarations.contains("") {
            ns.insert("".into(), SVG.into());
            node.attrs.insert("xmlns".into(), SVG.into());
        }
        let (p, local) = name.split_once(':').unwrap_or(("", name));
        let uri = ns.get(p).ok_or_else(|| {
            Error::new(
                at,
                "E_NAMESPACE",
                format!("Undeclared namespace prefix '{p}'"),
            )
        })?;
        node.namespace = uri.clone();
        if root && (uri != SVG || local != "svg") {
            return Err(Error::new(
                at,
                "E_XML",
                "The root must be an svg element in the SVG namespace",
            ));
        }
        let sig = if uri == SVG { signature(local) } else { &[] };
        let mut named = HashSet::new();
        let mut required = Attrs::from([(p.to_owned(), uri.clone())]);
        let n = values.iter().take_while(|(k, _, _)| k.is_none()).count();
        let mut callbacks = Vec::new();
        let mut typed = false;
        let mut path_animation = None;
        let mut endpoints = Vec::new();
        let mut count = None;
        for (i, (key, v, pos)) in values.into_iter().enumerate() {
            let k = if let Some(key) = key {
                if !declaration(&key) {
                    if let Some((prefix, suffix)) = key.split_once(':') {
                        let uri = ns.get(prefix).ok_or_else(|| {
                            Error::new(
                                pos,
                                "E_NAMESPACE",
                                format!("Undeclared namespace prefix '{prefix}'"),
                            )
                        })?;
                        if suffix == "href" && uri == "http://www.w3.org/1999/xlink" {
                            node.xlinks.push(key.clone());
                        }
                        required.insert(prefix.to_owned(), uri.to_owned());
                        if !named.insert((uri.clone(), suffix.to_owned())) {
                            return Err(Error::new(
                                pos,
                                "E_DUP_ATTR",
                                format!("Attribute {key} resolves to an existing XML attribute"),
                            ));
                        }
                    }
                    if node.attrs.contains_key(&key) {
                        return Err(Error::new(
                            node.fields.get(&key).map_or(pos, |f| f.at),
                            "E_DUP_ATTR",
                            format!("Attribute {key} conflicts with a positional argument"),
                        ));
                    }
                }
                key
            } else {
                if sig.is_empty() {
                    return Err(Error::new(
                        pos,
                        "E_PARSE",
                        format!(
                            "{name} does not accept positional arguments. Use named attributes"
                        ),
                    ));
                }
                if let (Some(k), Some(Field::Arg(expr))) = (sig.get(i), fields.get(i)) {
                    if !node.fields.contains_key(*k) {
                        record(&mut node.fields, k, "positional", pos, expr)
                    }
                }
                sig.get(i)
                    .ok_or_else(|| {
                        if local == "path" && matches!(&v, Value::Str(s) if s.starts_with('+')) {
                            return Error::new(pos, "E_PARSE", syntax::CONCAT_HINT);
                        }
                        Error::new(
                            pos,
                            "E_PARSE",
                            format!(
                                "{name} accepts at most {} positional arguments ({}), got {n}",
                                sig.len(),
                                sig.join(" ")
                            ),
                        )
                    })?
                    .to_string()
            };
            let text = match &v {
                Value::Path2D(path)
                    if uri == SVG
                        && matches!(
                            (local, k.as_str()),
                            ("path", "d")
                                | ("animateMotion", "path")
                                | ("animate", "from" | "to" | "by")
                        ) =>
                {
                    typed = true;
                    if local == "animate" {
                        path_animation = Some(pos);
                    }
                    self.svg_value(&Value::Str(path.source.clone()), pos)?
                }
                Value::Array(_) if uri == SVG => {
                    typed = true;
                    let items = v.items().unwrap();
                    if matches!(k.as_str(), "from" | "to" | "by") {
                        endpoints.push((pos, k.clone()));
                    }
                    if k == "values" {
                        if items.iter().any(|v| matches!(v, Value::Path2D(_))) {
                            path_animation = Some(pos);
                        }
                        count = Some(items.len())
                    }
                    if k == "kernelMatrix" {
                        node.kernel_shape = items
                            .first()
                            .and_then(Value::items)
                            .map(|row| (row.len(), items.len()));
                    }
                    let s = motion::array(local, &k, &items, pos)?;
                    self.svg_value(&Value::Str(s), pos).map_err(|mut e| {
                        e.details.insert("attribute".into(), json!(k));
                        e
                    })?
                }
                Value::Matrix(m)
                    if matches!(
                        k.as_str(),
                        "transform" | "patternTransform" | "gradientTransform"
                    ) =>
                {
                    typed = true;
                    m.svg(pos)?
                }
                Value::Bytes(b)
                    if uri == SVG
                        && matches!(local, "image" | "feImage")
                        && (k == "href" || node.xlinks.contains(&k)) =>
                {
                    self.data_uri(b, pos)?
                }
                _ if uri == SVG
                    && v.callable()
                    && (k == "transform" || k == "values" && motion::animation(local)) =>
                {
                    typed = true;
                    callbacks.push((k.clone(), v, pos));
                    String::new()
                }
                Value::Str(s) if !node.fields.get(&k).is_some_and(|f| f.kind == "positional") => {
                    s.clone()
                }
                _ => self.svg_value(&v, pos)?,
            };
            node.offsets
                .insert(k.clone(), node.fields.get(&k).map_or(pos, |f| f.at));
            node.attrs.insert(k, text);
        }
        if !root {
            for (prefix, uri) in required {
                if !declarations.contains(&prefix)
                    && self
                        .actual_ns
                        .last()
                        .and_then(|a| a.get(&prefix))
                        .map_or("", String::as_str)
                        != uri
                    && prefix != "xml"
                {
                    let k = if prefix.is_empty() {
                        "xmlns".into()
                    } else {
                        format!("xmlns:{prefix}")
                    };
                    node.attrs.insert(k, uri);
                }
            }
        }
        if uri == SVG {
            if let Some(pos) = path_animation {
                if !motion::path_target(&node) {
                    return Err(attr_error(pos, "values", "Path2D requires animate d"));
                }
            }
            for (pos, key) in endpoints {
                if local == "animate"
                    && !matches!(
                        node.attrs.get("attributeName").map(|s| s.trim()),
                        Some(
                            "points"
                                | "viewBox"
                                | "stroke-dasharray"
                                | "x"
                                | "y"
                                | "dx"
                                | "dy"
                                | "rotate"
                                | "values"
                                | "kernelMatrix"
                                | "order"
                                | "stdDeviation"
                                | "baseFrequency"
                                | "radius"
                                | "kernelUnitLength"
                        )
                    )
                {
                    return Err(attr_error(
                        pos,
                        &key,
                        "Expected a list-valued animation target",
                    ));
                }
            }
            self.motion(&mut node, count, callbacks)?;
            if typed || self.options.strict_svg {
                let cost = node
                    .attrs
                    .iter()
                    .filter(|(k, _)| !k.contains(':'))
                    .map(|(_, v)| v.chars().count())
                    .sum::<usize>();
                self.charge(at, 1 + cost / 8, cost * 4)?;
                validation::validate(&node, self.parents.last(), self.options.strict_svg)?
            }
        }
        Ok((node, ns))
    }
    pub(crate) fn count_node(&mut self, at: usize) -> Result<()> {
        self.charge(at, 1, 320 + 8 * self.stack.len())?;
        self.node_count += 1;
        if self.node_count > self.limits.nodes {
            return Err(self.exceeded(at, "nodes", self.node_count));
        }
        Ok(())
    }
    pub(crate) fn reserve(&mut self, at: usize, n: usize) -> Result<()> {
        self.output_bytes = self.output_bytes.saturating_add(n);
        if self.output_bytes > self.limits.output {
            return Err(self.exceeded(at, "output", self.output_bytes));
        }
        Ok(())
    }
    pub(crate) fn reserve_head(&mut self, node: &Node) -> Result<()> {
        self.reserve(node.at, node.name.len() + 3)?;
        for (k, v) in &node.attrs {
            let size = v
                .bytes()
                .map(|c| match c {
                    b'&' | b'\r' | b'\n' => 5,
                    b'<' | b'>' | b'\t' => 4,
                    b'"' => 6,
                    _ => 1usize,
                })
                .sum::<usize>();
            self.reserve(
                node.offsets.get(k).copied().unwrap_or(node.at),
                k.len() + size + 4,
            )?;
        }
        Ok(())
    }
    pub fn push_node(&mut self, node: Node) -> Result<()> {
        self.count_node(node.at)?;
        if node.is_element() {
            self.reserve_head(&node)?;
        }
        self.finish_node(node)
    }
    fn finish_node(&mut self, mut node: Node) -> Result<()> {
        if self.parents.is_empty() && node.is_element() && self.nodes.iter().any(Node::is_element) {
            return Err(Error::new(
                node.at,
                "E_XML",
                "A document can have only one root element",
            ));
        }
        if !node.projected {
            node.file = self.file;
            if node.calls.is_empty() {
                node.calls.clone_from(&self.stack);
                node.call_files.clone_from(&self.call_files);
            }
            node.trace = self
                .scope_ids
                .iter()
                .filter_map(|s| s["id"].as_u64().map(|i| i as usize))
                .collect();
        }
        let at = node.at;
        let name = node.name.clone();
        self.nodes.push(node);
        if self.scope_ids.is_empty() {
            self.step_references(self.nodes.len() - 1, false);
            self.event("node", &name, at)
        }
        Ok(())
    }
    fn children(&mut self, node: Node, ns: Attrs, body: &Block, env: &Env) -> Result<Flow> {
        let root = self.parents.is_empty();
        if root {
            self.canvas.clone_from(&node.attrs);
            self.canvas_active = true
        }
        let mut actual = self.actual_ns.last().cloned().unwrap_or_default();
        for (k, v) in &node.attrs {
            if declaration(k) {
                actual.insert(k.strip_prefix("xmlns:").unwrap_or("").into(), v.clone());
            }
        }
        self.preceding
            .push(std::mem::replace(&mut self.nodes, node.children.clone()));
        self.parents.push(node);
        self.namespaces.push(ns);
        self.actual_ns.push(actual);
        self.step_references(0, true);
        let flow = self.execute(body, env, true);
        let mut node = self.parents.pop().unwrap();
        self.namespaces.pop();
        self.actual_ns.pop();
        node.children = std::mem::replace(&mut self.nodes, self.preceding.pop().unwrap());
        if root {
            self.canvas_active = false;
        }
        let flow = match flow {
            Ok(f) => f,
            Err(e) => {
                self.nodes.push(node);
                return Err(e);
            }
        };
        if !node.children.is_empty() {
            self.reserve(node.at, node.name.len() + 2)?;
        }
        self.finish_node(node)?;
        Ok(flow)
    }
    pub(crate) fn emit(&mut self, stmt: &Stmt, env: &Env) -> Result<Flow> {
        self.emit_visual(stmt, env).map_err(|mut e| {
            if !e.details.contains_key("node") {
                let name = match &stmt.kind {
                    StmtKind::Setting(k, ..) | StmtKind::Element(k, ..) => k.clone(),
                    StmtKind::Literal(k, ..) => format!("!{k}"),
                    _ => "!raw-svg".into(),
                };
                let mut node = self.sources[self.file].position(stmt.at);
                node["name"] = json!(name);
                e.details.insert("node".into(), node);
            }
            self.capture(&mut e, env);
            e
        })
    }
    fn emit_visual(&mut self, stmt: &Stmt, env: &Env) -> Result<Flow> {
        let at = stmt.at;
        match &stmt.kind {
            StmtKind::Raw(s) => {
                let mut n = Node::new("!raw-svg", at);
                n.value = s.clone();
                self.push_node(n)?;
            }
            StmtKind::Setting(name, fields, body) => match name.as_str() {
                "!timeline" | "!sound" if self.parents.is_empty() || self.in_space() => {
                    return Err(Error::new(
                        at,
                        if name == "!sound" {
                            "E_AUDIO_CONTEXT"
                        } else {
                            "E_TIMELINE"
                        },
                        format!("{name} must be inside 2D SVG content"),
                    ))
                }
                "!sound" => self.sound(fields, env, at)?,
                "!timeline" => {
                    let clock = self.timeline(fields, env, at)?;
                    let old = self.clock.replace(clock);
                    let flow = self.execute(
                        body.as_ref()
                            .ok_or_else(|| Error::new(at, "E_TIMELINE", "Missing timeline body"))?,
                        env,
                        true,
                    );
                    self.clock = old;
                    return flow;
                }
                "!space3d" if self.parents.len() != 1 => {
                    return Err(Error::new(
                        at,
                        "E_3D",
                        "!space3d must be a direct child of the root svg",
                    ))
                }
                _ => return self.space_setting(name, fields, body.as_ref(), env, at),
            },
            StmtKind::Element(name, fields, body) => {
                if self.in_space() {
                    return self.space_element(name, fields, body.as_ref(), env, at);
                }
                self.count_node(at)?;
                let (mut node, ns) = self.element(name, fields, env, at)?;
                self.reserve_head(&node)?;
                for child in &mut node.children {
                    self.count_node(child.at)?;
                    self.reserve_head(child)?;
                    child.file = self.file;
                    child.calls.clone_from(&self.stack);
                    child.call_files.clone_from(&self.call_files);
                }
                if let Some(body) = body {
                    return self.children(node, ns, body, env);
                }
                if !node.children.is_empty() {
                    self.reserve(at, node.name.len() + 2)?;
                }
                self.finish_node(node)?;
            }
            StmtKind::Literal(kind, target, expr) => {
                if !self.in_space() {
                    self.count_node(at)?;
                }
                let v = self.eval(expr, env)?;
                if self.in_space() {
                    if kind != "text" {
                        return Err(Error::new(at, "E_3D", "Expected a 3D shape"));
                    }
                    return self.space_text(&v, at);
                }
                let text = self.svg_value(&v, expr.at)?;
                let node = markup::literal(kind, target, text, at, self.parents.is_empty())?;
                let size = if kind == "text" && !self.parents.is_empty() {
                    let mut out = String::new();
                    markup::escape(&node.value, false, &mut out);
                    out.len()
                } else {
                    serialize(std::slice::from_ref(&node)).len()
                };
                self.reserve(at, size)?;
                self.finish_node(node)?;
            }
            _ => {
                return Err(Error::new(
                    at,
                    "E_UNSUPPORTED",
                    "Expected a visual statement",
                ))
            }
        }
        Ok(Flow::Next)
    }
}

impl Vm {
    fn batch(
        &mut self,
        args: serde_json::Map<String, Json>,
        at: usize,
        index: Option<usize>,
        f: Option<&Closure>,
        execute: impl FnOnce(&mut Self) -> Result<Flow>,
    ) -> Result<Flow> {
        let start = self.nodes.len();
        let audio_start = self.audio.events.len();
        let id = self.next_id;
        self.next_id += 1;
        let parent = self
            .scope_ids
            .last()
            .map(|x| x["id"].clone())
            .unwrap_or(Json::Null);
        let name = f.map(|c| c.name.as_str());
        let caller = if f.is_some() {
            self.call_files.last().copied().unwrap_or(self.file)
        } else {
            self.file
        };
        let frame = match index {
            Some(i) => {
                let mut q = self.sources[self.file].position(at);
                if self.sources.len() == 1 {
                    q.as_object_mut().unwrap().remove("file");
                }
                q["index"] = i.into();
                q["bindings"] = json!(args);
                q
            }
            None => json!({"args":args}),
        };
        let prev = parent.as_u64().map_or(0, |n| n + 1);
        self.frames.push(json!([prev, frame]));
        let record = if self.options.observe {
            json!({"id":id,"name":name,"index":index,"source":self.sources[caller].position(at),
                "definition":f.map(|c|self.sources[c.file].position(c.at)),"args":args,"parent":parent})
        } else {
            json!({"id":id})
        };
        self.scope_ids.push(record);
        if let Some(c) = f {
            self.namespaces.push(
                self.macro_ns
                    .get(&(c.file, c.at))
                    .filter(|n| !n.is_empty())
                    .cloned()
                    .unwrap_or_else(base_ns),
            );
        }
        let flow = execute(self);
        if f.is_some() {
            self.namespaces.pop();
        }
        let mut entry = self.scope_ids.pop().unwrap();
        let flow = match flow {
            Ok(f) => f,
            Err(e) => {
                self.nodes.truncate(start);
                self.audio.events.truncate(audio_start);
                return Err(e);
            }
        };
        if self.options.observe {
            if !self.in_space() {
                entry["nodes"] = flat(&self.nodes[start..]);
            }
            entry["sounds"] = json!(&self.audio.events[audio_start..]);
            entry["timeline"] = json!(self.clock);
            if let Some(cb) = self.on_expansion.as_mut() {
                entry["contexts"] = json!(self.scope_ids);
                entry["files"] = json!(self.sources);
                cb(&entry)?;
            } else {
                self.expansions.push(entry);
            }
        }
        if self.scope_ids.is_empty() && self.nodes.len() > start {
            self.step_references(start, false);
            self.event("node", name.unwrap_or("loop"), at)
        }
        Ok(flow)
    }
    pub(crate) fn expand_uncached(&mut self, f: &Closure, env: &Env, at: usize) -> Result<()> {
        let Body::Block(b) = &f.body else {
            return Err(Error::new(at, "E_MACRO_CONTEXT", "Expected macro body"));
        };
        match self.batch(env.bindings(false), at, None, Some(f), |vm| {
            vm.execute(b, env, true)
        })? {
            Flow::Next | Flow::Return(_) => Ok(()),
            _ => Err(Error::new(
                at,
                "E_CONTROL_FLOW",
                "Control flow cannot cross a macro boundary",
            )),
        }
    }
    pub(crate) fn iteration(
        &mut self,
        args: serde_json::Map<String, Json>,
        at: usize,
        index: usize,
        execute: impl FnOnce(&mut Self) -> Result<Flow>,
    ) -> Result<Flow> {
        self.batch(args, at, Some(index), None, execute)
    }
}

// Callback snapshots use preorder rows so very deep documents never travel
// through the JSON serializer or consumer as recursively nested objects.
pub(crate) fn flat(nodes: &[Node]) -> Json {
    flat_open(&[], &[], nodes)
}
pub(crate) fn flat_open(parents: &[Node], preceding: &[Vec<Node>], nodes: &[Node]) -> Json {
    // Emit open parents and their siblings in document order, without cloning subtrees.
    let mut rows = vec![];
    let mut stack = Vec::new();
    for (i, siblings) in preceding
        .iter()
        .map(Vec::as_slice)
        .chain([nodes])
        .enumerate()
    {
        stack.extend(siblings.iter().rev());
        while let Some(n) = stack.pop() {
            rows.push(flat_row(n, n.children.len()));
            stack.extend(n.children.iter().rev());
        }
        if let Some(parent) = parents.get(i) {
            rows.push(flat_row(
                parent,
                preceding.get(i + 1).map_or(nodes.len(), |p| p.len() + 1),
            ));
        }
    }
    Json::Array(rows)
}
fn flat_row(n: &Node, count: usize) -> Json {
    json!({"name":n.name,"namespace":n.namespace,"at":n.at,"file":n.file,"attrs":n.attrs,
            "offsets":n.offsets,"target":n.target,"value":n.value,"calls":n.calls,"count":count,"trace":n.trace})
}
