//! Delivery adapters for encoded frames and static vector snapshots.
use super::*;
use std::fmt::Write;

pub fn png(frame: &Frame) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    let rgba = frame.rgba()?;
    let mut encoder = png::Encoder::new(&mut bytes, frame.size[0], frame.size[1]);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let err = |e: png::EncodingError| Error::new("E_PNG", e.to_string(), 0);
    let mut writer = encoder.write_header().map_err(err)?;
    writer.write_image_data(&rgba).map_err(err)?;
    writer.finish().map_err(err)?;
    Ok(bytes)
}

pub(super) fn matrix([a, b, c, d, e, f]: Transform) -> String {
    format!("matrix({a} {b} {c} {d} {e} {f})")
}
pub(super) fn path_data(out: &mut String, verbs: &[Verb]) {
    for verb in verbs {
        verb.visit(|cmd, points| {
            out.push(cmd);
            for (i, [x, y]) in points.iter().enumerate() {
                if i != 0 {
                    out.push(' ');
                }
                write!(out, "{x} {y}").unwrap();
            }
        });
    }
}
fn geometry(out: &mut String, g: &Geometry) {
    match g {
        Geometry::Rect(x, y, w, h) => {
            write!(out, r#"<rect x="{x}" y="{y}" width="{w}" height="{h}""#)
        }
        Geometry::Circle(x, y, r) => write!(out, r#"<circle cx="{x}" cy="{y}" r="{r}""#),
        Geometry::Ellipse(x, y, a, b) => {
            write!(out, r#"<ellipse cx="{x}" cy="{y}" rx="{a}" ry="{b}""#)
        }
        Geometry::Path(verbs) => {
            out.push_str("<path d=\"");
            path_data(out, verbs);
            write!(out, "\"")
        }
    }
    .unwrap()
}
fn color(out: &mut String, name: &str, [r, g, b, a]: Color) {
    let rgb = u32::from_be_bytes([0, r, g, b]);
    write!(out, r##" {name}="#{rgb:06x}""##).unwrap();
    if a != 255 {
        let prefix = name.strip_suffix("-color").unwrap_or(name);
        write!(out, r#" {prefix}-opacity="{}""#, f64::from(a) / 255.).unwrap();
    }
}
#[derive(Default)]
struct Vector {
    defs: String,
    body: String,
    next: usize,
    reserved: std::collections::HashSet<usize>,
}
impl Vector {
    fn reserve_ids(&mut self, nodes: &SceneNodes) {
        for n in nodes.authored() {
            if let Some(id) =
                n.id.as_deref()
                    .and_then(|s| s.strip_prefix('p'))
                    .and_then(|s| s.split('_').next()?.parse::<usize>().ok())
            {
                self.reserved.insert(id);
            }
            if let NodeKind::Group(ref children) = n.kind {
                self.reserve_ids(children);
            }
        }
    }
    fn paint_id(&mut self) -> usize {
        while self.reserved.contains(&self.next) {
            self.next += 1;
        }
        self.next += 1;
        self.next - 1
    }
    fn paint(&mut self, name: &str, paint: &Paint) {
        let (kind, stops, xf) = match paint {
            Paint::Solid(c) => return color(&mut self.body, name, *c),
            Paint::Gradient(g) => match g.as_ref() {
                crate::scene::Gradient::Linear {
                    start: [x, y],
                    end: [a, b],
                    stops,
                    transform,
                } => {
                    write!(
                        self.defs,
                        r#"<linearGradient x1="{x}" y1="{y}" x2="{a}" y2="{b}""#
                    )
                    .unwrap();
                    ("linear", stops, transform)
                }
                crate::scene::Gradient::Radial {
                    center: [x, y],
                    focal: [a, b],
                    radius,
                    stops,
                    transform,
                } => {
                    write!(
                        self.defs,
                        r#"<radialGradient cx="{x}" cy="{y}" fx="{a}" fy="{b}" r="{radius}""#
                    )
                    .unwrap();
                    ("radial", stops, transform)
                }
            },
        };
        let id = self.paint_id();
        write!(
            self.defs,
            r#" gradientUnits="userSpaceOnUse" gradientTransform="{}" id="p{id}">"#,
            matrix(*xf)
        )
        .unwrap();
        for (offset, c) in stops.iter() {
            write!(self.defs, r#"<stop offset="{offset}""#).unwrap();
            color(&mut self.defs, "stop-color", *c);
            self.defs.push_str("/>");
        }
        write!(self.defs, "</{kind}Gradient>").unwrap();
        write!(self.body, r#" {name}="url(#p{id})""#).unwrap();
    }
    fn nodes(&mut self, nodes: &SceneNodes) -> Result<()> {
        nodes.try_visit(|node| {
            match &node.kind {
                NodeKind::Vector(_) | NodeKind::Group(_) => self.body.push_str("<g"),
                NodeKind::Draw {
                    geometry: g,
                    fill,
                    stroke,
                    even_odd,
                } => {
                    geometry(&mut self.body, g);
                    if let Some(p) = fill {
                        self.paint("fill", p);
                    } else {
                        self.body.push_str(r#" fill="none""#);
                    }
                    if *even_odd {
                        self.body.push_str(r#" fill-rule="evenodd""#)
                    }
                    if let Some(s) = stroke {
                        self.paint("stroke", &s.paint);
                        let cap = match s.cap {
                            Cap::Butt => "butt",
                            Cap::Round => "round",
                            Cap::Square => "square",
                        };
                        let join = match s.join {
                            Join::Miter => "miter",
                            Join::Round => "round",
                            Join::Bevel => "bevel",
                        };
                        write!(self.body,r#" stroke-width="{}" stroke-linecap="{cap}" stroke-linejoin="{join}" stroke-miterlimit="{}""#,s.width,s.miter_limit).unwrap();
                        if !s.dash.is_empty() {
                            write!(
                                self.body,
                                r#" stroke-dashoffset="{}" stroke-dasharray="{}""#,
                                s.dash_offset,
                                s.dash
                                    .iter()
                                    .map(f64::to_string)
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            )
                            .unwrap();
                        }
                    }
                }
            }
            if let Some(id) = &node.id {
                self.body.push_str(" id=\"");
                crate::svg::escape(id, true, &mut self.body);
                self.body.push('"');
            }
            if node.transform != IDENTITY {
                write!(self.body, r#" transform="{}""#, matrix(node.transform)).unwrap()
            }
            if node.opacity != 1. {
                write!(self.body, r#" opacity="{}""#, node.opacity).unwrap()
            }
            if let Some(g) = &node.clip {
                let id = self.paint_id();
                write!(self.defs, r#"<clipPath id="p{id}">"#).unwrap();
                geometry(&mut self.defs, g);
                self.defs.push_str("/></clipPath>");
                write!(self.body, r#" clip-path="url(#p{id})""#).unwrap();
            }
            if let NodeKind::Group(children) = &node.kind {
                self.body.push('>');
                self.nodes(children)?;
                self.body.push_str("</g>");
            } else if let NodeKind::Vector(layer) = &node.kind {
                let resolved;
                let svg = if let VectorMarkup::Inline(value) = &layer.markup {
                    value
                } else {
                    let index = self.paint_id();
                    resolved = layer.tree.to_string(&resvg::usvg::WriteOptions {
                        id_prefix: Some(format!("p{index}_")),
                        preserve_text: true,
                        ..Default::default()
                    });
                    &resolved
                };
                // The surrounding numeric groups already map the viewport.
                // A fragment's synthetic viewport must not clip its contents.
                self.body.push('>');
                self.body
                    .push_str(&svg.replacen("<svg ", "<svg overflow=\"visible\" ", 1));
                self.body.push_str("</g>");
            } else {
                self.body.push_str("/>");
            }
            if self.body.len() + self.defs.len() > 64 << 20 {
                return Err(Error::new(
                    "E_MEMORY_BUDGET",
                    "Vector output exceeds 64 MiB",
                    node.origin,
                ));
            }
            Ok(())
        })
    }
}
/// A single instant, with round-tripping binary64 geometry. No motion sampling.
pub fn svg(scene: &Scene) -> Result<String> {
    scene.validate()?;
    if let Some(Node {
        kind: NodeKind::Vector(layer),
        ..
    }) = scene.nodes.authored().next()
    {
        if let VectorMarkup::Document(markup) = &layer.markup {
            return Ok(markup.clone());
        }
    }
    let mut v = Vector::default();
    v.reserve_ids(&scene.nodes);
    v.nodes(&scene.nodes)?;
    let [w, h] = scene.size;
    let mut out = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" preserveAspectRatio="none">"#
    );
    if !v.defs.is_empty() {
        write!(out, "<defs>{}</defs>", v.defs).unwrap()
    }
    out.push_str(&v.body);
    out.push_str("</svg>");
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packed_svg_color_keeps_channel_padding_and_alpha() {
        for r in 0u8..=255 {
            let (g, b) = (r.wrapping_mul(17), 255 - r);
            let mut text = String::new();
            color(&mut text, "stop-color", [r, g, b, r]);
            let mut expected = format!(r##" stop-color="#{r:02x}{g:02x}{b:02x}""##);
            if r != 255 {
                write!(expected, r#" stop-opacity="{}""#, f64::from(r) / 255.).unwrap();
            }
            assert_eq!(text, expected);
        }
    }

    #[test]
    fn png_is_straight_alpha_and_packed() {
        let f = Frame {
            pixels: Arc::new([64, 0, 128, 128, 0, 0, 0, 0]),
            size: [2, 1],
            origin_px: [8, 12],
        };
        let data = png(&f).unwrap();
        let mut r = png::Decoder::new(&data[..]).read_info().unwrap();
        let mut buf = [9; 8];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(buf, [128, 0, 255, 128, 0, 0, 0, 0]);
    }
}
