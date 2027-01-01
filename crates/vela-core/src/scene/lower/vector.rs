//! Static local effects compile to independent numerical display trees.
//! Only non-local semantics such as CSS selectors and linked animation
//! clocks require the full document context.
mod fragment;
mod stroke;
use super::*;
use resvg::usvg;
use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    LazyLock,
};

pub(super) fn requires_layer(n: &Element, root: &Element) -> bool {
    match n.local() {
        "text" | "image" | "style" | "pattern" | "marker" | "mask" | "filter" | "symbol"
        | "switch" | "a" | "animateMotion" | "set" => return true,
        "animate" | "animateTransform"
            if crate::svg::clock_seconds(get(n, "begin", "0"), true)
                .is_none_or(|t| !t.is_finite()) =>
        {
            return true
        }
        "svg" if !std::ptr::eq(n, root) => return true,
        "clipPath"
            if n.children.len() != 1
                || n.attrs.contains_key("transform")
                || get(n, "clipPathUnits", "userSpaceOnUse") != "userSpaceOnUse"
                || n.children.iter().any(|child| {
                    child.attrs.contains_key("transform")
                        || child.attrs.contains_key("clip-rule")
                        || matches!(child.local(), "use" | "g")
                }) =>
        {
            return true
        }
        "linearGradient" | "radialGradient"
            if get(n, "spreadMethod", "pad") != "pad"
                || n.attrs.contains_key("href")
                || n.attrs.contains_key("xlink:href")
                || n.children
                    .iter()
                    .any(|child| child.attrs.contains_key("style")) =>
        {
            return true
        }
        "animate"
            if !matches!(
                get(n, "attributeName", ""),
                "x" | "y" | "cx" | "cy" | "opacity" | "r" | "width" | "height" | "rx" | "ry" | "d"
            ) =>
        {
            return true
        }
        _ => {}
    }
    n.attrs.iter().any(|(k, v)| match k.as_str() {
        "style" | "filter" | "mask" | "marker-start" | "marker-mid" | "marker-end" | "marker"
        | "paint-order" | "visibility" | "mix-blend-mode" | "shape-rendering" | "isolation"
        | "vector-effect" => true,
        "x" | "y" | "width" | "height" | "x1" | "y1" | "x2" | "y2" | "cx" | "cy" | "r" | "rx"
        | "ry" | "opacity" | "stroke-width" | "stroke-dashoffset" | "stroke-opacity"
        | "fill-opacity" => {
            !matches!(
                n.local(),
                "svg" | "linearGradient" | "radialGradient" | "use"
            ) && v
                .strip_suffix("px")
                .unwrap_or(v)
                .ends_with(|c: char| c.is_ascii_alphabetic())
        }
        _ => false,
    })
}

// Validate the entire source, including unused or hidden resources, before
// separating independent fragments. Never let culling bypass this policy.
pub(super) fn validate(src: &Element, location: usize) -> Result<()> {
    let href = get(src, "href", get(src, "xlink:href", ""));
    if !href.is_empty()
        && !(href.starts_with('#')
            || matches!(src.local(), "image" | "feImage") && href.starts_with("data:image/"))
    {
        return Err(unsupported(
            location,
            "Only local references and embedded bitmap data are allowed",
        ));
    }
    // usvg normally treats malformed URLs as invisible images. Reject
    // malformed payloads at their source before freezing the timeline.
    if href.starts_with("data:") {
        let (data, _) = data_url::DataUrl::process(href)
            .ok()
            .and_then(|url| url.decode_to_vec().ok())
            .ok_or_else(|| Error::new("E_IMAGE_FORMAT", "Invalid embedded image data", location))?;
        crate::image::identify(&data, location)
            .map_err(|e| Error::new(&e.code, e.message, location))?;
    }
    if src.local() == "style" {
        for child in &src.children {
            check_css(&child.value, location)?;
        }
    }
    if let Some(style) = src.attrs.get("style") {
        check_css(style, location)?;
    }
    if !matches!(
        get(src, "vector-effect", "none"),
        "none" | "non-scaling-stroke"
    ) || src.attrs.contains_key("transform-origin")
        || src.attrs.contains_key("transform-box")
    {
        return Err(unsupported(
            location,
            "Unsupported vector effect or transform reference box",
        ));
    }
    Ok(())
}

struct Target {
    path: Vec<usize>,
    at: usize,
    tracks: Vec<Track>,
}

pub(super) struct Timeline {
    root: Element,
    size: [f64; 2],
    at: usize,
    text: bool,
    output_limit: usize,
    targets: Vec<Target>,
    strokes: Vec<(Vec<usize>, usize)>,
}

