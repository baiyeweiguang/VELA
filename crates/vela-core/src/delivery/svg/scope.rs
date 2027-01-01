//! Bind IDs after expansion, including replayed fragments and projected shapes.
//! The cache stores local IDs. Only the assembled tree has a parent namespace.
use super::{Execution, Node, Result, SVG};
use crate::Error;
use regex::Regex;
use std::{collections::HashMap, sync::LazyLock};

pub(crate) static URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)/\*.*?\*/|\burl\(\s*['"]?#([^\s'"()\\]+)['"]?\s*\)|"[^"]*"|'[^']*'"#)
        .unwrap()
});
pub(crate) static TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|;)\s*([^\s;]+)\.[a-zA-Z_][\w-]*").unwrap());
pub(crate) fn css_attribute(key: &str) -> bool {
    matches!(
        key,
        "fill"
            | "stroke"
            | "clip-path"
            | "mask"
            | "filter"
            | "cursor"
            | "marker"
            | "marker-start"
            | "marker-mid"
            | "marker-end"
            | "style"
            | "color-profile"
            | "shape-inside"
            | "shape-subtract"
            | "offset-path"
    )
}

/// Match literal SVG IDs first, followed by a group path and then a short name.
/// Callers must reject ties at the best rank.
pub fn id_match(id: &str, requested: &str) -> u8 {
    if id == requested {
        3
    } else if requested.contains('.') && id == requested.replace('.', "--") {
        2
    } else if id
        .rsplit_once("--")
        .is_some_and(|(_, leaf)| leaf == requested)
    {
        1
    } else {
        0
    }
}

/// Rebuild a qualified lookup path from the emitted group hierarchy.
pub fn qualified(parent: &str, id: &str) -> String {
    if parent.is_empty() || id.strip_prefix(parent).is_some_and(|s| s.starts_with("--")) {
        id.to_owned()
    } else {
        format!("{parent}--{id}")
    }
}

pub fn child_scope(parent: &str, n: &Node) -> String {
    if scoped_group(n) {
        if let Some(id) = n.attrs.get("id").or_else(|| n.attrs.get("xml:id")) {
            return qualified(parent, id);
        }
    }
    parent.to_owned()
}

pub fn scoped_match(parent: &str, id: &str, requested: &str) -> u8 {
    let rank = id_match(id, requested);
    if rank < 2
        && (requested.contains('.') || requested.contains("--"))
        && qualified(parent, id) == requested.replace('.', "--")
    {
        2
    } else {
        rank
    }
}

#[derive(Default)]
struct Names {
    // An explicit root ID takes precedence over the unique short-name lookup.
    ids: HashMap<String, String>,
    short: HashMap<String, Option<String>>,
    variants: HashMap<String, Vec<String>>,
}
fn reference(at: usize, msg: String) -> Error {
    Error::new(at, "E_REFERENCE", msg)
}
fn source(mut err: Error, n: &Node) -> Error {
    err.file = Some(n.file);
    err.stack.clone_from(&n.calls);
    err.call_files.clone_from(&n.call_files);
    err
}

fn scoped_group(n: &Node) -> bool {
    n.local() == "g"
        && !n
            .attrs
            .get("id")
            .is_some_and(|id| vela_stdlib::binding::internal_id(id))
}

impl Names {
    fn declare(&mut self, vm: &mut Execution, nodes: &mut [Node], parent: &str) -> Result<()> {
        for n in nodes {
            if !n.is_element() || n.namespace != SVG {
                continue;
            }
            let mut scope = parent;
            let key = if n.attrs.contains_key("id") {
                "id"
            } else {
                "xml:id"
            };
            if let Some(raw) = n.attrs.get(key) {
                let at = n.offsets.get(key).copied().unwrap_or(n.at);
                let id = if parent.is_empty() || vela_stdlib::binding::internal_id(raw) {
                    raw.clone()
                } else {
                    vm.reserve(at, parent.len() + 2)?;
                    let id = format!("{parent}--{raw}");
                    if id.len() > vm.budget.limits.string {
                        return Err(source(vm.budget.exceeded(at, "string", id.len()), n));
                    }
                    self.variants
                        .entry(raw.clone())
                        .or_default()
                        .push(id.clone());
                    self.short
                        .entry(raw.clone())
                        .and_modify(|v| *v = None)
                        .or_insert_with(|| Some(id.clone()));
                    id
                };
                if self
                    .ids
                    .insert(id.clone(), raw.clone())
                    .is_some_and(|previous| previous != *raw)
                {
                    return Err(source(
                        reference(
                            at,
                            format!("SVG ID '{id}' conflicts with a named group path"),
                        ),
                        n,
                    ));
                }
                if *raw != id {
                    n.attrs.insert(key.into(), id);
                }
                if scoped_group(n) {
                    scope = &n.attrs[key];
                }
            }
            self.declare(vm, &mut n.children, scope)?;
        }
        Ok(())
    }

