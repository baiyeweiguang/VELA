//! Projected faces, strokes and anchors are ordered globally. Reconstitute
//! named groups directly when contiguous. For interleaved groups keep a
//! single definition and paint its fragments via use in their original order.
use super::*;

pub(super) fn assemble<H: Host>(
    vm: &mut H,
    groups: &IndexMap<usize, (Node, Vec<usize>)>,
    nodes: Vec<Node>,
    paths: Vec<Vec<usize>>,
    needs_ns: bool,
    at: usize,
) -> Result<Vec<Node>> {
    let mut last = HashMap::new();
    let mut split = HashSet::new();
    for (i, path) in paths.iter().enumerate() {
        for &key in path {
            if last.insert(key, i).is_some_and(|j| j + 1 != i) {
                split.insert(path[0]);
            }
        }
    }

    fn register<H: Host>(vm: &mut H, mut n: Node, ns: bool) -> Result<Node> {
        if ns {
            n.attrs.insert("xmlns".into(), crate::svg::SVG.into());
        }
        vm.reserve(&n)?;
        Ok(n)
    }
    let mut roots = vec![];
    let mut defs = Node::new("defs", at);
    let mut positions = HashMap::new();
    // Even an empty or fully culled named group remains addressable.
    let empty = groups
        .iter()
        .filter(|(k, _)| !last.contains_key(k))
        .map(|(&key, (_, parent))| {
            let mut path = parent.clone();
            path.push(key);
            (None, path)
        });
    for (mut item, path) in nodes.into_iter().map(Some).zip(paths).chain(empty) {
        let mut dst = if path.first().is_some_and(|k| split.contains(k)) {
            if let Some(node) = item.take() {
                let id = format!("__vela_plane_{}_layer", vm.state().serial);
                vm.state_mut().serial += 1;
                let mut instance = Node::new("use", node.at);
                instance.attrs.insert("href".into(), format!("#{id}"));
                instance.file = node.file;
                instance.calls.clone_from(&node.calls);
                instance.call_files.clone_from(&node.call_files);
                instance.trace.clone_from(&node.trace);
                roots.push(register(vm, instance, needs_ns)?);
                let mut fragment = Node::new("g", node.at);
                fragment.projected = true;
                fragment.attrs.insert("id".into(), id);
                fragment.children.push(node);
                item = Some(register(vm, fragment, false)?);
            }
            &mut defs.children
        } else {
            &mut roots
        };
        for key in path {
            let i = match positions.get(&key) {
                Some(&i) => i,
                None => {
                    let i = dst.len();
                    dst.push(register(vm, groups[&key].0.clone(), needs_ns)?);
                    positions.insert(key, i);
                    i
                }
            };
            dst = &mut dst[i].children;
        }
        dst.extend(item);
    }
    if !defs.children.is_empty() {
        roots.insert(0, register(vm, defs, needs_ns)?);
    }
    Ok(roots)
}
