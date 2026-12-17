//! Pixel reads for tools ([`crate::tool::ToolQuery`]): one pixel, or the average of a square.
//!
//! Source for the average (GPL-3.0-or-later): `app/core/gimppickable.c`, `gimp_pickable_real_get_pixel_average`: the
//! pixels inside the pickable are averaged as premultiplied linear light ("RaGaBaA double").
//!
//! The merged sample comes from the cached display tiles (8-bit premultiplied), so the colour of a nearly transparent
//! composite loses precision.

use gimp_engine::render::{RenderRequest, TilePixels};
use gimp_engine::{LayerId, ColorSpace, DisplayFormat, DocId, Engine, Rect, Rgba};
use gimp_engine_mem::MemEngine;

use crate::tool::ToolQuery;

pub(crate) struct EnginePixels {
    pub engine: MemEngine,
    pub doc: DocId,
}

fn to_linear(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = ((a.x + a.w as i32).min(b.x + b.w as i32), (a.y + a.h as i32).min(b.y + b.h as i32));
    Rect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
}

impl EnginePixels {
    /// Straight-alpha RGBA8 of the composite inside `region` (which lies inside the image), row by row.
    fn merged(&self, region: Rect) -> Option<Vec<[u8; 4]>> {
        let request = RenderRequest {
            doc: self.doc,
            level: 0,
            region,
            output: ColorSpace::SRGB,
            format: DisplayFormat::Bgra8,
            prefer_gpu: false,
            include_pending: false,
        };
        let batch = self.engine.render_tiles(&request, &[]).ok()?;
        let mut out = vec![[0u8; 4]; (region.w * region.h) as usize];
        for t in batch.tiles {
            let TilePixels::Cpu(data) = t.pixels else { return None };
            let (ox, oy) = ((t.key.tx * t.tile_size) as i32, (t.key.ty * t.tile_size) as i32);
            let part = intersect(region, Rect::new(ox, oy, t.width, t.height));
            for y in part.y..part.y + part.h as i32 {
                for x in part.x..part.x + part.w as i32 {
                    let s = (((y - oy) as u32 * t.width + (x - ox) as u32) * 4) as usize;
                    let a = data[s + 3];
                    let un = |v: u8| if a > 0 { (v as f32 * 255.0 / a as f32).min(255.0).round() as u8 } else { 0 };
                    out[((y - region.y) as u32 * region.w + (x - region.x) as u32) as usize] =
                        [un(data[s + 2]), un(data[s + 1]), un(data[s]), a];
                }
            }
        }
        Some(out)
    }
}

impl ToolQuery for EnginePixels {
    /// GIMP `gimp_image_pick_layer`: visible, with alpha above `GIMP_PICK_OPACITY_THRESHOLD` (0.001, so any non-zero
    /// byte). Layer opacity does not count.
    fn pick_layer(&self, at: (i32, i32)) -> Option<LayerId> {
        let info = self.engine.document(self.doc).ok()?;
        let pixel = Rect::new(at.0, at.1, 1, 1);
        info.layers
            .iter()
            .filter(|l| l.visible)
            .find(|l| self.engine.read_layer(self.doc, l.id, pixel).is_ok_and(|(p, _)| p.data[3] > 0))
            .map(|l| l.id)
    }

    fn sample_pixel(&self, at: (i32, i32), merged: bool, radius: u32) -> Option<Rgba> {
        let info = self.engine.document(self.doc).ok()?;
        let side = 2 * radius + 1;
        let square = Rect::new(at.0.saturating_sub(radius as i32), at.1.saturating_sub(radius as i32), side, side);
        let at = Rect::new(at.0, at.1, 1, 1);
        let (region, pixels) = if merged {
            let image = Rect::new(0, 0, info.size.w, info.size.h);
            if intersect(at, image).is_empty() {
                return None;
            }
            let region = intersect(square, image);
            (region, self.merged(region)?)
        } else {
            let layer = info.active_layer?;
            let (_, bounds) = self.engine.read_layer(self.doc, layer, at).ok()?;
            if intersect(at, bounds).is_empty() {
                return None;
            }
            let region = intersect(square, bounds);
            let (buffer, _) = self.engine.read_layer(self.doc, layer, region).ok()?;
            (region, buffer.data.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect())
        };
        let unit = |v: u8| v as f32 / 255.0;
        if radius == 0 {
            let p = pixels.first()?;
            return Some(Rgba { r: unit(p[0]), g: unit(p[1]), b: unit(p[2]), a: unit(p[3]) });
        }
        let mut sum = [0f64; 4];
        for p in &pixels {
            let a = unit(p[3]);
            for c in 0..3 {
                sum[c] += (to_linear(unit(p[c])) * a) as f64;
            }
            sum[3] += a as f64;
        }
        let n = (region.w * region.h) as f64;
        let color = |c: usize| if sum[3] > 0.0 { to_srgb((sum[c] / sum[3]) as f32) } else { 0.0 };
        Some(Rgba { r: color(0), g: color(1), b: color(2), a: (sum[3] / n) as f32 })
    }
}
