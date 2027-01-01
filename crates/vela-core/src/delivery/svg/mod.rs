//! Structured SVG nodes, attribute resolution and visual execution.
mod markup;
pub(crate) mod scope;
pub(crate) mod viewport;
pub use scope::{child_scope, id_match, qualified, scoped_match};
mod array;
mod transform;
pub(crate) mod validation;
pub use validation::{clock_seconds, encode_xml};
pub(crate) mod optimize;
use crate::{
    builtins::decimal,
    frontend,
    ir::{self, Block, Body, Directive, Field, Stmt, StmtKind},
    Closure, Env, Error, Execution, Flow, Result, Value,
};
pub(crate) use array::encode as array_value;
use indexmap::IndexMap;
pub use markup::serialize;
#[cfg(feature = "scene")]
pub(crate) use markup::{escape, serialize_indexed};

use serde_json::{json, Value as Json};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

pub use vela_stdlib::svg::{Attrs, FieldOrigin, Node, SVG};
pub(crate) fn validation_chars(node: &Node) -> usize {
    node.attrs
        .iter()
        .filter(|(k, _)| !k.contains(':'))
        .map(|(_, v)| v.chars().count())
        .sum()
}

pub(crate) fn validation_cost(chars: usize) -> (usize, usize) {
    (1 + chars / 8, chars * 4)
}
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS: &str = "http://www.w3.org/2000/xmlns/";
fn ungroup(mut expr: &ir::Expr) -> &ir::ExprKind {
    while let ir::ExprKind::Group(inner) = &expr.kind {
        expr = inner;
    }
    &expr.kind
}

