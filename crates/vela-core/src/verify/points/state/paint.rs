use super::*;
pub(super) mod dash;
mod ramp;
type Color = [Q; 4];

pub(in crate::verify::points) fn color(s: &str) -> Check<Color> {
    let name = s.trim().to_ascii_lowercase();
    let h = match name.as_str() {
        "none" | "transparent" => "00000000",
        "black" => "000",
        "white" => "fff",
        "red" => "f00",
        "green" => "008000",
        "blue" => "00f",
        "yellow" => "ff0",
        "lime" => "0f0",
        "cyan" | "aqua" => "0ff",
        "magenta" | "fuchsia" => "f0f",
        "gray" | "grey" => "808080",
        "orange" => "ffa500",
        "purple" => "800080",
        v => v
            .strip_prefix('#')
            .ok_or("Unsupported SVG color or paint server")?,
    };
    if !matches!(h.len(), 3 | 4 | 6 | 8) || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Unsupported color".into());
    }
    let len = if h.len() <= 4 { 1 } else { 2 };
    let mut out = std::array::from_fn(|_| Q::one());
    for (i, c) in h.as_bytes().chunks(len).enumerate() {
        let byte = u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap();
        out[i] = int(byte) / int(if len == 1 { 15 } else { 255 });
    }
    Ok(out)
}

fn rgba(s: &Sample, alpha: &Q) -> Check<Color> {
    let mut c = color(s.from)?;
    if !s.progress.lo.is_zero() {
        let end = color(s.to)?;
        if c[3] != end[3] || s.from == "none" || s.to == "none" {
            return Err("Unsupported paint interpolation".into());
        }
        for (x, y) in c.iter_mut().zip(end) {
            *x += (y - &*x) * &s.progress.lo;
        }
    }
    c[3] *= alpha;
    let a = c[3].clone();
    for v in &mut c[..3] {
        *v *= &a
    }
    Ok(c)
}

