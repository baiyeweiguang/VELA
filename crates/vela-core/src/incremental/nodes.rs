//! Source positions are encoded as indices into the current statement's
//! syntax or frozen scene. Expansion traces likewise use the current scope
//! prefix and relative ids, so unrelated edits need no cache invalidation.
use super::*;

// An offset in an imported macro may equal a caller offset by coincidence.
// Its file is part of its identity. Scene offsets are already interned by
// the projection fingerprint, independent of the recorded shape's file.
pub(super) type Position = (usize, usize);

struct Mapper<'a> {
    vm: &'a Vm,
    positions: &'a [Position],
    reverse: Option<HashMap<Position, usize>>,
    base: usize,
    project: bool,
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
            for field in node.fields.values_mut() {
                self.at(node.file, &mut field.at)?;
                self.at(node.file, &mut field.value)?;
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
                    if let Some(scope) = self.vm.scope_ids.get(i) {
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
                        if *id >= self.vm.limits.steps {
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
    vm: &Vm,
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
    }
    .map(&mut result)?;
    Some(result)
}
pub(super) fn decode(
    vm: &Vm,
    nodes: &mut [Node],
    positions: &[Position],
    project: bool,
) -> Option<()> {
    Mapper {
        vm,
        positions,
        reverse: None,
        base: vm.next_id,
        project,
    }
    .map(nodes)
}

pub(super) fn pack_frames(vm: &Vm, base: usize, positions: &[Position]) -> Option<Vec<Json>> {
    let mut frames = vm.frames.get(base..)?.to_vec();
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

pub(super) fn unpack_frames(vm: &Vm, frames: &mut [Json], positions: &[Position]) -> Option<()> {
    for frame in frames {
        let parent = frame.get(0)?.as_u64()? as usize;
        let parent = if parent == 0 {
            vm.scope_ids
                .last()
                .and_then(|s| s["id"].as_u64())
                .map_or(0, |id| id as usize + 1)
        } else {
            vm.next_id.checked_add(parent)?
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
            if vm.sources.len() == 1 {
                map.remove("file");
            }
        }
    }
    Some(())
}

pub(super) fn rebase_orders(nodes: &mut [Node], old: usize, current: usize) {
    for node in nodes {
        if node.projected && node.projection_order >= old {
            node.projection_order = node
                .projection_order
                .saturating_sub(old)
                .saturating_add(current);
        }
        rebase_orders(&mut node.children, old, current);
    }
}
