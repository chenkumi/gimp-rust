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
    /// Distinct per open document (engines number their documents alike).
    pub key: u64,
}

pub(crate) fn to_linear(v: f32) -> f32 {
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
    fn source_handle(&self, layer: LayerId) -> Option<crate::tool::SourceHandle> {
        let (engine, doc) = (self.engine.clone(), self.doc);
        let read = move |merged: bool| {
            if merged {
                let image = engine.flatten(doc).ok().filter(|p| p.format == gimp_engine::PixelFormat::RGBA8)?;
                return Some((image, gimp_engine::Point { x: 0, y: 0 }));
            }
            let bounds = engine.read_layer(doc, layer, Rect::new(0, 0, 1, 1)).ok()?.1;
            let (pixels, _) = engine.read_layer(doc, layer, bounds).ok()?;
            Some((pixels, gimp_engine::Point { x: bounds.x, y: bounds.y }))
        };
        Some(crate::tool::SourceHandle { image: self.key, read: std::sync::Arc::new(read) })
    }

    fn image_key(&self) -> u64 {
        self.key
    }

    /// GIMP `gimp_image_pick_layer`: visible, with alpha above `GIMP_PICK_OPACITY_THRESHOLD` (0.001, so any non-zero
    /// byte). Layer opacity does not count.
    fn pick_layer(&self, at: (i32, i32)) -> Option<LayerId> {
        let info = self.engine.document(self.doc).ok()?;
        let pixel = Rect::new(at.0, at.1, 1, 1);
        // Layer groups are looked into, not picked (GIMP lists a group before its children, so it can win itself;
        // picking the layer under the pointer is what the user means). A hidden group hides its children.
        fn pick(engine: &MemEngine, doc: DocId, layers: &[gimp_engine::LayerInfo], pixel: Rect) -> Option<LayerId> {
            layers.iter().filter(|l| l.visible).find_map(|l| {
                if l.kind == gimp_engine::LayerKind::Group {
                    return pick(engine, doc, &l.children, pixel);
                }
                engine.read_layer(doc, l.id, pixel).is_ok_and(|(p, _)| p.data[3] > 0).then_some(l.id)
            })
        }
        pick(&self.engine, self.doc, &info.layers, pixel)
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

/// The whole image at the smallest mip level that is at most 512 px on a side, as straight-alpha RGBA8 (the Navigation
/// panel's thumbnail). Reads cached display tiles, so only the tiles that changed are recomposed.
pub(crate) fn overview(engine: &MemEngine, doc: DocId) -> Option<(u32, u32, Vec<u8>)> {
    let info = engine.document(doc).ok()?;
    let mut level = 0u8;
    while (info.size.w.max(info.size.h) >> level) > 512 {
        level += 1;
    }
    let request = RenderRequest {
        doc,
        level,
        region: Rect::new(0, 0, info.size.w, info.size.h),
        output: ColorSpace::SRGB,
        format: DisplayFormat::Bgra8,
        prefer_gpu: false,
        include_pending: false,
    };
    let batch = engine.render_tiles(&request, &[]).ok()?;
    let (mut w, mut h) = (0u32, 0u32);
    for t in &batch.tiles {
        w = w.max(t.key.tx * t.tile_size + t.width);
        h = h.max(t.key.ty * t.tile_size + t.height);
    }
    let mut out = vec![0u8; (w * h * 4) as usize];
    for t in batch.tiles {
        let TilePixels::Cpu(data) = t.pixels else { return None };
        for y in 0..t.height {
            for x in 0..t.width {
                let s = ((y * t.width + x) * 4) as usize;
                let d = (((t.key.ty * t.tile_size + y) * w + t.key.tx * t.tile_size + x) * 4) as usize;
                let a = data[s + 3];
                let un = |v: u8| if a > 0 { (v as f32 * 255.0 / a as f32).min(255.0).round() as u8 } else { 0 };
                out[d..d + 4].copy_from_slice(&[un(data[s + 2]), un(data[s + 1]), un(data[s]), a]);
            }
        }
    }
    Some((w, h, out))
}

/// `gimp_rgb_to_hsv`: hue in 0..1, saturation and value in 0..1.
pub(crate) fn to_hsv(c: Rgba) -> (f32, f32, f32) {
    let (max, min) = (c.r.max(c.g).max(c.b), c.r.min(c.g).min(c.b));
    let v = max;
    let delta = max - min;
    if max <= 0.0 || delta <= 0.0 {
        return (0.0, 0.0, v);
    }
    let s = delta / max;
    let h = if c.r >= max { (c.g - c.b) / delta } else if c.g >= max { 2.0 + (c.b - c.r) / delta } else { 4.0 + (c.r - c.g) / delta };
    ((h / 6.0).rem_euclid(1.0), s, v)
}

/// A colour as the Pointer and Sample Points panels show it (`gimp_color_frame_update`, the modes the front end offers).
///
/// LCh, LAB, CMYK, xyY and Yu'v' follow babl without a profile: LAB and XYZ relative to D50, CMYK as `K = 1 - max`.
///
/// Not aligned: the pixel value is the 8-bit sRGB display value whatever the image's precision (GIMP prints the image's
/// own values), and the image's ICC and CMYK profiles are not applied.
pub fn pick_text(mode: gimp_engine::ColorPickMode, c: Rgba) -> String {
    use gimp_engine::ColorPickMode as M;
    let u8s = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let pct = |v: f32| v.clamp(0.0, 1.0) * 100.0;
    match mode {
        M::RgbPercent => format!("R {:.1}  G {:.1}  B {:.1}  A {:.1}  %", pct(c.r), pct(c.g), pct(c.b), pct(c.a)),
        M::Grayscale => format!("Gray {:.1}%  A {:.1}%", pct(0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b), pct(c.a)),
        M::Hsv => {
            let (h, s, v) = to_hsv(c);
            format!("H {:.1}°  S {:.1}%  V {:.1}%  A {:.1}%", h * 360.0, pct(s), pct(v), pct(c.a))
        }
        M::RgbU8 | M::Pixel => format!("R {}  G {}  B {}  A {}", u8s(c.r), u8s(c.g), u8s(c.b), u8s(c.a)),
        M::Lab | M::Lch => {
            let [l, a, b] = gimp_engine_mem::rgb_to_lab([c.r, c.g, c.b].map(to_linear));
            // 捨入成 0 的負值不顯示負號。
            let zero = |v: f32| if v.abs() < 0.05 { 0.0 } else { v };
            if mode == M::Lab {
                format!("L* {:.1}  a* {:.1}  b* {:.1}  A {:.1}%", zero(l), zero(a), zero(b), pct(c.a))
            } else {
                let chroma = a.hypot(b);
                let hue = if chroma < 0.05 { 0.0 } else { b.atan2(a).to_degrees().rem_euclid(360.0) };
                format!("L* {:.1}  C* {:.1}  h° {:.1}  A {:.1}%", zero(l), chroma, hue, pct(c.a))
            }
        }
        M::Cmyk => {
            let [cy, m, y, k] = cmyk([c.r, c.g, c.b].map(to_linear));
            format!("C {:.0}%  M {:.0}%  Y {:.0}%  K {:.0}%  A {:.1}%", cy * 100.0, m * 100.0, y * 100.0, k * 100.0, pct(c.a))
        }
        M::Xyy | M::Yuv => {
            let l = [c.r, c.g, c.b].map(to_linear);
            // 線性 sRGB → XYZ(D50,Bradford 適應)。
            let [x, y, z] = [[0.4360747, 0.3850649, 0.1430804], [0.2225045, 0.7168786, 0.0606169], [0.0139322, 0.0971045, 0.7141733]].map(|r: [f32; 3]| r[0] * l[0] + r[1] * l[1] + r[2] * l[2]);
            // 黑色沒有色度,用 D50 白點的。
            let [x, y_, z] = if x + y + z > 0.0 { [x, y, z] } else { [0.964_22, 1.0, 0.825_21] };
            if mode == M::Xyy {
                let sum = x + y_ + z;
                format!("x {:.6}  y {:.6}  Y {:.6}  A {:.1}%", x / sum, y_ / sum, y, pct(c.a))
            } else {
                let d = x + 15.0 * y_ + 3.0 * z;
                format!("Y {:.6}  u' {:.6}  v' {:.6}  A {:.1}%", y, 4.0 * x / d, 9.0 * y_ / d, pct(c.a))
            }
        }
    }
}

/// babl's CMYK without a profile, from linear RGB; black is 100 % of all four.
pub(crate) fn cmyk(linear: [f32; 3]) -> [f32; 4] {
    let max = linear.into_iter().fold(0.0f32, f32::max);
    let [c, m, y] = linear.map(|v| if max > 0.0 { (max - v) / max } else { 1.0 });
    [c, m, y, 1.0 - max]
}
