//! 圖層遮罩:每個圖層最多一個灰階遮罩(8 位元,稀疏 256px 分塊,沒配置的分塊 = 0 = 完全透明)。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimplayer.c` 的 `gimp_layer_create_mask`(白、黑、選取、Alpha 四種初始內容)、
//! `gimp_layer_apply_mask`(套用 = 遮罩乘進 Alpha 色版,沒有 Alpha 色版時先加上;刪除 = 直接丟掉)、
//! `gimp_layer_set_apply_mask`(停用遮罩)、`gimp_layer_set_show_mask`(顯示遮罩本身)、`gimp_layer_set_edit_mask`;
//! 合成時圖層的 Alpha 乘上遮罩(`gimp_layer_get_mask` 在 `gimp_drawable_get_buffer` 之後的 apply-mask 運算)。
//!
//! 未對齊:
//! - 遮罩一律存 8 位元,16 位元與浮點文件也一樣(精度比 GIMP 低);
//! - 「Add Layer Mask」沒有「反相」選項,也沒有 Grayscale copy / Channel 兩種初始內容;
//! - 沒有筆刷畫在遮罩上;編輯遮罩只經「填滿 / 清除」(填入顏色的亮度,受選取限制);
//! - 變形、翻轉、旋轉、縮放圖層、合併、拼合還不會處理帶遮罩的圖層,會被拒絕(先套用或刪除遮罩)。

use std::collections::HashMap;

use gimp_engine::command::MaskInit;
use gimp_engine::{EngineError, Rect, Result, TileCoord};

use crate::selection::Selection;
use crate::state::{Layer, LayerMask, TileData, STORE_TILE};

const T: usize = (STORE_TILE * STORE_TILE) as usize;

fn full_tile(v: u8) -> TileData {
    TileData::from(vec![v; T])
}

