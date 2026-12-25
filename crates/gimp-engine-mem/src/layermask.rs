//! 圖層遮罩:每個圖層最多一個灰階遮罩(8 位元,稀疏 256px 分塊,沒配置的分塊 = 0 = 完全透明)。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimplayer.c` 的 `gimp_layer_create_mask`(白、黑、選取、Alpha 四種初始內容)、
//! `gimp_layer_apply_mask`(套用 = 遮罩乘進 Alpha 色版,沒有 Alpha 色版時先加上;刪除 = 直接丟掉)、
//! `gimp_layer_set_apply_mask`(停用遮罩)、`gimp_layer_set_show_mask`(顯示遮罩本身)、`gimp_layer_set_edit_mask`;
//! 合成時圖層的 Alpha 乘上遮罩(`gimp_layer_get_mask` 在 `gimp_drawable_get_buffer` 之後的 apply-mask 運算)。
//!
//! 未對齊:
//! - 遮罩一律存 8 位元,16 位元與浮點文件也一樣(精度比 GIMP 低;XCF 存成文件精度的 Y,與 GIMP 實際檔案的對照只讀過原始碼);
//! - 「Add Layer Mask」沒有「反相」選項,也沒有 Grayscale copy / Channel 兩種初始內容;
//! - 編輯目標是遮罩時,筆刷、橡皮擦、填色、漸層與描線畫在灰階替身上(見 `apply.rs`),顏色取 Rec. 709 亮度;
//! - 變形、翻轉、旋轉、縮放圖層、裁切會讓遮罩跟著動(見 `both`);合併與拼合把遮罩併進結果(停用的遮罩不算)。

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

/// 遮罩在圖層範圍內反相。
pub fn invert(mask: &mut LayerMask, layer: Rect) {
    for c in Layer::coords_in(layer) {
        let tr = Layer::tile_rect(c);
        let part = crate::apply::intersect(tr, layer);
        let mut tile = mask.tiles.get(&c).map_or_else(|| vec![0u8; T], |t| t.to_vec());
        for y in part.y..part.y + part.h as i32 {
            let at = (y - tr.y) as usize * STORE_TILE as usize + (part.x - tr.x) as usize;
            tile[at..at + part.w as usize].iter_mut().for_each(|v| *v = 255 - *v);
        }
        mask.tiles.insert(c, TileData::from(tile));
    }
}

/// *Transfer layer's alpha channel* 的後半:圖層的 Alpha 全部設成不透明(顏色不動,沒有分塊的地方成為不透明黑)。
pub fn clear_alpha(layer: &mut Layer) {
    if !layer.has_alpha {
        return;
    }
    let bpp = layer.bpp;
    let opaque: Vec<u8> = match bpp {
        16 => 1.0f32.to_le_bytes().to_vec(),
        8 => vec![255, 255],
        _ => vec![255],
    };
    let local = layer.local_rect();
    for c in Layer::coords_in(local) {
        let tr = Layer::tile_rect(c);
        let part = crate::apply::intersect(tr, local);
        let tile = layer.tile_for_write(c);
        for y in part.y..part.y + part.h as i32 {
            for x in part.x..part.x + part.w as i32 {
                let end = ((y - tr.y) as usize * STORE_TILE as usize + (x - tr.x) as usize + 1) * bpp;
                tile[end - opaque.len()..end].copy_from_slice(&opaque);
            }
        }
    }
    layer.generation = crate::state::next_gen();
}