    fn resolve(&self, mut parent: &str, raw: &str, at: usize) -> Result<Option<&str>> {
        let path = raw.replace('.', "--");
        loop {
            for name in [raw, path.as_str()] {
                if parent.is_empty() {
                    if let Some((id, _)) = self.ids.get_key_value(name) {
                        return Ok(Some(id));
                    }
                } else if let Some((id, _)) = self.ids.get_key_value(&format!("{parent}--{name}")) {
                    return Ok(Some(id));
                }
                if raw == path {
                    break;
                }
            }
            if parent.is_empty() {
                break;
            }
            parent = parent.rsplit_once("--").map_or("", |(p, _)| p);
        }
        match self.short.get(raw) {
            Some(None) => Err(reference(
                at,
                format!(
                    "Ambiguous reference #{raw}. Qualify it with the group id, e.g. #group.{raw}"
                ),
            )),
            Some(Some(id)) => Ok(Some(id)),
            None => Ok(None),
        }
    }

    fn exported<'a>(&'a self, path: &'a str) -> &'a str {
        if let Some(raw) = self.ids.get(path) {
            if !self.ids.contains_key(raw) && self.short.get(raw).is_some_and(Option::is_some) {
                return raw;
            }
        }
        path
    }

    // Only rewrite selector tokens before a rule opening brace. In particular
    // a paint such as #abc, a quoted string or a comment is not a selector.
    fn selectors(
        &self,
        vm: &mut Execution,
        scope: &str,
        css: &mut String,
        at: usize,
    ) -> Result<()> {
        static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r##"(?s)/\*.*?\*/|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|#([\w-]+)|[{};,()]"##)
                .unwrap()
        });
        let mut pending = Vec::new();
        let mut parts = Vec::new();
        let mut start = 0;
        let mut copied = 0;
        let mut depth = 0usize;
        let mut out = String::new();
        for cap in TOKEN.captures_iter(css) {
            let token = cap.get(0).unwrap();
            if let Some(key) = cap.get(1) {
                if self
                    .variants
                    .get(key.as_str())
                    .is_some_and(|ids| ids.len() > 1 || self.ids.contains_key(key.as_str()))
                {
                    pending.push((token.range(), key.as_str()));
                }
                continue;
            }
            match token.as_str() {
                "(" => {
                    depth += 1;
                    continue;
                }
                ")" => {
                    depth = depth.saturating_sub(1);
                    continue;
                }
                "," if depth == 0 => {}
                "{" | "}" | ";" => {}
                _ => continue,
            }
            if !pending.is_empty() {
                parts.push((start, token.start(), std::mem::take(&mut pending)));
            }
            start = token.end();
            match token.as_str() {
                "," => continue,
                "{" => {}
                _ => {
                    parts.clear();
                    continue;
                }
            }
            for (mut start, end, entries) in parts.drain(..) {
                // Expand the selector list using CSS 2 syntax, also understood
                // by the rasterizer. Charge each copy before allocating it.
                out.push_str(&css[copied..start]);
                let mut selectors = vec![String::new()];
                for (range, key) in entries {
                    let ids = match self.resolve(scope, key, at) {
                        Ok(Some(path)) => vec![self.exported(path)],
                        Ok(None) => vec![key],
                        Err(_) => self.variants[key].iter().map(String::as_str).collect(),
                    };
                    let mut next = Vec::new();
                    let mut size = 0usize;
                    for prefix in selectors {
                        for id in &ids {
                            let gap = &css[start..range.start];
                            let bytes = prefix.len() + gap.len() + id.len() + 2;
                            size = size.saturating_add(bytes);
                            if size > vm.budget.limits.string {
                                return Err(vm.budget.exceeded(at, "string", size));
                            }
                            vm.reserve(at, bytes)?;
                            next.push(format!("{prefix}{gap}#{id}"));
                        }
                    }
                    selectors = next;
                    start = range.end;
                }
                let tail = &css[start..end];
                for (i, selector) in selectors.into_iter().enumerate() {
                    let bytes = tail.len() + selector.len() + 1;
                    let total = out.len().saturating_add(bytes);
                    if total > vm.budget.limits.string {
                        return Err(vm.budget.exceeded(at, "string", total));
                    }
                    vm.reserve(at, bytes)?;
                    if i != 0 {
                        out.push(',');
                    }
                    out.push_str(&selector);
                    out.push_str(tail);
                }
                copied = end;
            }
        }
        if copied != 0 {
            out.push_str(&css[copied..]);
            *css = out;
        }
        Ok(())
    }

    fn rewrite(
        &self,
        vm: &mut Execution,
        scope: &str,
        value: &mut String,
        pattern: &Regex,
        at: usize,
    ) -> Result<()> {
        let mut out = String::new();
        let mut last = 0;
        for capture in pattern.captures_iter(value) {
            let Some(m) = capture.get(1) else { continue };
            if value[..capture.get(0).unwrap().start()].ends_with('-') {
                continue;
            }
            let key = percent_encoding::percent_decode_str(m.as_str()).decode_utf8_lossy();
            if let Some(id) = self.resolve(scope, &key, at)? {
                let id = self.exported(id);
                if id != key {
                    vm.reserve(at, id.len().saturating_sub(m.len()))?;
                    out.push_str(&value[last..m.start()]);
                    out.push_str(id);
                    last = m.end();
                }
            }
        }
        if last > 0 {
            out.push_str(&value[last..]);
            *value = out;
        }
        Ok(())
    }

    fn bind(&self, vm: &mut Execution, nodes: &mut [Node], parent: &str) -> Result<()> {
        static HREF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*#(\S+)\s*$").unwrap());
        static LIST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\S+)").unwrap());
        for n in nodes {
            if n.namespace != SVG || !n.is_element() {
                continue;
            }
            let group = scoped_group(n);
            let animation = matches!(n.local(), "set" | "animate");
            let scope = if group {
                n.attrs
                    .get("id")
                    .or_else(|| n.attrs.get("xml:id"))
                    .map_or(parent, String::as_str)
            } else {
                parent
            };
            if n.local() == "style" {
                for c in n
                    .children
                    .iter_mut()
                    .filter(|c| matches!(c.name.as_str(), "!text" | "!cdata"))
                {
                    self.selectors(vm, scope, &mut c.value, c.at)?;
                    self.rewrite(vm, scope, &mut c.value, &URL, c.at)?;
                }
            }
            self.bind(vm, &mut n.children, scope)?;
            let scope = group.then(|| scope.to_owned());
            for (key, value) in &mut n.attrs {
                if matches!(key.as_str(), "id" | "xml:id") {
                    let actual = self.exported(value);
                    if actual != value {
                        *value = actual.to_owned();
                    }
                    continue;
                }
                let pattern = match key.as_str() {
                    "href" | "xlink:href" => &HREF,
                    _ if n.xlinks.contains(key) => &HREF,
                    "begin" | "end" => &TIME,
                    "aria-labelledby" | "aria-describedby" => &LIST,
                    k if css_attribute(k) && value.contains('#') => &URL,
                    _ => continue,
                };
                let at = n.offsets.get(key).copied().unwrap_or(n.at);
                if let Err(e) =
                    self.rewrite(vm, scope.as_deref().unwrap_or(parent), value, pattern, at)
                {
                    return Err(source(e, n));
                }
                // Chromium can read the first '-' in a scoped event ID as
                // a negative time offset. An explicit zero disambiguates it.
                if animation && key == "begin" && value.ends_with(".click") && value.contains('-') {
                    vm.reserve(at, 3)?;
                    value.push_str("+0s");
                }
            }
        }
        Ok(())
    }
}

impl Execution {
    pub(crate) fn scope_objects(&mut self) -> Result<()> {
        let mut nodes = std::mem::take(&mut self.document.nodes);
        let mut names = Names::default();
        let result = names.declare(self, &mut nodes, "").and_then(|()| {
            if names.short.is_empty() {
                return Ok(());
            }
            names.bind(self, &mut nodes, "")
        });
        self.document.nodes = nodes;
        result
    }
}