impl Timeline {
    pub(super) fn sample(
        &self,
        time: &num_rational::BigRational,
        cancel: &CancelToken,
    ) -> Result<Scene> {
        cancel.check()?;
        let mut node = self.root.clone();
        for target in &self.targets {
            cancel.check()?;
            let mut dst = &mut node;
            for &i in &target.path {
                dst = &mut dst.children[i]
            }
            for track in &target.tracks {
                track.apply_element(dst, time, target.at)?
            }
        }
        self.resolve(&mut node)
    }
    fn resolve(&self, node: &mut Element) -> Result<Scene> {
        for (indices, at) in &self.strokes {
            stroke::normalize(node, indices, *at)?;
        }
        let markup = crate::serialize(std::slice::from_ref(node));
        if markup.len() > self.output_limit {
            return Err(Error::new(
                "E_BUDGET",
                "SVG document layer exceeds the output budget",
                self.at,
            ));
        }
        let key = digest(&markup);
        let mut layer = resolve(markup, self.at, self.text, key, VectorMarkup::Document)?;
        layer.record_hidden(std::slice::from_ref(node));
        Ok(Scene {
            size: self.size,
            nodes: Arc::new([Node {
                id: None,
                origin: self.at,
                transform: IDENTITY,
                opacity: 1.,
                clip: None,
                kind: NodeKind::Vector(Arc::new(layer)),
            }])
            .into(),
        })
    }
}

pub(super) fn compile(
    vm: &mut Execution,
    root: &Element,
    size: [f64; 2],
    program: &crate::ir::Program,
    at: usize,
    ids: &HashMap<&str, &Element>,
) -> Result<Template> {
    // Do not copy expanded VM provenance or retain mutable host objects.
    let mut root_copy = Element::new(&root.name, at);
    let mut targets = vec![];
    let mut strokes = vec![];
    let mut text = false;
    let mut stack = vec![(root, &mut root_copy, Vec::new())];
    while let Some((src, dst, path)) = stack.pop() {
        let location = program.byte(entry_offset(src, &vm.via));
        if path.len() > 100 {
            return Err(unsupported(location, "SVG document nesting limit reached"));
        }
        text |= src.local() == "text";
        if get(src, "vector-effect", "none") == "non-scaling-stroke" {
            strokes.push((path.clone(), location));
        }
        dst.attrs = src.attrs.clone();
        dst.value = src.value.clone();
        let mut tracks = vec![];
        let mut children = vec![];
        for n in &src.children {
            match n.local() {
                "animate" | "animateTransform" | "set" | "animateMotion" => {
                    let origin = program.byte(entry_offset(n, &vm.via));
                    if let Some(track) = Track::in_document(vm, n, origin, ids)? {
                        tracks.push(track);
                    }
                }
                "!pi" | "!comment" => (),
                _ => {
                    children.push(n);
                    dst.children.push(Element::new(&n.name, n.at));
                }
            }
        }
        for (i, (child, copy)) in children.into_iter().zip(&mut dst.children).enumerate() {
            let mut indices = path.clone();
            indices.push(i);
            stack.push((child, copy, indices));
        }
        if !tracks.is_empty() {
            tracks.sort_by_key(Track::is_motion);
            targets.push(Target {
                path,
                at: location,
                tracks,
            });
        }
    }
    // Resolve omitted extents with the same intrinsic viewport used by
    // the numeric renderer. Percentages inside the scene remain untouched.
    for (key, v) in ["width", "height"].into_iter().zip(size) {
        if get(&root_copy, key, "auto") == "auto" {
            root_copy.attrs.insert(key.into(), v.to_string());
        }
    }
    let mut doc = Timeline {
        root: root_copy,
        size,
        at,
        text,
        output_limit: vm.budget.limits.output,
        targets,
        strokes,
    };
    let mut result = Template {
        scene: Scene {
            size,
            nodes: Default::default(),
        },
        svg: None,
        checked: None,
        motions: vec![],
        viewport_transform: IDENTITY,
        document: None,
    };
    if doc.targets.is_empty() {
        let mut node = std::mem::take(&mut doc.root);
        result.scene = doc.resolve(&mut node)?;
    } else {
        result.document = Some(Box::new(doc));
    }
    Ok(result)
}

fn check_css(css: &str, at: usize) -> Result<()> {
    let value = css.to_ascii_lowercase();
    if [
        "@import",
        "@keyframes",
        "@font-face",
        "animation:",
        "animation-name:",
        "transition:",
    ]
    .iter()
    .any(|s| value.contains(s))
    {
        return Err(unsupported(
            at,
            "Native SVG accepts static CSS and local system fonts",
        ));
    }
    Ok(())
}