// Evaluating a key here could repeat side effects or add dependencies to
// an incremental query. Keep only complete, statically known short paths.
fn static_path(mut expr: &ir::ExprKind) -> Option<String> {
    use ir::ExprKind as E;
    let mut parts = Vec::new();
    let mut remaining = 96usize;
    while let E::Get(base, key, false) = expr {
        let part = match ungroup(key) {
            E::Str(s) if s.len() <= 4 * remaining && frontend::identifier_name(s) => {
                format!(".{s}")
            }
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
    expr: &ir::Expr,
) {
    let (binding, path) = match ungroup(expr) {
        ir::ExprKind::Id(name) => (Some(name.clone()), None),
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
            argument: None,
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
pub(crate) type Fields = Vec<(Option<String>, Value, usize)>;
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
        "textPath" => &["href"],
        "stop" => &["offset", "stop-color"],
        "linearGradient" => &["x1", "y1", "x2", "y2"],
        "radialGradient" => &["cx", "cy", "r"],
        _ => &[],
    }
}
// The group primitive has a named-only signature. It must still use
// native XML field semantics, including on the numeric draw path.
pub(crate) fn native_tag(name: &str) -> bool {
    name == "g" || !signature(name).is_empty()
}

/// SVG elements without a positional signature are still markup when
/// a same-named ordinary helper is in scope. An explicit element factory
/// wins over this fallback, and qualified names are never in this set.
pub(crate) fn markup_tag(name: &str, fields: &[Field]) -> bool {
    matches!(
        name,
        "a" | "animate"
            | "animateMotion"
            | "animateTransform"
            | "clipPath"
            | "defs"
            | "desc"
            | "discard"
            | "filter"
            | "marker"
            | "mask"
            | "metadata"
            | "mpath"
            | "pattern"
            | "script"
            | "set"
            | "style"
            | "switch"
            | "symbol"
            | "title"
            | "view"
            | "feBlend"
            | "feColorMatrix"
            | "feComponentTransfer"
            | "feComposite"
            | "feConvolveMatrix"
            | "feDiffuseLighting"
            | "feDisplacementMap"
            | "feDistantLight"
            | "feDropShadow"
            | "feFlood"
            | "feFuncA"
            | "feFuncB"
            | "feFuncG"
            | "feFuncR"
            | "feGaussianBlur"
            | "feImage"
            | "feMerge"
            | "feMergeNode"
            | "feMorphology"
            | "feOffset"
            | "fePointLight"
            | "feSpecularLighting"
            | "feSpotLight"
            | "feTile"
            | "feTurbulence"
    ) && fields.iter().all(|f| !matches!(f, Field::Arg(_)))
}

fn base_ns() -> Attrs {
    Attrs::from([("xml".into(), XML.into()), ("".into(), SVG.into())])
}
fn attr_error(at: usize, k: &str, msg: &str) -> Error {
    let mut e = Error::new(at, "E_SVG_VALUE", msg);
    e.details.insert("attribute".into(), k.into());
    e
}
impl Execution {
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
        if units > self.budget.limits.string {
            return Err(self.budget.exceeded(at, "string", units));
        }
        self.budget.charge(at, 1 + text.chars().count() / 64, 96)?;
        frontend::check_xml(&text, at)?;
        Ok(text)
    }
    // Snapshot arrays and objects at insertion time, including aliases. A later
    // expression in this same header can still mutate the original object.
    fn freeze(&mut self, v: Value, at: usize) -> Result<Value> {
        fn copy(
            vm: &mut Execution,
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
                    vm.budget.charge(at, 1 + a.len(), 96 + 8 * a.len())?;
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
                    vm.budget.charge(at, 1 + o.len(), 96 + 48 * o.len())?;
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
        self.read_fields(fields, env, None, None, false)
    }
    pub(crate) fn read_fields(
        &mut self,
        fields: &[Field],
        env: &Env,
        mut origins: Option<&mut IndexMap<String, FieldOrigin>>,
        tag: Option<&str>,
        user: bool,
    ) -> Result<Fields> {
        let mut args = vec![];
        let mut named = IndexMap::new();
        for f in fields {
            if self.is_key(f) {
                self.place_key(f, env)?;
                continue;
            }
            let expr = match f {
                Field::Arg(e) | Field::Named(_, _, e) | Field::Spread(e) => e,
            };
            let at = expr.at;
            let v = match expr.kind {
                ir::ExprKind::Bare(_, n) if user => {
                    self.budget.charge(at, 1, 0)?;
                    Value::Num(n)
                }
                _ => self.eval(expr, env)?,
            };
            if user {
                // Slots already resolve names. Preserve argument identity and
                // order just as in a parenthesized call. Only XML freezes data.
                args.push((None, v, at));
                continue;
            }
            let spread = matches!(f, Field::Spread(_)).then(|| v.clone());
            let entries = match f {
                Field::Arg(_) => {
                    if let (Some(map), Some(key)) = (
                        origins.as_deref_mut(),
                        tag.and_then(|k| signature(k).get(args.len())),
                    ) {
                        record(map, key, "positional", at, expr);
                    }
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
                    self.budget.charge(at, o.len(), 96 * o.len())?;
                    o.iter().map(|(k, v)| (k.clone(), v.clone(), at)).collect()
                }
            };
            for (k, value, k_at) in entries {
                if !frontend::is_qname(&k) {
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
                    );
                    if let Some(obj) = &spread {
                        map[&k].argument = self.attribute_site(obj, &k);
                    }
                }
                let value = if let Some(tag) = tag {
                    match value {
                        Value::Array(_) if array::accepts(tag, &k) => value,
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
                        _ if value.callable() => {
                            return Err(attr_error(at, &k, "Use an expression of time for an SVG attribute, for example $(rotate(90*time))"));
                        }
                        _ => Value::Str(self.svg_value(&value, at)?),
                    }
                } else {
                    value
                };
                named.insert(k, (self.freeze(value, at)?, at));
            }
        }
        if let Some(map) = origins {
            for field in map.values_mut() {
                field.argument = field
                    .argument
                    .or_else(|| field.binding.as_deref().and_then(|k| env.origin(k)));
            }
        }
        args.extend(named.into_iter().map(|(k, (v, at))| (Some(k), v, at)));
        Ok(args)
    }
    pub(crate) fn bound_element(
        &mut self,
        mut node: Node,
        values: Fields,
    ) -> Result<(Node, Attrs)> {
        let name = node.name.as_str();
        let at = node.at;
        let root = self.document.parents.is_empty();
        let mut ns = self
            .document
            .namespaces
            .last()
            .cloned()
            .unwrap_or_else(base_ns);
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
        let mut typed = false;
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
                sig.get(i)
                    .ok_or_else(|| {
                        if local == "path" && matches!(&v, Value::Str(s) if s.starts_with('+')) {
                            return Error::new(pos, "E_PARSE", frontend::CONCAT_HINT);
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
                Value::Path2D(path) if uri == SVG && local == "path" && k == "d" => {
                    typed = true;
                    self.svg_value(&Value::Str(path.source.clone()), pos)?
                }
                Value::Array(_) if uri == SVG => {
                    typed = true;
                    let items = v.items().unwrap();
                    if k == "kernelMatrix" {
                        node.kernel_shape = items
                            .first()
                            .and_then(Value::items)
                            .map(|row| (row.len(), items.len()));
                    }
                    let s = array::encode(local, &k, &items, pos)?;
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
                        .document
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
        if uri == SVG && (typed || self.options.strict_svg) {
            let (steps, size) = validation_cost(validation_chars(&node));
            self.budget.charge(at, steps, size)?;
            validation::validate(&node, self.document.parents.last(), self.options.strict_svg)?
        }
        Ok((node, ns))
    }
    pub(crate) fn count_node(&mut self, at: usize) -> Result<()> {
        self.budget.charge(at, 1, 320 + 8 * self.stack.len())?;
        self.budget.node_count += 1;
        if self.budget.node_count > self.budget.limits.nodes {
            return Err(self.budget.exceeded(at, "nodes", self.budget.node_count));
        }
        Ok(())
    }
    pub(crate) fn reserve(&mut self, at: usize, n: usize) -> Result<()> {
        self.budget.output_bytes = self.budget.output_bytes.saturating_add(n);
        if self.budget.output_bytes > self.budget.limits.output {
            return Err(self.budget.exceeded(at, "output", self.budget.output_bytes));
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
    pub(crate) fn finish_node(&mut self, mut node: Node) -> Result<()> {
        if node.placement.is_none() {
            node.placement = self.current_placement();
        }
        // A sampled scene has neither a DOM event stream nor a scripting
        // engine. Honor explicitly conditional SVG browser content here,
        // keeping the usual diagnostics for unguarded scripts and CSS.
        if self.target == crate::Target::Scene
            && node.namespace == SVG
            && (matches!(node.local(), "set" | "animate")
                || matches!(
                    (
                        node.local(),
                        node.attrs.get("requiredFeatures").map(String::as_str)
                    ),
                    ("script", Some("http://www.w3.org/TR/SVG11/feature#Script"))
                        | (
                            "style",
                            Some("http://www.w3.org/TR/SVG11/feature#Animation")
                        )
                ))
        {
            return Ok(());
        }
        if self.document.parents.is_empty()
            && node.is_element()
            && self.document.nodes.iter().any(Node::is_element)
        {
            return Err(Error::new(
                node.at,
                "E_XML",
                "A document can have only one root element",
            ));
        }
        if node.generated_order().is_none() {
            node.file = self.file;
            if node.calls.is_empty() {
                node.calls.clone_from(&self.stack);
                node.call_files.clone_from(&self.call_files);
            }
            node.trace = self
                .trace
                .scope_ids
                .iter()
                .filter_map(|s| s["id"].as_u64().map(|i| i as usize))
                .collect();
        }
        let at = node.at;
        let name = node.name.clone();
        self.document.nodes.push(node);
        if self.trace.scope_ids.is_empty() {
            self.step_references(self.document.nodes.len() - 1, false);
            self.event("node", &name, at)
        }
        Ok(())
    }
    pub(crate) fn children(
        &mut self,
        node: Node,
        ns: Attrs,
        body: &Block,
        env: &Env,
    ) -> Result<Flow> {
        let root = self.document.parents.is_empty();
        if root {
            self.document.canvas.clone_from(&node.attrs);
            self.document.canvas_active = true
        }
        let mut actual = self.document.actual_ns.last().cloned().unwrap_or_default();
        for (k, v) in &node.attrs {
            if declaration(k) {
                actual.insert(k.strip_prefix("xmlns:").unwrap_or("").into(), v.clone());
            }
        }
        self.document.preceding.push(std::mem::replace(
            &mut self.document.nodes,
            node.children.clone(),
        ));
        self.document.parents.push(node);
        self.document.namespaces.push(ns);
        self.document.actual_ns.push(actual);
        self.step_references(0, true);
        let flow = self.execute(body, env, true);
        let mut node = self.document.parents.pop().unwrap();
        self.document.namespaces.pop();
        self.document.actual_ns.pop();
        node.children = std::mem::replace(
            &mut self.document.nodes,
            self.document.preceding.pop().unwrap(),
        );
        if root {
            self.document.canvas_active = false;
        }
        let flow = match flow {
            Ok(f) => f,
            Err(e) => {
                self.document.nodes.push(node);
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
        let framed = self.begin_submission(stmt)?;
        let result = self.emit_visual(stmt, env);
        if framed {
            self.end_submission();
        }
        result.map_err(|mut e| {
            if !e.details.contains_key("node") {
                let name = match &stmt.kind {
                    StmtKind::Setting(k, ..) => k.to_string(),
                    StmtKind::Element(k, ..) => k.clone(),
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
        if self.collecting.is_some()
            && !matches!(
                stmt.kind,
                StmtKind::Element(..) | StmtKind::Setting(Directive::Emit, ..)
            )
        {
            return Err(Error::new(
                at,
                "E_FRAGMENT",
                "Wrap visual effects in a fragment before passing them as children",
            ));
        }
        match &stmt.kind {
            StmtKind::Raw(s) => {
                let mut n = Node::new("!raw-svg", at);
                n.value = s.clone();
                self.push_node(n)?;
            }
            StmtKind::Setting(name, fields, body) => match name {
                Directive::Emit => {
                    let [Field::Arg(expr), ..] = fields.as_slice() else {
                        return Err(Error::new(
                            at,
                            "E_FRAGMENT",
                            "Expected !emit followed by a fragment",
                        ));
                    };
                    let value = self.eval(expr, env)?;
                    if let Some(key) = fields.get(1) {
                        self.place_key(key, env)?;
                    }
                    self.emit_fragment(value, at)?;
                }
                Directive::Duration => {
                    self.work_duration(
                        stmt.work_duration().expect("validated work duration"),
                        env,
                    )?;
                }
                Directive::Sound if self.observation.inspecting => {
                    return Err(Error::new(
                        at,
                        "E_READONLY",
                        "Cannot register sound during inspection",
                    ))
                }
                Directive::Sound => {
                    return (self.provider(at)?.sink)(
                        vela_stdlib::binding::Sink::Pcm,
                        self,
                        fields,
                        body.as_ref(),
                        env,
                        at,
                    )
                }
            },
            StmtKind::Element(name, fields, body) => {
                // Quoted XML names opt out of lexical function dispatch.
                let literal = self.sources.get(self.file).is_some_and(|s| {
                    matches!(s.text.as_bytes().get(stmt.byte), Some(b'"' | b'\''))
                });
                if !literal && self.call_tag(name, fields, body.as_ref(), env, at)? {
                    return Ok(Flow::Next);
                }
                self.count_node(at)?;
                let mut node = Node::new(name, at);
                let values = self.read_fields(
                    fields,
                    env,
                    Some(&mut node.fields),
                    Some(name.rsplit(':').next().unwrap()),
                    false,
                )?;
                let (mut node, ns) = self.bound_element(node, values)?;
                #[cfg(feature = "scene")]
                if name == "g" && self.document.retime.is_some() {
                    self.capture_transform(fields, env, &node);
                }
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
                if !self.extension_active() {
                    self.count_node(at)?;
                }
                let v = self.eval(expr, env)?;
                let text = self.svg_value(&v, expr.at)?;
                let node =
                    markup::literal(kind, target, text, at, self.document.parents.is_empty())?;
                let size = if kind == "text" && !self.document.parents.is_empty() {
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

impl Execution {
    pub(crate) fn batch(
        &mut self,
        args: serde_json::Map<String, Json>,
        at: usize,
        index: Option<usize>,
        f: Option<(&str, usize, usize)>,
        emit: Option<(usize, usize)>,
        execute: impl FnOnce(&mut Self) -> Result<Flow>,
    ) -> Result<Flow> {
        let start = self.document.nodes.len();
        let audio_start = self.audio.events.len();
        let id = self.trace.next_id;
        self.trace.next_id += 1;
        let parent = self
            .trace
            .scope_ids
            .last()
            .map(|x| x["id"].clone())
            .unwrap_or(Json::Null);
        let name = f.map(|c| c.0);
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
            None => {
                let mut frame = emit
                    .map(|(file, at)| self.sources[file].position(at))
                    .unwrap_or_else(|| json!({}));
                frame["args"] = json!(args);
                frame
            }
        };
        let prev = parent.as_u64().map_or(0, |n| n + 1);
        self.trace.frames.push(json!([prev, frame]));
        let record = if self.options.observe {
            json!({"id":id,"name":name,"index":index,"source":self.sources[caller].position(at),
                "definition":f.map(|c|self.sources[c.1].position(c.2)),"args":args,"parent":parent})
        } else {
            json!({"id":id})
        };
        let mut record = record;
        if let Some((file, at)) = emit {
            record["emit"] = if self.options.observe {
                self.sources[file].position(at)
            } else {
                Json::Bool(true)
            };
        }
        self.trace.scope_ids.push(record);
        if let Some(c) = f {
            self.document.namespaces.push(
                self.document
                    .macro_ns
                    .get(&(c.1, c.2))
                    .filter(|n| !n.is_empty())
                    .cloned()
                    .unwrap_or_else(base_ns),
            );
        }
        let flow = execute(self);
        if f.is_some() {
            self.document.namespaces.pop();
        }
        let mut entry = self.trace.scope_ids.pop().unwrap();
        let flow = match flow {
            Ok(f) => f,
            Err(e) => {
                self.document.nodes.truncate(start);
                self.audio.events.truncate(audio_start);
                return Err(e);
            }
        };
        if self.options.observe {
            if !self.extension_active() {
                entry["nodes"] = flat(&self.document.nodes[start..]);
            }
            entry["sounds"] = json!(&self.audio.events[audio_start..]);
            if let Some(cb) = self.trace.on_expansion.as_mut() {
                entry["contexts"] = json!(self.trace.scope_ids);
                entry["files"] = json!(self.sources);
                cb(&entry)?;
            } else {
                self.trace.expansions.push(entry);
            }
        }
        if self.trace.scope_ids.is_empty() && self.document.nodes.len() > start {
            self.step_references(start, false);
            self.event("node", name.unwrap_or("loop"), at)
        }
        Ok(flow)
    }
    pub(crate) fn expand_uncached(&mut self, f: &Closure, env: &Env, at: usize) -> Result<()> {
        let Body::Block(b) = &f.body else {
            return Err(Error::new(at, "E_MACRO_CONTEXT", "Expected macro body"));
        };
        match self.batch(
            env.bindings(false),
            at,
            None,
            Some((&f.name, f.file, f.at)),
            None,
            |vm| vm.execute(b, env, true),
        )? {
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
        self.batch(args, at, Some(index), None, None, execute)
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
