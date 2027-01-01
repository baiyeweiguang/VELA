use super::*;
use sha2::{Digest, Sha256};

pub fn vertex_key(tag: &[u8], matrix: &Matrix, vertices: &[V3]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(tag);
    for v in matrix.iter().chain(vertices) {
        for x in v {
            h.update(x.to_le_bytes());
        }
    }
    h.finalize().into()
}

/// The shape sequence establishes occlusion order. World transforms and
/// topology have already been fingerprinted when their immutable buffers
/// were acquired. Paint *indices* participate in visible face grouping;
/// their colour strings and the authored source positions do not.
impl Scene {
    pub fn geometry_key(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"space-visibility-v2");
        h.update(self.digits.to_le_bytes());
        let Camera {
            eye,
            target,
            up,
            near,
            far,
            at: _,
        } = self.camera;
        let Lens {
            fx,
            fy,
            cx,
            cy,
            ortho,
        } = self.lens;
        h.update([ortho as u8, self.viewport.is_some() as u8]);
        for x in eye
            .into_iter()
            .chain(target)
            .chain(up)
            .chain([near, far, fx, fy, cx, cy])
            .chain(self.viewport.into_iter().flatten())
        {
            h.update(x.to_le_bytes());
        }
        let row = |h: &mut Sha256, ids: &[usize]| {
            h.update(ids.len().to_le_bytes());
            for i in ids {
                h.update(i.to_le_bytes());
            }
        };
        for s in &self.shapes {
            let c = &s.contours;
            h.update([
                s.kind as u8,
                s.simple_stroke as u8,
                s.round_cap as u8,
                s.paint_server as u8,
                c.silhouette as u8,
                c.crease as u8,
                c.material as u8,
                c.border as u8,
                c.hidden as u8,
                c.textured as u8,
                s.oval.is_some() as u8,
                s.world_key.is_some() as u8,
                s.topology_key.is_some() as u8,
            ]);
            h.update(c.crease_cosine.to_le_bytes());
            row(&mut h, &c.groups);
            if let Some(o) = s.oval {
                for v in [o.center, o.a, o.b].into_iter().flatten() {
                    h.update(v.to_le_bytes());
                }
            } else if let Some(key) = s.world_key {
                h.update(key);
            } else {
                h.update(s.vertices.len().to_le_bytes());
                for v in s.vertices.iter().flatten() {
                    h.update(v.to_le_bytes());
                }
            }
            h.update(s.paths.len().to_le_bytes());
            h.update(s.faces.len().to_le_bytes());
            if let Some(key) = s.topology_key {
                h.update(key);
            } else {
                for points in &s.paths {
                    row(&mut h, points);
                }
                for (points, _) in &s.faces {
                    row(&mut h, points);
                }
            }
            for (_, paint) in &s.faces {
                h.update(paint.unwrap_or(usize::MAX).to_le_bytes());
            }
        }
        h.finalize().into()
    }
}

impl Frame {
    pub fn bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|e| {
                size_of::<Entry>()
                    + match &e.payload {
                        Payload::Path(p) => size_of_val(&*p.verbs),
                        Payload::Arc { data, verbs } => data.len() + size_of_val(&**verbs),
                        _ => 0,
                    }
            })
            .sum()
    }
}
