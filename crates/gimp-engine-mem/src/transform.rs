//! 仿射與透視變形(旋轉、縮放、傾斜、透視…)與重新取樣。
//!
//! 移植自(GPL-3.0-or-later):
//! - GIMP `app/core/gimpdrawable-transform.c` 的 `gimp_drawable_transform_buffer_affine`,
//!   `app/core/gimp-transform-resize.c` 的 `gimp_transform_resize_adjust`(裁切方式「調整」:外框取變形後四角的
//!   floor / ceil)。
//! - GEGL `buffer/gegl-sampler-linear.c`、`gegl-sampler-cubic.c`(b = 0.5 的 `cubicKernel`)與
//!   `gegl-sampler-private.h` 的 `_gegl_sampler_box_get`(縮小到一半以下時超取樣)。像素中心在 +0.5,
//!   超出來源的取樣是透明,取樣值是預乘的(線性光文件在線性值上)。
//!
//! 有選取時,引擎先把選取剪成浮動選取(見 `float.rs`),變形的是浮動圖層(GIMP 的 `gimp_drawable_transform_paste`)。
//! `Mask` 路徑只給預覽用:在縮小後的影子狀態上原地剪下,變形後的像素放進另一個浮動圖層(外框不受原圖層限制),畫面與浮動後相同。
//! NoHalo / LoHalo 見 `halo.rs`:取樣器自己處理縮小(EWA),所以不走上面的超取樣。
//! 未對齊:裁切方式只有「調整」;透視變形越過地平線時只有「調整」與「裁切」尺寸能用(其他兩種需要完整的四角,拒絕);路徑不裁切,仍拒絕。

use std::collections::HashMap;

use gimp_engine::{Affine, EngineError, Interpolation, Point, Projective, Rect, Result, Size, TileCoord};
use rayon::prelude::*;

use crate::linear::Light;
use crate::apply::intersect;
use crate::flip::paste;
use crate::linear;
use crate::state::{Layer, TileData, STORE_TILE};

/// 變形後圖層的面積上限。
const MAX_AREA: u64 = 1 << 29;

/// 選取遮罩,在呼叫端的座標系:`row(x, y, out)` 填一列。
pub struct Mask<'a> {
    pub bounds: Rect,
    pub row: &'a (dyn Fn(i32, i32, &mut [u8]) + Sync),
}

/// 正向或反向的 3×3 矩陣 `[a, b, c, d, tx, ty, g, h, i]`:w = g·x + h·y + i。
pub type Matrix = [f64; 9];

/// 點 `(x, y)` 變形後的位置;在地平線後面(w ≤ 0)時沒有。
pub(crate) fn map(m: &Matrix, x: f64, y: f64) -> Option<(f64, f64)> {
    let w = m[6] * x + m[7] * y + m[8];
    (w > 1e-9).then(|| ((m[0] * x + m[2] * y + m[4]) / w, (m[1] * x + m[3] * y + m[5]) / w))
}

/// `GIMP_TRANSFORM_NEAR_Z`:w 小於它的部分裁掉。
const NEAR_Z: f64 = 0.02;

/// `area` 變形後的多邊形(`gimp_transform_polygon`):地平線後面的部分沿近平面裁掉;整塊都在後面時是空的。
pub(crate) fn polygon(m: &Matrix, area: Rect) -> Vec<(f64, f64)> {
    let (x0, y0) = (area.x as f64, area.y as f64);
    let (x1, y1) = (x0 + area.w as f64, y0 + area.h as f64);
    let h = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5], m[6] * x + m[7] * y + m[8]]);
    let mut out = Vec::with_capacity(5);
    for i in 0..4 {
        let (curr, next) = (h[i], h[(i + 1) % 4]);
        if curr[2] >= NEAR_Z {
            out.push((curr[0] / curr[2], curr[1] / curr[2]));
        }
        if (curr[2] >= NEAR_Z) != (next[2] >= NEAR_Z) {
            let t = (curr[2] - NEAR_Z) / (curr[2] - next[2]);
            out.push(((curr[0] + (next[0] - curr[0]) * t) / NEAR_Z, (curr[1] + (next[1] - curr[1]) * t) / NEAR_Z));
        }
    }
    out
}

