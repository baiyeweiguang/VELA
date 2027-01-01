//! Source positions are encoded as indices into the current statement's
//! syntax or frozen scene. Expansion traces likewise use the current scope
//! prefix and relative ids, so unrelated edits need no cache invalidation.
use super::*;

// An offset in an imported macro may equal a caller offset by coincidence.
// Its file is part of its identity. Scene offsets are already interned by
// the projection fingerprint, independent of the recorded shape's file.
pub(super) type Position = (usize, usize);

struct Mapper<'a> {
    vm: &'a Execution,
    positions: &'a [Position],
    reverse: Option<HashMap<Position, usize>>,
    base: usize,
    project: bool,
    rebase_from: Option<usize>,
}

impl Mapper<'_> {
    fn at(&self, file: usize, at: &mut usize) -> Option<()> {
        let file = if self.project { usize::MAX } else { file };
        *at = if let Some(map) = &self.reverse {
            *map.get(&(file, *at))?
        } else {
            let &(owner, value) = self.positions.get(*at)?;
            if owner != file {
                return None;
            }
            value
        };
        Some(())
    }
    fn map(&self, nodes: &mut [Node]) -> Option<()> {
        for node in nodes {
            if node.file >= self.vm.sources.len() {
                return None;
            }
            if node.call_files.iter().any(|i| *i >= self.vm.sources.len()) {
                return None;
            }
            self.at(node.file, &mut node.at)?;
            if let Some(old) = self.rebase_from {
                node.rebase_order(old, self.vm.budget.node_count);
            }
            for field in node.fields.values_mut() {
                self.at(node.file, &mut field.at)?;
                self.at(node.file, &mut field.value)?;
                if let Some((file, at)) = &mut field.argument {
                    self.at(*file, at)?;
                }
            }
            for at in node.offsets.values_mut() {
                self.at(node.file, at)?;
            }
            for (i, (name, at)) in node.calls.iter_mut().enumerate() {
                if let Some((live, pos)) = self.vm.stack.get(i) {
                    if live != name {
                        return None;
                    }
                    *at = if self.reverse.is_some() { 0 } else { *pos };
                } else {
                    self.at(node.call_files.get(i).copied().unwrap_or(node.file), at)?;
                }
            }
            if !self.project && !node.trace.is_empty() {
                for (i, id) in node.trace.iter_mut().enumerate() {
                    if let Some(scope) = self.vm.trace.scope_ids.get(i) {
                        *id = if self.reverse.is_some() {
                            0
                        } else {
                            scope.get("id")?.as_u64()? as usize
                        };
                    } else {
                        *id = if self.reverse.is_some() {
                            id.checked_sub(self.base)?
                        } else {
                            id.checked_add(self.base)?
                        };
                        if *id >= self.vm.budget.limits.steps {
                            return None;
                        }
                    }
                }
            }
            self.map(&mut node.children)?;
        }
        Some(())
    }
}
pub(super) fn encode(
    vm: &Execution,
    nodes: &[Node],
    positions: &[Position],
    base: usize,
    project: bool,
) -> Option<Vec<Node>> {
    let mut result = nodes.to_vec();
    let reverse = Some(
        positions
            .iter()
            .copied()
            .enumerate()
            .map(|(i, at)| (at, i))
            .collect(),
    );
    Mapper {
        vm,
        positions,
        reverse,
        base,
        project,
        rebase_from: None,
    }
    .map(&mut result)?;
    Some(result)
}
pub(super) fn decode(
    vm: &Execution,
    nodes: &mut [Node],
    positions: &[Position],
    rebase_from: Option<usize>,
) -> Option<()> {
    Mapper {
        vm,
        positions,
        reverse: None,
        base: vm.trace.next_id,
        project: rebase_from.is_some(),
        rebase_from,
    }
    .map(nodes)
}

pub(super) fn pack_frames(
    vm: &Execution,
    base: usize,
    positions: &[Position],
) -> Option<Vec<Json>> {
    let mut frames = vm.frame_slice(base)?.to_vec();
    let reverse: HashMap<_, _> = positions
        .iter()
        .copied()
        .enumerate()
        .map(|(i, at)| (at, i))
        .collect();
    for frame in &mut frames {
        let parent = frame[0].as_u64()? as usize;
        frame[0] = parent.saturating_sub(base).into();
        if let Some(at) = frame[1].get("offset") {
            let at = at.as_u64()? as usize;
            let file = if vm.sources.len() == 1 {
                0
            } else {
                let name = frame[1].get("file")?.as_str()?;
                vm.sources.iter().position(|s| s.name == name)?
            };
            let values = frame[1].as_object_mut()?;
            values.remove("column");
            values.remove("line");
            values.insert("file".into(), file.into());
            values.insert("offset".into(), (*reverse.get(&(file, at))?).into());
        }
    }
    Some(frames)
}

pub(super) fn unpack_frames(
    vm: &Execution,
    frames: &mut [Json],
    positions: &[Position],
) -> Option<()> {
    for frame in frames {
        let parent = frame.get(0)?.as_u64()? as usize;
        let parent = if parent == 0 {
            vm.trace
                .scope_ids
                .last()
                .and_then(|s| s["id"].as_u64())
                .map_or(0, |id| id as usize + 1)
        } else {
            vm.trace.next_id.checked_add(parent)?
        };
        frame[0] = parent.into();
        if let Some(at) = frame.get(1)?.get("offset") {
            let &(file, at) = positions.get(at.as_u64()? as usize)?;
            if file != frame[1].get("file")?.as_u64()? as usize {
                return None;
            }
            let p = vm.sources.get(file)?.position(at);
            let map = frame[1].as_object_mut()?;
            map.extend(p.as_object()?.clone());
            if vm.sources.len() == 1 && map.contains_key("index") {
                map.remove("file");
            }
        }
    }
    Some(())
}
