pub(super) use crate::svg::viewport::{get, numbers, unsupported};
mod ports;
pub(crate) mod retime;
mod snapshot;
mod vector;
use super::{tracks::Track, *};
use crate::Node as Element;
use indexmap::IndexMap;
pub(crate) use ports::Ports;
use std::collections::HashMap;

pub(crate) struct Template {
    pub(crate) scene: Scene,
    pub(crate) svg: Option<Arc<[u8]>>,
    pub(crate) checked: Option<snapshot::Checked>,
    viewport_transform: Transform,
    motions: Vec<(Vec<usize>, Vec<Track>)>,
    document: Option<Box<vector::Timeline>>,
}
impl Template {
    // Only rely on a translated root when its retained pose is fixed.
    pub(super) fn can_prune_regions(&self, replay: bool) -> bool {
        (!replay || self.viewport_transform == IDENTITY)
            && !self.motions.iter().any(|(path, _)| path.is_empty())
    }

    pub(super) fn pose(&self, at: Time, cancel: &CancelToken) -> Result<Pose> {
        Ok(Pose {
            scene: self.at(at, cancel)?,
            svg: self.svg.clone(),
        })
    }
    pub(super) fn at(&self, time: Time, cancel: &CancelToken) -> Result<Scene> {
        let Time(n, d) = time.normalized()?;
        let t = std::cell::LazyCell::new(|| num_rational::BigRational::new_raw(n.into(), d.into()));
        if let Some(doc) = &self.document {
            return doc.sample(&t, cancel);
        }
        let mut scene = self.scene.clone();
        for (indices, tracks) in &self.motions {
            cancel.check()?;
            let mut nodes: &mut Arc<[Node]> = &mut scene.nodes;
            for &index in indices {
                let node = &mut Arc::make_mut(nodes)[index];
                if let NodeKind::Group(children) = &mut node.kind {
                    nodes = children;
                } else {
                    unreachable!()
                }
            }
            // Each track stores the index within its parent.
            for track in tracks {
                track.apply(&mut Arc::make_mut(nodes)[track.child], &t)?;
            }
        }
        // SVG transform animation replaces only the attribute. The viewBox
        // mapping remains in force even during a non-additive root track.
        if self.viewport_transform != IDENTITY {
            for root in Arc::<[Node]>::make_mut(&mut scene.nodes) {
                root.transform = compose(root.transform, self.viewport_transform);
            }
        }
        Ok(scene)
    }
}
fn graphics(n: &Element) -> bool {
    n.is_element()
        && !matches!(
            n.local(),
            "title"
                | "desc"
                | "metadata"
                | "defs"
                | "animate"
                | "animateTransform"
                | "linearGradient"
                | "radialGradient"
                | "clipPath"
                | "mask"
                | "pattern"
                | "filter"
                | "marker"
                | "symbol"
        )
        && get(n, "display", "") != "none"
}
fn number(s: &str, at: usize) -> Result<f64> {
    s.strip_suffix("px")
        .unwrap_or(s)
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
        .ok_or_else(|| unsupported(at, format!("Expected a number in scene units, got {s}")))
}
fn transform(s: &str, at: usize) -> Result<Transform> {
    if s.is_empty() || s == "none" {
        return Ok(IDENTITY);
    }
    let m = s
        .parse::<svgtypes::Transform>()
        .map_err(|_| unsupported(at, "Invalid transform"))?;
    Ok([m.a, m.b, m.c, m.d, m.e, m.f])
}
pub(super) fn path(s: &str, at: usize) -> Result<Arc<[Verb]>> {
    use svgtypes::SimplePathSegment::*;
    svgtypes::SimplifyingPathParser::from(s)
        .map(|v| {
            Ok(match v.map_err(|_| unsupported(at, "Invalid path data"))? {
                MoveTo { x, y } => Verb::Move(x, y),
                LineTo { x, y } => Verb::Line(x, y),
                Quadratic { x1, y1, x, y } => Verb::Quad(x1, y1, x, y),
                CurveTo {
                    x1,
                    y1,
                    x2,
                    y2,
                    x,
                    y,
                } => Verb::Cubic(x1, y1, x2, y2, x, y),
                ClosePath => Verb::Close,
            })
        })
        .collect()
}
fn alpha(text: &str, at: usize) -> Result<f64> {
    let value = if let Some(p) = text.strip_suffix('%') {
        number(p, at)? / 100.
    } else {
        number(text, at)?
    };
    Ok(value.clamp(0., 1.))
}
fn geometry(n: &Element, at: usize, viewport: &super::viewport::Viewport) -> Result<Geometry> {
    use Verb::*;
    let num = |k| length(viewport, k, get(n, k, "0"), at);
    Ok(match n.local() {
        "circle" => Geometry::Circle(num("cx")?, num("cy")?, num("r")?),
        "ellipse" => Geometry::Ellipse(num("cx")?, num("cy")?, num("rx")?, num("ry")?),
        "line" => Geometry::Path(Arc::new([
            Move(num("x1")?, num("y1")?),
            Line(num("x2")?, num("y2")?),
        ])),
        "rect" => {
            let (x, y, w, h) = (num("x")?, num("y")?, num("width")?, num("height")?);
            let r = num(if n.attrs.contains_key("rx") {
                "rx"
            } else {
                "ry"
            })?
            .min(w / 2.);
            let s = num(if n.attrs.contains_key("ry") {
                "ry"
            } else {
                "rx"
            })?
            .min(h / 2.);
            if r < 0. || s < 0. || w < 0. || h < 0. {
                return Err(unsupported(at, "Invalid rectangle dimensions"));
            }
            if r == 0. || s == 0. {
                Geometry::Rect(x, y, w, h)
            } else {
                let (b, d) = (x + w, y + h);
                let k = 0.5522847498307936;
                let (u, v) = (r * (1. - k), s * (1. - k));
                Geometry::Path(Arc::new([
                    Move(x + r, y),
                    Line(b - r, y),
                    Cubic(b - u, y, b, y + v, b, y + s),
                    Line(b, d - s),
                    Cubic(b, d - v, b - u, d, b - r, d),
                    Line(x + r, d),
                    Cubic(x + u, d, x, d - v, x, d - s),
                    Line(x, y + s),
                    Cubic(x, y + v, x + u, y, x + r, y),
                    Close,
                ]))
            }
        }
        "path" => Geometry::Path(path(get(n, "d", ""), at)?),
        "polygon" | "polyline" => {
            let v = numbers(get(n, "points", ""), at)?;
            if v.len() % 2 != 0 || v.is_empty() {
                return Err(unsupported(at, "Expected pairs of coordinates"));
            }
            let mut verbs = vec![Move(v[0], v[1])];
            verbs.extend(v[2..].chunks_exact(2).map(|p| Line(p[0], p[1])));
            if n.local() == "polygon" {
                verbs.push(Close)
            }
            Geometry::Path(verbs.into())
        }
        name => {
            return Err(unsupported(
                at,
                format!("Native scene does not support <{name}>"),
            ))
        }
    })
}
pub(crate) fn color(text: &str, alpha: f64, at: usize) -> Result<Color> {
    let c = text
        .parse::<svgtypes::Color>()
        .map_err(|_| unsupported(at, format!("Unsupported paint {text}")))?;
    Ok([
        c.red,
        c.green,
        c.blue,
        (f64::from(c.alpha) * alpha.clamp(0., 1.)).round() as u8,
    ])
}
// The native API reports UTF-8 byte offsets in the entry file. VM events
// instead carry scalar offsets in their individual definition files.
fn entry_offset(node: &Element, via: &[Option<(usize, usize)>]) -> usize {
    if node.file == 0 {
        return node.at;
    }
    if let Some((_, at)) = node
        .calls
        .iter()
        .zip(&node.call_files)
        .rev()
        .find_map(|(call, &file)| (file == 0).then_some(call))
    {
        return *at;
    }
    let mut file = node.file;
    while let Some(&Some((parent, at))) = via.get(file) {
        if parent == 0 {
            return at;
        }
        file = parent;
    }
    0
}

