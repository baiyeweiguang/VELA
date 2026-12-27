//! Evaluate the SVG drawing order in root coordinates. For a selected subtree
//! we only need its support and the fully opaque part of each later sibling.
//! At a common ancestor opacity is applied *after* the siblings are combined.
use super::*;
use state::{paint::Paint, sample::Frame, Instant};
mod composite;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Target,
    Cover,
    Envelope,
    Clip,
    Frame,
    // A point can refute a comparison even if some other paint is
    // unresolved. Such layers retain conservative bounds and no colour.
    Probe,
}

enum Layer {
    Shape(Region, Option<Ink>),
    Group(Vec<Layer>, Q, Option<Region>),
}
struct Ink {
    rgba: [Q; 4],
    source: String,
}

fn empty(r: &Region) -> bool {
    matches!(&*r.0, Expr::Parts(v) if v.is_empty())
}

// A balanced union bounds the recursion depth even for long lists of siblings.
fn union(mut regions: Vec<Region>) -> Region {
    regions.retain(|r| !empty(r));
    while regions.len() > 1 {
        regions = regions
            .chunks(2)
            .map(|pair| match pair {
                [a, b] => a.combine("∪", b),
                _ => pair[0].clone(),
            })
            .collect();
    }
    regions.pop().unwrap_or_else(Region::empty)
}

fn clip(r: Region, mask: &Region, fuel: &mut usize) -> Check<Region> {
    if empty(&r) || empty(mask) || r.separated(mask, fuel)? {
        return Ok(Region::empty());
    }
    // Retain primitive geometry (including circle areas) for simple
    // redundant clips. Subdividing Béziers here would repeat a full
    // containment proof on every visibility query. Keep the intersection.
    if matches!(&*mask.0, Expr::Parts(v) if v.len()==1 && v[0].degrees.is_empty())
        && r.compare("⊆", mask, fuel) == Ok(true)
    {
        return Ok(r);
    }
    charge(fuel, 1)?;
    Ok(r.combine("∩", mask))
}

impl Layer {
    fn empty() -> Self {
        Self::Shape(Region::empty(), None)
    }
    fn region(self, fuel: &mut usize) -> Check<Region> {
        match self {
            Self::Shape(r, _) => Ok(r),
            Self::Group(children, _, mask) => {
                let r = union(
                    children
                        .into_iter()
                        .map(|c| c.region(fuel))
                        .collect::<Check<_>>()?,
                );
                if let Some(mask) = mask {
                    clip(r, &mask, fuel)
                } else {
                    Ok(r)
                }
            }
        }
    }
}

struct Layers<'a, 'b> {
    scene: &'a Scene,
    query: Query<'b>,
    path: Vec<&'a Element>,
    fuel: &'b mut usize,
    trace: &'b mut Trace,
    visits: usize,
}
fn label(e: &Element, i: usize) -> String {
    match e.node.attrs.get("id") {
        Some(id) => format!("{}#{id}", e.node.name),
        None => format!("{}[{i}]", e.node.name),
    }
}

// Source-over blends affect color but a translucent layer cannot
// completely cover the backdrop. Do not overlook an opacity override.
fn translucent_blend(n: &Node) -> bool {
    let style = get(n, "style").trim().trim_end_matches(';');
    let Some((key, value)) = style.split_once(':') else {
        return false;
    };
    key.trim() == "mix-blend-mode"
        && matches!(
            value.trim(),
            "normal"
                | "multiply"
                | "screen"
                | "overlay"
                | "darken"
                | "lighten"
                | "color-dodge"
                | "color-burn"
                | "hard-light"
                | "soft-light"
                | "difference"
                | "exclusion"
                | "hue"
                | "saturation"
                | "color"
                | "luminosity"
        )
        && !n.attrs.contains_key("class")
        && n.children.is_empty()
        && coord(get(n, "opacity")).is_ok_and(|alpha| alpha >= int(0) && alpha < int(1))
}

fn drawable(n: &Node) -> bool {
    !matches!(
        n.name.as_str(),
        "title"
            | "desc"
            | "metadata"
            | "defs"
            | "linearGradient"
            | "radialGradient"
            | "pattern"
            | "clipPath"
            | "mask"
            | "filter"
            | "symbol"
            | "marker"
    )
}

