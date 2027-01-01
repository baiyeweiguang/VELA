//! Static SVG reuse. Stage disjoint edits, measure the actual serialized
//! document and restore the prior nodes if either size check fails.
use super::*;
use crate::{serialize, Error};
use flate2::{write::GzEncoder, Compression};
use std::{collections::HashMap, io::Write};

fn shape(name: &str) -> bool {
    matches!(
        name,
        "g" | "path" | "circle" | "ellipse" | "line" | "polygon" | "polyline" | "rect" | "use"
    )
}
fn fixed(k: &str) -> bool {
    matches!(
        k,
        "id" | "style"
            | "clip-path"
            | "mask"
            | "filter"
            | "marker"
            | "marker-start"
            | "marker-mid"
            | "marker-end"
            | "vector-effect"
            | "transform-origin"
            | "transform-box"
            | "pointer-events"
            | "cursor"
            | "display"
            | "visibility"
    )
}
fn static_tag(name: &str) -> bool {
    shape(name)
        || matches!(
            name,
            "defs"
                | "symbol"
                | "stop"
                | "linearGradient"
                | "radialGradient"
                | "clipPath"
                | "mask"
                | "filter"
                | "pattern"
                | "feTurbulence"
                | "feColorMatrix"
                | "feDisplacementMap"
                | "feGaussianBlur"
                | "feBlend"
                | "feOffset"
                | "feMerge"
                | "feMergeNode"
                | "title"
                | "desc"
                | "text"
                | "tspan"
        )
}

pub(super) fn drawable(root: &Node) -> Vec<Address> {
    drawable_from(root, Vec::new())
}
fn drawable_from(root: &Node, start: Address) -> Vec<Address> {
    let mut live = Vec::new();
    let mut stack = vec![start];
    while let Some(path) = stack.pop() {
        for (i, child) in node(root, &path).children.iter().enumerate().rev() {
            if shape(&child.name) {
                let mut id = path.clone();
                id.push(i);
                stack.push(id);
            }
        }
        if !node(root, &path).attrs.keys().any(|k| fixed(k)) && shape(&node(root, &path).name) {
            live.push(path);
        }
    }
    live
}

fn attr_bytes(k: &str, v: &str) -> usize {
    let mut text = String::new();
    super::super::markup::escape(v, true, &mut text);
    4 + k.len() + text.len()
}

fn markup(n: &Node) -> usize {
    n.name.len()
        + 3
        + n.attrs.iter().map(|(k, v)| attr_bytes(k, v)).sum::<usize>()
        + if n.children.is_empty() {
            0
        } else {
            n.name.len() + 2
        }
}

fn sorted(attrs: &Attrs) -> Paint {
    let mut pairs: Paint = attrs.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    pairs.sort();
    pairs
}

struct Batch {
    nodes: Vec<Address>,
    cost: usize,
}

// Intern child order, every descendant transform, and sorted attributes.
// Only a candidate root's own transform can vary across its instances.
fn groups(root: &Node, live: &[Address]) -> Vec<Batch> {
    let mut intern = HashMap::new();
    let mut index: HashMap<Address, (usize, usize)> = HashMap::new();
    let mut batches = IndexMap::new();
    for address in live.iter().rev() {
        let n = node(root, address);
        let children: Option<Vec<_>> = (0..n.children.len())
            .map(|j| {
                let mut child = address.clone();
                child.push(j);
                index.get(&child).copied()
            })
            .collect();
        let Some(children) = children else { continue };
        let mut attrs = sorted(&n.attrs);
        let serials: Vec<_> = children.iter().map(|c| c.0).collect();
        let next = intern.len();
        let id = *intern
            .entry((&n.name, attrs.clone(), serials.clone()))
            .or_insert(next);
        let size = markup(n) + children.iter().map(|c| c.1).sum::<usize>();
        index.insert(address.clone(), (id, size));
        if n.name == "g" && !children.is_empty() {
            attrs.retain(|(k, _)| k != "transform");
            let cost = size
                - n.attrs
                    .get("transform")
                    .map_or(0, |v| attr_bytes("transform", v));
            batches
                .entry((cost, attrs, serials))
                .or_insert_with(Vec::new)
                .push(address.clone());
        }
    }
    let mut out: Vec<_> = batches
        .into_iter()
        .filter_map(|((cost, _, _), mut nodes)| {
            nodes.reverse();
            (nodes.len() > 1).then_some(Batch { nodes, cost })
        })
        .collect();
    out.sort_by_key(|b| std::cmp::Reverse(b.cost));
    out
}