fn alpha_of(px: &[u8]) -> u8 {
    match px.len() {
        4 => px[3],
        8 => (u16::from_le_bytes([px[6], px[7]]) as u32 * 255 / 65535) as u8,
        _ => (f32::from_le_bytes([px[12], px[13], px[14], px[15]]).clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
    }
}

/// 新遮罩;`selection` 是文件目前的選取(沒有選取 = 全 0,與 GIMP 相同)。
pub fn create(layer: &Layer, init: MaskInit, selection: Option<&Selection>) -> LayerMask {
    let mut tiles: HashMap<TileCoord, TileData> = HashMap::new();
    let local = layer.local_rect();
    match init {
        MaskInit::White => {
            for c in Layer::coords_in(local) {
                tiles.insert(c, full_tile(255));
            }
        }
        MaskInit::Black => {}
        MaskInit::FromSelection => {
            for c in Layer::coords_in(local) {
                let tr = Layer::tile_rect(c);
                let part = crate::apply::intersect(tr, local);
                let mut tile = vec![0u8; T];
                if let Some(s) = selection {
                    let mut row = vec![0u8; part.w as usize];
                    for y in part.y..part.y + part.h as i32 {
                        s.fill_mask(Rect::new(part.x + layer.offset.x, y + layer.offset.y, part.w, 1), &mut row);
                        let at = ((y - tr.y) as usize) * STORE_TILE as usize + (part.x - tr.x) as usize;
                        tile[at..at + row.len()].copy_from_slice(&row);
                    }
                }
                if tile.iter().any(|&v| v != 0) {
                    tiles.insert(c, TileData::from(tile));
                }
            }
        }
        MaskInit::FromLayerAlpha => {
            let bpp = layer.bpp;
            for c in Layer::coords_in(local) {
                let part = crate::apply::intersect(Layer::tile_rect(c), local);
                let tr = Layer::tile_rect(c);
                let tile = if layer.has_alpha {
                    let Some(src) = layer.tiles.get(&c) else { continue };
                    let mut tile = vec![0u8; T];
                    for y in part.y..part.y + part.h as i32 {
                        for x in part.x..part.x + part.w as i32 {
                            let i = ((y - tr.y) as usize * STORE_TILE as usize + (x - tr.x) as usize) * bpp;
                            tile[i / bpp] = alpha_of(&src[i..i + bpp]);
                        }
                    }
                    tile
                } else {
                    // 沒有 Alpha 色版 = 整層不透明。
                    let mut tile = vec![0u8; T];
                    for y in part.y..part.y + part.h as i32 {
                        let at = (y - tr.y) as usize * STORE_TILE as usize + (part.x - tr.x) as usize;
                        tile[at..at + part.w as usize].fill(255);
                    }
                    tile
                };
                if tile.iter().any(|&v| v != 0) {
                    tiles.insert(c, TileData::from(tile));
                }
            }
        }
    }
    LayerMask { tiles, show: false, apply: true, edit: true }
}

/// 遮罩乘進圖層的 Alpha 色版(沒有 Alpha 色版時先加上;完全被遮掉的像素清成 0)。呼叫端之後丟掉遮罩。
pub fn apply_to_alpha(layer: &mut Layer) {
    let Some(mask) = layer.mask.take() else { return };
    layer.has_alpha = true;
    let bpp = layer.bpp;
    let coords: Vec<TileCoord> = Layer::coords_in(layer.local_rect()).collect();
    for c in coords {
        let Some(src) = layer.tiles.get(&c).cloned() else { continue };
        let mut out = src.to_vec();
        match mask.tiles.get(&c) {
            None => out.fill(0),
            Some(m) => {
                for (px, &v) in out.chunks_exact_mut(bpp).zip(m.iter()) {
                    scale_alpha(px, v);
                }
            }
        }
        if out.iter().all(|&b| b == 0) {
            layer.tiles.remove(&c);
        } else {
            layer.tiles.insert(c, TileData::from(out));
        }
    }
}

/// 像素的 Alpha 乘上 `m / 255`(四捨五入);Alpha 成 0 時整個像素清成 0。
pub fn scale_alpha(px: &mut [u8], m: u8) {
    match px.len() {
        4 => px[3] = ((px[3] as u32 * m as u32 + 127) / 255) as u8,
        8 => {
            let a = u16::from_le_bytes([px[6], px[7]]) as u32;
            px[6..8].copy_from_slice(&(((a * m as u32 + 127) / 255) as u16).to_le_bytes());
        }
        _ => {
            let a = f32::from_le_bytes([px[12], px[13], px[14], px[15]]) * m as f32 / 255.0;
            px[12..16].copy_from_slice(&a.to_le_bytes());
        }
    }
    let zero = match px.len() {
        4 => px[3] == 0,
        8 => px[6] == 0 && px[7] == 0,
        _ => f32::from_le_bytes([px[12], px[13], px[14], px[15]]) <= 0.0,
    };
    if zero {
        px.fill(0);
    }
}

/// 合成用的分塊:`show` 時是遮罩的灰階(不透明),否則是 Alpha 乘過遮罩的圖層分塊;完全透明的分塊回 `None`。
/// 停用的遮罩(`apply == false`)不影響圖層,除非 `show`。
pub fn composite_tile(layer: &Layer, mask: &LayerMask, coord: TileCoord, tile: Option<&[u8]>) -> Option<Vec<u8>> {
    let bpp = layer.bpp;
    let m = mask.tiles.get(&coord);
    if mask.show {
        let m = m.map_or_else(|| vec![0u8; T], |m| m.to_vec());
        let mut out = vec![0u8; T * bpp];
        for (px, &v) in out.chunks_exact_mut(bpp).zip(&m) {
            match bpp {
                4 => px.copy_from_slice(&[v, v, v, 255]),
                8 => {
                    let w = (v as u16 * 257).to_le_bytes();
                    for i in 0..3 {
                        px[i * 2..i * 2 + 2].copy_from_slice(&w);
                    }
                    px[6..8].copy_from_slice(&65535u16.to_le_bytes());
                }
                _ => {
                    let f = (v as f32 / 255.0).to_le_bytes();
                    for i in 0..3 {
                        px[i * 4..i * 4 + 4].copy_from_slice(&f);
                    }
                    px[12..16].copy_from_slice(&1.0f32.to_le_bytes());
                }
            }
        }
        return Some(out);
    }
    let tile = tile?;
    if !mask.apply {
        return Some(tile.to_vec());
    }
    let m = m?;
    let mut out = tile.to_vec();
    for (px, &v) in out.chunks_exact_mut(bpp).zip(m.iter()) {
        if v != 255 {
            scale_alpha(px, v);
        }
    }
    Some(out)
}

/// 把選取範圍內的遮罩值設成 `value`(沒有選取時整個遮罩);回傳改變的文件範圍。
pub fn fill(layer: &mut Layer, value: u8, selection: Option<&Selection>) -> Result<Rect> {
    let local = layer.local_rect();
    let offset = layer.offset;
    let mask = layer.mask.as_mut().ok_or_else(|| EngineError::NotAllowed("the layer has no mask".into()))?;
    for c in Layer::coords_in(local) {
        let tr = Layer::tile_rect(c);
        let part = crate::apply::intersect(tr, local);
        let mut tile = mask.tiles.get(&c).map_or_else(|| vec![0u8; T], |t| t.to_vec());
        let mut row = vec![255u8; part.w as usize];
        for y in part.y..part.y + part.h as i32 {
            if let Some(s) = selection {
                s.fill_mask(Rect::new(part.x + offset.x, y + offset.y, part.w, 1), &mut row);
            }
            let at = (y - tr.y) as usize * STORE_TILE as usize + (part.x - tr.x) as usize;
            for (d, &w) in tile[at..at + row.len()].iter_mut().zip(&row) {
                *d = ((*d as u32 * (255 - w as u32) + value as u32 * w as u32 + 127) / 255) as u8;
            }
        }
        if tile.iter().all(|&v| v == 0) {
            mask.tiles.remove(&c);
        } else {
            mask.tiles.insert(c, TileData::from(tile));
        }
    }
    Ok(layer.doc_rect())
}

/// 遮罩值作為選取(圖層可有位移,超出圖層的部分為 0)。
pub fn to_selection(size: gimp_engine::Size, layer: &Layer) -> Result<Option<Selection>> {
    let mask = layer.mask.as_ref().ok_or_else(|| EngineError::NotAllowed("the layer has no mask".into()))?;
    let t = STORE_TILE as i32;
    Ok(Selection::from_fn(size, layer.doc_rect(), |x, y| {
        let (lx, ly) = (x - layer.offset.x, y - layer.offset.y);
        mask.tiles.get(&TileCoord { tx: lx.div_euclid(t), ty: ly.div_euclid(t) }).map_or(0, |m| m[(ly.rem_euclid(t) * t + lx.rem_euclid(t)) as usize])
    }))
}

/// 圖層遮罩的像素(`GRAY8`,與圖層同大),沒有遮罩為 `None`。
pub fn pixels(layer: &Layer) -> Option<gimp_engine::extension::PixelBuffer> {
    let mask = layer.mask.as_ref()?;
    let (w, h) = (layer.size.w as usize, layer.size.h as usize);
    let mut data = vec![0u8; w * h];
    let t = STORE_TILE as usize;
    for (c, tile) in &mask.tiles {
        let (x0, y0) = (c.tx as usize * t, c.ty as usize * t);
        for y in y0..(y0 + t).min(h) {
            let n = (x0 + t).min(w).saturating_sub(x0);
            data[y * w + x0..y * w + x0 + n].copy_from_slice(&tile[(y - y0) * t..(y - y0) * t + n]);
        }
    }
    Some(gimp_engine::extension::PixelBuffer { size: layer.size, format: gimp_engine::PixelFormat::GRAY8, data })
}

/// 載入的遮罩(`GRAY8`)變成圖層遮罩;`state` = (顯示, 編輯, 有作用)。
pub fn from_pixels(buf: &gimp_engine::extension::PixelBuffer, state: (bool, bool, bool)) -> LayerMask {
    let (w, h) = (buf.size.w as usize, buf.size.h as usize);
    let t = STORE_TILE as usize;
    let mut tiles = HashMap::new();
    for ty in 0..h.div_ceil(t) {
        for tx in 0..w.div_ceil(t) {
            let mut tile = vec![0u8; T];
            for y in ty * t..((ty + 1) * t).min(h) {
                let n = ((tx + 1) * t).min(w) - tx * t;
                tile[(y - ty * t) * t..(y - ty * t) * t + n].copy_from_slice(&buf.data[y * w + tx * t..y * w + tx * t + n]);
            }
            if tile.iter().any(|&v| v != 0) {
                tiles.insert(TileCoord { tx: tx as i32, ty: ty as i32 }, TileData::from(tile));
            }
        }
    }
    LayerMask { tiles, show: state.0, edit: state.1, apply: state.2 }
}
