//! Optional passes on a complete, standalone SVG. Only compiler-generated
//! paint values or a bounded subset of authored tokens may enter generated CSS.
mod reuse;

use super::SVG;
use crate::{render::encoding, Attrs, Node, Result, Vm};
use indexmap::IndexMap;
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

type Address = Vec<usize>;
type Paint = Vec<(String, String)>;

fn node<'a>(mut root: &'a Node, address: &[usize]) -> &'a Node {
    for &index in address {
        root = &root.children[index];
    }
    root
}
fn node_mut<'a>(mut root: &'a mut Node, address: &[usize]) -> &'a mut Node {
    for &index in address {
        root = &mut root.children[index];
    }
    root
}

fn walk(root: &Node) -> Vec<Address> {
    let mut out = Vec::new();
    let mut stack = vec![Vec::new()];
    while let Some(path) = stack.pop() {
        let current = node(root, &path);
        for i in (0..current.children.len()).rev() {
            let mut child = path.clone();
            child.push(i);
            stack.push(child);
        }
        out.push(path);
    }
    out
}

fn generated(name: &str, source: &Node) -> Node {
    let mut out = Node::new(name, source.at);
    out.file = source.file;
    out.calls.clone_from(&source.calls);
    out.call_files.clone_from(&source.call_files);
    out.trace.clone_from(&source.trace);
    out
}

fn safe(n: &Node) -> bool {
    if matches!(
        n.local(),
        "style" | "script" | "foreignObject" | "link" | "handler" | "!pi"
    ) {
        return false;
    }
    for (k, v) in &n.attrs {
        if matches!(k.as_str(), "class" | "style" | "xml:base")
            || k.to_ascii_lowercase().starts_with("on")
        {
            return false;
        }
        if k == "attributeName"
            && (matches!(v.trim(), "class" | "style")
                || v.trim() == "d" && n.attrs.keys().any(|a| a.rsplit(':').next() == Some("href")))
        {
            return false;
        }
    }
    true
}

fn polyline(vm: &mut Vm, n: &mut Node) -> Result<bool> {
    let Some(path) = n.attrs.get("d").filter(|s| s.starts_with('M')) else {
        return Ok(false);
    };
    let Some(compact) = encoding::authored_static(vm, n.at, path)? else {
        return Ok(false);
    };
    if !n.children.is_empty() {
        if n.children.len() != 1 {
            return Ok(false);
        }
        let anim = &mut n.children[0];
        if anim.local() != "animate" || anim.namespace != SVG || !anim.children.is_empty() {
            return Ok(false);
        }
        let a = &mut anim.attrs;
        if a.get("attributeName").map(String::as_str) != Some("d")
            || a.get("calcMode").is_some_and(|v| v != "linear")
            || a.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "attributeName"
                        | "values"
                        | "begin"
                        | "end"
                        | "dur"
                        | "fill"
                        | "repeatCount"
                        | "repeatDur"
                        | "calcMode"
                        | "restart"
                )
            })
        {
            return Ok(false);
        }
        let Some(values) = a.get("values") else {
            return Ok(false);
        };
        if !(1..=2048).contains(&values.matches(';').count()) {
            return Ok(false);
        }
        let Some(track) = encoding::authored_track(vm, anim.at, values)? else {
            return Ok(false);
        };
        if track.cost() < values.len() {
            let series = track.values.join(";");
            vm.charge(anim.at, 1 + series.len() / 64, 4 * series.len())?;
            a.insert("values".into(), series);
            if let Some(times) = track.times {
                a.insert("keyTimes".into(), times.join(";"));
            }
        }
    }
    if compact.len() < path.len() {
        n.attrs.insert("d".into(), compact);
    }
    *vm.svg_stats.entry("paths_2d".into()).or_default() += 1;
    Ok(true)
}

