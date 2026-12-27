//! A tile can have holes. Equality of two uses needs a stable definition
//! and placement, whereas its painted support only gives an outer bound.
use super::*;

use crate::verify::artifact::coord;
use std::collections::HashSet;

#[derive(Clone)]
pub(in crate::verify) struct Tile {
    pub object_box: bool,
    pub lattice: Option<[Q; 2]>,
}

impl Scene {
    pub(in crate::verify) fn static_pattern(
        &self,
        paint: &str,
        fuel: &mut usize,
    ) -> Check<Option<Tile>> {
        let Some(&index) = self.ids.get(reference(paint)?) else {
            return Ok(None);
        };
        if self.elements[index].node.name != "pattern" {
            return Ok(None);
        }
        charge(fuel, 1)?;
        if let Some(tile) = self.patterns.borrow().get(&index) {
            return Ok(Some(tile.clone()));
        }
        self.static_resource(index, &mut vec![], &mut HashSet::new(), fuel)?;
        let mut units = None;
        let mut content = None;
        let mut size = [None, None];
        let mut transformed = false;
        let mut current = Some(index);
        while let Some(i) = current {
            let n = &self.elements[i].node;
            if n.name != "pattern" {
                return Err("Expected a local pattern template".into());
            }
            units = units.or(n.attrs.get("patternUnits"));
            content = content.or(n.attrs.get("patternContentUnits"));
            transformed |= n.attrs.contains_key("patternTransform");
            for (dim, k) in size.iter_mut().zip(["width", "height"]) {
                if dim.is_none() {
                    *dim = n.attrs.get(k);
                }
            }
            current = n
                .attrs
                .get("href")
                .or_else(|| n.attrs.get("xlink:href"))
                .and_then(|s| s.strip_prefix('#'))
                .and_then(|id| self.ids.get(id).copied());
        }
        let dimension = |s: Option<&String>| -> Check<Q> {
            let s = s.ok_or("Missing SVG pattern dimension")?;
            let value = coord(
                s.strip_suffix('%')
                    .or_else(|| s.strip_suffix("px"))
                    .unwrap_or(s),
            )?;
            if value <= int(0) {
                return Err("Expected positive SVG pattern dimensions".into());
            }
            Ok(value)
        };
        let dims = [dimension(size[0])?, dimension(size[1])?];
        let object_box = units.map(String::as_str) != Some("userSpaceOnUse")
            || content.is_some_and(|s| s != "userSpaceOnUse");
        let lattice =
            (!object_box && !transformed && size.into_iter().flatten().all(|s| !s.ends_with('%')))
                .then_some(dims);
        let tile = Tile {
            object_box,
            lattice,
        };
        self.patterns.borrow_mut().insert(index, tile.clone());
        Ok(Some(tile))
    }

    fn static_resource(
        &self,
        index: usize,
        path: &mut Vec<usize>,
        checked: &mut HashSet<usize>,
        fuel: &mut usize,
    ) -> Check<()> {
        // Shared use trees and paint servers form a graph. Only mark a
        // node after its descendants so a back-edge still reports a cycle.
        charge(fuel, 1)?;
        if checked.contains(&index) {
            return Ok(());
        }
        if path.len() >= 48 || path.contains(&index) {
            return Err("Cyclic or nested SVG paint resource".into());
        }
        let e = &self.elements[index];
        let n = &e.node;
        charge(fuel, 1 + e.children.len() + n.attrs.len())?;
        if !matches!(
            n.name.as_str(),
            "pattern"
                | "use"
                | "g"
                | "circle"
                | "ellipse"
                | "rect"
                | "path"
                | "polygon"
                | "polyline"
                | "line"
                | "linearGradient"
                | "radialGradient"
                | "stop"
                | "defs"
                | "title"
                | "desc"
        ) || !n.children.is_empty()
        {
            return Err("Expected static SVG pattern content".into());
        }
        path.push(index);
        // Inherited presentation attributes on a definition also matter.
        for i in self.lineage(Some(index)) {
            charge(fuel, 1)?;
            let parent = &self.elements[i];
            if parent
                .node
                .children
                .iter()
                .any(|a| a.name != "animateTransform")
                || [
                    "class",
                    "style",
                    "filter",
                    "mask",
                    "clip-path",
                    "marker",
                    "marker-start",
                    "marker-mid",
                    "marker-end",
                ]
                .iter()
                .any(|k| parent.node.attrs.contains_key(*k))
            {
                return Err("Unsupported styled or animated pattern dependency".into());
            }
            if i == index || !path.contains(&i) {
                for key in ["fill", "stroke"] {
                    if let Some(v) = parent.node.attrs.get(key) {
                        if v.starts_with("url(") {
                            let id = reference(v)?;
                            self.static_resource(
                                *self.ids.get(id).ok_or("Missing pattern paint")?,
                                path,
                                checked,
                                fuel,
                            )?;
                        } else {
                            crate::verify::observation::paint::color(v)?;
                        }
                    }
                }
            }
        }
        for key in ["href", "xlink:href"] {
            if let Some(href) = n.attrs.get(key) {
                let target = href
                    .strip_prefix('#')
                    .and_then(|id| self.ids.get(id))
                    .ok_or("Expected local SVG pattern dependency")?;
                self.static_resource(*target, path, checked, fuel)?;
            }
        }
        for &i in &e.children {
            self.static_resource(i, path, checked, fuel)?;
        }
        path.pop();
        checked.insert(index);
        Ok(())
    }
}
