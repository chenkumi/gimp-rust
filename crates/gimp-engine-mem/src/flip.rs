//! 翻轉圖層像素(不重採樣,只搬移)。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimpdrawable-transform.c` 的 `gimp_drawable_transform_buffer_flip`,
//! 以及 `app/tools/gimptransformtool.c` 的 `gimp_transform_tool_check_selected_objects`(拒絕條件)。
//! 翻轉軸是圖層的中心,圖層位移不變。有選取時,引擎先把選取剪成浮動選取(見 `float.rs`),翻的是浮動圖層。

use std::collections::HashMap;
use std::sync::Arc;

use gimp_engine::{EngineError, Rect, Result, TileCoord};
use rayon::prelude::*;

use crate::linear::Light;
use crate::apply::intersect;
use crate::linear;
use crate::state::{Layer, TileData, STORE_TILE};

/// 翻轉一個圖層;回傳改變的文件範圍。
pub fn flip_layer(layer: &mut Layer, horizontal: bool) -> Result<Rect> {
    if layer.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    if !layer.visible {
        return Err(EngineError::NotAllowed("layer is not visible".into()));
    }
    let area = layer.local_rect(); // 圖層座標
    let coords: Vec<TileCoord> = Layer::coords_in(area).collect();
    let src = &*layer;
    let done: Vec<(TileCoord, Option<TileData>)> =
        coords.par_iter().filter_map(|&c| flipped_tile(src, c, area, horizontal).map(|t| (c, t))).collect();
    for (c, tile) in done {
        match tile {
            Some(t) => layer.tiles.insert(c, t),
            None => layer.tiles.remove(&c),
        };
    }
    Ok(Rect::new(area.x + layer.offset.x, area.y + layer.offset.y, area.w, area.h))
}

/// 讀一段水平像素(圖層座標);沒配置的分塊是透明。`bpp` 是圖層每像素的儲存位元組數。
pub(crate) fn read_run(tiles: &HashMap<TileCoord, TileData>, x: i32, y: i32, out: &mut [u8], bpp: usize) {
    let t = STORE_TILE as i32;
    let end = x + (out.len() / bpp) as i32;
    let mut at = x;
    while at < end {
        let c = TileCoord { tx: at.div_euclid(t), ty: y.div_euclid(t) };
        let next = end.min((c.tx + 1) * t);
        let dst = &mut out[(at - x) as usize * bpp..(next - x) as usize * bpp];
        match tiles.get(&c) {
            Some(data) => {
                let from = (y.rem_euclid(t) * t + at.rem_euclid(t)) as usize * bpp;
                dst.copy_from_slice(&data[from..from + dst.len()]);
            }
            None => dst.fill(0),
        }
        at = next;
    }
}

/// `paste` 的 16 位元版(小端 RGBA16;遮罩仍是 8 位元)。
fn paste16(dst: &mut [u8], float: &[u8], from_mask: u8, to_mask: u8, light: Light) {
    let rd = |p: &[u8], c: usize| u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]);
    let part = |a: u16, m: u8| ((a as u32 * m as u32 + 127) / 255) as u16;
    let (fa, ba) = (part(rd(float, 3), from_mask), part(rd(dst, 3), 255 - to_mask));
    let mut out = [rd(dst, 0), rd(dst, 1), rd(dst, 2), ba];
    if fa == 0 {
        // 只剪掉 `to_mask` 的部分。
    } else if ba == 0 || fa == 65535 {
        out = [rd(float, 0), rd(float, 1), rd(float, 2), fa];
    } else {
        let (a, da) = (fa as f32 / 65535.0, ba as f32 / 65535.0);
        let oa = a + da * (1.0 - a);
        for c in 0..3 {
            out[c] = if light.on() {
                linear::over_straight16(light, out[c], rd(float, c), a, da, oa)
            } else {
                ((rd(float, c) as f32 * a + out[c] as f32 * da * (1.0 - a)) / oa + 0.5) as u16
            };
        }
        out[3] = (oa * 65535.0 + 0.5) as u16;
    }
    if out[3] == 0 {
        out = [0; 4];
    }
    for c in 0..4 {
        dst[c * 2..c * 2 + 2].copy_from_slice(&out[c].to_le_bytes());
    }
}