fn paint_key(k: &str) -> bool {
    matches!(
        k,
        "fill"
            | "stroke"
            | "opacity"
            | "stroke-width"
            | "stroke-opacity"
            | "stroke-miterlimit"
            | "stroke-linejoin"
            | "stroke-linecap"
            | "stroke-dasharray"
    )
}

fn allowed(k: &str, v: &str, static_paint: bool) -> bool {
    static COLOR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:#[0-9a-fA-F]{3,8}|[a-zA-Z]+|url\(#[a-zA-Z_][a-zA-Z_0-9.-]*\))$").unwrap()
    });
    static NUMBER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:px|%)?$").unwrap());
    static DASHES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+)(?: +(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+))*$")
            .unwrap()
    });
    match k {
        "fill" | "stroke" => COLOR.is_match(v),
        "opacity" | "stroke-width" | "stroke-opacity" | "stroke-miterlimit" => NUMBER.is_match(v),
        "stroke-linejoin" => matches!(v, "miter" | "round" | "bevel"),
        "stroke-linecap" => matches!(v, "butt" | "round" | "square"),
        "stroke-dasharray" => static_paint && DASHES.is_match(v),
        _ => false,
    }
}

fn suffix(mut serial: usize) -> String {
    const LABELS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut result = String::new();
    loop {
        result.insert(0, LABELS[serial % 62] as char);
        if serial < 62 {
            return result;
        }
        serial = serial / 62 - 1;
    }
}

fn gain(paint: &Paint, count: usize, name: &str) -> isize {
    let fields = paint.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>();
    let per_node = fields + 4 * paint.len();
    let css = name.len() + 2 + fields + 2 * paint.len();
    (count * per_node) as isize - (count * (9 + name.len()) + css) as isize
}

fn pool_styles(
    vm: &mut Vm,
    root: &mut Node,
    items: Vec<Address>,
    reuse: Option<&mut reuse::Reuse>,
) -> Result<()> {
    if items.len() < 2 || vm.node_count + 2 > vm.limits.nodes {
        return Ok(());
    }
    let standalone = reuse.is_some();
    vm.charge(
        root.at,
        items.len(),
        items.len() * if standalone { 512 } else { 128 },
    )?;
    let mut groups: IndexMap<Paint, Vec<usize>> = IndexMap::new();
    for (i, path) in items.iter().enumerate() {
        let mut paint: Paint = node(root, path)
            .attrs
            .iter()
            .filter(|(k, v)| allowed(k, v, standalone))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if paint.is_empty() {
            continue;
        }
        paint.sort();
        groups.entry(paint.clone()).or_default().push(i);
        if standalone {
            for key in ["opacity", "stroke-width"] {
                let n = paint.len();
                paint.retain(|(k, _)| k != key);
                if !paint.is_empty() && paint.len() != n {
                    groups.entry(paint.clone()).or_default().push(i);
                }
            }
        }
    }
    let mut batches: Vec<_> = groups.into_iter().collect();
    if standalone {
        batches.sort_by_key(|(paint, ids)| -gain(paint, ids.len(), "v0"));
    }
    let mut used = HashSet::new();
    let mut rules = String::new();
    let mut edits = Vec::new();
    let mut saved = 0;
    let mut count = 0;
    for (paint, mut ids) in batches {
        ids.retain(|i| !used.contains(i));
        if ids.len() < 2 {
            continue;
        }
        let name = if standalone {
            format!("v{}", suffix(count))
        } else {
            format!("v{count}")
        };
        let bytes = gain(&paint, ids.len(), &name);
        if bytes <= 0 {
            continue;
        }
        saved += bytes;
        count += 1;
        rules.push('.');
        rules.push_str(&name);
        rules.push('{');
        for (j, (k, v)) in paint.iter().enumerate() {
            if j > 0 {
                rules.push(';');
            }
            rules.push_str(k);
            rules.push(':');
            rules.push_str(v);
        }
        rules.push('}');
        for id in ids {
            used.insert(id);
            let path = &items[id];
            let mut attrs = node(root, path).attrs.clone();
            attrs.retain(|key, _| !paint.iter().any(|p| p.0 == *key));
            attrs.insert("class".into(), name.clone());
            edits.push(reuse::Edit::Attributes(path.clone(), attrs));
        }
    }
    let tag = format!("{}style", root.name.strip_suffix("svg").unwrap_or(""));
    saved -= (2 * tag.len() + 5) as isize;
    if saved <= 0 || rules.len() > vm.limits.string {
        return Ok(());
    }
    let source = node(root, edits[0].address());
    vm.charge(source.at, 1 + rules.len() / 64, 4 * rules.len())?;
    let mut text = generated("!text", source);
    text.value = rules;
    let mut style = generated(&tag, source);
    style.children.push(text);
    if let Some(reuse) = reuse {
        if !reuse.accept(vm, root, style, edits, 2)? {
            return Ok(());
        }
    } else {
        for mut edit in edits {
            edit.swap(root);
        }
        root.children.push(style);
        vm.node_count += 2;
    }
    vm.svg_stats.insert("style_rules".into(), count);
    vm.svg_stats
        .insert("style_bytes_saved".into(), saved as usize);
    Ok(())
}

