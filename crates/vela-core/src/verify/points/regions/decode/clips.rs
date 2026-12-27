//! For an upper-containment claim no later paint can enlarge the
//! contribution of a clipped object. Check the clip before walking covers.
use super::*;
impl Scene {
    pub(in crate::verify) fn clip_subset(
        &self,
        id: &str,
        boundary: &str,
        fuel: &mut usize,
    ) -> Check<bool> {
        let (Some(&target), Some(&outline)) = (self.ids.get(id), self.ids.get(boundary)) else {
            return Ok(false);
        };
        let mut current = Some(target);
        let mut ancestors = vec![];
        while let Some(i) = current {
            charge(fuel, 1)?;
            let e = &self.elements[i];
            let n = &e.node;
            if ancestors.len() > 48
                || i != target && i != 0 && n.name != "g"
                || [
                    "style",
                    "class",
                    "filter",
                    "mask",
                    "marker",
                    "marker-start",
                    "marker-end",
                ]
                .iter()
                .any(|k| n.attrs.contains_key(*k))
                || n.children.iter().any(|a| {
                    a.name != "animateTransform"
                        && (a.name != "animate"
                            || matches!(
                                get(a, "attributeName"),
                                "clip-path" | "filter" | "style" | "class" | "transform"
                            ))
                })
            {
                return Ok(false);
            }
            ancestors.push(i);
            current = e.parent;
        }
        let outline = &self.elements[outline];
        for i in ancestors {
            let subject = &self.elements[i];
            let Ok(id) = reference(get(&subject.node, "clip-path")) else {
                continue;
            };
            let Some(&clip) = self.ids.get(id) else {
                continue;
            };
            let mask = &self.elements[clip];
            let [j] = mask.children.as_slice() else {
                continue;
            };
            let shape = &self.elements[*j];
            if mask.node.name != "clipPath"
                || !matches!(get(&mask.node, "clipPathUnits"), "" | "userSpaceOnUse")
                || shape.node.name != outline.node.name
                || !matches!(shape.node.name.as_str(), "polygon" | "path")
                || outline.parent != subject.parent
                || subject.node.name == "use"
                || !shape.children.is_empty()
                || !outline.children.is_empty()
                || !mask.node.children.is_empty()
            {
                continue;
            }
            // The referenced shape's coordinate system is the one of the
            // clipped element, independent of the location of its definition.
            let mut source = Vec::new();
            for e in [subject, mask, shape] {
                source.extend(read_tracks(&e.node, e.parent.is_none(), true)?);
            }
            if source != read_tracks(&outline.node, false, true)? {
                continue;
            }
            let mut parent = Some(*j);
            while let Some(k) = parent {
                charge(fuel, 1)?;
                let e = &self.elements[k];
                if !matches!(get(&e.node, "clip-rule"), "" | "nonzero")
                    || ["style", "class", "filter", "mask"]
                        .iter()
                        .any(|k| e.node.attrs.contains_key(*k))
                    || e.node
                        .children
                        .iter()
                        .any(|a| get(a, "attributeName") == "clip-rule")
                {
                    return Ok(false);
                }
                parent = e.parent;
            }
            let contours = |e: &Element, f: &mut usize| -> Check<bool> {
                if e.node.children.iter().any(|a| {
                    a.name != "animateTransform"
                        && (a.name != "animate"
                            || !matches!(get(a, "attributeName"), "d" | "points"))
                }) {
                    return Ok(false);
                }
                Ok(e.contours
                    .get_or_init(|| Contours::read(&e.node, f))
                    .as_ref()
                    .map_err(Clone::clone)?
                    .closed())
            };
            if contours(shape, fuel)?
                && contours(outline, fuel)?
                && shape.contours.get() == outline.contours.get()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