static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut db = usvg::fontdb::Database::new();
    db.load_system_fonts();
    let choose = |families: &[&str]| {
        families
            .iter()
            .find(|&&name| {
                db.faces()
                    .any(|face| face.families.iter().any(|(f, _)| f == name))
            })
            .map(|name| name.to_string())
            .or_else(|| db.faces().next()?.families.first().map(|(s, _)| s.clone()))
            .unwrap_or_default()
    };
    let sans = choose(&["Arial", "Liberation Sans", "DejaVu Sans", "Noto Sans"]);
    let serif = choose(&[
        "Times New Roman",
        "Liberation Serif",
        "DejaVu Serif",
        "Noto Serif",
    ]);
    let mono = choose(&[
        "Courier New",
        "Liberation Mono",
        "DejaVu Sans Mono",
        "Noto Sans Mono",
    ]);
    db.set_sans_serif_family(sans);
    db.set_serif_family(serif);
    db.set_monospace_family(mono);
    Arc::new(db)
});

fn digest(markup: &str) -> [u8; 32] {
    Sha256::new_with_prefix(b"vela/scene/vector/1")
        .chain_update(markup.as_bytes())
        .finalize()
        .into()
}

fn resolve(
    markup: String,
    at: usize,
    text: bool,
    digest: [u8; 32],
    output: fn(String) -> VectorMarkup,
) -> Result<VectorLayer> {
    // Disable usvg's default filesystem resolver, including inside filters.
    // Only accept raster formats already supported by VELA image resources.
    let images = AtomicUsize::new(0);
    let invalid = AtomicBool::new(false);
    let mut options = usvg::Options::default();
    if text {
        options.fontdb = FONTS.clone();
        if options.fontdb.faces().next().is_none() {
            return Err(unsupported(
                at,
                "No system fonts available for text shaping",
            ));
        }
        options.font_family = options
            .fontdb
            .family_name(&usvg::fontdb::Family::Serif)
            .into();
        options.font_size = 16.;
    }
    options.image_href_resolver = usvg::ImageHrefResolver {
        resolve_string: Box::new(|_, _| None),
        resolve_data: Box::new(|_, bytes, _| {
            let Ok((format, width, height)) = crate::image::identify(&bytes, at) else {
                invalid.store(true, Ordering::Relaxed);
                return None;
            };
            let size = width as usize * height as usize * 4;
            if images
                .fetch_add(size, Ordering::Relaxed)
                .saturating_add(size)
                > 128 << 20
            {
                return None;
            }
            Some(match format {
                "png" => usvg::ImageKind::PNG(bytes),
                "jpeg" => usvg::ImageKind::JPEG(bytes),
                "webp" => usvg::ImageKind::WEBP(bytes),
                _ => return None,
            })
        }),
    };
    let xml =
        usvg::roxmltree::Document::parse(&markup).map_err(|e| unsupported(at, e.to_string()))?;
    let tree =
        usvg::Tree::from_xmltree(&xml, &options).map_err(|e| unsupported(at, e.to_string()))?;
    if invalid.load(Ordering::Relaxed) {
        return Err(Error::new(
            "E_IMAGE_FORMAT",
            "Expected an embedded PNG, JPEG or WebP image",
            at,
        ));
    }
    let image_bytes = images.load(Ordering::Relaxed);
    if image_bytes > 128 << 20 {
        return Err(Error::new(
            "E_MEMORY_BUDGET",
            "Embedded images exceed the decoded pixel limit",
            at,
        ));
    }
    let bytes = std::mem::size_of::<VectorLayer>()
        .saturating_add(xml.descendants().count().saturating_mul(512))
        .saturating_add(markup.len().saturating_mul(4));
    Ok(VectorLayer {
        hidden_ids: Default::default(),
        markup: output(markup),
        tree,
        digest,
        bytes,
        image_bytes,
    })
}

impl VectorLayer {
    // Only the authored graphics subtree matters. Resource definitions copied
    // into an isolated layer are not additional instances of their IDs.
    fn record_hidden(&mut self, nodes: &[Element]) {
        let mut stack: Vec<_> = nodes.iter().collect();
        let mut names = Vec::<Box<str>>::new();
        while let Some(n) = stack.pop() {
            if !graphics(n) || matches!(n.local(), "style" | "animateMotion" | "set") {
                continue;
            }
            if let Some(id) = n.attrs.get("id").or_else(|| n.attrs.get("xml:id")) {
                self.bytes = self.bytes.saturating_add(size_of::<Box<str>>() + id.len());
                names.push(id.as_str().into());
            }
            stack.extend(&n.children);
        }
        self.hidden_ids = names.into_boxed_slice();
    }
}