fn length(viewport: &super::viewport::Viewport, key: &str, text: &str, at: usize) -> Result<f64> {
    if let Some(p) = text.strip_suffix('%') {
        return Ok(number(p, at)? / 100. * viewport.extent(key));
    }
    number(text, at)
}

// Styles borrow the input tree only during lowering. Insertion order is
// observable in material keys and in the markup of independent SVG layers.
type Style<'a> = IndexMap<&'a str, &'a str>;

struct Fragment<'a> {
    style: Style<'a>,
    children: Arc<[Node]>,
    cost: usize,
}
struct Lower<'a> {
    root: &'a Element,
    slots: &'a mut [crate::runtime::draw::regions::Slot],
    ports: Option<&'a Ports>,
    stats: &'a mut Stats,
    layer_budget: usize,
    image_budget: usize,
    ids: HashMap<&'a str, &'a Element>,
    via: &'a [Option<(usize, usize)>],
    program: &'a crate::ir::Program,
    viewport: super::viewport::Viewport,
    template: Template,
    remaining: usize,
    active: Vec<&'a str>,
    fragments: HashMap<&'a str, Fragment<'a>>,
}
impl<'a> Lower<'a> {
    fn origin(&self, n: &Element) -> usize {
        self.program.byte(entry_offset(n, self.via))
    }

    fn reference(&self, n: &Element, at: usize) -> Result<(&'a str, &'a Element)> {
        let xlink = n.xlinks.first().map_or("xlink:href", String::as_str);
        let href = get(n, "href", get(n, xlink, ""));
        let fragment = href
            .strip_prefix('#')
            .filter(|s| !s.is_empty())
            .ok_or_else(|| unsupported(at, "Expected a local #id on use"))?;
        let decoded = percent_encoding::percent_decode_str(fragment)
            .decode_utf8()
            .map_err(|_| unsupported(at, "Invalid UTF-8 in use reference"))?;
        self.ids
            .get_key_value(decoded.as_ref())
            .map(|(&id, &target)| (id, target))
            .ok_or_else(|| unsupported(at, format!("Unknown use target {href}")))
    }

