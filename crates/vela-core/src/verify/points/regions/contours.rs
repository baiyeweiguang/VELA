//! SVG interpolation is linear in matching command arguments. Resolving
//! relative coordinates and reflected controls commutes with interpolation.
use super::*;

#[derive(PartialEq)]
struct Layout {
    degrees: Vec<usize>,
    closed: bool,
}

#[derive(PartialEq)]
pub(in crate::verify::points) struct Contours {
    layout: Vec<Layout>,
    coordinates: Track,
}

impl Contours {
    pub(super) fn read(n: &Node, fuel: &mut usize) -> Check<Self> {
        let path = n.name == "path";
        let (clock, rows, splines) =
            observations::samples(n, if path { "d" } else { "points" }, "")?;
        let mut layout: Vec<Layout> = vec![];
        let mut template = None;
        let mut keys = Vec::new();
        let mut count = 0;
        for (time, text) in rows {
            let mut signature = vec![];
            let mut coordinates = vec![];
            if path {
                let segments = state::shape::path_with_signature(text, fuel, &mut signature)?;
                for (segment, &(cmd, _)) in segments.into_iter().zip(&signature) {
                    if template.is_none() {
                        if cmd == b'M' {
                            layout.push(Layout {
                                degrees: vec![],
                                closed: false,
                            });
                        } else {
                            let item = layout.last_mut().ok_or("Missing moveto")?;
                            if item.closed {
                                return Err("Expected moveto after closepath".into());
                            }
                            item.closed = cmd == b'Z';
                            item.degrees.push(segment.len() - 1);
                        }
                    }
                    coordinates
                        .extend(segment.into_iter().skip(usize::from(cmd != b'M')).flatten());
                }
            } else {
                let points = state::shape::points(text, fuel)?;
                signature.resize(points.len(), (b'L', false));
                if template.is_none() {
                    layout.push(Layout {
                        degrees: vec![1; points.len().saturating_sub(1)],
                        closed: n.name == "polygon",
                    });
                }
                coordinates.extend(points.into_iter().flatten().flatten());
            }
            if template.as_ref().is_some_and(|s| s != &signature) {
                return Err("Expected matching SVG contour commands across keyframes".into());
            }
            template = Some(signature);
            count += coordinates.len();
            if count > 262144 || layout.len() > 8192 {
                return Err("Region coordinate limit exceeded".into());
            }
            keys.push((time, coordinates));
        }
        if layout.is_empty() || layout.iter().any(|l| l.degrees.is_empty()) {
            return Err("Expected nonempty SVG contours".into());
        }
        let before = if clock.as_ref().is_some_and(|c| c.begin > int(0)) {
            keys.remove(0).1
        } else {
            vec![]
        };
        Ok(Self {
            layout,
            coordinates: Track {
                kind: Kind::Translate,
                keys,
                clock,
                before,
                splines,
            },
        })
    }

    pub(super) fn closed(&self) -> bool {
        matches!(self.layout.as_slice(),[one] if one.closed)
    }

    pub(super) fn parts(&self, query: &decode::Query, fuel: &mut usize) -> Check<Vec<Part>> {
        let coords = query.ranges(&self.coordinates, fuel)?;
        let mut points = coords.as_chunks::<2>().0.iter();
        let mut parts = Vec::with_capacity(self.layout.len());
        for l in &self.layout {
            let n = 1 + l.degrees.iter().sum::<usize>();
            let mut p = Part::new(points.by_ref().take(n).cloned().collect(), l.closed);
            // Separate closed contours may cancel via winding. Their union
            // safely encloses a compound path but cannot prove an interior.
            if self.layout.len() > 1 {
                p.compound = self.layout.len();
                if l.closed {
                    p.outer = true;
                }
            }
            if l.degrees.iter().any(|&d| d > 1) {
                p.degrees.clone_from(&l.degrees);
                p.outer = true;
            }
            parts.push(p);
        }
        Ok(parts)
    }
}
