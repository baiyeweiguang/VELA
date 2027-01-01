//! Immutable inputs to retained draws. Origin, scoped name and painting order
//! are always supplied by the current execution, never by a cache entry.
use super::*;
use sha2::{Digest, Sha256};
use vela_stdlib::ports::Value;
pub(crate) use vela_stdlib::ports::{Material, Ports};
// Hash the length as well as the bytes, including the distinction between
// absent and empty attributes (e.g. rect rx/ry defaults).
fn field(h: &mut Sha256, s: &str) {
    h.update(s.len().to_le_bytes());
    h.update(s.as_bytes());
}

impl Lower<'_> {
    fn key(&self, kind: u8) -> Sha256 {
        let mut h = Sha256::new();
        h.update([kind]);
        for v in self.viewport.user_size {
            h.update(v.to_bits().to_le_bytes());
        }
        h
    }
    pub(super) fn shape(&mut self, n: &Element, at: usize) -> Result<Arc<Geometry>> {
        let build = || match &n.projected_geometry {
            Some(shape) => Ok(shape.clone()),
            None => geometry(n, at, &self.viewport).map(Arc::new),
        };
        let Some(ports) = self.ports else {
            return build();
        };
        let mut h = self.key(0);
        field(&mut h, n.local());
        for &k in crate::svg::signature(n.local()).iter().chain(&["rx", "ry"]) {
            if let Some(v) = n.attrs.get(k) {
                field(&mut h, k);
                field(&mut h, v);
            }
        }
        let key = h.finalize().into();
        if let Some(Value::Geometry(g)) = ports.get(key) {
            self.stats.add("geometry_hits", 1);
            return Ok(g);
        }
        let g = build()?;
        ports.put(key, Value::Geometry(g.clone()));
        self.stats.add("geometry_instances_built", 1);
        Ok(g)
    }

    pub(super) fn material(
        &mut self,
        attrs: &Style<'_>,
        g: &Geometry,
        at: usize,
    ) -> Result<Arc<Material>> {
        // Resource paints can read stop definitions, the geometry's box
        // and the animation context. Never reuse by URL alone.
        let cacheable = !attrs.values().any(|s| s.trim().starts_with("url("));
        let key = self.ports.filter(|_| cacheable).map(|_| {
            let mut h = self.key(1);
            for (k, v) in attrs {
                field(&mut h, k);
                field(&mut h, v);
            }
            h.finalize().into()
        });
        if let (Some(p), Some(k)) = (self.ports, key) {
            if let Some(Value::Material(m)) = p.get(k) {
                self.stats.add("material_hits", 1);
                return Ok(m);
            }
        }
        let material = Arc::new(self.resolve_material(attrs, g, at)?);
        if let (Some(p), Some(k)) = (self.ports, key) {
            p.put(k, Value::Material(material.clone()));
        }
        self.stats.add("material_builds", 1);
        Ok(material)
    }

    pub(super) fn transform(&mut self, s: &str, at: usize) -> Result<Transform> {
        if s.is_empty() {
            return Ok(IDENTITY);
        }
        let Some(p) = self.ports else {
            return transform(s, at);
        };
        let mut h = Sha256::new();
        h.update([2]);
        h.update(s.as_bytes());
        let k = h.finalize().into();
        if let Some(Value::Transform(t)) = p.get(k) {
            self.stats.add("transform_hits", 1);
            return Ok(t);
        }
        let t = transform(s, at)?;
        p.put(k, Value::Transform(t));
        self.stats.add("transform_builds", 1);
        Ok(t)
    }
    pub(super) fn placement(
        &mut self,
        n: &Element,
        xf: Transform,
        at: usize,
    ) -> Result<(Transform, bool)> {
        let x = get(n, "x", "0");
        let y = get(n, "y", "0");
        let key = self.ports.map(|_| {
            let mut h = self.key(3);
            for v in xf {
                h.update(v.to_bits().to_le_bytes());
            }
            field(&mut h, x);
            field(&mut h, y);
            h.finalize().into()
        });
        if let (Some(p), Some(k)) = (self.ports, key) {
            if let Some(Value::Instance(t, zero)) = p.get(k) {
                self.stats.add("placement_hits", 1);
                return Ok((t, zero));
            }
        }
        let x = length(&self.viewport, "x", x, at)?;
        let y = length(&self.viewport, "y", y, at)?;
        let zero = x == 0. && y == 0.;
        let t = compose(xf, [1., 0., 0., 1., x, y]);
        if let (Some(p), Some(k)) = (self.ports, key) {
            p.put(k, Value::Instance(t, zero));
        }
        self.stats.add("placement_builds", 1);
        Ok((t, zero))
    }
}