    fn instance(
        &mut self,
        n: &Element,
        style: &Style<'a>,
        indices: &mut Vec<usize>,
        at: usize,
    ) -> Result<Arc<[Node]>> {
        let (id, target) = self.reference(n, at)?;
        if !matches!(
            target.local(),
            "g" | "use" | "rect" | "circle" | "ellipse" | "line" | "path" | "polygon" | "polyline"
        ) {
            return Err(unsupported(
                at,
                format!("Unsupported use target <{}>", target.local()),
            ));
        }
        if self.active.contains(&id) {
            return Err(unsupported(at, format!("Cyclic use reference #{id}")));
        }
        if self.active.len() >= 32 {
            return Err(unsupported(at, "Too many nested use references"));
        }
        // A cached static fragment is immutable. Each occurrence still costs
        // its logical expansion, even when no new geometry is allocated.
        if let Some(fragment) = self.fragments.get(id).filter(|f| &f.style == style) {
            self.remaining = self
                .remaining
                .checked_sub(fragment.cost)
                .ok_or_else(|| unsupported(at, "Instance limit reached"))?;
            return Ok(fragment.children.clone());
        }
        self.active.push(id);
        let before = self.remaining;
        let motions = self.template.motions.len();
        let children = self.nodes(std::slice::from_ref(target), style, indices)?;
        self.active.pop();
        // Motion records store instance paths, so generate those per use.
        if self.template.motions.len() == motions {
            self.fragments.insert(
                id,
                Fragment {
                    style: style.clone(),
                    children: children.clone(),
                    cost: before - self.remaining,
                },
            );
        }
        Ok(children)
    }