/// `area` 變形後的外框;整塊都在地平線後面時原樣傳回。
pub fn transformed_bounds(m: &Matrix, area: Rect) -> Rect {
    let points = polygon(m, area);
    if points.is_empty() {
        return area;
    }
    let (mut min, mut max) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
    for p in points {
        min = (min.0.min(p.0), min.1.min(p.1));
        max = (max.0.max(p.0), max.1.max(p.1));
    }
    // `matrix` 是 f32,給整數邊界一點容差(90° 旋轉不可多出一列)。
    const EPS: f64 = 1e-2;
    let (left, top) = ((min.0 + EPS).floor(), (min.1 + EPS).floor());
    let (right, bottom) = ((max.0 - EPS).ceil(), (max.1 - EPS).ceil());
    Rect::new(left as i32, top as i32, (right - left).max(1.0) as u32, (bottom - top).max(1.0) as u32)
}

pub(crate) fn invert(m: &Matrix) -> Option<Matrix> {
    let [a, b, c, d, e, f, g, h, i] = *m;
    let det = a * (d * i - f * h) - c * (b * i - f * g) + e * (b * h - d * g);
    if !det.is_finite() || det.abs() < 1e-9 {
        return None;
    }
    // 伴隨矩陣除以行列式;仿射時最後一列仍是 `0 0 1`。
    Some([
        (d * i - f * h) / det,
        (f * g - b * i) / det,
        (e * h - c * i) / det,
        (a * i - e * g) / det,
        (c * f - e * d) / det,
        (e * b - a * f) / det,
        (b * h - d * g) / det,
        (c * g - a * h) / det,
        (a * d - c * b) / det,
    ])
}

/// 取樣來源:一塊連續的 RGBA8 或小端 RGBA16(非預乘)。
pub(crate) struct Source {
    /// 每像素位元組數(4 或 8)。
    bpp: usize,
    /// 16 位元來源是否解碼成線性光。
    light: Light,
    data: Vec<u8>,
    w: i32,
    h: i32,
    /// 解碼表:8 位元 → 取樣空間。
    decode: [f32; 256],
    /// 來源之外怎麼取樣(只有 Warp 用:夾住或循環;預設透明)。
    pub(crate) abyss: gimp_engine::warp::Abyss,
}

impl Source {
    /// 只有 Alpha 有意義的 8 位元來源(選取遮罩的變形用):`values` 是 `w × h` 的遮罩值。
    pub(crate) fn from_mask(values: &[u8], w: i32, h: i32) -> Source {
        let data = values.iter().flat_map(|&v| [255, 255, 255, v]).collect();
        Source { bpp: 4, light: Light::Off, data, w, h, decode: std::array::from_fn(|i| i as f32 / 255.0), abyss: Default::default() }
    }