impl<'a, 'b> Layers<'a, 'b> {
    fn new(
        scene: &'a Scene,
        time: &'b Range,
        left: bool,
        fuel: &'b mut usize,
        trace: &'b mut Trace,
    ) -> Check<Self> {
        if time.lo < int(0) || left && time.lo.is_zero() {
            return Err("Expected nonnegative times and positive left limits".into());
        }
        Ok(Self {
            scene,
            query: Query {
                time,
                left,
                painted: true,
                transforms: Default::default(),
            },
            path: vec![],
            fuel,
            trace,
            visits: 0,
        })
    }

    fn enter(&mut self, index: usize) -> Check<&'a Element> {
        charge(self.fuel, self.path.len() + 1)?;
        self.visits += 1;
        let e = &self.scene.elements[index];
        if self.path.len() >= 48
            || self.visits > 8192
            || self.path.iter().any(|p| std::ptr::eq(*p, e))
        {
            return Err("Visibility layer budget exceeded".into());
        }
        self.trace.blocked_element = Some(label(e, index));
        if e.node.name == "svg" && index != 0 {
            return Err("Unsupported nested viewport".into());
        }
        for key in [
            "filter",
            "mask",
            "style",
            "class",
            "marker",
            "marker-start",
            "marker-end",
            "marker-mid",
            "vector-effect",
            "mix-blend-mode",
            "color-interpolation",
        ] {
            if e.node.attrs.contains_key(key) {
                return Err(format!("Unsupported {key} on {}", e.node.name));
            }
        }
        if e.node.children.iter().any(|a| {
            a.name != "animateTransform"
                && (a.name != "animate"
                    || matches!(
                        get(a, "attributeName"),
                        "clip-path"
                            | "display"
                            | "visibility"
                            | "transform"
                            | "filter"
                            | "mask"
                            | "class"
                            | "style"
                    ))
        }) {
            return Err("Unsupported visibility animation".into());
        }
        self.path.push(e);
        Ok(e)
    }
    fn opacity(&mut self, n: &Node, mode: Mode) -> Check<Q> {
        if !n
            .children
            .iter()
            .any(|a| get(a, "attributeName") == "opacity")
        {
            return n
                .attrs
                .get("opacity")
                .map_or(Ok(int(1)), |s| Ok(coord(s)?.clamp(int(0), int(1))));
        }
        // Only the zero and one thresholds affect support and occlusion.
        let alpha = self.query.axis(n, "opacity", self.fuel)?;
        if mode == Mode::Cover {
            if alpha.lo >= int(1) {
                Ok(int(1))
            } else if alpha.hi < int(1) {
                Ok(int(0))
            } else {
                Err("Bounds overlap".into())
            }
        } else if alpha.hi <= int(0) {
            Ok(int(0))
        } else if alpha.lo > int(0) {
            Ok(int(1))
        } else {
            Err("Bounds overlap".into())
        }
    }
    // Only the coordinate system comes from the referencing element.
    // Above the nearest clipPath, styles inherit from its definition tree.
    fn clip_styles(&mut self) -> Check<Vec<&'a Element>> {
        let start = self
            .path
            .iter()
            .rposition(|e| e.node.name == "clipPath")
            .ok_or("Missing clip definition")?;
        let mut ancestors = Vec::new();
        let mut parent = self.path[start].parent;
        while let Some(i) = parent {
            if ancestors.len() >= 48 {
                return Err("Clip inheritance depth limit".into());
            }
            let e = &self.scene.elements[i];
            ancestors.push(e);
            parent = e.parent;
        }
        ancestors.reverse();
        ancestors.extend_from_slice(&self.path[start..]);
        for e in &ancestors {
            let n = &e.node;
            charge(self.fuel, 1 + n.children.len())?;
            if n.attrs.contains_key("class")
                || n.attrs.contains_key("style")
                || n.children.iter().any(|a| {
                    matches!(
                        get(a, "attributeName"),
                        "visibility" | "clip-rule" | "class" | "style"
                    )
                })
            {
                return Err("Unsupported styled or animated clip inheritance".into());
            }
        }
        Ok(ancestors)
    }
    fn mask(&mut self, e: &Element) -> Check<Option<Region>> {
        let url = get(&e.node, "clip-path");
        if matches!(url, "" | "none") {
            return Ok(None);
        }
        if e.node.name == "use" {
            return Err("Unsupported clip on a use instance".into());
        }
        let i = *self
            .scene
            .ids
            .get(reference(url)?)
            .ok_or("Missing clip path")?;
        let n = &self.scene.elements[i].node;
        if n.name != "clipPath" || !matches!(get(n, "clipPathUnits"), "" | "userSpaceOnUse") {
            return Err("Expected a userSpaceOnUse clip path".into());
        }
        // A hidden child need not make the whole clip empty. Keep the
        // diagnostic only after combining the children in instance space.
        let previous = self.trace.empty_paint.take();
        let layer = self.walk(i, Mode::Clip, Paint::default())?;
        let mask = layer.region(self.fuel)?;
        if empty(&mask) {
            let detail = self
                .trace
                .empty_paint
                .get_or_insert_with(|| serde_json::json!({"reason":"Empty clipPath"}));
            detail["definition"] = get(n, "id").into();
            detail["clip-path"] = url.into();
        } else {
            self.trace.empty_paint = previous;
        }
        Ok(Some(mask))
    }
    fn walk(&mut self, index: usize, mode: Mode, paint: Paint<'a>) -> Check<Layer> {
        let e = self.enter(index)?;
        let layer = self.render(e, index, mode, paint);
        self.path.pop();
        layer
    }

    fn render(
        &mut self,
        e: &'a Element,
        index: usize,
        mode: Mode,
        mut paint: Paint<'a>,
    ) -> Check<Layer> {
        let n = &e.node;
        if get(n, "display") == "none" {
            return Ok(Layer::empty());
        }
        let opacity = match mode {
            Mode::Frame | Mode::Probe => {
                let times =
                    std::array::from_fn(|_| Instant(self.query.time.lo.clone(), self.query.left));
                let frame = Frame::read(n, &times, false, self.fuel)?;
                paint.update(&frame, 0)?;
                paint.layer_opacity()
            }
            Mode::Clip | Mode::Envelope => int(1),
            _ => self.opacity(n, mode)?,
        };
        if opacity.is_zero() || mode == Mode::Cover && opacity < int(1) {
            return Ok(Layer::empty());
        }
        let mask = if mode == Mode::Envelope {
            None
        } else {
            self.mask(e)?
        };
        self.trace.blocked_element = Some(label(e, index));
        let mut children = vec![];
        match n.name.as_str() {
            "g" | "svg" | "clipPath" => {
                if mode == Mode::Clip && n.name != "clipPath" {
                    return Err("Unsupported clip child".into());
                }
                for &j in &e.children {
                    if drawable(&self.scene.elements[j].node) {
                        children.push(self.walk(j, mode, paint.clone())?);
                    }
                }
            }
            "use" => {
                let target = n
                    .attrs
                    .get("href")
                    .or_else(|| n.attrs.get("xlink:href"))
                    .and_then(|s| s.strip_prefix('#'))
                    .and_then(|key| self.scene.ids.get(key))
                    .ok_or("Unknown local reference")?;
                if !drawable(&self.scene.elements[*target].node) {
                    return Err("Unsupported use instance".into());
                }
                children.push(self.walk(*target, mode, paint)?);
            }
            _ => {
                let clip_styles = (mode == Mode::Clip)
                    .then(|| self.clip_styles())
                    .transpose()?;
                let style = |key: &str| {
                    clip_styles
                        .as_deref()
                        .unwrap_or(&self.path)
                        .iter()
                        .rev()
                        .find_map(|p| p.node.attrs.get(key))
                        .map(String::as_str)
                        .unwrap_or("")
                };
                match style("visibility") {
                    value @ ("hidden" | "collapse") => {
                        if let Some(owner) = clip_styles.as_ref().and_then(|path| {
                            path.iter()
                                .rev()
                                .find(|p| p.node.attrs.contains_key("visibility"))
                        }) {
                            self.trace.empty_paint = Some(serde_json::json!({
                                "reason":"Hidden clip content", "attribute":"visibility",
                                "value":value, "declared_on":owner.node.name
                            }));
                        }
                        return Ok(Layer::empty());
                    }
                    "" | "visible" => (),
                    _ => return Err("Unsupported visibility".into()),
                }
                let enclose_arc = mode == Mode::Probe
                    && n.name == "path"
                    && get(n, "d").contains(['A', 'a'])
                    && !n.children.iter().any(|a| get(a, "attributeName") == "d");
                let ink = if matches!(mode, Mode::Frame | Mode::Probe) {
                    if !matches!(style("fill-rule"), "" | "nonzero") {
                        return Err("Unsupported frame fill rule".into());
                    }
                    if paint.invisible(n.name == "line") {
                        return Ok(Layer::empty());
                    }
                    match paint.solid_fill() {
                        Ok(c) if c[3].is_zero() || n.name == "line" => return Ok(Layer::empty()),
                        Ok(_) if enclose_arc => None,
                        Ok(rgba) => Some(Ink {
                            rgba,
                            source: self
                                .path
                                .iter()
                                .rev()
                                .find_map(|p| p.node.attrs.get("id").map(|v| format!("#{v}")))
                                .unwrap_or_else(|| label(e, index)),
                        }),
                        Err(_) if mode == Mode::Probe => None,
                        Err(e) => return Err(e),
                    }
                } else {
                    None
                };
                if mode == Mode::Clip {
                    match style("clip-rule") {
                        "" | "nonzero" => (),
                        "evenodd"
                            if matches!(
                                n.name.as_str(),
                                "rect" | "ellipse" | "circle" | "line"
                            ) =>
                        {
                            ()
                        }
                        rule => return Err(format!("Unsupported clip-rule={rule} on {}", n.name)),
                    }
                    if n.name == "line" {
                        return Ok(Layer::empty());
                    }
                }
                let mut parts = if enclose_arc {
                    vec![Part::new(
                        state::shape::path_enclosure(get(n, "d"), self.fuel)?,
                        false,
                    )]
                } else {
                    self.query.parts(e, self.fuel)?
                };
                let compound = parts.len() > 1;
                for p in &mut parts {
                    if mode == Mode::Probe && ink.is_none() {
                        p.radius += paint
                            .stroke_pad(style("stroke-linejoin"), style("stroke-miterlimit"))?;
                    } else if matches!(mode, Mode::Target | Mode::Cover | Mode::Envelope) {
                        if compound {
                            p.outer = true
                        }
                        if !self.scene.paint(
                            p,
                            n,
                            &self.path,
                            if matches!(mode, Mode::Cover | Mode::Envelope) {
                                PaintKind::Opaque
                            } else {
                                PaintKind::Visible
                            },
                            self.fuel,
                            self.trace,
                        )? {
                            return Ok(Layer::empty());
                        }
                    } else {
                        if p.arc.is_some() {
                            return Err("Unsupported circular arc fill or clip".into());
                        }
                        if unfilled(p, n) {
                            return Ok(Layer::empty());
                        }
                        if uncertain_area(p, n, self.fuel)? {
                            return Err("Bounds overlap".into());
                        }
                        p.closed = true;
                    }
                    if !self.query.map(p, &self.path, self.fuel)? {
                        return Ok(Layer::empty());
                    }
                }
                let shape = Layer::Shape(Region(Rc::new(Expr::Parts(parts))), ink);
                if mask.is_none() && opacity.is_one() {
                    return Ok(shape);
                }
                children.push(shape);
            }
        }
        Ok(Layer::Group(children, opacity, mask))
    }
}