    fn paint(&self, text: &str, alpha: f64, g: &Geometry, at: usize) -> Result<Option<Paint>> {
        if text == "none" {
            return Ok(None);
        }
        let Some(id) = text.strip_prefix("url(#").and_then(|s| s.strip_suffix(')')) else {
            return Ok(Some(Paint::Solid(color(text, alpha, at)?)));
        };
        let n = self
            .ids
            .get(id)
            .ok_or_else(|| unsupported(at, format!("Unknown gradient #{id}")))?;
        if !matches!(n.local(), "linearGradient" | "radialGradient") {
            return Err(unsupported(at, "Expected a gradient paint server"));
        }
        if get(n, "spreadMethod", "pad") != "pad"
            || n.attrs.contains_key("href")
            || n.attrs.contains_key("xlink:href")
        {
            return Err(unsupported(
                at,
                "Only direct, padded gradients are supported",
            ));
        }
        let object = match get(n, "gradientUnits", "objectBoundingBox") {
            "objectBoundingBox" => true,
            "userSpaceOnUse" => false,
            _ => return Err(unsupported(at, "Invalid gradientUnits")),
        };
        let mut xf = transform(get(n, "gradientTransform", ""), at)?;
        if object {
            let (x, y, w, h) = match *g {
                Geometry::Rect(x, y, w, h) => (x, y, w, h),
                Geometry::Circle(x, y, r) => (x - r, y - r, 2. * r, 2. * r),
                Geometry::Ellipse(x, y, a, b) => (x - a, y - b, 2. * a, 2. * b),
                Geometry::Path(ref verbs) => {
                    let Some(Verb::Move(ax, ay)) = verbs.first().copied() else {
                        return Err(unsupported(at, "Expected a path start"));
                    };
                    let Some(rect) = crate::raster::path_bounds(verbs, [ax, ay]) else {
                        return Ok(None);
                    };
                    (
                        ax + f64::from(rect.x()),
                        ay + f64::from(rect.y()),
                        f64::from(rect.width()),
                        f64::from(rect.height()),
                    )
                }
            };
            if w == 0. || h == 0. {
                return Ok(None);
            }
            xf = compose([w, 0., 0., h, x, y], xf);
        }
        let fraction = |s: &str| {
            if let Some(v) = s.strip_suffix('%') {
                Ok(number(v, at)? / 100.)
            } else {
                number(s, at)
            }
        };
        let coord = |k: &str, default: &str| {
            let v = get(n, k, default);
            if object {
                return fraction(v);
            }
            length(&self.viewport, k, v, at)
        };
        let mut previous = 0.;
        let stops = n
            .children
            .iter()
            .filter(|n| n.is_element())
            .map(|s| {
                if s.local() != "stop"
                    || s.attrs.contains_key("style")
                    || s.children.iter().any(Element::is_element)
                {
                    return Err(unsupported(at, "Expected explicit gradient stops"));
                }
                // SVG offsets clamp to [0, 1] and never decrease.
                previous = fraction(get(s, "offset", "0"))?.clamp(previous, 1.);
                Ok((
                    previous,
                    color(
                        get(s, "stop-color", "black"),
                        alpha * self::alpha(get(s, "stop-opacity", "1"), at)?,
                        at,
                    )?,
                ))
            })
            .collect::<Result<Arc<[_]>>>()?;
        if stops.len() < 2 {
            return Ok(stops.first().map(|(_, color)| Paint::Solid(*color)));
        }
        Ok(Some(Paint::Gradient(Arc::new(match n.local() {
            "linearGradient" => Gradient::Linear {
                start: [coord("x1", "0")?, coord("y1", "0")?],
                end: [coord("x2", "100%")?, coord("y2", "0")?],
                stops,
                transform: xf,
            },
            "radialGradient" => Gradient::Radial {
                center: [coord("cx", "50%")?, coord("cy", "50%")?],
                radius: coord("r", "50%")?,
                focal: [
                    coord("fx", get(n, "cx", "50%"))?,
                    coord("fy", get(n, "cy", "50%"))?,
                ],
                stops,
                transform: xf,
            },
            _ => return Err(unsupported(at, "Expected a gradient paint server")),
        }))))
    }
    fn draw(&mut self, n: &Element, attrs: &Style<'_>, at: usize) -> Result<NodeKind> {
        let geometry = self.shape(n, at)?;
        if n.children
            .iter()
            .any(|c| c.local() == "animate" && get(c, "attributeName", "") != "opacity")
        {
            for key in ["fill", "stroke"] {
                if let Some(dst) = attrs
                    .get(key)
                    .and_then(|v| v.strip_prefix("url(#"))
                    .and_then(|v| v.strip_suffix(')'))
                    .and_then(|id| self.ids.get(id))
                {
                    if get(dst, "gradientUnits", "objectBoundingBox") != "userSpaceOnUse" {
                        return Err(unsupported(
                            at,
                            "Use userSpaceOnUse for a gradient on animated geometry",
                        ));
                    }
                }
            }
        }
        let m = self.material(attrs, &geometry, at)?;
        Ok(NodeKind::Draw {
            geometry,
            fill: m.fill.clone(),
            stroke: m.stroke.clone(),
            even_odd: m.even_odd,
        })
    }
    fn resolve_material(
        &self,
        attrs: &Style<'_>,
        geometry: &Geometry,
        at: usize,
    ) -> Result<ports::Material> {
        let val = |k, default| attrs.get(k).copied().unwrap_or(default);
        let paint = |key, default, opacity| {
            let p = val(key, default);
            let p = if p == "currentColor" {
                val("color", "black")
            } else {
                p
            };
            self.paint(p, alpha(val(opacity, "1"), at)?, geometry, at)
        };
        let fill = paint("fill", "black", "fill-opacity")?;
        let stroke = if let Some(paint) = paint("stroke", "none", "stroke-opacity")? {
            let mut dash = match val("stroke-dasharray", "none") {
                "none" => vec![],
                s => numbers(s, at)?,
            };
            if dash.len() % 2 == 1 {
                dash.extend_from_within(..)
            }
            let cap = match val("stroke-linecap", "butt") {
                "round" => Cap::Round,
                "square" => Cap::Square,
                "butt" => Cap::Butt,
                _ => return Err(unsupported(at, "Unsupported line cap")),
            };
            let join = match val("stroke-linejoin", "miter") {
                "round" => Join::Round,
                "bevel" => Join::Bevel,
                "miter" => Join::Miter,
                _ => return Err(unsupported(at, "Unsupported line join")),
            };
            Some(Stroke {
                paint,
                cap,
                join,
                width: length(&self.viewport, "stroke-width", val("stroke-width", "1"), at)?,
                miter_limit: number(val("stroke-miterlimit", "4"), at)?,
                dash: dash.into(),
                dash_offset: length(
                    &self.viewport,
                    "stroke-dashoffset",
                    val("stroke-dashoffset", "0"),
                    at,
                )?,
            })
        } else {
            None
        };
        Ok(ports::Material {
            fill,
            stroke,
            even_odd: val("fill-rule", "nonzero") == "evenodd",
        })
    }
    fn nodes(
        &mut self,
        nodes: &'a [Element],
        style: &Style<'a>,
        indices: &mut Vec<usize>,
    ) -> Result<Arc<[Node]>> {
        let mut out = vec![];
        // Siblings share scratch capacity, never each other's overrides.
        // A child with no local declarations uses its parent's map directly.
        let mut local = Style::new();
        // Slots are positions in the output stream, not synthetic SVG
        // elements. Hidden definitions and non-painting statements therefore
        // never shift siblings into a different paint order.
        let region_root = indices.len() == 1 && !self.slots.is_empty();
        let (mut slot, mut next) = (0, 0);
        while next <= nodes.len() {
            if region_root {
                if let Some(s) = self.slots.get_mut(slot).filter(|s| s.emitted.start == next) {
                    s.insert = out.len();
                    slot += 1;
                    // Translated documents used to validate the whole initial
                    // scene at bind time. Keep that diagnostic order. Each
                    // typed shape or group occupies one child until splice.
                    // Replayed debits, in contrast, emit no children.
                    if self.viewport.transform != IDENTITY && !s.emitted.is_empty() {
                        s.replace = s.emitted.len();
                        continue;
                    }
                    next = s.emitted.end;
                    self.remaining = self.remaining.checked_sub(s.cost.nodes).ok_or_else(|| {
                        unsupported(self.origin(self.root), "Instance or nesting limit reached")
                    })?;
                    continue;
                }
            }
            let Some(n) = nodes.get(next) else { break };
            next += 1;
            if !graphics(n) {
                continue;
            }
            let at = self.origin(n);
            if self.remaining == 0 || indices.len() > 100 {
                return Err(unsupported(at, "Instance or nesting limit reached"));
            }
            self.remaining -= 1;
            let id = if self.active.is_empty() {
                n.attrs
                    .get("id")
                    .or_else(|| n.attrs.get("xml:id"))
                    .map(|s| Arc::from(s.as_str()))
            } else {
                None
            };
            if self.needs_layer(n, style) {
                let kind = self.layer(n, style, at)?;
                out.push(Node {
                    origin: at,
                    id,
                    kind,
                    transform: IDENTITY,
                    opacity: 1.,
                    clip: None,
                });
                continue;
            }
            let mut overridden = false;
            for (k, v) in &n.attrs {
                match k.as_str() {
                    "fill"
                    | "fill-opacity"
                    | "fill-rule"
                    | "color"
                    | "stroke"
                    | "stroke-width"
                    | "stroke-linecap"
                    | "stroke-linejoin"
                    | "stroke-miterlimit"
                    | "stroke-opacity"
                    | "stroke-dasharray"
                    | "stroke-dashoffset"
                    | "font"
                    | "font-size"
                    | "font-family"
                    | "font-style"
                    | "font-weight"
                    | "font-stretch"
                    | "font-variant"
                    | "letter-spacing"
                    | "word-spacing"
                    | "text-anchor"
                    | "text-rendering"
                    | "writing-mode"
                    | "direction"
                    | "dominant-baseline"
                    | "xml:space"
                    | "xml:lang"
                    | "image-rendering"
                    | "color-interpolation"
                    | "color-interpolation-filters" => {
                        if v != "inherit" {
                            if !overridden {
                                local.clone_from(style);
                                overridden = true;
                            }
                            local.insert(k, v);
                        }
                    }
                    _ => {}
                }
            }
            let attrs = if overridden { &local } else { style };
            let mut xf = self.transform(get(n, "transform", ""), at)?;
            let opacity = alpha(get(n, "opacity", "1"), at)?;
            let clip = if let Some(id) = n.attrs.get("clip-path") {
                let dst = id
                    .strip_prefix("url(#")
                    .and_then(|s| s.strip_suffix(')'))
                    .and_then(|s| self.ids.get(s))
                    .ok_or_else(|| unsupported(at, "Expected local clipPath"))?;
                if dst.local() != "clipPath"
                    || dst.children.len() != 1
                    || dst.attrs.contains_key("transform")
                    || dst.children[0].attrs.keys().any(|k| {
                        matches!(
                            k.as_str(),
                            "transform"
                                | "style"
                                | "clip-rule"
                                | "display"
                                | "visibility"
                                | "clip-path"
                        )
                    })
                    || !dst.children[0].children.is_empty()
                    || get(dst, "clipPathUnits", "userSpaceOnUse") != "userSpaceOnUse"
                {
                    return Err(unsupported(at, "Expected a single local clip shape"));
                }
                Some(self.shape(&dst.children[0], at)?)
            } else {
                None
            };
            let tracks = n
                .children
                .iter()
                .filter(|c| matches!(c.local(), "animate" | "animateTransform"))
                .map(|c| Track::new(c, at, out.len()))
                .collect::<Result<Vec<_>>>()?;
            if !tracks.is_empty() {
                self.template.motions.push((indices.clone(), tracks))
            }
            indices.push(out.len());
            let kind = match n.local() {
                "svg" if indices.len() == 1 => {
                    NodeKind::Group(self.nodes(&n.children, attrs, indices)?.into())
                }
                "g" => NodeKind::Group(self.nodes(&n.children, attrs, indices)?.into()),
                "use" => {
                    let (placement, zero) = self.placement(n, xf, at)?;
                    for child in n.children.iter().filter(|child| child.is_element()) {
                        match child.local() {
                            "title" | "desc" => (),
                            "animate" if get(child, "attributeName", "") == "opacity" => (),
                            "animateTransform" if zero => (),
                            _ => {
                                return Err(unsupported(
                                    at,
                                    "Unsupported child or animation on use",
                                ))
                            }
                        }
                    }
                    xf = placement;
                    NodeKind::Group(self.instance(n, attrs, indices, at)?.into())
                }
                _ => {
                    if n.children.iter().any(|c| {
                        c.is_element()
                            && !matches!(
                                c.local(),
                                "title" | "desc" | "animate" | "animateTransform"
                            )
                    }) {
                        return Err(unsupported(at, "Unsupported child on native draw"));
                    }
                    self.draw(n, attrs, at)?
                }
            };
            indices.pop();
            out.push(Node {
                origin: at,
                id,
                kind,
                opacity,
                clip,
                transform: xf,
            });
        }
        Ok(out.into())
    }
}
pub(super) fn compile(vm: &mut Execution, program: &crate::ir::Program) -> Result<Template> {
    // Parsing motion curves charges the VM's path budgets. Temporarily separate
    // immutable emitted nodes from the VM so all tracks share those budgets.
    let nodes = std::mem::take(&mut vm.document.nodes);
    let nodes = if let [raw] = nodes.as_slice() {
        if raw.name == "!raw-svg" {
            crate::media::xml::read_layer(vm, raw).map_err(|e| {
                let byte = program.byte(e.at);
                Error::new(&e.code, e.message, byte)
            })?
        } else {
            nodes
        }
    } else {
        nodes
    };
    let result = compile_nodes(vm, &nodes, program);
    vm.document.nodes = nodes;
    result
}
fn compile_nodes(
    vm: &mut Execution,
    nodes: &[Element],
    program: &crate::ir::Program,
) -> Result<Template> {
    let root = nodes
        .iter()
        .find(|n| n.local() == "svg")
        .ok_or_else(|| unsupported(0, "Expected a structured svg root"))?;
    let at = program.byte(entry_offset(root, &vm.via));
    let viewport = super::viewport::viewport(root, at)?;
    let size = viewport.size;
    let viewport_transform = viewport.transform;
    let mut ids = HashMap::new();
    // Sheets and scripts can change other elements even from a non-painted
    // subtree. Processing instructions can also precede the SVG root.
    let mut todo: Vec<_> = nodes.iter().map(|n| (n, 0, false)).collect();
    let mut global = false;
    let mut animated = false;
    let mut complex = false;
    let mut shared = false;
    while let Some((n, depth, context)) = todo.pop() {
        let location = program.byte(entry_offset(n, &vm.via));
        if depth > 100 {
            return Err(unsupported(location, "SVG document nesting limit reached"));
        }
        vector::validate(n, location)?;
        let track = matches!(
            n.local(),
            "animate" | "animateTransform" | "set" | "animateMotion"
        );
        animated |= track;
        let local = vector::requires_layer(n, root);
        let context = context || local || matches!(n.local(), "defs" | "clipPath");
        shared |= n.local() == "use" || n.attrs.values().any(|v| v.contains("url("));
        global |= track && context
            || n.local() == "style"
            || n.attrs.contains_key("mix-blend-mode")
            || get(n, "style", "")
                .to_ascii_lowercase()
                .contains("mix-blend-mode")
            || get(n, "vector-effect", "none") == "non-scaling-stroke";
        if matches!(n.local(), "script" | "foreignObject")
            || n.name == "!pi" && n.target == "xml-stylesheet"
            || n.attrs
                .keys()
                .any(|name| name.starts_with("on") && name.len() > 2)
        {
            return Err(unsupported(
                location,
                format!(
                    "Unsupported dynamic, foreign or executable SVG content on <{}>",
                    n.name
                ),
            ));
        }
        // A sampled geometric track can change the gradient's reference
        // rectangle. Never freeze that box at the initial pose.
        complex |= local
            || matches!(n.local(), "linearGradient" | "radialGradient")
                && get(n, "gradientUnits", "objectBoundingBox") == "objectBoundingBox";
        if let Some(id) = n.attrs.get("id").or_else(|| n.attrs.get("xml:id")) {
            ids.insert(id.as_str(), n);
        }
        todo.extend(n.children.iter().map(|child| (child, depth + 1, context)))
    }
    if global
        // Shared resources can couple an animated geometry to a paint
        // server. An unrelated static label is an independent local layer.
        || animated && (vm.binding.vector_export || complex && shared)
        || vector::requires_layer(root, root)
        || root.attrs.contains_key("clip-path") && complex
    {
        return vector::compile(vm, root, size, program, at, &ids);
    }
    let remember = vm.binding.vector_export
        && !vm.binding.replaying
        && vm.reads_time()
        && !vm.needs_delivery()
        && nodes.len() == 1
        && !root.attrs.contains_key("transform");
    let mut lower = Lower {
        slots: &mut vm.region_slots,
        ports: vm.binding.ports.as_ref(),
        stats: &mut vm.binding.stats,
        root,
        layer_budget: vm.budget.limits.output,
        image_budget: 128 << 20,
        ids,
        via: &vm.via,
        program,
        viewport,
        template: Template {
            svg: None,
            checked: None,
            viewport_transform,
            scene: Scene {
                size,
                nodes: Default::default(),
            },
            motions: vec![],
            document: None,
        },
        remaining: vm.budget.limits.nodes.min(1_000_000),
        active: vec![],
        fragments: HashMap::new(),
    };
    lower.stats.add("numeric_scene_builds", 1);
    lower.template.scene.nodes = lower.nodes(nodes, &Style::new(), &mut vec![])?.into();
    lower.template.scene.validate()?;
    // Preserve shared resources, text and source IDs for a vector request.
    // An explicit SVG animation must use its sampled pose, never its timeline.
    if vm.binding.vector_export && !animated {
        lower.template.svg = Some(snapshot(
            root,
            size,
            vm.budget.limits.output,
            at,
            vm.document.retime.as_deref_mut(),
        )?);
        // No local vector layers: neither layer bytes nor effects can vary.
        if remember && lower.layer_budget == vm.budget.limits.output {
            let coordinates = !lower
                .ids
                .values()
                .any(|n| matches!(n.local(), "linearGradient" | "radialGradient"));
            lower.template.checked = snapshot::Checked::new(root, &lower.viewport, coordinates);
        }
    }
    Ok(lower.template)
}