    #[inline]
    fn get(&self, x: i32, y: i32) -> [f32; 4] {
        let (x, y) = if x < 0 || y < 0 || x >= self.w || y >= self.h {
            match self.abyss {
                gimp_engine::warp::Abyss::None => return [0.0; 4],
                gimp_engine::warp::Abyss::Clamp => (x.clamp(0, self.w - 1), y.clamp(0, self.h - 1)),
                gimp_engine::warp::Abyss::Loop => (x.rem_euclid(self.w), y.rem_euclid(self.h)),
            }
        } else {
            (x, y)
        };
        let at = (y as usize * self.w as usize + x as usize) * self.bpp;
        let p = &self.data[at..at + self.bpp];
        if self.bpp == 16 {
            let v = |c: usize| f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]]);
            let a = v(3);
            return [v(0) * a, v(1) * a, v(2) * a, a];
        }
        if self.bpp == 8 {
            let v = |c: usize| u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]);
            let a = v(3) as f32 / 65535.0;
            let col = |c: usize| if self.light.on() { linear::decode16(self.light, v(c)) } else { v(c) as f32 / 65535.0 } * a;
            return [col(0), col(1), col(2), a];
        }
        let a = p[3] as f32 / 255.0;
        [self.decode[p[0] as usize] * a, self.decode[p[1] as usize] * a, self.decode[p[2] as usize] * a, a]
    }

    /// NoHalo / LoHalo;`jinv` 是縮小時的反 Jacobian `[a, b, c, d]`。
    fn halo(&self, x: f64, y: f64, interpolation: Interpolation, jinv: Option<[f64; 4]>) -> [f32; 4] {
        let get = |i: i32, j: i32| self.get(i, j);
        if interpolation == Interpolation::NoHalo { crate::halo::nohalo(&get, x, y, jinv) } else { crate::halo::lohalo(&get, x, y, jinv) }
    }

    fn interpolate(&self, x: f64, y: f64, interpolation: Interpolation) -> [f32; 4] {
        if interpolation == Interpolation::None {
            return self.get(x.floor() as i32, y.floor() as i32);
        }
        if matches!(interpolation, Interpolation::NoHalo | Interpolation::LoHalo) {
            return self.halo(x, y, interpolation, None);
        }
        let (x, y) = (x - 0.5, y - 0.5);
        let (ix, iy) = (x.floor() as i32, y.floor() as i32);
        let (fx, fy) = ((x - ix as f64) as f32, (y - iy as f64) as f32);
        let (from, weights_x, weights_y) = match interpolation {
            Interpolation::Linear => (0, [1.0 - fx, fx, 0.0, 0.0], [1.0 - fy, fy, 0.0, 0.0]),
            _ => (
                -1,
                std::array::from_fn(|i| cubic_kernel(fx - (i as f32 - 1.0))),
                std::array::from_fn(|i| cubic_kernel(fy - (i as f32 - 1.0))),
            ),
        };
        let taps = if interpolation == Interpolation::Linear { 2 } else { 4 };
        let mut out = [0.0f32; 4];
        for j in 0..taps {
            for i in 0..taps {
                let w = weights_x[i] * weights_y[j];
                if w == 0.0 {
                    continue;
                }
                let p = self.get(ix + from + i as i32, iy + from + j as i32);
                for c in 0..4 {
                    out[c] += w * p[c];
                }
            }
        }
        out
    }
}

/// GEGL `cubicKernel`,b = 0.5、c = (1 − b) / 2。
fn cubic_kernel(x: f32) -> f32 {
    let (b, c) = (0.5f32, 0.25f32);
    let ax = x.abs();
    let (x2, x3) = (ax * ax, ax * ax * ax);
    if ax > 2.0 {
        0.0
    } else if ax < 1.0 {
        ((12.0 - 9.0 * b - 6.0 * c) * x3 + (-18.0 + 12.0 * b + 6.0 * c) * x2 + (6.0 - 2.0 * b)) / 6.0
    } else {
        ((-b - 6.0 * c) * x3 + (6.0 * b + 30.0 * c) * x2 + (-12.0 * b - 48.0 * c) * ax + (8.0 * b + 24.0 * c)) / 6.0
    }
}

/// 把 `layer` 的 `area`(圖層座標)讀成連續緩衝區;有遮罩時 alpha 乘上遮罩。
pub(crate) fn read_source(layer: &Layer, area: Rect, mask: Option<&Mask>, light: Light) -> Source {
    let (w, h) = (area.w as usize, area.h as usize);
    let bpp = layer.bpp;
    let mut data = vec![0u8; w * h * bpp];
    let t = STORE_TILE as i32;
    data.par_chunks_mut(w * bpp).enumerate().for_each(|(row, out)| {
        let y = area.y + row as i32;
        let mut x = area.x;
        while x < area.x + area.w as i32 {
            let c = TileCoord { tx: x.div_euclid(t), ty: y.div_euclid(t) };
            let next = (area.x + area.w as i32).min((c.tx + 1) * t);
            if let Some(tile) = layer.tiles.get(&c) {
                let from = (y.rem_euclid(t) * t + x.rem_euclid(t)) as usize * bpp;
                let dst = &mut out[(x - area.x) as usize * bpp..(next - area.x) as usize * bpp];
                dst.copy_from_slice(&tile[from..from + dst.len()]);
            }
            x = next;
        }
        if let Some(m) = mask {
            let mut values = vec![0u8; w];
            (m.row)(area.x + layer.offset.x, y + layer.offset.y, &mut values);
            for (p, v) in out.chunks_exact_mut(bpp).zip(values) {
                if bpp == 16 {
                    let a = f32::from_le_bytes([p[12], p[13], p[14], p[15]]) * v as f32 / 255.0;
                    p[12..16].copy_from_slice(&a.to_le_bytes());
                } else if bpp == 8 {
                    let a = (u16::from_le_bytes([p[6], p[7]]) as u32 * v as u32 + 127) / 255;
                    p[6..8].copy_from_slice(&(a as u16).to_le_bytes());
                } else {
                    p[3] = ((p[3] as u32 * v as u32 + 127) / 255) as u8;
                }
            }
        }
    });
    let decode = std::array::from_fn(|i| if light.on() { linear::decode(light, i as u8) } else { i as f32 / 255.0 });
    Source { bpp, light, data, w: w as i32, h: h as i32, decode, abyss: Default::default() }
}

