//! Flat vector colour is constant on each face of the joint arrangement.
//! Evaluate all faces (including edges and vertices) with rational source-over.
//! Browser sampling is deliberately outside this module.
use super::*;
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Default)]
struct Pixel<'a> {
    rgba: [Q; 4],
    top: Option<&'a str>,
}
// Preserve element order, but forget IDs and invisible copies. A cover from
// inside an opacity group never escapes to its parent's stacking context.
impl Layer {
    fn prune(
        &mut self,
        viewport: &Region,
        cover: Option<&Region>,
        fuel: &mut usize,
    ) -> Check<bool> {
        charge(fuel, 1)?;
        match self {
            Self::Shape(r, ink) => {
                if ink.is_none() || r.separated(viewport, fuel)? {
                    return Ok(false);
                }
                if let Some(top) = cover {
                    if r.compare("⊆", top, fuel) == Ok(true) {
                        return Ok(false);
                    }
                    charge(fuel, 1)?;
                }
                Ok(true)
            }
            Self::Group(children, _, _) => {
                let mut top = cover.cloned();
                let mut keep = vec![];
                for mut child in children.drain(..).rev() {
                    if child.prune(viewport, top.as_ref(), fuel)? {
                        if let Self::Shape(r, Some(ink)) = &child {
                            if ink.rgba[3].is_one() {
                                top = Some(r.clone())
                            }
                        }
                        keep.push(child);
                    }
                }
                keep.reverse();
                *children = keep;
                Ok(!children.is_empty())
            }
        }
    }
    fn same(&self, b: &Self) -> bool {
        match (self, b) {
            (Self::Shape(a, Some(x)), Self::Shape(b, Some(y))) if x.rgba == y.rgba => {
                let (Expr::Parts(a), Expr::Parts(b)) = (&*a.0, &*b.0) else {
                    return false;
                };
                a.len() == b.len()
                    && a.iter().zip(b).all(|(p, q)| {
                        p.fixed()
                            && q.fixed()
                            && p.closed == q.closed
                            && p.radius == q.radius
                            && p.compound == q.compound
                            && p.points.len() == q.points.len()
                            && p.points
                                .iter()
                                .flatten()
                                .zip(q.points.iter().flatten())
                                .all(|(l, r)| l.lo == r.lo)
                    })
            }
            (Self::Group(a, x, None), Self::Group(b, y, None)) => {
                x == y && a.len() == b.len() && a.iter().zip(b).all(|(l, r)| l.same(r))
            }
            _ => false,
        }
    }
    // On curved shapes exact extrema can expose a counterexample. They do
    // not form a complete partition: matching values leave the claim open.
    fn cuts(&self, cuts: &mut [BTreeSet<Q>; 2], fuel: &mut usize) -> Check<bool> {
        match self {
            Self::Shape(r, _) => {
                if let Expr::Parts(v) = &*r.0 {
                    if let [p] = v.as_slice() {
                        if !p.radius.is_zero() && p.fixed() {
                            for (axis, bounds) in cuts.iter_mut().zip(p.hull()) {
                                axis.insert(&bounds.lo - &p.radius);
                                axis.insert((&bounds.lo + &bounds.hi) / int(2));
                                axis.insert(&bounds.hi + &p.radius);
                            }
                            return Ok(false);
                        }
                    }
                }
                r.cuts(cuts, fuel)?;
                Ok(true)
            }
            Self::Group(children, _, mask) => {
                if let Some(mask) = mask {
                    mask.cuts(cuts, fuel)?
                }
                let mut exhaustive = true;
                for child in children {
                    exhaustive &= child.cuts(cuts, fuel)?;
                }
                Ok(exhaustive)
            }
        }
    }
    fn at<'a>(&'a self, p: &Point, fuel: &mut usize) -> Check<Pixel<'a>> {
        charge(fuel, 1)?;
        let mut result = Pixel::default();
        match self {
            Self::Shape(r, Some(ink)) if r.has(p.clone(), fuel)? => {
                result.rgba = ink.rgba.clone();
                result.top = Some(&ink.source);
            }
            Self::Shape(..) => (),
            Self::Group(children, opacity, mask) => {
                if let Some(mask) = mask {
                    if !mask.has(p.clone(), fuel)? {
                        return Ok(result);
                    }
                }
                // Top to bottom. Once opaque, all lower layers are irrelevant.
                for child in children.iter().rev() {
                    let c = child.at(p, fuel)?;
                    if c.rgba[3].is_zero() {
                        continue;
                    }
                    result.top = result.top.or(c.top);
                    let transmittance = int(1) - &result.rgba[3];
                    for (x, y) in result.rgba.iter_mut().zip(c.rgba) {
                        *x += &transmittance * y;
                        if x.denom().bits() > 4096 {
                            return Err("Verification arithmetic budget exceeded".into());
                        }
                    }
                    if result.rgba[3].is_one() {
                        break;
                    }
                }
                if !opacity.is_one() {
                    for x in &mut result.rgba {
                        *x *= opacity;
                    }
                }
            }
        }
        Ok(result)
    }
}