#[derive(Clone)]
pub(in crate::verify::points) struct Paint<'a> {
    colors: [Sample<'a>; 2],
    alpha: [Q; 2],
    opacity: Q,
    width: Q,
    dash: dash::Dash<'a>,
}
impl Default for Paint<'_> {
    fn default() -> Self {
        Self {
            colors: [Sample::constant("black"), Sample::constant("none")],
            alpha: [Q::one(), Q::one()],
            opacity: Q::one(),
            width: Q::one(),
            dash: Default::default(),
        }
    }
}
impl<'a> Paint<'a> {
    pub fn update(&mut self, f: &Frame<'a>, i: usize) -> Check<()> {
        let alpha =
            |k: &str| -> Check<Q> { Ok(f.value(k, i, "1").scalar()?.clamp(Q::zero(), Q::one())) };
        self.opacity *= alpha("opacity")?;
        for (j, (c, a)) in [("fill", "fill-opacity"), ("stroke", "stroke-opacity")]
            .into_iter()
            .enumerate()
        {
            if f.active(c, i) {
                self.colors[j] = f.value(c, i, if j == 0 { "black" } else { "none" })
            }
            if f.active(a, i) {
                self.alpha[j] = alpha(a)?
            }
        }
        self.dash.update(f, i);
        if f.active("stroke-width", i) {
            self.width = f.value("stroke-width", i, "1").scalar()?
        }
        Ok(())
    }
    // Frame composition applies group opacity once to the combined children.
    pub(in crate::verify::points) fn layer_opacity(&mut self) -> Q {
        std::mem::replace(&mut self.opacity, Q::one())
    }
    pub(in crate::verify::points) fn stroke_pad(&self, join: &str, limit: &str) -> Check<Q> {
        // One full width also encloses square caps on dashed strokes.
        let factor = match join {
            "round" | "bevel" => int(1),
            "" | "miter" if limit.is_empty() => int(2),
            "" | "miter" => (crate::verify::artifact::coord(limit)? / int(2)).max(int(1)),
            _ => return Err("Unsupported stroke join".into()),
        };
        Ok(self.width.abs() * factor)
    }
    pub(in crate::verify::points) fn solid_fill(&self) -> Check<Color> {
        if !self.width.is_zero()
            && !self.alpha[1].is_zero()
            && !rgba(&self.colors[1], &self.alpha[1])?[3].is_zero()
        {
            return Err("Composited frame requires unstroked fills".into());
        }
        rgba(&self.colors[0], &self.alpha[0])
    }
    pub fn hidden(&self) -> bool {
        self.opacity.is_zero()
    }
    pub fn invisible(&self, line: bool) -> bool {
        (0..2).all(|j| {
            let s = &self.colors[j];
            (j == 0 && line)
                || (j == 1 && self.width.is_zero())
                || self.alpha[j].is_zero()
                || (s.from == s.to && matches!(s.from, "none" | "transparent"))
                || (s.from.starts_with('#')
                    && rgba(s, &self.alpha[j]).is_ok_and(|c| c[3].is_zero()))
        })
    }
    pub(super) fn compare(
        &self,
        b: &Self,
        ctx: &mut Comparison,
        chain: &Chain,
        frame: &Frame,
    ) -> Check<()> {
        let same_geometry = frame.same_geometry(false);
        for j in usize::from(frame.node.name == "line")..2 {
            let key = ["fill", "stroke"][j];
            let a = &self.colors[j];
            let z = &b.colors[j];
            let aa = &self.alpha[j] * &self.opacity;
            let ab = &b.alpha[j] * &b.opacity;
            if a.from.starts_with("url(") || z.from.starts_with("url(") {
                if a != z || a.from != a.to || aa != ab {
                    return Err("Changing paint server".into());
                }
                if let Some(tile) = ctx.scene.static_pattern(a.from, ctx.fuel)? {
                    if tile.object_box && !same_geometry {
                        return Err("Changing pattern bounding box".into());
                    }
                    if !chain.same() {
                        let lattice = tile.lattice.ok_or("Changing pattern transform")?;
                        let mut delta = [int(0), int(0)];
                        for step in &chain.steps {
                            if step.track.kind != Kind::Translate {
                                return Err("Changing pattern transform".into());
                            }
                            let [l, r] = step.exact_rows()?;
                            for k in 0..2 {
                                delta[k] += r[k] - l[k];
                            }
                        }
                        if (0..2).any(|k| !(&delta[k] / &lattice[k]).is_integer()) {
                            return Err("Changing pattern phase".into());
                        }
                    }
                } else {
                    let gradient = ctx.scene.static_gradient(a.from, ctx.fuel)?;
                    // Geometry comparison already bounds displacement of corresponding
                    // points. With unchanged local geometry the gradient follows them
                    // through the same transform. Local deformation can instead cancel
                    // that transform in root space while sliding along the gradient.
                    if gradient.coverage(false) != gradient::Coverage::Empty
                        && !same_geometry
                        && !aa.is_zero()
                    {
                        ramp::compare(ctx, frame, chain, &gradient, key, &aa)
                            .map_err(|e| format!("{key} {}: {e}", a.from))?;
                        if ctx.failure.is_some() {
                            break;
                        }
                    }
                }
            } else {
                if a != z || aa != ab {
                    let x = rgba(a, &aa)?;
                    let y = rgba(z, &ab)?;
                    let (index, delta) = x
                        .iter()
                        .zip(&y)
                        .enumerate()
                        .map(|(k, (a, b))| (k, (a - b).abs()))
                        .max_by(|a, b| a.1.cmp(&b.1))
                        .unwrap();
                    if delta > ctx.color_limit {
                        ctx.fail(key, &delta, &ctx.color_limit.clone(), "channel");
                        if let Some(info) = &mut ctx.failure {
                            info["channel"] = json!(["r", "g", "b", "alpha"][index]);
                            info["values"] = json!([show(&x[index]), show(&y[index])]);
                        }
                        break;
                    }
                }
                if a.from == "none" && z.from == "none" {
                    continue;
                }
            }
            if j == 1 {
                if self.width.is_zero() && b.width.is_zero() || aa.is_zero() && ab.is_zero() {
                    continue;
                }
                self.dash.compare(&b.dash, ctx)?;
                if ctx.failure.is_none() {
                    chain.compare_widths([&self.width, &b.width], ctx)?;
                }
            }
        }
        Ok(())
    }
}