/// 目的像素(文件座標)的顏色;`m` 把文件座標映到來源緩衝區座標。
/// 回傳的 `[u8; 16]` 只有前 `src.bpp` 個位元組有意義。
pub(crate) fn render(src: &Source, m: &Matrix, x: i32, y: i32, interpolation: Interpolation, light: Light) -> [u8; 16] {
    let (dx, dy) = (x as f64 + 0.5, y as f64 + 0.5);
    let Some((sx, sy)) = map(m, dx, dy) else { return [0; 16] };
    // 這個像素上的 Jacobian `[a, b, c, d]`(仿射時就是矩陣本身)。
    let w = m[6] * dx + m[7] * dy + m[8];
    let j = [(m[0] - sx * m[6]) / w, (m[1] - sy * m[6]) / w, (m[2] - sx * m[7]) / w, (m[3] - sy * m[7]) / w];
    let m = &j;
    let (u2, v2) = (m[0] * m[0] + m[1] * m[1], m[2] * m[2] + m[3] * m[3]);
    let max = if interpolation == Interpolation::Cubic { 5 } else { 4 };
    let p = if matches!(interpolation, Interpolation::NoHalo | Interpolation::LoHalo) {
        src.halo(sx, sy, interpolation, Some([m[0], m[2], m[1], m[3]]))
    } else if interpolation != Interpolation::None && (u2 >= 4.0 || v2 >= 4.0) {
        // `_gegl_sampler_box_get`:在目的像素對應的平行四邊形上均勻取樣後平均。
        let samples = |n2: f64| (n2.sqrt().floor() as i32).clamp(1, max);
        let (us, vs) = (samples(u2), samples(v2));
        let (u_dx, u_dy) = (m[0] / us as f64, m[1] / us as f64);
        let (v_dx, v_dy) = (m[2] / vs as f64, m[3] / vs as f64);
        let x0 = sx - (m[0] - u_dx + m[2] - v_dx) / 2.0;
        let y0 = sy - (m[1] - u_dy + m[3] - v_dy) / 2.0;
        let mut sum = [0.0f32; 4];
        for v in 0..vs {
            for u in 0..us {
                let p = src.interpolate(x0 + u as f64 * u_dx + v as f64 * v_dx, y0 + u as f64 * u_dy + v as f64 * v_dy, interpolation);
                for c in 0..4 {
                    sum[c] += p[c];
                }
            }
        }
        sum.map(|v| v / (us * vs) as f32)
    } else {
        src.interpolate(sx, sy, interpolation)
    };
    let a = p[3].clamp(0.0, 1.0);
    if src.bpp == 16 {
        // 32 位元浮點:線性、非預乘,顏色不截斷(三次內插可能過衝,GIMP 的浮點同樣不截斷)。
        if a <= 0.0 {
            return [0; 16];
        }
        let mut out = [0u8; 16];
        for (i, s) in [p[0] / a, p[1] / a, p[2] / a, a].into_iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&s.to_le_bytes());
        }
        return out;
    }
    if src.bpp == 8 {
        let alpha = (a * 65535.0 + 0.5) as u16;
        if alpha == 0 {
            return [0; 16];
        }
        let color = |v: f32| {
            let v = (v / a).clamp(0.0, 1.0);
            if light.on() { linear::encode16(light, v) } else { (v * 65535.0 + 0.5) as u16 }
        };
        let mut out = [0u8; 16];
        for (i, s) in [color(p[0]), color(p[1]), color(p[2]), alpha].into_iter().enumerate() {
            out[i * 2..i * 2 + 2].copy_from_slice(&s.to_le_bytes());
        }
        return out;
    }
    let alpha = (a * 255.0 + 0.5) as u8;
    if alpha == 0 {
        return [0; 16];
    }
    let color = |v: f32| {
        let v = (v / a).clamp(0.0, 1.0);
        if light.on() { linear::encode(light, v) } else { (v * 255.0 + 0.5) as u8 }
    };
    let mut out = [0u8; 16];
    out[..4].copy_from_slice(&[color(p[0]), color(p[1]), color(p[2]), alpha]);
    out
}