impl Scene {
    // A clip is an upper bound on every descendant's contribution. Resolve
    // it in the referencing element's coordinate system, including ancestors.
    pub(super) fn bounded_by_clip(
        &self,
        path: &[usize],
        boundary: &str,
        time: &Range,
        left: bool,
        fuel: &mut usize,
    ) -> Check<bool> {
        let mut trace = Trace::default();
        let outer = self.region(
            boundary,
            if left { "@leftDisk" } else { "@disk" },
            time,
            0,
            fuel,
            &mut trace,
        )?;
        let mut layers = Layers::new(self, time, left, fuel, &mut trace)?;
        for &i in path.iter().rev() {
            let e = layers.enter(i)?;
            if let Some(mask) = layers.mask(e)? {
                if mask.compare("⊆", &outer, layers.fuel) == Ok(true) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(in crate::verify) fn visible(
        &self,
        id: &str,
        time: &Range,
        left: bool,
        fuel: &mut usize,
        trace: &mut Trace,
    ) -> Check<Region> {
        let index = *self
            .ids
            .get(id)
            .ok_or_else(|| format!("Unknown SVG id {id}"))?;
        let mut ancestors = vec![];
        let mut parent = self.elements[index].parent;
        while let Some(i) = parent {
            if ancestors.len() >= 48 {
                return Err("Visibility layer budget exceeded".into());
            }
            ancestors.push(i);
            parent = self.elements[i].parent;
        }
        trace.visible = true;
        let mut layers = Layers::new(self, time, left, fuel, trace)?;
        if !drawable(&self.elements[index].node) {
            return Ok(Region::empty());
        }
        for &i in ancestors.iter().rev() {
            let n = &layers.enter(i)?.node;
            if !drawable(n)
                || get(n, "display") == "none"
                || layers.opacity(n, Mode::Target)?.is_zero()
            {
                layers.trace.blocked_element = None;
                return Ok(Region::empty());
            }
            if !matches!(n.name.as_str(), "svg" | "g") {
                return Err("Unsupported visibility ancestor".into());
            }
        }
        let mut result = layers
            .walk(index, Mode::Target, Paint::default())?
            .region(layers.fuel)?;
        let mut current = index;
        for parent in ancestors {
            if empty(&result) {
                break;
            }
            let e = &self.elements[parent];
            let mut covers = vec![];
            for &j in e.children.iter().rev().take_while(|&&j| j != current) {
                if !drawable(&self.elements[j].node) {
                    continue;
                }
                if translucent_blend(&self.elements[j].node) {
                    continue;
                }
                // The bounds of a whole-cycle cover can reject it on every
                // smaller time slice, before expanding use trees or paint.
                if !left {
                    if let Some((span, bounds)) = self.cover_boxes.borrow().get(&j) {
                        if span.lo <= time.lo
                            && span.hi >= time.hi
                            && result.outer_box(layers.fuel)?.is_some_and(|b| {
                                (0..2).any(|k| b[k].hi < bounds[k].lo || b[k].lo > bounds[k].hi)
                            })
                        {
                            continue;
                        }
                    }
                }
                let (cover, outer) = match layers.walk(j, Mode::Cover, Paint::default()) {
                    Ok(layer) => (layer.region(layers.fuel)?, false),
                    Err(reason) if reason == "Bounds overlap" => {
                        // An unrelated opacity crossing must not force a
                        // temporal split. Dropping opacity and clips only
                        // provides an outer bound, never a covering set.
                        let layer = layers.walk(j, Mode::Envelope, Paint::default())?;
                        (layer.region(layers.fuel)?, true)
                    }
                    Err(e) => return Err(e),
                };
                if !left && time.lo < time.hi {
                    if let Some(b) = cover.outer_box(layers.fuel)? {
                        self.cover_boxes
                            .borrow_mut()
                            .entry(j)
                            .or_insert_with(|| (time.clone(), b));
                    }
                }
                if !empty(&cover) && !result.separated(&cover, layers.fuel)? {
                    if outer {
                        return Err("Bounds overlap".into());
                    }
                    if let Some(id) = self.elements[j].node.attrs.get("id") {
                        layers.trace.object(id)
                    }
                    covers.push(cover);
                }
            }
            if !covers.is_empty() {
                let top = union(covers);
                result = result.combine("∖", &top);
            }
            if let Some(mask) = layers.mask(e)? {
                result = clip(result, &mask, layers.fuel)?;
            }
            layers.path.pop();
            current = parent;
        }
        layers.trace.blocked_element = None;
        clip(result, &self.viewport()?, layers.fuel)
    }
}