fn movable(k: &str) -> bool {
    paint_key(k) || matches!(k, "d" | "transform" | "stroke-dashoffset")
}

fn paths(root: &Node, live: Vec<Address>) -> Vec<Batch> {
    let mut batches = IndexMap::new();
    for address in live {
        let n = node(root, &address);
        if n.name == "path" && n.children.is_empty() && n.attrs.keys().all(|k| movable(k)) {
            if let Some(data) = n.attrs.get("d").filter(|s| !s.is_empty()) {
                batches.entry(data).or_insert_with(Vec::new).push(address);
            }
        }
    }
    batches
        .into_iter()
        .filter_map(|(data, nodes)| {
            (nodes.len() > 1).then(|| Batch {
                nodes,
                cost: 7 + attr_bytes("d", data),
            })
        })
        .collect()
}

pub(super) enum Edit {
    Replace(Address, Box<Node>),
    Attributes(Address, Attrs),
}

impl Edit {
    pub fn address(&self) -> &Address {
        match self {
            Self::Replace(path, _) | Self::Attributes(path, _) => path,
        }
    }
    pub fn swap(&mut self, root: &mut Node) {
        match self {
            Self::Replace(path, new) => std::mem::swap(node_mut(root, path), new),
            Self::Attributes(path, new) => std::mem::swap(&mut node_mut(root, path).attrs, new),
        }
    }
}

fn measure(vm: &mut Execution, root: &Node) -> Result<(usize, usize)> {
    vm.budget
        .charge(root.at, vm.budget.node_count, 320 * 1024)?;
    let data = serialize(std::slice::from_ref(root));
    vm.budget
        .charge(root.at, 1 + data.len() / 64, 2 * data.len())?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    let compressed = encoder
        .write_all(data.as_bytes())
        .and_then(|_| encoder.finish())
        .map_err(|err| Error::new(root.at, "E_BACKEND", err.to_string()))?;
    Ok((data.len(), compressed.len()))
}

pub(super) struct Reuse {
    size: Option<(usize, usize)>,
    ids: HashSet<String>,
    serial: usize,
    templates: Vec<Address>,
}