/// 以 `matrix`(文件座標,正向)變形圖層;回傳改變的文件範圍。`clip`(文件座標)限制要算出的部分,預覽用。
///
/// 沒有遮罩:圖層換成變形後的外框。有遮罩(只給預覽用):`layer` 原處剪掉遮罩的部分,變形後的像素放在回傳的
/// 浮動圖層裡(外框不受原圖層大小限制,與提交時先浮動再變形的結果相同);呼叫端要把它疊在 `layer` 上方。
pub fn transform_layer(
    layer: &mut Layer,
    mask: Option<Mask>,
    matrix: &Matrix,
    interpolation: Interpolation,
    light: Light,
    clip: Option<Rect>,
    resize: gimp_engine::command::TransformResize,
) -> Result<(Rect, Option<Layer>)> {
    if layer.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    if !layer.visible {
        return Err(EngineError::NotAllowed("layer is not visible".into()));
    }
    let (ox, oy) = (layer.offset.x, layer.offset.y);
    // 來源範圍(圖層座標)。
    let mut area = layer.local_rect();
    if let Some(m) = &mask {
        area = intersect(area, Rect::new(m.bounds.x - ox, m.bounds.y - oy, m.bounds.w, m.bounds.h));
        if area.is_empty() {
            return Err(EngineError::NotAllowed("the selection does not intersect the layer".into()));
        }
    }
    if *matrix == affine(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]) {
        return Ok((Rect::new(0, 0, 0, 0), None));
    }
    let doc_area = Rect::new(area.x + ox, area.y + oy, area.w, area.h);
    let (right, bottom) = ((doc_area.x + doc_area.w as i32) as f64, (doc_area.y + doc_area.h as i32) as f64);
    let (left, top) = (doc_area.x as f64, doc_area.y as f64);
    let behind = [(left, top), (right, top), (left, bottom), (right, bottom)].iter().any(|&(x, y)| map(matrix, x, y).is_none());
    let needs_corners = matches!(resize, gimp_engine::command::TransformResize::Crop | gimp_engine::command::TransformResize::CropWithAspect);
    if polygon(matrix, doc_area).is_empty() || (behind && needs_corners) {
        return Err(EngineError::NotAllowed("the transformation goes past the horizon".into()));
    }
    let bounds = match resize {
        gimp_engine::command::TransformResize::Adjust => transformed_bounds(matrix, doc_area),
        gimp_engine::command::TransformResize::Clip => doc_area,
        resize => {
            let corners = [(left, top), (right, top), (right, bottom), (left, bottom)].map(|(x, y)| map(matrix, x, y).expect("checked above"));
            crate::transform_resize::boundary(doc_area, corners, resize)
        }
    };
    if bounds.w as u64 * bounds.h as u64 > MAX_AREA {
        return Err(EngineError::NotAllowed("the transformed layer is too large".into()));
    }
    let mut to_source = invert(matrix).ok_or_else(|| EngineError::NotAllowed("the transformation is degenerate".into()))?;
    // 平移到來源緩衝區座標:x − x0·w。
    for (row, origin) in [(0, doc_area.x as f64), (1, doc_area.y as f64)] {
        to_source[row] -= origin * to_source[6];
        to_source[row + 2] -= origin * to_source[7];
        to_source[row + 4] -= origin * to_source[8];
    }
    let src = read_source(layer, area, mask.as_ref(), light);

    // 變形後的像素放在外框裡(沒有選取時外框就是新的圖層,有選取時是浮動圖層)。
    let (offset, size) = (Point { x: bounds.x, y: bounds.y }, Size { w: bounds.w, h: bounds.h });
    let mut out_area = intersect(bounds, Rect::new(offset.x, offset.y, size.w, size.h));
    if let Some(c) = clip {
        out_area = intersect(out_area, c);
    }
    let local = Rect::new(out_area.x - offset.x, out_area.y - offset.y, out_area.w, out_area.h);
    let t = STORE_TILE as i32;
    let coords: Vec<TileCoord> = if local.is_empty() { vec![] } else { Layer::coords_in(local).collect() };
    let new_tiles: HashMap<TileCoord, TileData> = coords
        .par_iter()
        .filter_map(|&c| {
            let part = intersect(Layer::tile_rect(c), local);
            let bpp = src.bpp;
            let mut tile = vec![0u8; (t * t) as usize * bpp];
            for y in part.y..part.y + part.h as i32 {
                for x in part.x..part.x + part.w as i32 {
                    let p = render(&src, &to_source, x + offset.x, y + offset.y, interpolation, light);
                    let at = ((y - c.ty * t) * t + x - c.tx * t) as usize * bpp;
                    tile[at..at + bpp].copy_from_slice(&p[..bpp]);
                }
            }
            tile.iter().any(|&b| b != 0).then(|| (c, TileData::from(tile)))
        })
        .collect();

    let Some(mask) = mask else {
        layer.offset = offset;
        layer.size = size;
        layer.tiles = new_tiles;
        let (l, top) = (doc_area.x.min(bounds.x), doc_area.y.min(bounds.y));
        let r = (doc_area.x + doc_area.w as i32).max(bounds.x + bounds.w as i32);
        let b = (doc_area.y + doc_area.h as i32).max(bounds.y + bounds.h as i32);
        return Ok((Rect::new(l, top, (r - l) as u32, (b - top) as u32), None));
    };
    // 原處剪掉遮罩的部分。
    let cut_area = intersect(area, Rect::new(0, 0, layer.size.w, layer.size.h));
    let cut: Vec<(TileCoord, TileData)> = Layer::coords_in(cut_area)
        .collect::<Vec<_>>()
        .par_iter()
        .filter_map(|&c| {
            let existing = layer.tiles.get(&c)?;
            let mut tile = existing.to_vec();
            let tile_rect = Layer::tile_rect(c);
            let part = intersect(tile_rect, cut_area);
            let mut values = vec![0u8; t as usize];
            for y in part.y..part.y + part.h as i32 {
                values.fill(0);
                let at = (part.x - tile_rect.x) as usize;
                (mask.row)(part.x + ox, y + oy, &mut values[at..at + part.w as usize]);
                let bpp = layer.bpp;
                let row = (y - tile_rect.y) as usize * t as usize * bpp;
                for x in 0..t as usize {
                    let p = row + x * bpp;
                    paste(&mut tile[p..p + bpp], &[0u8; 8][..bpp], 255, values[x], light);
                }
            }
            Some((c, TileData::from(tile)))
        })
        .collect();
    for (c, tile) in cut {
        if tile.iter().any(|&b| b != 0) {
            layer.tiles.insert(c, tile);
        } else {
            layer.tiles.remove(&c);
        }
    }
    let mut floated = Layer::new(layer.id, "Floated Layer".into(), size);
    floated.bpp = layer.bpp;
    floated.raw = layer.raw;
    floated.offset = offset;
    floated.tiles = new_tiles;
    let (a, b) = (doc_area, out_area);
    let changed = crate::apply::union(Some(a), (!b.is_empty()).then_some(b)).expect("has a source area");
    Ok((changed, Some(floated)))
}

/// 介面的 f32 矩陣轉成 3×3 的 f64。
pub fn widen(m: Projective) -> Matrix {
    let [a, b, c, d, e, f, g, h] = m.map(f64::from);
    [a, b, c, d, e, f, g, h, 1.0]
}

/// 仿射矩陣 `[a, b, c, d, tx, ty]` 當作 3×3。
pub fn affine(&[a, b, c, d, e, f]: &[f64; 6]) -> Matrix {
    [a, b, c, d, e, f, 0.0, 0.0, 1.0]
}

/// 介面的 [`Affine`] 轉成 f64。
pub fn widen_affine(m: Affine) -> [f64; 6] {
    m.map(f64::from)
}
