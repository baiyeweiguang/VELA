//! Before walking covers, try to prove containment for a larger region.
//! Neither a clip nor subsequent paint can enlarge a layer's contribution.
use super::*;
impl Scene {
    // Containment survives a common transform. Before clipping and
    // occlusion the painted contour is an upper bound on visible paint.
    pub(in crate::verify) fn synchronized_subset(
        &self,
        id: &str,
        boundary: &str,
        painted: bool,
        fuel: &mut usize,
    ) -> Check<bool> {
        let (Some(&i), Some(&j)) = (self.ids.get(id), self.ids.get(boundary)) else {
            return Ok(false);
        };
        let (a, b) = (&self.elements[i], &self.elements[j]);
        if a.parent != b.parent
            || ![a, b]
                .iter()
                .all(|e| matches!(e.node.name.as_str(), "path" | "polygon"))
            || tracks(&a.node, false)? != tracks(&b.node, false)?
        {
            return Ok(false);
        }
        let mut path = vec![a];
        let mut parent = a.parent;
        while let Some(k) = parent {
            let e = &self.elements[k];
            if path.len() >= 48 || !matches!(e.node.name.as_str(), "svg" | "g") {
                return Ok(false);
            }
            tracks(&e.node, k == 0)?;
            path.push(e);
            parent = e.parent;
        }
        path.reverse();
        let [x, y] = [a, b].map(|e| {
            e.contours
                .get_or_init(|| Contours::read(&e.node, fuel))
                .as_ref()
                .map_err(Clone::clone)
        });
        x?.synchronized_subset(y?, fuel, |inner, fuel| {
            if painted {
                self.paint(
                    inner,
                    &a.node,
                    &path,
                    PaintKind::Painted,
                    fuel,
                    &mut Trace::default(),
                )?;
            }
            Ok(())
        })
    }

    pub(in crate::verify) fn clip_subset(
        &self,
        id: &str,
        boundary: &str,
        time: &Range,
        left: bool,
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
        // Identical clip paths need no geometric subdivision, even if
        // their boundaries coincide throughout a long animation.
        let outline = &self.elements[outline];
        let mut has_clip = false;
        for &i in &ancestors {
            let subject = &self.elements[i];
            let Ok(id) = reference(get(&subject.node, "clip-path")) else {
                continue;
            };
            let Some(&clip) = self.ids.get(id) else {
                continue;
            };
            has_clip = true;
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
        Ok(has_clip && self.bounded_by_clip(&ancestors, boundary, time, left, fuel) == Ok(true))
    }
}