impl Reuse {
    pub fn new(root: &Node, addresses: &[Address]) -> Option<Self> {
        static LOCAL: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^#[a-zA-Z_][a-zA-Z0-9_.-]*$").unwrap());
        static URL: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^url\(#[a-zA-Z0-9_.-]+\)$").unwrap());
        if root.name != "svg" {
            return None;
        }
        let mut ids = HashSet::new();
        let mut references = Vec::new();
        for address in addresses {
            let n = node(root, address);
            if matches!(n.name.as_str(), "!comment" | "!text") {
                continue;
            }
            if n.namespace != SVG || !address.is_empty() && !static_tag(&n.name) {
                return None;
            }
            for (k, v) in &n.attrs {
                if k.contains(':') || k == "class" || k.to_ascii_lowercase().starts_with("on") {
                    return None;
                }
                if !address.is_empty()
                    && (matches!(k.as_str(), "tabindex" | "role" | "xmlns")
                        || k.starts_with("aria-"))
                {
                    return None;
                }
                if k == "style"
                    && !matches!(
                        v.as_str(),
                        "mix-blend-mode:screen"
                            | "mix-blend-mode:multiply"
                            | "mix-blend-mode:overlay"
                            | "mix-blend-mode:soft-light"
                    )
                {
                    return None;
                }
                if k == "id" && !ids.insert(v.clone()) {
                    return None;
                }
                if k == "href" {
                    if !LOCAL.is_match(v) {
                        return None;
                    }
                    references.push(&v[1..]);
                }
                let lower = v.to_ascii_lowercase();
                if lower.contains("var(") || v.contains('\\') {
                    return None;
                }
                if lower.contains("url(") {
                    if !URL.is_match(v) {
                        return None;
                    }
                    references.push(&v[5..v.len() - 1]);
                } else if matches!(k.as_str(), "fill" | "stroke")
                    && (lower.contains("context-fill") || lower.contains("context-stroke"))
                {
                    return None;
                }
            }
        }
        if references.iter().any(|r| !ids.contains(*r)) {
            return None;
        }
        Some(Self {
            size: None,
            ids,
            serial: 0,
            templates: Vec::new(),
        })
    }

    pub fn accept(
        &mut self,
        vm: &mut Execution,
        root: &mut Node,
        extra: Node,
        mut edits: Vec<Edit>,
        created: usize,
    ) -> Result<bool> {
        if edits.is_empty() || vm.budget.node_count + created > vm.budget.limits.nodes {
            return Ok(false);
        }
        let before = if let Some(size) = self.size {
            size
        } else {
            let size = measure(vm, root)?;
            self.size = Some(size);
            size
        };
        for edit in &mut edits {
            edit.swap(root);
        }
        root.children.push(extra);
        let size = measure(vm, root);
        if let Ok(after) = size {
            if after.0 < before.0 && after.1 <= before.1 {
                vm.budget.node_count += created;
                vm.budget.charge(root.at, created, 320 * created)?;
                *vm.document
                    .svg_stats
                    .entry("reuse_bytes_saved".into())
                    .or_default() += before.0 - after.0;
                *vm.document
                    .svg_stats
                    .entry("reuse_gzip_bytes_saved".into())
                    .or_default() += before.1 - after.1;
                self.size = Some(after);
                return Ok(true);
            }
        }
        root.children.pop();
        for edit in edits.iter_mut().rev() {
            edit.swap(root);
        }
        size.map(|_| false)
    }

    fn name(&mut self) -> String {
        loop {
            let name = format!("r{}", suffix(self.serial));
            if !self.ids.contains(&name) {
                return name;
            }
            self.serial += 1;
        }
    }

    fn commit(
        &mut self,
        vm: &mut Execution,
        root: &mut Node,
        kind: &str,
        defs: Vec<Node>,
        edits: Vec<Edit>,
        created: usize,
    ) -> Result<()> {
        if defs.is_empty() {
            return Ok(());
        }
        let (count, uses, index) = (defs.len(), edits.len(), root.children.len());
        let mut wrapper = generated("defs", root);
        wrapper.children = defs;
        if self.accept(vm, root, wrapper, edits, created + 1)? {
            for (j, def) in root.children[index].children.iter().enumerate() {
                self.ids.insert(def.attrs["id"].clone());
                if kind == "group" {
                    self.templates.push(vec![index, j]);
                }
            }
            vm.document.svg_stats.insert(format!("{kind}_defs"), count);
            vm.document.svg_stats.insert(format!("{kind}_uses"), uses);
        } else {
            self.serial = 0;
        }
        Ok(())
    }

    fn share(
        &mut self,
        vm: &mut Execution,
        root: &mut Node,
        kind: &str,
        batches: Vec<Batch>,
    ) -> Result<()> {
        let mut defs = Vec::new();
        let mut edits = Vec::new();
        let mut hidden = HashSet::<Address>::new();
        let shared = |k: &str| {
            if kind == "group" {
                k != "transform"
            } else {
                k == "d"
            }
        };
        for Batch { mut nodes, cost } in batches {
            nodes.retain(|path| !(1..=path.len()).any(|i| hidden.contains(&path[..i])));
            if nodes.len() < 2 {
                continue;
            }
            let name = self.name();
            let count = nodes.len();
            if (count - 1) * cost
                <= name.len() + 6 + count * format!("<use href=\"#{name}\"/>").len()
                || name.len() + 1 > vm.budget.limits.string
            {
                continue;
            }
            let first = node(root, &nodes[0]);
            let mut template = generated(&first.name, first);
            template.attrs.insert("id".into(), name.clone());
            template.attrs.extend(
                first
                    .attrs
                    .iter()
                    .filter(|(k, _)| shared(k))
                    .map(|(k, v)| (k.clone(), v.clone())),
            );
            template.children.clone_from(&first.children);
            defs.push(template);
            self.serial += 1;
            for address in nodes {
                if kind == "group" {
                    hidden.insert(address.clone());
                }
                let n = node(root, &address);
                let mut instance = generated("use", n);
                instance.attrs.insert("href".into(), format!("#{name}"));
                instance.attrs.extend(
                    n.attrs
                        .iter()
                        .filter(|(k, _)| !shared(k))
                        .map(|(k, v)| (k.clone(), v.clone())),
                );
                edits.push(Edit::Replace(address, Box::new(instance)));
            }
        }
        let created = defs.len();
        self.commit(vm, root, kind, defs, edits, created)
    }

    fn live(&self, root: &Node) -> Vec<Address> {
        let mut live = drawable(root);
        for group in &self.templates {
            live.extend(drawable_from(root, group.clone()));
        }
        live
    }

    pub fn factor(&mut self, vm: &mut Execution, root: &mut Node) -> Result<()> {
        let bytes = serialize(std::slice::from_ref(root)).len();
        vm.budget.charge(
            root.at,
            3 * vm.budget.node_count,
            1024 * vm.budget.node_count + bytes,
        )?;
        let batches = groups(root, &drawable(root));
        self.share(vm, root, "group", batches)?;
        if vm.options.svg_target == "chromium" {
            vm.budget.charge(
                root.at,
                vm.budget.node_count,
                512 * vm.budget.node_count + 2 * self.size.map_or(bytes, |s| s.0),
            )?;
            self.layers(vm, root)?;
        }
        let batches = paths(root, self.live(root));
        self.share(vm, root, "path", batches)
    }

    // Chromium can parameterize a stack of strokes with one shared CSS path.
    // Whitelist every substituted token separately, including complete path
    // validation: a valid SVG prefix alone is insufficient for CSS path().
    fn layers(&mut self, vm: &mut Execution, root: &mut Node) -> Result<()> {
        static NUMBER: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^-?(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+)$").unwrap());
        static DATA: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[MmZzLlHhVvCcSsQqTtAaEe0-9., +\-]+$").unwrap());
        let mut stacks = IndexMap::new();
        for address in self.live(root) {
            let group = node(root, &address);
            if group.name != "g"
                || !(2..=32).contains(&group.children.len())
                || group.attrs.keys().any(|k| {
                    !matches!(
                        k.as_str(),
                        "fill" | "stroke" | "stroke-linejoin" | "stroke-linecap"
                    )
                })
            {
                continue;
            }
            let Some(data) = group.children[0].attrs.get("d") else {
                continue;
            };
            if !DATA.is_match(data)
                || group.children.iter().any(|p| {
                    p.name != "path"
                        || !p.children.is_empty()
                        || p.attrs.get("d") != Some(data)
                        || p.attrs.keys().any(|k| !movable(k))
                })
            {
                continue;
            }
            if crate::model::path_signature(data, group.at).is_err() {
                continue;
            }
            let rows: Vec<_> = group
                .children
                .iter()
                .map(|p| {
                    sorted(&p.attrs)
                        .into_iter()
                        .map(|(k, v)| {
                            let variable = k == "d"
                                || matches!(
                                    k.as_str(),
                                    "opacity" | "stroke-width" | "stroke-dashoffset"
                                ) && NUMBER.is_match(&v);
                            (k, (!variable).then_some(v))
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            stacks
                .entry((sorted(&group.attrs), rows))
                .or_insert_with(Vec::new)
                .push(address);
        }
        let mut defs = Vec::new();
        let mut edits = Vec::new();
        let mut created = 0;
        for batch in stacks.into_values().filter(|b| b.len() > 1) {
            let first = node(root, &batch[0]);
            let name = self.name();
            let mut template = generated("g", first);
            template.attrs.insert("id".into(), name.clone());
            template.attrs.extend(first.attrs.clone());
            let mut params = Vec::new();
            for (i, path) in first.children.iter().enumerate() {
                let mut child = generated("path", path);
                let mut css = String::from("d:var(--a)");
                for (k, v) in &path.attrs {
                    if k == "d" {
                        continue;
                    }
                    if batch
                        .iter()
                        .all(|addr| node(root, addr).children[i].attrs[k] == *v)
                    {
                        child.attrs.insert(k.clone(), v.clone());
                    } else {
                        params.push((i, k));
                        css.push_str(&format!(";{k}:var(--{})", suffix(params.len())));
                    }
                }
                child.attrs.insert("style".into(), css);
                template.children.push(child);
            }
            if template
                .children
                .iter()
                .any(|n| n.attrs["style"].len() > vm.budget.limits.string)
            {
                continue;
            }
            let mut uses = Vec::new();
            let mut before = 0;
            let mut after = layer_size(&template);
            let mut fits = true;
            for address in batch {
                let group = node(root, &address);
                let mut vars = format!("--a:path('{}')", group.children[0].attrs["d"]);
                for (j, &(i, k)) in params.iter().enumerate() {
                    vars.push_str(&format!(
                        ";--{}:{}",
                        suffix(j + 1),
                        group.children[i].attrs[k]
                    ));
                }
                if vars.len() > vm.budget.limits.string {
                    fits = false;
                    break;
                }
                let mut instance = generated("use", group);
                instance.attrs.insert("href".into(), format!("#{name}"));
                instance.attrs.insert("style".into(), vars);
                before += layer_size(group);
                after += layer_size(&instance);
                uses.push(Edit::Replace(address, Box::new(instance)));
            }
            if !fits || after >= before {
                continue;
            }
            self.serial += 1;
            created += 1 + template.children.len();
            defs.push(template);
            edits.extend(uses);
        }
        self.commit(vm, root, "layer", defs, edits, created)
    }
}

fn layer_size(n: &Node) -> usize {
    markup(n) + n.children.iter().map(markup).sum::<usize>()
}
