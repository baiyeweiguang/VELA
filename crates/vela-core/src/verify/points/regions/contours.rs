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

    // The first three vertices of a collapsing contour must be collinear.
    // Their signed double area under linear interpolation is quadratic in u.
    // These roots only schedule exact replays, never establish a verdict.
    pub(in crate::verify::points) fn collapse_phases(
        &self,
        phases: &mut Vec<Q>,
        fuel: &mut usize,
    ) -> Check<()> {
        for pair in self.coordinates.keys.windows(2) {
            let [(t0, p), (t1, q)] = pair else {
                unreachable!()
            };
            if p.len() < 6 || phases.len() >= 2048 {
                break;
            }
            charge(fuel, 12)?;
            let edges = |v: &[Q]| {
                [
                    [&v[2] - &v[0], &v[3] - &v[1]],
                    [&v[4] - &v[0], &v[5] - &v[1]],
                ]
            };
            let [x, y] = edges(p);
            let [u, v] = edges(q);
            let (dx, dy) = (sub(&u, &x), sub(&v, &y));
            let det = |a: &XY, b: &XY| &a[0] * &b[1] - &a[1] * &b[0];
            let a = det(&dx, &dy);
            let b = det(&dx, &y) + det(&x, &dy);
            let c = det(&x, &y);
            let mut push = |u: Q| {
                if u > int(0) && u < int(1) {
                    phases.push(t0 + u * (t1 - t0));
                }
            };
            if a.is_zero() {
                if !b.is_zero() {
                    push(-c / b);
                }
            } else {
                let d = b.pow(2) - int(4) * &a * c;
                if d >= int(0) {
                    let root = Range::point(d).sqrt()?;
                    if let Ok(r) = root.singleton() {
                        push((-&b + r) / (int(2) * &a));
                        push((-b - r) / (int(2) * a));
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn closed(&self) -> bool {
        matches!(self.layout.as_slice(),[one] if one.closed)
    }

    pub(super) fn parts(&self, query: &decode::Query, fuel: &mut usize) -> Check<Vec<Part>> {
        let coords = query.ranges(&self.coordinates, fuel)?;
        Ok(self.decode(&coords))
    }

    fn decode(&self, coords: &[Range]) -> Vec<Part> {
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
        parts
    }

    // Both paths interpolate with the same scalar on each segment. Subtract
    // one moving origin before taking ranges, so a large common motion costs
    // no precision. Proving all segments once covers every repetition.
    pub(super) fn synchronized_subset(
        &self,
        outer: &Self,
        fuel: &mut usize,
        mut prepare: impl FnMut(&mut Part, &mut usize) -> Check<()>,
    ) -> Check<bool> {
        let (a, b) = (&self.coordinates, &outer.coordinates);
        if !self.closed()
            || !outer.closed()
            || a.clock != b.clock
            || a.splines != b.splines
            || a.keys.len() != b.keys.len()
            || a.keys.iter().zip(&b.keys).any(|(x, y)| x.0 != y.0)
        {
            return Ok(false);
        }
        let mut segment = |x: &[Q], y: &[Q], u: &[Q], v: &[Q]| -> Check<bool> {
            charge(fuel, (x.len() + u.len()) * 4)?;
            let relative = |l: &[Q], r: &[Q]| -> Vec<Range> {
                l.iter()
                    .zip(r)
                    .enumerate()
                    .map(|(i, (p, q))| {
                        let mut range = Range::point(p - &x[i % 2]);
                        include(&mut range, &(q - &y[i % 2]));
                        range
                    })
                    .collect()
            };
            let mut inner = self.decode(&relative(x, y)).remove(0);
            prepare(&mut inner, fuel)?;
            let container = outer.decode(&relative(u, v)).remove(0);
            Ok(container.contour_contains(&inner, fuel) == Ok(true))
        };
        if !a.before.is_empty() && !segment(&a.before, &a.before, &b.before, &b.before)? {
            return Ok(false);
        }
        if a.keys.len() == 1 {
            return segment(&a.keys[0].1, &a.keys[0].1, &b.keys[0].1, &b.keys[0].1);
        }
        for (x, y) in a.keys.windows(2).zip(b.keys.windows(2)) {
            if !certify([&x[0].1, &y[0].1], [&x[1].1, &y[1].1], 3, &mut segment)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

// Subdivide common progress, not wall time. A failed enclosure merely
// declines this shortcut and lets the time solver search for a witness.
fn certify(
    l: [&[Q]; 2],
    r: [&[Q]; 2],
    depth: usize,
    segment: &mut impl FnMut(&[Q], &[Q], &[Q], &[Q]) -> Check<bool>,
) -> Check<bool> {
    if segment(l[0], r[0], l[1], r[1])? {
        return Ok(true);
    }
    if depth == 0 {
        return Ok(false);
    }
    let mid = [0, 1].map(|i| {
        l[i].iter()
            .zip(r[i])
            .map(|(a, b)| (a + b) / int(2))
            .collect::<Vec<_>>()
    });
    let m = mid.each_ref().map(Vec::as_slice);
    Ok(certify(l, m, depth - 1, segment)? && certify(m, r, depth - 1, segment)?)
}