/// `paste` 的 32 位元浮點版(線性、非預乘 RGBA f32)。
fn paste_f32(dst: &mut [u8], float: &[u8], from_mask: u8, to_mask: u8) {
    let rd = |p: &[u8], c: usize| f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]]);
    let (fa, ba) = (rd(float, 3) * from_mask as f32 / 255.0, rd(dst, 3) * (255 - to_mask) as f32 / 255.0);
    let mut out = [rd(dst, 0), rd(dst, 1), rd(dst, 2), ba];
    if fa <= 0.0 {
        // 只剪掉 `to_mask` 的部分。
    } else if ba <= 0.0 || fa >= 1.0 {
        out = [rd(float, 0), rd(float, 1), rd(float, 2), fa];
    } else {
        let oa = fa + ba * (1.0 - fa);
        for c in 0..3 {
            out[c] = (rd(float, c) * fa + out[c] * ba * (1.0 - fa)) / oa;
        }
        out[3] = oa;
    }
    if out[3] <= 0.0 {
        out = [0.0; 4];
    }
    for c in 0..4 {
        dst[c * 4..c * 4 + 4].copy_from_slice(&out[c].to_le_bytes());
    }
}

/// 一個儲存分塊翻轉後的內容:`None` = 不必改,`Some(None)` = 整塊透明(保持稀疏)。
fn flipped_tile(layer: &Layer, c: TileCoord, area: Rect, horizontal: bool) -> Option<Option<TileData>> {
    let t = STORE_TILE as i32;
    let part = intersect(Layer::tile_rect(c), area);
    let bpp = layer.bpp;
    let n = part.w as usize * bpp;
    let mut out = layer.tiles.get(&c).map_or_else(|| vec![0u8; (t * t) as usize * bpp], |d| d.to_vec());
    let mut run = vec![0u8; n];
    for y in part.y..part.y + part.h as i32 {
        let (sx, sy) = if horizontal {
            (2 * area.x + area.w as i32 - part.x - part.w as i32, y)
        } else {
            (part.x, 2 * area.y + area.h as i32 - 1 - y)
        };
        read_run(&layer.tiles, sx, sy, &mut run, bpp);
        if horizontal {
            if bpp == 4 {
                as_pixels(&mut run).reverse();
            } else {
                let count = run.len() / bpp;
                for i in 0..count / 2 {
                    for k in 0..bpp {
                        run.swap(i * bpp + k, (count - 1 - i) * bpp + k);
                    }
                }
            }
        }
        let row = ((y - c.ty * t) * t + part.x - c.tx * t) as usize * bpp;
        out[row..row + n].copy_from_slice(&run);
    }
    if out.iter().all(|&b| b == 0) {
        return layer.tiles.contains_key(&c).then_some(None);
    }
    Some(Some(Arc::from(out)))
}

fn as_pixels(bytes: &mut [u8]) -> &mut [[u8; 4]] {
    let (pixels, _) = bytes.as_chunks_mut::<4>();
    pixels
}

/// 填色用:`mode` 不是 Normal 時走 `mode.rs`;`cover` 是覆蓋率(0..=255)。
pub(crate) fn paste_mode(dst: &mut [u8], src: &[u8], cover: u8, mode: gimp_engine::command::PaintMode, light: Light, dice: u32) {
    if mode == gimp_engine::command::PaintMode::Normal {
        return paste(dst, src, cover, 0, light);
    }
    let (old, src) = (crate::mode::read(light, dst), crate::mode::read(light, src));
    crate::mode::paint(mode, light, dst, old, src, src[3] * cover as f32 / 255.0, dice);
}

/// `dst` 先被剪掉 `to_mask` 的部分,再把浮動像素(`float` 乘上 `from_mask`)以 Normal 疊上去(非預乘 RGBA8,或 8 位元組的 RGBA16)。
pub(crate) fn paste(dst: &mut [u8], float: &[u8], from_mask: u8, to_mask: u8, light: Light) {
    if dst.len() == 16 {
        return paste_f32(dst, float, from_mask, to_mask);
    }
    if dst.len() == 8 {
        return paste16(dst, float, from_mask, to_mask, light);
    }
    let part = |a: u8, m: u8| ((a as u32 * m as u32 + 127) / 255) as u8;
    let (fa, ba) = (part(float[3], from_mask), part(dst[3], 255 - to_mask));
    if fa == 0 {
        dst[3] = ba;
    } else if ba == 0 || fa == 255 {
        dst[..3].copy_from_slice(&float[..3]);
        dst[3] = fa;
    } else {
        let (a, da) = (fa as f32 / 255.0, ba as f32 / 255.0);
        let oa = a + da * (1.0 - a);
        for c in 0..3 {
            dst[c] = if light.on() {
                linear::over_straight(light, dst[c], float[c], a, da, oa)
            } else {
                ((float[c] as f32 * a + dst[c] as f32 * da * (1.0 - a)) / oa + 0.5) as u8
            };
        }
        dst[3] = (oa * 255.0 + 0.5) as u8;
    }
    if dst[3] == 0 {
        dst.fill(0);
    }
}
