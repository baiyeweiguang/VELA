//! Integer coverages are exact inside the CPU backend's numeric envelope.
use super::{cache::Key, plan::Shape};
use crate::scene::{Color, Geometry, Paint, Stroke};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Fill {
    pub edges: [i32; 4],
    pub color: Color,
}

impl Fill {
    pub fn aligned(
        shape: &Shape<'_>,
        fill: Option<&Paint>,
        stroke: Option<&Stroke>,
    ) -> Option<Self> {
        let Geometry::Rect(_, _, w, h) = *shape.geometry else {
            return None;
        };
        let Some(&Paint::Solid(color)) = fill else {
            return None;
        };
        let [a, b, c, d, tx, ty] = shape.xf;
        if stroke.is_some() || color[3] != 255 || [a, b, c, d] != [1., 0., 0., 1.] {
            return None;
        }
        let [x, y] = shape.anchor;
        let (x, y) = (x + tx, y + ty);
        // Stay inside the CPU backend's f32 precision envelope even after
        // translating to the last 256 px cell intersecting this shape.
        if [x, y, w, h]
            .iter()
            .any(|&n| n.abs() > (1 << 19) as f64 || n != (n as i32) as f64)
        {
            return None;
        }
        Some(Self {
            edges: [x as i32, y as i32, (x + w) as i32, (y + h) as i32],
            color,
        })
    }

    pub(super) fn paint(
        self,
        bytes: &mut [u8],
        [ox, oy, stride, _]: [u32; 4],
        [l, t, r, b]: [i32; 4],
    ) -> bool {
        let [x, y, u, v] = self.edges;
        let (x, y, u, v) = (x.max(l), y.max(t), u.min(r), v.min(b));
        if x >= u || y >= v {
            return false;
        }
        let dst = bytes.as_chunks_mut::<4>().0;
        for row in y..v {
            let start = (row as usize - oy as usize) * stride as usize;
            dst[start + x as usize - ox as usize..start + u as usize - ox as usize]
                .fill(self.color);
        }
        true
    }
}

pub(super) enum DrawKey {
    Rect(Fill),
    Path(Key),
}