/// 新遮罩;`selection` 是文件目前的選取(`Channel` 時是那個通道的內容)(沒有選取 = 全 0,與 GIMP 相同)。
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
        MaskInit::FromSelection | MaskInit::Channel(_) => {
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
        MaskInit::GrayCopy => {
            // `gimp_layer_create_mask` 的 `GIMP_ADD_MASK_COPY`:轉灰階;有 Alpha 時在線性光下壓平到透明上(乘上 Alpha)。
            let bpp = layer.bpp;
            for c in Layer::coords_in(local) {
                let Some(src) = layer.tiles.get(&c) else { continue };
                let tr = Layer::tile_rect(c);
                let part = crate::apply::intersect(tr, local);
                let mut tile = vec![0u8; T];
                for y in part.y..part.y + part.h as i32 {
                    for x in part.x..part.x + part.w as i32 {
                        let at = (y - tr.y) as usize * STORE_TILE as usize + (x - tr.x) as usize;
                        let p = crate::px8(&src[at * bpp..(at + 1) * bpp], layer.raw).map(|v| v as f32 / 255.0);
                        let gray = crate::apply::gray_of(gimp_engine::Rgba { r: p[0], g: p[1], b: p[2], a: 1.0 }).r;
                        let v = if layer.has_alpha { crate::fcomp::encode(crate::fcomp::decode(gray) * p[3]) } else { gray };
                        tile[at] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    }
                }
                if tile.iter().any(|&v| v != 0) {
                    tiles.insert(c, TileData::from(tile));
                }
            }
        }
        MaskInit::FromLayerAlpha | MaskInit::AlphaTransfer => {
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
    LayerMask { tiles, show: false, apply: true, edit: true, clip: None }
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

/// 浮動圖層被選取裁切時的遮罩(見 `LayerMask::clip`)。
pub fn clip_to(selection: &std::sync::Arc<Selection>, offset: gimp_engine::Point, size: gimp_engine::Size) -> LayerMask {
    let mut data = vec![0u8; (size.w * size.h) as usize];
    selection.fill_mask(gimp_engine::Rect::new(offset.x, offset.y, size.w, size.h), &mut data);
    let mut m = from_pixels(&gimp_engine::extension::PixelBuffer { size, format: gimp_engine::PixelFormat::GRAY8, data }, (false, false, true));
    m.clip = Some((selection.clone(), offset));
    m
}

/// 浮動圖層移動過就重算裁切遮罩。
pub fn reclip(state: &mut crate::state::State) {
    for l in state.layers.iter_mut().filter(|l| l.floating_of.is_some()) {
        if let Some((sel, at)) = l.mask.as_ref().and_then(|m| m.clip.clone()) {
            if at != l.offset {
                l.mask = Some(clip_to(&sel, l.offset, l.size));
                l.generation = crate::state::next_gen();
            }
        }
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
    LayerMask { tiles, show: state.0, edit: state.1, apply: state.2, clip: None }
}

/// 幾何運算(翻轉、旋轉、縮放、變形、裁切)要讓遮罩跟著圖層:把遮罩當成一個 RGBA8 圖層(R = G = B = 遮罩值,
/// 圖層範圍內不透明),對它做同樣的運算,再換回遮罩。`f(圖層, 是否為遮罩)` 會先後對真正的圖層與遮罩各呼叫一次,
/// 回傳圖層那一次的結果。
/// 未對齊:重採樣(變形)時遮罩依 RGBA8 圖層的規則內插(不在線性光下),超出來源的邊緣值維持內側的值,
/// 邊緣的透明度由圖層自己的 Alpha 負責。
pub fn both<R>(layer: &mut Layer, f: impl Fn(&mut Layer, bool) -> Result<R>) -> Result<R> {
    let mut stand_in = as_layer(layer);
    // 濾鏡遮罩走同一條路:各自當成一個暫時的遮罩圖層。
    let effect_masks: Vec<(usize, Layer)> = layer
        .effects
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let mut alone = Layer::new(layer.id, "mask".into(), layer.size);
            (alone.offset, alone.mask) = (layer.offset, Some(from_pixels(e.mask.as_deref()?, (false, false, true))));
            as_layer(&alone).map(|ml| (i, ml))
        })
        .collect();
    let r = f(layer, false)?;
    for (i, mut ml) in effect_masks {
        f(&mut ml, true)?;
        let mut alone = Layer::new(ml.id, "mask".into(), ml.size);
        alone.mask = Some(mask_of(&ml, (false, false, true)));
        if let (Some(e), Some(buffer)) = (layer.effects.get_mut(i), pixels(&alone)) {
            e.mask = Some(std::sync::Arc::new(buffer));
        }
    }
    if let Some(ml) = stand_in.as_mut() {
        f(ml, true)?;
        let (show, edit, apply) = layer.mask.as_ref().map_or((false, true, true), |m| (m.show, m.edit, m.apply));
        layer.mask = Some(mask_of(ml, (show, edit, apply)));
    }
    Ok(r)
}

/// 遮罩替身圖層換回遮罩(取紅色分量)。
fn mask_of(ml: &Layer, (show, edit, apply): (bool, bool, bool)) -> LayerMask {
    let tiles = ml
        .tiles
        .iter()
        .filter_map(|(c, t)| {
            let v: Vec<u8> = t.chunks_exact(4).map(|p| p[0]).collect();
            v.iter().any(|&b| b != 0).then(|| (*c, TileData::from(v)))
        })
        .collect();
    LayerMask { tiles, show, edit, apply, clip: None }
}

fn as_layer(layer: &Layer) -> Option<Layer> {
    let mask = layer.mask.as_ref()?;
    let mut ml = Layer::new(layer.id, "mask".into(), layer.size);
    ml.offset = layer.offset;
    let (w, h) = (layer.size.w as i32, layer.size.h as i32);
    let t = STORE_TILE as i32;
    for c in Layer::coords_in(layer.local_rect()) {
        let mut tile = vec![0u8; T * 4];
        let m = mask.tiles.get(&c);
        for y in 0..t.min(h - c.ty * t) {
            for x in 0..t.min(w - c.tx * t) {
                let i = (y * t + x) as usize;
                let v = m.map_or(0, |m| m[i]);
                tile[i * 4..i * 4 + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        ml.tiles.insert(c, TileData::from(tile));
    }
    Some(ml)
}

/// 筆劃用的替身圖層(遮罩當成 RGBA8 圖層,見 `both`)。
pub fn stand_in(layer: &Layer) -> Option<Layer> {
    as_layer(layer)
}

/// 顏色在遮罩上的值:亮度(Rec. 709,對儲存值)× Alpha,存成 RGBA8 的 [v, v, v, 255 × Alpha]。
/// 筆劃的顏色 Alpha 留在 Alpha 位置,印章會依它把遮罩值混向 v。
pub fn gray_u8(c: gimp_engine::Rgba) -> [u8; 4] {
    let v = ((0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    [v, v, v, (c.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8]
}

/// 把替身圖層在 `area`(圖層座標)內的分塊寫回遮罩。
pub fn sync_tiles(layer: &mut Layer, stand_in: &Layer, area: Rect) {
    let Some(mask) = layer.mask.as_mut() else { return };
    for c in Layer::coords_in(area) {
        let v: Option<Vec<u8>> = stand_in.tiles.get(&c).map(|t| t.chunks_exact(4).map(|p| p[0]).collect());
        match v {
            Some(v) if v.iter().any(|&b| b != 0) => {
                mask.tiles.insert(c, TileData::from(v));
            }
            _ => {
                mask.tiles.remove(&c);
            }
        }
    }
    layer.generation = crate::state::next_gen();
}