fn optimize(vm: &mut Vm, root: &mut Node, single: bool, no_pi: bool) -> Result<()> {
    if !vm.options.optimize_2d {
        // Plain 2D documents do not pay for the optional document pass.
        let mut stack = vec![&*root];
        let mut any_projected = false;
        while let Some(node) = stack.pop() {
            if node.projected {
                any_projected = true;
                break;
            }
            stack.extend(&node.children);
        }
        if !any_projected {
            return Ok(());
        }
    }
    vm.charge(root.at, vm.node_count, 16 * vm.node_count)?;
    let addresses = walk(root);
    let css_safe = no_pi && addresses.iter().all(|p| safe(node(root, p)));
    let mut items: Vec<_> = addresses
        .iter()
        .filter(|p| node(root, p).projected)
        .cloned()
        .collect();
    items.sort_by_key(|path| node(root, path).projection_order);
    let generated = !items.is_empty();
    if css_safe && vm.options.optimize_2d {
        for path in addresses.iter().rev() {
            let n = node_mut(root, path);
            if !n.projected && n.namespace == SVG && n.local() == "path" && polyline(vm, n)? {
                items.push(path.clone());
            }
        }
    }
    if single && vm.options.optimize_2d && !generated {
        if let Some(mut reuse) = reuse::Reuse::new(root, &addresses) {
            reuse.factor(vm, root)?;
            let live = reuse::drawable(root);
            return pool_styles(vm, root, live, Some(&mut reuse));
        }
    }
    if css_safe {
        pool_styles(vm, root, items, None)?;
    }
    Ok(())
}

pub(crate) fn finish(vm: &mut Vm) -> Result<()> {
    for key in [
        "tracks",
        "fitted_tracks",
        "input_keys",
        "output_keys",
        "style_rules",
        "style_bytes_saved",
        "paths_2d",
        "group_defs",
        "group_uses",
        "path_defs",
        "path_uses",
        "layer_defs",
        "layer_uses",
        "reuse_bytes_saved",
        "reuse_gzip_bytes_saved",
    ] {
        vm.svg_stats.entry(key.into()).or_default();
    }
    if vm.options.optimization == 0 {
        return Ok(());
    }
    let mut nodes = std::mem::take(&mut vm.nodes);
    let single = nodes.len() == 1;
    let no_pi = !nodes.iter().any(|n| n.name == "!pi");
    let result = if let Some(root) = nodes
        .iter_mut()
        .find(|n| n.is_element() && n.local() == "svg")
    {
        optimize(vm, root, single, no_pi)
    } else {
        Ok(())
    };
    vm.nodes = nodes;
    result
}

#[cfg(test)]
mod tests;
