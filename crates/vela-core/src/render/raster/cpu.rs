use super::{
    cache::{Block, RenderCache, Surface},
    keys,
    plan::{Draw, Layer, Op, Shape},
};
use crate::scene::{
    compose, CancelToken, Cap, Color, Error, Geometry, Join, Paint, Result, Stats, Stroke,
    Transform, Verb,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tiny_skia as sk;

pub(super) struct Backend<'a> {
    pub cache: &'a RenderCache,
    pub cancel: &'a CancelToken,
    pub stats: &'a mut Stats,
    pub viewport: [u32; 2],
    pub optimized: bool,
}

impl Backend<'_> {
    pub fn tile(&mut self, tile: [u32; 4], ops: &[Op<'_>]) -> Result<Arc<[u8]>> {
        if self.optimized {
            if let Some(bytes) = super::plan::pages::tile(self, tile, ops)? {
                return Ok(bytes);
            }
        }
        let key = keys::tile(self.viewport, tile, ops);
        if let Some(Block::Pixels(bytes)) = self.cache.get(&key) {
            self.stats.add("tile_hits", 1);
            return Ok(bytes);
        }
        self.stats.add("tile_draws", 1);
        self.stats
            .add("computed_pixels", u64::from(tile[2]) * u64::from(tile[3]));
        let bytes: Arc<[u8]> = self.paint(tile, ops)?.take().into();
        self.cache.put(key, Block::Pixels(bytes.clone()));
        Ok(bytes)
    }

    fn paint(&mut self, tile: [u32; 4], ops: &[Op<'_>]) -> Result<sk::Pixmap> {
        let mut dst = sk::Pixmap::new(tile[2], tile[3])
            .ok_or_else(|| Error::new("E_MEMORY_BUDGET", "Cannot allocate render pass", 0))?;
        self.paint_into(&mut dst, tile, ops)?;
        Ok(dst)
    }

    pub(super) fn paint_into(
        &mut self,
        dst: &mut sk::Pixmap,
        tile: [u32; 4],
        ops: &[Op<'_>],
    ) -> Result<()> {
        self.paint_layers(dst, tile, ops, &mut None)
    }

    pub(super) fn paint_layers(
        &mut self,
        dst: &mut sk::Pixmap,
        tile: [u32; 4],
        mut ops: &[Op<'_>],
        buffer: &mut Option<sk::Pixmap>,
    ) -> Result<()> {
        while let Some((&op, tail)) = ops.split_first() {
            self.cancel.check()?;
            ops = tail;
            match op {
                Op::Draw(draw) => self.draw(dst, tile, draw)?,
                Op::Vector(v) => {
                    self.stats.add("ops_drawn", 1);
                    let [w, h] = self.viewport;
                    let full = [0, 0, w, h];
                    if v.layer.whole_surface() && tile != full {
                        // Filter inputs may be arbitrarily far outside the
                        // tile. Isolate this effect; never re-grid its peers.
                        let key = Sha256::new_with_prefix(b"vela/ordered/effect/1")
                            .chain_update(keys::tile(self.viewport, full, &[op]))
                            .finalize()
                            .into();
                        let pixels = if let Some(Block::Pixels(pixels)) = self.cache.get(&key) {
                            self.stats.add("effect_hits", 1);
                            pixels
                        } else {
                            let mut surface = sk::Pixmap::new(w, h).ok_or_else(|| {
                                Error::new(
                                    "E_MEMORY_BUDGET",
                                    "Cannot allocate effect surface",
                                    v.origin,
                                )
                            })?;
                            self.stats.add("vector_passes", 1);
                            self.stats
                                .add("computed_pixels", u64::from(w) * u64::from(h));
                            super::vector::paint(v.layer, v.xf, full, &mut surface);
                            let pixels: Arc<[u8]> = surface.take().into();
                            self.cache.put(key, Block::Pixels(pixels.clone()));
                            pixels
                        };
                        let src = sk::PixmapRef::from_bytes(&pixels, w, h).unwrap();
                        dst.draw_pixmap(
                            -(tile[0] as i32),
                            -(tile[1] as i32),
                            src,
                            &Default::default(),
                            sk::Transform::identity(),
                            None,
                        );
                    } else {
                        self.stats.add("vector_passes", 1);
                        super::vector::paint(v.layer, v.xf, tile, dst);
                    }
                }
                Op::Begin(layer, len) => {
                    // The isolated pass is rendered on transparent black. Only
                    // this exact prefix-independent surface can be reused on
                    // another background, before applying opacity and clip.
                    let body = &ops[..len];
                    let child_key = Sha256::new_with_prefix(b"vela/ordered/layer/1")
                        .chain_update(keys::tile(self.viewport, tile, body))
                        .finalize()
                        .into();
                    let surface = match self.cache.get(&child_key) {
                        Some(Block::Layer(surface)) => {
                            self.stats.add("layer_hits", 1);
                            surface
                        }
                        _ => {
                            self.stats.add("layer_draws", 1);
                            let surface = match body {
                                [Op::Draw(draw)] if self.optimized && self.cache.enabled() => {
                                    self.single_layer(tile, draw, buffer)?
                                }
                                _ => pack(self.paint(tile, body)?, self.cache.enabled()),
                            };
                            self.cache.put(child_key, Block::Layer(surface.clone()));
                            surface
                        }
                    };
                    self.composite(dst, tile, layer, &surface)?;
                    ops = &ops[len + 1..];
                }
                Op::End => unreachable!("balanced display list"),
            }
        }
        self.cancel.check()
    }

    // Rasterize with the original full-cell transform and clip. A small
    // fill can reuse the transparent cell if we extract and clear the
    // entire possible support before the next draw. Keep the ordinary
    // trim and opacity composite, including both RGBA8 rounding points.
    fn single_layer(
        &mut self,
        tile: [u32; 4],
        draw: &Draw<'_>,
        buffer: &mut Option<sk::Pixmap>,
    ) -> Result<Surface> {
        let Some([left, top, w, h]) = small_fill(tile, draw) else {
            return Ok(pack(self.paint(tile, &[Op::Draw(draw)])?, true));
        };
        if buffer.is_none() {
            *buffer =
                Some(sk::Pixmap::new(tile[2], tile[3]).ok_or_else(|| {
                    Error::new("E_MEMORY_BUDGET", "Cannot allocate render pass", 0)
                })?);
        }
        let pass = buffer.as_mut().unwrap();
        self.cancel.check()?;
        self.draw(pass, tile, draw)?;
        self.cancel.check()?;
        let mut crop = sk::Pixmap::new(w, h)
            .ok_or_else(|| Error::new("E_MEMORY_BUDGET", "Cannot allocate layer crop", 0))?;
        let stride = tile[2] as usize * 4;
        for (y, dst) in crop.data_mut().chunks_exact_mut(w as usize * 4).enumerate() {
            let start = (top as usize + y) * stride + left as usize * 4;
            let row = &mut pass.data_mut()[start..start + dst.len()];
            dst.copy_from_slice(row);
            row.fill(0);
        }
        debug_assert!(pass.data().iter().all(|v| *v == 0));
        let mut surface = pack(crop, true);
        surface.rect[0] += left;
        surface.rect[1] += top;
        self.stats.add("small_layer_draws", 1);
        Ok(surface)
    }

    fn path(&mut self, shape: &Shape<'_>) -> Result<Option<Arc<sk::Path>>> {
        if let Some(Block::Path(path)) = self.cache.get(&shape.key()) {
            self.stats.add("raster_path_hits", 1);
            return Ok(Some(path));
        }
        let Some(path) = local_path(shape)? else {
            return Ok(None);
        };
        let path = Arc::new(path);
        self.stats.add("raster_paths_built", 1);
        self.cache.put(shape.key(), Block::Path(path.clone()));
        Ok(Some(path))
    }

    fn draw(&mut self, dst: &mut sk::Pixmap, tile: [u32; 4], draw: &Draw<'_>) -> Result<()> {
        let shape = &draw.shape;
        let Some(path) = self.path(shape)? else {
            return Ok(());
        };
        let xf = device(shape, tile, &path)?;
        if let Some(fill) = draw.fill {
            let rule = if draw.even_odd {
                sk::FillRule::EvenOdd
            } else {
                sk::FillRule::Winding
            };
            dst.fill_path(&path, &brush(shape, fill)?, rule, xf, None);
        }
        if let Some(stroke) = draw.stroke {
            let style = pen(shape.origin, stroke, &path)?;
            dst.stroke_path(&path, &brush(shape, &stroke.paint)?, &style, xf, None);
        }
        self.stats.add("ops_drawn", 1);
        Ok(())
    }

    fn composite(
        &mut self,
        dst: &mut sk::Pixmap,
        tile: [u32; 4],
        layer: &Layer<'_>,
        surface: &Surface,
    ) -> Result<()> {
        let [_, _, w, h] = tile;
        let mask = if let Some(clip) = &layer.clip {
            let Some(path) = self.path(clip)? else {
                return Ok(());
            };
            let mut mask = sk::Mask::new(w, h).ok_or_else(|| {
                Error::new("E_MEMORY_BUDGET", "Cannot allocate clip mask", clip.origin)
            })?;
            mask.fill_path(
                &path,
                sk::FillRule::Winding,
                true,
                device(clip, tile, &path)?,
            );
            Some(mask)
        } else {
            None
        };
        let [x, y, w, h] = surface.rect;
        self.stats
            .add("layer_composite_pixels", u64::from(w) * u64::from(h));
        if w == 0 {
            return Ok(());
        }
        let src = sk::PixmapRef::from_bytes(&surface.pixels, w, h).unwrap();
        let paint = sk::PixmapPaint {
            opacity: layer.opacity as f32,
            ..Default::default()
        };
        dst.draw_pixmap(
            x as i32,
            y as i32,
            src,
            &paint,
            sk::Transform::identity(),
            mask.as_ref(),
        );
        Ok(())
    }
}

// Unit-scale, unstroked shapes have a simple local control hull.
// Rebase like device() before narrowing. For these small coordinates
// f32 conversion is within 0.001 px, well inside the planner's two-pixel
// margin. Use the full cell, even when the caller requested only a crop.
fn small_fill([tx, ty, w, h]: [u32; 4], draw: &Draw<'_>) -> Option<[u32; 4]> {
    let [1., 0., 0., 1., dx, dy] = draw.shape.xf else {
        return None;
    };
    if draw.stroke.is_some() {
        return None;
    }
    let [l, t, r, b] = match *draw.shape.geometry {
        Geometry::Rect(_, _, w, h) => [0., 0., w, h],
        Geometry::Circle(_, _, r) => [-r, -r, r, r],
        Geometry::Ellipse(_, _, a, b) => [-a, -b, a, b],
        Geometry::Path(_) => return None,
    };
    let [ax, ay] = draw.shape.anchor;
    let x = (ax + dx) - tx as f64;
    let y = (ay + dy) - ty as f64;
    if x.abs().max(y.abs()).max(r).max(b) > 512. {
        return None;
    }
    let left = (x + l - 2.).floor() as u32;
    let top = (y + t - 2.).floor() as u32;
    let width = ((x + r + 2.).ceil() as u32).min(w).checked_sub(left)?;
    let height = ((y + b + 2.).ceil() as u32).min(h).checked_sub(top)?;
    (width * height > 0 && width * height * 4 < w * h).then_some([left, top, width, height])
}

// Keep the raster clip and AA phase fixed. Only trim transparent black
// *after* drawing, when integer translation is exact and the destination
// mask still uses full-cell coordinates. A zero-cache reference skips this.
fn pack(pass: sk::Pixmap, compact: bool) -> Surface {
    let (w, h) = (pass.width(), pass.height());
    let stride = w as usize * 4;
    let mut bytes = pass.take();
    let mut rect = [0, 0, w, h];
    if compact {
        let zero = &[0u8; super::CELL as usize * 4][..stride];
        let mut rows = bytes.chunks_exact(stride);
        let Some(top) = rows.position(|r| r != zero) else {
            return Surface {
                rect: [0; 4],
                pixels: Arc::default(),
            };
        };
        let bottom = bytes.chunks_exact(stride).rposition(|r| r != zero).unwrap() + 1;
        let (mut left, mut right) = (w as usize, 0);
        for row in bytes[top * stride..bottom * stride].chunks_exact(stride) {
            if let Some(x) = row.chunks_exact(4).position(|p| p != [0; 4]) {
                left = left.min(x);
                right = right.max(row.chunks_exact(4).rposition(|p| p != [0; 4]).unwrap() + 1);
                if left == 0 && right == w as usize {
                    break;
                }
            }
        }
        let span = (right - left) * 4;
        for y in top..bottom {
            let start = y * stride + left * 4;
            bytes.copy_within(start..start + span, (y - top) * span);
        }
        bytes.truncate((bottom - top) * span);
        rect = [
            left as u32,
            top as u32,
            (right - left) as u32,
            (bottom - top) as u32,
        ];
    }
    Surface {
        rect,
        pixels: bytes.into(),
    }
}

fn precision(at: usize) -> Error {
    Error::new(
        "E_UNSUPPORTED",
        "Geometry or paint exceeds ordered CPU precision",
        at,
    )
}

fn translate(x: f64, y: f64) -> Transform {
    [1., 0., 0., 1., x, y]
}

fn matrix(xf: Transform, at: usize) -> Result<sk::Transform> {
    let [a, b, c, d, e, f] = xf.map(|v| v as f32);
    let m = sk::Transform::from_row(a, b, c, d, e, f);
    if !m.is_finite() || a * d == b * c {
        return Err(precision(at));
    }
    Ok(m)
}

// Rebase large model coordinates and the cell origin in f64 before
// narrowing. Both gradients and geometry retain their global phase.
fn device(shape: &Shape<'_>, tile: [u32; 4], path: &sk::Path) -> Result<sk::Transform> {
    let [x, y] = shape.anchor;
    let mut xf = compose(shape.xf, translate(x, y));
    xf[4] -= tile[0] as f64;
    xf[5] -= tile[1] as f64;
    let b = path.bounds();
    let dx = f64::from(b.left().abs().max(b.right().abs()));
    let dy = f64::from(b.top().abs().max(b.bottom().abs()));
    for i in 0..2 {
        if xf[i].abs() * dx + xf[i + 2].abs() * dy + xf[i + 4].abs() > (1u64 << 21) as f64 {
            return Err(precision(shape.origin));
        }
    }
    matrix(xf, shape.origin)
}

pub(crate) fn path_bounds(verbs: &[Verb], anchor: [f64; 2]) -> Option<sk::Rect> {
    build_path(verbs, anchor).finish()?.compute_tight_bounds()
}

fn build_path(verbs: &[Verb], [ax, ay]: [f64; 2]) -> sk::PathBuilder {
    let u = |v| (v - ax) as f32;
    let v = |w| (w - ay) as f32;
    let mut path = sk::PathBuilder::new();
    for &verb in verbs.iter() {
        match verb {
            Verb::Move(x, y) => path.move_to(u(x), v(y)),
            Verb::Line(x, y) => path.line_to(u(x), v(y)),
            Verb::Quad(a, b, x, y) => path.quad_to(u(a), v(b), u(x), v(y)),
            Verb::Cubic(a, b, c, d, x, y) => path.cubic_to(u(a), v(b), u(c), v(d), u(x), v(y)),
            Verb::Close => path.close(),
        }
    }
    path
}

fn local_path(shape: &Shape<'_>) -> Result<Option<sk::Path>> {
    let rect = |x: f64, y: f64, w: f64, h: f64| {
        sk::Rect::from_xywh(x as f32, y as f32, w as f32, h as f32)
            .ok_or_else(|| precision(shape.origin))
    };
    let oval = |a: f64, b: f64| {
        if a == 0. || b == 0. {
            return Ok(None);
        }
        // Match the SVG quarter-arc cubic convention for ordinary ovals.
        // For large radii the error of four cubics exceeds 0.1 scene unit.
        if a.max(b) >= 360. {
            return sk::PathBuilder::from_oval(rect(-a, -b, 2. * a, 2. * b)?)
                .map(Some)
                .ok_or_else(|| precision(shape.origin));
        }
        let k = 0.5522847498307936;
        let (u, v) = ((k * a) as f32, (k * b) as f32);
        let (a, b) = (a as f32, b as f32);
        let mut path = sk::PathBuilder::new();
        path.move_to(a, 0.);
        path.cubic_to(a, v, u, b, 0., b);
        path.cubic_to(-u, b, -a, v, -a, 0.);
        path.cubic_to(-a, -v, -u, -b, 0., -b);
        path.cubic_to(u, -b, a, -v, a, 0.);
        path.close();
        path.finish()
            .map(Some)
            .ok_or_else(|| precision(shape.origin))
    };
    match *shape.geometry {
        Geometry::Rect(_, _, w, h) => {
            if w == 0. || h == 0. {
                return Ok(None);
            }
            Ok(Some(sk::PathBuilder::from_rect(rect(0., 0., w, h)?)))
        }
        Geometry::Circle(_, _, r) => oval(r, r),
        Geometry::Ellipse(_, _, a, b) => oval(a, b),
        Geometry::Path(ref verbs) => {
            let path = build_path(verbs, shape.anchor);
            if path.len() < 2 {
                return Ok(None);
            }
            path.finish()
                .map(Some)
                .ok_or_else(|| precision(shape.origin))
        }
    }
}

fn pen(at: usize, s: &Stroke, path: &sk::Path) -> Result<sk::Stroke> {
    let dash = if s.dash.is_empty() {
        None
    } else {
        let mut pattern: Vec<_> = s.dash.iter().map(|v| *v as f32).collect();
        if pattern.len() % 2 != 0 {
            pattern.extend_from_within(..);
        }
        // Guard the raster library's dash expansion cap before the painter
        // could silently omit the stroke. Use control polygon length.
        let perimeter: f64 = path
            .points()
            .windows(2)
            .map(|p| (p[1].x as f64 - p[0].x as f64).abs() + (p[1].y as f64 - p[0].y as f64).abs())
            .sum();
        let period: f64 = pattern.iter().map(|v| *v as f64).sum();
        if perimeter * pattern.len() as f64 > period * 990_000. {
            return Err(Error::new(
                "E_MEMORY_BUDGET",
                "Dash expansion exceeds CPU limits",
                at,
            ));
        }
        Some(sk::StrokeDash::new(pattern, s.dash_offset as f32).ok_or_else(|| precision(at))?)
    };
    let width = s.width as f32;
    let miter_limit = s.miter_limit as f32;
    if !width.is_finite() || width == 0. || !miter_limit.is_finite() {
        return Err(precision(at));
    }
    Ok(sk::Stroke {
        width,
        miter_limit,
        dash,
        line_cap: match s.cap {
            Cap::Butt => sk::LineCap::Butt,
            Cap::Round => sk::LineCap::Round,
            Cap::Square => sk::LineCap::Square,
        },
        line_join: match s.join {
            Join::Miter => sk::LineJoin::Miter,
            Join::Round => sk::LineJoin::Round,
            Join::Bevel => sk::LineJoin::Bevel,
        },
    })
}

fn color([r, g, b, a]: Color) -> sk::Color {
    sk::Color::from_rgba8(r, g, b, a)
}

fn brush(shape: &Shape<'_>, paint: &Paint) -> Result<sk::Paint<'static>> {
    let stops = |values: &[(f64, Color)]| {
        values
            .iter()
            .map(|(t, c)| sk::GradientStop::new(*t as f32, color(*c)))
            .collect()
    };
    let point =
        |[x, y]: [f64; 2], [a, b]: [f64; 2]| sk::Point::from_xy((x - a) as f32, (y - b) as f32);
    let xf = |transform: Transform, [x, y]: [f64; 2]| {
        let [ax, ay] = shape.anchor;
        matrix(
            compose(translate(-ax, -ay), compose(transform, translate(x, y))),
            shape.origin,
        )
    };
    let zero = sk::Point::from_xy(0., 0.);
    let shader = match paint {
        Paint::Solid(rgba) => Some(sk::Shader::SolidColor(color(*rgba))),
        Paint::Gradient(g) => match g.as_ref() {
            crate::scene::Gradient::Linear {
                start,
                end,
                stops: values,
                transform,
            } => sk::LinearGradient::new(
                zero,
                point(*end, *start),
                stops(values),
                sk::SpreadMode::Pad,
                xf(*transform, *start)?,
            ),
            crate::scene::Gradient::Radial {
                center,
                radius,
                focal,
                stops: values,
                transform,
            } => sk::RadialGradient::new(
                point(*focal, *center),
                zero,
                *radius as f32,
                stops(values),
                sk::SpreadMode::Pad,
                xf(*transform, *center)?,
            ),
        },
    }
    .ok_or_else(|| precision(shape.origin))?;
    Ok(sk::Paint {
        shader,
        force_hq_pipeline: true,
        ..Default::default()
    })
}
