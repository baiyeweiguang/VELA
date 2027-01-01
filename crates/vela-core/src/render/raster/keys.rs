//! Keys depend on the current ordered list and its effective state, never a
//! historical dirty set. All variable-size sequences use length prefixes.
use super::{cache::Key, plan::Op, rect::DrawKey};
use crate::scene::{Geometry, Paint, Stroke, Transform};
use sha2::{Digest, Sha256};

fn numbers(hasher: &mut Sha256, values: &[f64]) {
    for value in values {
        hasher.update(value.to_le_bytes());
    }
}

pub(super) fn path(geometry: &Geometry) -> Key {
    let mut h = Sha256::new_with_prefix(b"vela/ordered/path/2");
    match *geometry {
        Geometry::Rect(x, y, w, height) => {
            h.update([0]);
            numbers(&mut h, &[x, y, w, height]);
        }
        Geometry::Circle(x, y, r) => {
            h.update([1]);
            numbers(&mut h, &[x, y, r]);
        }
        Geometry::Ellipse(x, y, a, b) => {
            h.update([2]);
            numbers(&mut h, &[x, y, a, b]);
        }
        Geometry::Path(ref verbs) => {
            h.update([3]);
            for verb in verbs.iter() {
                verb.visit(|cmd, points| {
                    h.update([cmd as u8]);
                    numbers(&mut h, points.as_flattened());
                });
            }
        }
    }
    h.finalize().into()
}

fn paint(h: &mut Sha256, paint: &Paint) {
    let stops = match paint {
        Paint::Solid(rgba) => {
            h.update([0]);
            h.update(rgba);
            return;
        }
        Paint::Gradient(g) => match g.as_ref() {
            crate::scene::Gradient::Linear {
                start,
                end,
                stops,
                transform,
            } => {
                h.update([1]);
                numbers(h, start);
                numbers(h, end);
                numbers(h, transform);
                stops
            }
            crate::scene::Gradient::Radial {
                center,
                radius,
                focal,
                stops,
                transform,
            } => {
                h.update([2]);
                numbers(h, center);
                numbers(h, &[*radius]);
                numbers(h, focal);
                numbers(h, transform);
                stops
            }
        },
    };
    h.update((stops.len() as u64).to_le_bytes());
    for (offset, color) in stops.iter() {
        h.update(offset.to_le_bytes());
        h.update(color);
    }
}

pub(super) fn draw(
    path: Key,
    xf: &Transform,
    fill: Option<&Paint>,
    stroke: Option<&Stroke>,
    even_odd: bool,
) -> Key {
    let mut h = Sha256::new_with_prefix(b"vela/ordered/draw/1");
    h.update(path);
    numbers(&mut h, xf);
    h.update([even_odd as u8, fill.is_some() as u8, stroke.is_some() as u8]);
    if let Some(fill) = fill {
        paint(&mut h, fill);
    }
    if let Some(s) = stroke {
        paint(&mut h, &s.paint);
        h.update([s.cap as u8, s.join as u8]);
        numbers(&mut h, &[s.width, s.miter_limit, s.dash_offset]);
        numbers(&mut h, &s.dash);
    }
    h.finalize().into()
}

pub(super) fn tile(viewport: [u32; 2], tile: [u32; 4], ops: &[Op<'_>]) -> Key {
    let mut h = Sha256::new_with_prefix(b"vela/ordered/srgb8/tile/1");
    for value in viewport.into_iter().chain(tile) {
        h.update(value.to_le_bytes());
    }
    for op in ops {
        match op {
            Op::Draw(draw) => match draw.key {
                DrawKey::Path(key) => {
                    h.update([0]);
                    h.update(key);
                }
                DrawKey::Rect(f) => {
                    h.update([4]);
                    for v in f.edges {
                        h.update(v.to_le_bytes());
                    }
                    h.update(f.color);
                }
            },
            Op::Begin(layer, _) => {
                h.update([1, layer.clip.is_some() as u8]);
                h.update(layer.opacity.to_le_bytes());
                if let Some(clip) = &layer.clip {
                    h.update(clip.key());
                    numbers(&mut h, &clip.xf);
                }
            }
            Op::End => h.update([2]),
            Op::Vector(v) => {
                h.update([3]);
                h.update(v.layer.digest);
                numbers(&mut h, &v.xf);
            }
        }
    }
    h.finalize().into()
}
