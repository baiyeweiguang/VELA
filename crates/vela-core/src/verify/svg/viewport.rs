use super::*;
use crate::verify::artifact::coord;
use num_traits::{One, Zero};
// A pose can use the declared px scale without reading the root's motion.
// Region queries separately require a static coordinate system.
pub(in crate::verify) struct Viewport<'a>(pub &'a Node);
impl Viewport<'_> {
    fn centered(&self) -> bool {
        matches!(
            get(self.0, "preserveAspectRatio"),
            "" | "xMidYMid" | "xMidYMid meet"
        )
    }
    fn box_values(&self) -> Check<Vec<Q>> {
        numbers(get(self.0, "viewBox"))
    }
    fn meet(w: &Q, h: &Q, view: &[Q]) -> Q {
        (w / &view[2]).min(h / &view[3])
    }
    pub(in crate::verify) fn extent(&self, axis: usize) -> Check<Q> {
        if self.0.attrs.contains_key("viewBox") {
            return self
                .box_values()?
                .get(2 + axis)
                .cloned()
                .ok_or_else(|| "Expected SVG viewBox".into());
        }
        coord(get(self.0, ["width", "height"][axis]))
    }
    pub(in crate::verify) fn pose_scale(&self) -> Check<Q> {
        let dimension = |key| {
            let s = get(self.0, key);
            crate::verify::animation::Sample::constant(s.strip_suffix("px").unwrap_or(s))
                .scalar()
                .map_err(|_| "Expected a fixed viewport for px(...)".to_owned())
        };
        let (w, h) = (dimension("width")?, dimension("height")?);
        if w <= int(0) || h <= int(0) {
            return Err("Expected positive viewport dimensions".into());
        }
        if !self.0.attrs.contains_key("viewBox") {
            return Ok(Q::one());
        }
        let v = self.box_values()?;
        if v.len() != 4 || v[2] <= int(0) || v[3] <= int(0) || !self.centered() {
            return Err("Expected a uniform SVG viewport".into());
        }
        Ok(Self::meet(&w, &h, &v))
    }
}

impl Scene {
    // Missing physical dimensions still permit a design-space viewport.
    pub(in crate::verify) fn viewport_box(&self) -> Check<([Q; 4], Option<Q>)> {
        let n = &self.elements[0].node;
        self.elements[0]
            .tracks
            .get_or_init(|| tracks(n, true))
            .as_ref()
            .map_err(Clone::clone)?;
        let viewport = Viewport(n);
        if !viewport.centered()
            || n.children
                .iter()
                .any(|a| matches!(get(a, "attributeName"), "width" | "height" | "x" | "y"))
        {
            return Err("Expected a static xMidYMid meet viewport".into());
        }
        let size = |key| -> Check<Q> {
            let raw = get(n, key);
            let v = coord(raw.strip_suffix("px").unwrap_or(raw))?;
            if v <= Q::zero() {
                return Err("Expected positive fixed dimensions".into());
            }
            Ok(v)
        };
        let fixed = match (get(n, "width"), get(n, "height")) {
            ("", "") => None,
            _ => Some((size("width")?, size("height")?)),
        };
        if !n.attrs.contains_key("viewBox") {
            let (w, h) = fixed.ok_or("Expected a viewBox or fixed viewport")?;
            return Ok(([int(0), int(0), w, h], Some(Q::one())));
        }
        let view: [Q; 4] = viewport
            .box_values()?
            .try_into()
            .map_err(|_| "Invalid viewBox")?;
        let [x, y, w, h] = &view;
        if w <= &Q::zero() || h <= &Q::zero() {
            return Err("Expected a positive viewBox".into());
        }
        if let Some((a, b)) = fixed {
            let scale = Viewport::meet(&a, &b, &view);
            let (dx, dy) = (a / &scale, b / &scale);
            return Ok((
                [x + (w - &dx) / int(2), y + (h - &dy) / int(2), dx, dy],
                Some(scale),
            ));
        }
        Ok((view, None))
    }
    pub(in crate::verify) fn scale(&self) -> Check<&Q> {
        self.scale
            .get_or_init(|| {
                self.viewport_box()?
                    .1
                    .ok_or_else(|| "Expected a fixed viewport for px(...)".into())
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}