impl Scene {
    // Equal animation inputs imply equal paint even on curves and gradients.
    // Only use this certificate on a closed, self-contained SVG vocabulary.
    fn unchanged_inputs(&self, times: &[Instant; 2], fuel: &mut usize) -> Check<bool> {
        for e in &self.elements {
            let n = &e.node;
            charge(fuel, 1)?;
            if !matches!(
                n.name.as_str(),
                "svg"
                    | "g"
                    | "path"
                    | "polygon"
                    | "polyline"
                    | "rect"
                    | "line"
                    | "ellipse"
                    | "circle"
                    | "defs"
                    | "clipPath"
                    | "use"
                    | "linearGradient"
                    | "radialGradient"
                    | "stop"
                    | "title"
                    | "desc"
            ) || n.attrs.contains_key("filter")
                || n.attrs.contains_key("mask")
                || n.attrs.contains_key("class")
                || n.attrs.contains_key("style")
            {
                return Ok(false);
            }
            if ["href", "xlink:href"]
                .iter()
                .any(|k| n.attrs.get(*k).is_some_and(|s| !s.starts_with('#')))
            {
                return Ok(false);
            }
            if n.children.is_empty() {
                continue;
            }
            if !Frame::read(n, times, false, fuel)?.unchanged() {
                return Ok(false);
            }
            for track in read_tracks(n, e.parent.is_none(), true)? {
                let Some(_) = &track.clock else {
                    continue;
                };
                charge(fuel, track.keys.len())?;
                let phases = times.each_ref().map(|t| track.phase(&t.0, t.1));
                if phases[0] == phases[1] {
                    continue;
                }
                let mut sample = |u: &Option<Q>| -> Check<Vec<Q>> {
                    let mut row = track
                        .row(u, fuel)?
                        .iter()
                        .map(|r| r.singleton().cloned())
                        .collect::<Check<Vec<_>>>()?;
                    if track.kind == Kind::Rotate {
                        row[0] = &row[0] - (&row[0] / int(360)).floor() * int(360);
                    }
                    Ok(row)
                };
                if sample(&phases[0])? != sample(&phases[1])? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
    pub(in crate::verify) fn compare_frames(
        &self,
        times: [Instant; 2],
        approx: bool,
        fuel: &mut usize,
        trace: &mut Trace,
    ) -> Check<(Option<Value>, Value)> {
        let limit = if approx { int(1) / int(255) } else { int(0) };
        let mut summary = json!({"object":"svg","attribute":"composite","times":times.each_ref().map(|t|format!("{}{}",show(&t.0),if t.1{"⁻"}else{""})),
            "channel_limit":limit.to_string(),"unit":"premultiplied RGBA"});
        trace.state = Some(summary.clone());
        if times.iter().any(|t| t.0 < int(0) || t.1 && t.0.is_zero()) {
            return Err("Expected nonnegative times and positive left limits".into());
        }
        let viewport = self.viewport()?;
        if self.unchanged_inputs(&times, fuel) == Ok(true) {
            summary["method"] = json!("identical_animation_inputs");
            summary["max_difference"] = json!("0");
            trace.state = None;
            return Ok((None, summary));
        }
        charge(fuel, 1)?;
        summary["method"] = json!("rectilinear_composite");
        let mut build = |t: &Instant| -> Check<Layer> {
            let time = Range::point(t.0.clone());
            let mut layers = Layers::new(self, &time, t.1, fuel, trace)?;
            layers.walk(0, Mode::Frame, Paint::default())
        };
        let mut a = build(&times[0])?;
        let mut b = build(&times[1])?;
        trace.blocked_element = None;
        a.prune(&viewport, None, fuel)?;
        b.prune(&viewport, None, fuel)?;
        if a.same(&b) {
            summary["method"] = json!("identical_visible_layers");
            summary["max_difference"] = json!("0");
            trace.state = None;
            return Ok((None, summary));
        }
        let mut cuts = std::array::from_fn(|_| BTreeSet::new());
        viewport.cuts(&mut cuts, fuel)?;
        let left = a.cuts(&mut cuts, fuel)?;
        let right = b.cuts(&mut cuts, fuel)?;
        let exhaustive = left && right;
        if !exhaustive {
            summary["method"] = json!("composite_point_witness")
        }
        let [xs, ys] = Region::grid(cuts, false, fuel)?;
        // Bound the product as well as each individual limit. The optional
        // verification step budget can be tighter, but is unlimited by default.
        if xs
            .len()
            .saturating_mul(ys.len())
            .saturating_mul(self.elements.len())
            > 2_000_000
        {
            return Err("Frame comparison budget exceeded".into());
        }
        let mut faces = 0usize;
        let mut peak = int(0);
        for (x, w) in &xs {
            for (y, h) in &ys {
                if w.is_none() || h.is_none() {
                    continue;
                }
                let p = [Range::point(x.clone()), Range::point(y.clone())];
                if !viewport.has(p.clone(), fuel)? {
                    continue;
                }
                faces += 1;
                let l = a.at(&p, fuel)?;
                let r = b.at(&p, fuel)?;
                for (i, (u, v)) in l.rgba.iter().zip(&r.rgba).enumerate() {
                    let delta = (u - v).abs();
                    if delta > limit {
                        let mut detail = summary.clone();
                        let channel = ["r", "g", "b", "alpha"][i];
                        for id in [l.top, r.top]
                            .into_iter()
                            .flatten()
                            .filter_map(|id| id.strip_prefix('#'))
                        {
                            trace.object(id)
                        }
                        detail["point"] = json!([show(x), show(y)]);
                        detail["sources"] = json!([l.top, r.top]);
                        detail["channel"] = json!(channel);
                        detail["values"] = json!([show(u), show(v)]);
                        detail["difference"] = json!(show(&delta));
                        detail["limit"] = json!(show(&limit));
                        detail["display"] = json!(format!(
                            "composite [{}, {}] {channel} {} vs {} · Δ {} (limit {})",
                            show(x),
                            show(y),
                            show(u),
                            show(v),
                            show(&delta),
                            show(&limit)
                        ));
                        trace.state = None;
                        return Ok((Some(detail), summary));
                    }
                    peak = peak.max(delta);
                }
            }
        }
        if !exhaustive {
            return Err("Cannot certify curved composite boundaries".into());
        }
        summary["faces"] = json!(faces);
        summary["max_difference"] = json!(peak.to_string());
        trace.state = None;
        Ok((None, summary))
    }
}
