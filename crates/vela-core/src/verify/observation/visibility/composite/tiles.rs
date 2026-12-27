//! A translated group may paint the same content through different copies.
//! Match in paint order. Drop a copy only if all its paint misses the viewport.
use super::*;

#[derive(Default)]
pub(super) struct Probes {
    pub points: Vec<XY>,
    pub delta: XY,
}

struct Tile<'a> {
    element: &'a Element,
    offset: [Q; 2],
    rest: Vec<Track>,
}

impl<'a> Tile<'a> {
    fn read(element: &'a Element) -> Check<Self> {
        let n = &element.node;
        if !n.children.is_empty() || n.attrs.contains_key("clip-path") {
            return Err("Expected a static tile instance".into());
        }
        let mut rest = read_tracks(n, false, true)?;
        let offset = match n.name.as_str() {
            "use" if rest.is_empty() => {
                let value = |k| n.attrs.get(k).map_or(Ok(int(0)), |s| coord(s));
                [value("x")?, value("y")?]
            }
            "g" if rest.first().is_some_and(|t| t.kind == Kind::Translate) => {
                let row = rest.remove(0).keys.remove(0).1;
                [row[0].clone(), row[1].clone()]
            }
            "g" => [int(0), int(0)],
            _ => return Err("Expected a translated group or instance".into()),
        };
        Ok(Self {
            element,
            offset,
            rest,
        })
    }
}

impl Scene {
    fn matching_tiles(
        &self,
        a: &Tile,
        b: &Tile,
        shifts: &[Vec<Q>; 2],
        fuel: &mut usize,
    ) -> Check<bool> {
        if (0..2).any(|k| &shifts[0][k] + &a.offset[k] != &shifts[1][k] + &b.offset[k])
            || a.rest != b.rest
        {
            return Ok(false);
        }
        let mut pending = vec![(a.element, b.element, true)];
        while let Some((l, r, root)) = pending.pop() {
            charge(fuel, 1 + l.children.len() + l.node.attrs.len())?;
            let (x, y) = (&l.node, &r.node);
            let ignore = |key: &str| {
                root && (key == "transform" || (x.name == "use" && matches!(key, "x" | "y")))
            };
            if x.name != y.name
                || l.children.len() != r.children.len()
                || x.children.len() != y.children.len()
                || x.attrs
                    .iter()
                    .any(|(k, v)| !ignore(k) && y.attrs.get(k) != Some(v))
                || y.attrs
                    .keys()
                    .any(|k| !ignore(k) && !x.attrs.contains_key(k))
                || x.children
                    .iter()
                    .zip(&y.children)
                    .any(|(p, q)| p.name != q.name || p.attrs != q.attrs)
            {
                return Ok(false);
            }
            pending.extend(
                l.children
                    .iter()
                    .zip(&r.children)
                    .map(|(&i, &j)| (&self.elements[i], &self.elements[j], false)),
            );
        }
        Ok(true)
    }

    pub(super) fn same_tiles(
        &self,
        index: usize,
        shifts: &[Vec<Q>; 2],
        times: &[Instant; 2],
        viewport: &Region,
        probes: &mut Probes,
        fuel: &mut usize,
    ) -> Check<bool> {
        let g = &self.elements[index];
        let children = &g.children;
        let tiles = children
            .iter()
            .map(|&i| Tile::read(&self.elements[i]))
            .collect::<Check<Vec<_>>>()?;
        let region = |side: usize, k: usize, fuel: &mut usize| -> Check<Region> {
            let mut trace = Trace::default();
            let t = &times[side];
            let point = Range::point(t.0.clone());
            let mut layers = Layers::new(self, &point, t.1, fuel, &mut trace)?;
            layers.enter(0)?;
            layers.enter(index)?;
            layers
                .walk(children[k], Mode::Target, Paint::default())?
                .region(fuel)
        };
        let offscreen = |side: usize, k: usize, fuel: &mut usize| -> Check<bool> {
            let r = region(side, k, fuel)?;
            Ok(empty(&r) || r.separated(viewport, fuel)?)
        };
        // Several leading copies can be off screen on one side. Never
        // expand the same visible subtree again while skipping those copies.
        let mut visible_left = None;
        let (mut i, mut j) = (0, 0);
        while i < tiles.len() || j < tiles.len() {
            if i < tiles.len()
                && j < tiles.len()
                && self.matching_tiles(&tiles[i], &tiles[j], shifts, fuel)?
            {
                i += 1;
                j += 1;
                continue;
            }
            if i < tiles.len() && visible_left != Some(i) {
                if offscreen(0, i, fuel)? {
                    i += 1;
                    continue;
                }
                visible_left = Some(i);
            }
            if j < tiles.len() && offscreen(1, j, fuel)? {
                j += 1;
            } else {
                // A displacement can expose an arbitrarily thin strip. Try
                // exact midpoints between corresponding edges. Only the
                // final composited colours can establish a counterexample.
                if i < tiles.len() && j < tiles.len() {
                    probes.delta = [0, 1].map(|k| {
                        &shifts[1][k] + &tiles[j].offset[k] - &shifts[0][k] - &tiles[i].offset[k]
                    });
                    for part in region(0, i, fuel)?.parts()? {
                        if part.fixed() && part.solid() {
                            for (a, b) in edges(&part.vertices()?, true) {
                                charge(fuel, 1)?;
                                probes.points.push(
                                    [0, 1].map(|k| (&a[k] + &b[k] + &probes.delta[k]) / int(2)),
                                );
                                if probes.points.len() >= 64 {
                                    return Ok(false);
                                }
                            }
                        }
                    }
                }
                return Ok(false);
            }
        }
        Ok(true)
    }
}