fn snapshot(
    root: &Element,
    size: [f64; 2],
    limit: usize,
    at: usize,
    plan: Option<&mut retime::Plan>,
) -> Result<Arc<[u8]>> {
    let mut slots = plan.map(|p| p.spans(root));
    let doc =
        crate::svg::serialize_indexed(std::slice::from_ref(root), Some(size), |node, span| {
            if let Some(record) = &mut slots {
                record(node, span);
            }
        });
    if doc.len() > limit {
        return Err(Error::new(
            "E_BUDGET",
            "SVG snapshot exceeds the output budget",
            at,
        ));
    }
    Ok(doc.into_bytes().into())
}

impl Template {
    pub(super) fn snapshot(
        &self,
        vm: &Execution,
        program: &crate::ir::Program,
    ) -> Option<Result<Arc<[u8]>>> {
        let checked = self.checked.as_ref()?;
        let [root] = vm.document.nodes.as_slice() else {
            return None;
        };
        if vm.needs_delivery() || !vm.region_slots.is_empty() || root.local() != "svg" {
            return None;
        }
        let at = program.byte(entry_offset(root, &vm.via));
        let vp = viewport::viewport(root, at).ok()?;
        checked
            .accepts(root, &vp)
            .then(|| snapshot(root, vp.size, vm.budget.limits.output, at, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn children(n: &Node) -> &Arc<[Node]> {
        let NodeKind::Group(children) = &n.kind else {
            panic!("Expected group")
        };
        children
    }

    fn frame(scene: &Scene) -> Frame {
        let spec = FrameSpec {
            at: Time::default(),
            viewport_px: scene.size.map(|v| v as u32),
            roi_px: None,
        };
        crate::raster::render(
            scene,
            &spec,
            &crate::raster::RenderCache::new(0),
            &CancelToken::default(),
            &mut Stats::default(),
        )
        .unwrap()
    }

    fn scene(src: &str) -> Scene {
        let mut vm = Execution::new(Options::default());
        let program = vm
            .compile(crate::Output::scene(Time::default()), src)
            .unwrap();
        program
            .instantiate(Time::default(), &mut Stats::default())
            .unwrap()
    }

    #[test]
    fn gradient_percentages_scale_once() {
        let doc = scene(
            r##"vela! 0.8;
        svg! "0 0 100 100" width=200 height=200 {
          defs! { linearGradient! id=g gradientUnits=userSpaceOnUse x1="0%" x2="100%" {
            stop! 0 #000000;
            stop! 1 #ffffff;
          } }
          rect! 0 0 100 100 fill="url(#g)";
        }"##,
        );
        let pixels = frame(&doc).pixels;
        assert!((127..=129).contains(&pixels[4 * 100]));
        assert!(pixels[4 * 199] >= 254);
    }

    #[test]
    fn local_use_inherits_style_and_shares_only_static_fragments() {
        let doc = scene(
            r##"vela! 0.9;
        svg! "0 0 40 10" {
          defs! {
            rect! 0 0 4 4 id=tile;
            g! id=pair {use! #tile; use! #tile x=5 fill=blue;}
          }
          use! #pair fill=red;
          use! #pair fill=red x=10;
          use! #tile fill=blue x="25%" transform="scale(2)";
        }"##,
        );
        let instances = children(&doc.nodes[0]);
        assert!(Arc::ptr_eq(
            children(&instances[0]),
            children(&instances[1])
        ));
        let pixels = frame(&doc).pixels;
        for (x, color) in [
            (1, [255, 0, 0, 255]),
            (6, [0, 0, 255, 255]),
            (11, [255, 0, 0, 255]),
            (22, [0, 0, 255, 255]),
        ] {
            assert_eq!(&pixels[x * 4..x * 4 + 4], &color);
        }
    }

    #[test]
    fn sibling_overrides_do_not_leak_into_inherited_or_nested_paint() {
        let doc = scene(
            r##"vela! 0.9; svg! "0 0 28 6" {
              g! color=red fill=currentColor transform="translate(1 0)" opacity=0.5 {
                rect! 0 0 6 6 fill=blue fill-opacity=0.25;
                rect! 4 0 6 6 color=lime;
                g! fill=inherit { rect! 10 0 5 6; rect! 15 0 5 6 fill=blue; }
                rect! 20 0 5 6;
              }
            }"##,
        );
        let group = &children(&doc.nodes[0])[0];
        assert_eq!(group.transform[4], 1.);
        assert_eq!(group.opacity, 0.5);
        let pixels = frame(&doc).pixels;
        let pixel = |x: usize| &pixels[4 * x..4 * x + 4];
        // The second rectangle covers the first before group opacity applies.
        assert_eq!(pixel(0), [0; 4]);
        assert_eq!(pixel(2), [0, 0, 32, 32]);
        assert_eq!(pixel(6), [0, 128, 0, 128]);
        assert_eq!(pixel(12), [128, 0, 0, 128]);
        assert_eq!(pixel(17), [0, 0, 128, 128]);
        assert_eq!(pixel(22), pixel(12));
    }

    #[test]
    fn independent_layers_follow_inherited_resources_across_poses() {
        let src = r##"vela! 0.9; svg! "0 0 24 8" {
          defs! {
            linearGradient! id=a {stop! 0 red; stop! 1 red;}
            linearGradient! id=b {stop! 0 lime; stop! 1 lime;}
            filter! id=f {feOffset! dx=1;}
          }
          g! fill=$(time<1?"url(#a)":"url(#b)") {
            rect! 0 0 6 8 filter="url(#f)";
            rect! 8 0 6 8 style="fill:blue";
            rect! 16 0 6 8;
          }
        }"##;
        let program = Execution::new(Options::default())
            .compile(crate::Output::scene(Time::default()), src)
            .unwrap();
        for (t, color) in [
            (0, [255, 0, 0, 255]),
            (1, [0, 255, 0, 255]),
            (0, [255, 0, 0, 255]),
        ] {
            let doc = program
                .instantiate(Time(t, 1), &mut Stats::default())
                .unwrap();
            let draws = children(&children(&doc.nodes[0])[0]);
            assert!(matches!(draws[0].kind, NodeKind::Vector(_)));
            assert!(matches!(draws[1].kind, NodeKind::Vector(_)));
            assert!(matches!(draws[2].kind, NodeKind::Draw { .. }));
            assert_eq!(draws[0].origin, src.find("rect! 0").unwrap());
            let pixels = frame(&doc).pixels;
            assert_eq!(&pixels[0..4], &[0; 4]);
            assert_eq!(&pixels[12..16], &color);
            assert_eq!(&pixels[40..44], &[0, 0, 255, 255]);
            assert_eq!(&pixels[72..76], &color);
        }
    }

    #[test]
    fn local_use_rejects_cycles_and_external_references() {
        for body in [
            "defs! {g! id=a {use! #b;} g! id=b {use! #a;}} use! #a;",
            "use! \"other.svg#x\";",
        ] {
            let src = format!("vela! 0.9; svg! {{ {body} }}");
            let error = Execution::new(Options::default())
                .compile(crate::Output::scene(Time::default()), &src)
                .err()
                .unwrap();
            assert_eq!(error.code, "E_UNSUPPORTED");
            assert!(error.at > 0);
        }
    }

    #[test]
    fn reject_executable_content_in_non_painted_subtrees() {
        for body in [
            "defs! { script! {|void 0|} }",
            "g! display=none { script! {|void 0|} }",
        ] {
            let src = format!("vela! 0.8; svg! {{ {body} rect! 0 0 16 16; }}");
            let err = Execution::new(Options::default())
                .compile(crate::Output::scene(Time::default()), &src)
                .err()
                .unwrap();
            assert_eq!(err.code, "E_UNSUPPORTED");
        }
        let mut vm = Execution::new(Options::default());
        let mut pi = Element::new("!pi", 0);
        pi.target = "xml-stylesheet".into();
        vm.document.nodes = vec![pi, Element::new("svg", 0)];
        let program = vm.prepare("vela! 0.9;svg! {}").unwrap();
        assert_eq!(
            compile(&mut vm, program.entry()).err().unwrap().code,
            "E_UNSUPPORTED"
        );
    }

    #[test]
    fn module_origin_uses_nearest_entry_site_then_import() {
        let mut n = Element::new("rect", 999);
        n.file = 2;
        n.calls = vec![
            ("outer".into(), 1),
            ("draw".into(), 7),
            ("inner".into(), 80),
        ];
        n.call_files = vec![0, 0, 1];
        let via = [None, Some((0, 3)), Some((1, 4))];
        assert_eq!(entry_offset(&n, &via), 7);
        n.calls.clear();
        assert_eq!(entry_offset(&n, &via), 3);

        let src = "vela! 0.9; // 海\nimport {draw} from \"./part.vela\"; svg! { draw(); }";
        let mut vm = Execution::new(Options {
            modules_enabled: true,
            modules: HashMap::from([(
                "part.vela".into(),
                "vela! 0.9; export macro draw(){rect! 0 0 5 5;}".into(),
            )]),
            ..Options::default()
        });
        let program = vm
            .compile(crate::Output::scene(Time::default()), src)
            .unwrap();
        let doc = program
            .instantiate(Time::default(), &mut Stats::default())
            .unwrap();
        let origin = children(&doc.nodes[0])[0].origin;
        let site = src.rfind("draw()").unwrap();
        assert!((site..site + 6).contains(&origin), "{origin} vs {site}");
    }
}

#[cfg(test)]
mod snapshots {
    use super::*;
    use crate::Output;

    #[test]
    fn local_text_and_separate_motion_keep_independent_draws() {
        let src = r###"vela! 0.9; raw-svg! """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><text x="8" y="20">X</text><circle cx="2" cy="40" r="4" fill-opacity=".5"><animate attributeName="cx" from="2" to="30" dur="1s"/></circle></svg>""";"###;
        let p = Execution::new(Default::default())
            .compile(Output::scene(Time::default()), src)
            .unwrap();
        let layer = |t| {
            let s = p.instantiate(Time(t, 2), &mut Stats::default()).unwrap();
            let NodeKind::Group(ref children) = s.nodes[0].kind else {
                panic!()
            };
            let NodeKind::Vector(ref text) = children[0].kind else {
                panic!()
            };
            assert_eq!(s.nodes.len(), 1);
            assert!(
                matches!(&children[1].kind, NodeKind::Draw{geometry:g,..} if **g==Geometry::Circle(2.+14.*t as f64,40.,4.))
            );
            text.clone()
        };
        assert!(Arc::ptr_eq(&layer(0), &layer(1)));
        let v = Execution::new(Default::default())
            .compile(Output::scene(Time::default()).preserve_svg(), src)
            .unwrap();
        let svg = String::from_utf8(v.svg(Time(1, 2), &mut Stats::default()).unwrap()).unwrap();
        assert!(
            svg.contains(r#"fill-opacity=".5""#)
                && svg.contains(r#"cx="16""#)
                && !svg.contains("<animate"),
            "{svg}"
        );
    }

    #[test]
    fn vector_demand_keeps_authored_precision_and_arc_across_structure_changes() {
        for extra in ["", "title! {|T|}", r#"circle! $(4+time*4) 5 2;"#] {
            let source = format!(
                r##"vela! 0.9; svg! "0 0 64 64" {{
                path! "M1 2A5 8 0 0 1 20 12" fill=#284b63 fill-opacity=".5"; {extra}
            }}"##
            );
            let p = Execution::new(Default::default())
                .compile(Output::scene(Time::default()).preserve_svg(), &source)
                .unwrap();
            let svg = String::from_utf8(p.svg(Time(1, 2), &mut Stats::default()).unwrap()).unwrap();
            assert!(
                svg.contains(r#"fill-opacity=".5""#) && svg.contains("A5 8"),
                "{svg}"
            );
            assert!(!svg.contains("<animate"), "{svg}");
        }
    }
}
