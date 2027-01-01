//! Reuse only the proof that a native document lowers successfully. Each
//! observation still executes its program and serializes the current tree.
use super::*;

pub(crate) struct Checked {
    fixed: Box<[u8]>,
    coordinates: bool,
}

impl Checked {
    pub(super) fn new(
        root: &Element,
        viewport: &viewport::Viewport,
        coordinates: bool,
    ) -> Option<Self> {
        let mut fixed = Vec::new();
        visit(root, viewport, coordinates, &mut |s| {
            fixed.extend_from_slice(s);
            // 0xff cannot occur in a UTF-8 field.
            fixed.push(0xff);
            true
        })
        .then(|| Self {
            fixed: fixed.into_boxed_slice(),
            coordinates,
        })
    }

    pub(crate) fn bytes(&self) -> usize {
        self.fixed.len()
    }

    pub(in crate::scene) fn accepts(&self, root: &Element, viewport: &viewport::Viewport) -> bool {
        let mut rest = self.fixed.as_ref();
        visit(root, viewport, self.coordinates, &mut |s| {
            let Some(tail) = rest.strip_prefix(s).and_then(|v| v.strip_prefix(&[0xff])) else {
                return false;
            };
            rest = tail;
            true
        }) && rest.is_empty()
    }
}

// Child and attribute counts delimit the ordered tree. Preserve all inputs
// to layer selection, inherited paint, use expansion, clipping and budgets.
// Only omit local values whose entire numeric check can be repeated here.
// Root/viewBox and use placement compose transforms, so keep those exact.
fn visit(
    root: &Element,
    viewport: &viewport::Viewport,
    coordinates: bool,
    field: &mut impl FnMut(&[u8]) -> bool,
) -> bool {
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n.projected_geometry.is_some()
            || !n.xlinks.is_empty()
            || !field(n.name.as_bytes())
            || !field(n.value.as_bytes())
            || !field(n.target.as_bytes())
            || !field(&n.children.len().to_le_bytes())
            || !field(&n.attrs.len().to_le_bytes())
        {
            return false;
        }
        let tag = n.local();
        let local = matches!(
            tag,
            "g" | "rect" | "circle" | "ellipse" | "path" | "polygon" | "polyline" | "line"
        );
        // A change in radius or box can change a gradient matrix. Rounded
        // rectangles can also switch between paths and sharp geometry.
        let simple = coordinates
            && (matches!(tag, "circle" | "ellipse")
                || tag == "rect" && !n.attrs.contains_key("rx") && !n.attrs.contains_key("ry"));
        if simple && !geometry(n, 0, viewport).is_ok_and(|g| g.validate(0).is_ok()) {
            return false;
        }
        for (k, v) in &n.attrs {
            if !field(k.as_bytes()) {
                return false;
            }
            let ok = match k.as_str() {
                "transform" if local => {
                    transform(v.trim(), 0).is_ok_and(|m| m.iter().all(|x| x.is_finite()))
                }
                "opacity" if local => alpha(v.trim(), 0).is_ok(),
                _ if simple && crate::svg::signature(tag).contains(&k.as_str()) => true,
                _ => field(v.as_bytes()),
            };
            if !ok {
                return false;
            }
        }
        stack.extend(&n.children);
    }
    true
}
