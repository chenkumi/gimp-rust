//! 圖層遮罩:每個圖層最多一個灰階遮罩(文件精度:u8 / u16 / f32,稀疏 256px 分塊,沒配置的分塊 = 0 = 完全透明)。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimplayer.c` 的 `gimp_layer_create_mask`(白、黑、選取、Alpha 四種初始內容)、
//! `gimp_layer_apply_mask`(套用 = 遮罩乘進 Alpha 色版,沒有 Alpha 色版時先加上;刪除 = 直接丟掉)、
//! `gimp_layer_set_apply_mask`(停用遮罩)、`gimp_layer_set_show_mask`(顯示遮罩本身)、`gimp_layer_set_edit_mask`;
//! 合成時圖層的 Alpha 乘上遮罩(`gimp_layer_get_mask` 在 `gimp_drawable_get_buffer` 之後的 apply-mask 運算)。
//!
//! 未對齊:
//! - 遮罩依文件精度儲存;選取、通道、濾鏡遮罩仍是 8 位元,由它們建立的遮罩只有 8 位元的值。筆劃與 Warp 畫到的像素也是 8 位元。
//! - 「Add Layer Mask」沒有「反相」選項,也沒有 Grayscale copy / Channel 兩種初始內容;
//! - 編輯目標是遮罩時,筆刷、橡皮擦、填色、漸層與描線畫在灰階替身上(見 `apply.rs`),顏色取 Rec. 709 亮度;
//! - 變形、翻轉、旋轉、縮放圖層、裁切會讓遮罩跟著動(見 `both`);合併與拼合把遮罩併進結果(停用的遮罩不算)。

use gimp_engine::Precision;
use std::collections::HashMap;

use gimp_engine::command::MaskInit;
use gimp_engine::{EngineError, PathId, PathStroke, Rect, Result, TileCoord};

use crate::selection::Selection;
use crate::state::{Layer, LayerMask, TileData, STORE_TILE};

const T: usize = (STORE_TILE * STORE_TILE) as usize;

/// 遮罩一個樣本的位元組數:跟著圖層的儲存精度(1 = u8、2 = 小端 u16、4 = 小端 f32)。文件精度建立後不會改變。
pub fn bytes(layer: &Layer) -> usize {
    layer.bpp / 4
}

/// 分塊第 `i` 個樣本(0..1);樣本大小由分塊長度得知。
pub fn get(tile: &[u8], i: usize) -> f32 {
    match tile.len() / T {
        1 => tile[i] as f32 / 255.0,
        2 => u16::from_le_bytes([tile[i * 2], tile[i * 2 + 1]]) as f32 / 65535.0,
        _ => f32::from_le_bytes([tile[i * 4], tile[i * 4 + 1], tile[i * 4 + 2], tile[i * 4 + 3]]),
    }
}

fn put(tile: &mut [u8], i: usize, v: f32) {
    let v = v.clamp(0.0, 1.0);
    match tile.len() / T {
        1 => tile[i] = (v * 255.0 + 0.5) as u8,
        2 => tile[i * 2..i * 2 + 2].copy_from_slice(&((v * 65535.0 + 0.5) as u16).to_le_bytes()),
        _ => tile[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes()),
    }
}

/// 樣本量化成 8 位元。
pub fn get8(tile: &[u8], i: usize) -> u8 {
    if tile.len() == T { tile[i] } else { (get(tile, i).clamp(0.0, 1.0) * 255.0 + 0.5) as u8 }
}

fn full_tile(bytes: usize) -> TileData {
    let mut tile = vec![0u8; T * bytes];
    (0..T).for_each(|i| put(&mut tile, i, 1.0));
    TileData::from(tile)
}

fn any_set(tile: &[u8]) -> bool {
    tile.iter().any(|&v| v != 0)
}

/// 任一精度的灰階緩衝區(`GRAY8` / 16 位元 / 浮點)量化成 `GRAY8`。
pub fn gray8(buf: &gimp_engine::extension::PixelBuffer) -> Vec<u8> {
    match buf.format.precision {
        Precision::U8 => buf.data.clone(),
        Precision::U16 => buf.data.chunks_exact(2).map(|p| ((u16::from_le_bytes([p[0], p[1]]) as u32 * 255 + 32767) / 65535) as u8).collect(),
        _ => buf.data.chunks_exact(4).map(|p| (f32::from_le_bytes([p[0], p[1], p[2], p[3]]).clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect(),
    }
}

/// 遮罩緩衝區的格式。
pub fn gray_format(bytes: usize) -> gimp_engine::PixelFormat {
    let precision = match bytes {
        1 => Precision::U8,
        2 => Precision::U16,
        _ => Precision::F32,
    };
    gimp_engine::PixelFormat { precision, ..gimp_engine::PixelFormat::GRAY8 }
}

/// 圖層儲存像素的四個分量(0..1),RGB 是編碼值(同 `px8`,但保留精度)。
fn encoded(p: &[u8], raw: bool) -> [f32; 4] {
    let v16 = |c: usize| u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]) as f32 / 65535.0;
    let v32 = |c: usize| f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]]);
    match p.len() {
        4 => crate::px8(p, raw).map(|v| v as f32 / 255.0),
        8 if raw => [v16(0), v16(1), v16(2), v16(3)],
        8 => [crate::fcomp::encode(v16(0)), crate::fcomp::encode(v16(1)), crate::fcomp::encode(v16(2)), v16(3)],
        _ => [crate::fcomp::encode(v32(0)), crate::fcomp::encode(v32(1)), crate::fcomp::encode(v32(2)), v32(3)],
    }
}

pub fn invert(mask: &mut LayerMask, layer: Rect, bytes: usize) {
    for c in Layer::coords_in(layer) {
        let tr = Layer::tile_rect(c);
        let part = crate::apply::intersect(tr, layer);
        let mut tile = mask.tiles.get(&c).map_or_else(|| vec![0u8; T * bytes], |t| t.to_vec());
        for y in part.y..part.y + part.h as i32 {
            let at = (y - tr.y) as usize * STORE_TILE as usize + (part.x - tr.x) as usize;
            for i in at..at + part.w as usize {
                let v = get(&tile, i);
                put(&mut tile, i, 1.0 - v);
            }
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
    let n = bytes(layer);
    match init {
        MaskInit::White => {
            for c in Layer::coords_in(local) {
                tiles.insert(c, full_tile(n));
            }
        }
        MaskInit::Black => {}
        MaskInit::FromSelection | MaskInit::Channel(_) => {
            for c in Layer::coords_in(local) {
                let tr = Layer::tile_rect(c);
                let part = crate::apply::intersect(tr, local);
                let mut tile = vec![0u8; T * n];
                if let Some(s) = selection {
                    let mut row = vec![0u8; part.w as usize];
                    for y in part.y..part.y + part.h as i32 {
                        s.fill_mask(Rect::new(part.x + layer.offset.x, y + layer.offset.y, part.w, 1), &mut row);
                        let at = ((y - tr.y) as usize) * STORE_TILE as usize + (part.x - tr.x) as usize;
                        row.iter().enumerate().for_each(|(i, &v)| put(&mut tile, at + i, v as f32 / 255.0));
                    }
                }
                if any_set(&tile) {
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
                let mut tile = vec![0u8; T * n];
                for y in part.y..part.y + part.h as i32 {
                    for x in part.x..part.x + part.w as i32 {
                        let at = (y - tr.y) as usize * STORE_TILE as usize + (x - tr.x) as usize;
                        let p = encoded(&src[at * bpp..(at + 1) * bpp], layer.raw);
                        let gray = crate::apply::gray_of(gimp_engine::Rgba { r: p[0], g: p[1], b: p[2], a: 1.0 }).r;
                        let v = if layer.has_alpha { crate::fcomp::encode(crate::fcomp::decode(gray) * p[3]) } else { gray };
                        put(&mut tile, at, v);
                    }
                }
                if any_set(&tile) {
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
                    let mut tile = vec![0u8; T * n];
                    for y in part.y..part.y + part.h as i32 {
                        for x in part.x..part.x + part.w as i32 {
                            let i = ((y - tr.y) as usize * STORE_TILE as usize + (x - tr.x) as usize) * bpp;
                            tile[i / bpp * n..(i / bpp + 1) * n].copy_from_slice(&src[i + bpp - n..i + bpp]);
                        }
                    }
                    tile
                } else {
                    // 沒有 Alpha 色版 = 整層不透明。
                    let mut tile = vec![0u8; T * n];
                    for y in part.y..part.y + part.h as i32 {
                        let at = (y - tr.y) as usize * STORE_TILE as usize + (part.x - tr.x) as usize;
                        (at..at + part.w as usize).for_each(|i| put(&mut tile, i, 1.0));
                    }
                    tile
                };
                if any_set(&tile) {
                    tiles.insert(c, TileData::from(tile));
                }
            }
        }
    }
    LayerMask { tiles, show: false, apply: true, edit: true, clip: None, vector: None }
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
                for (i, px) in out.chunks_exact_mut(bpp).enumerate() {
                    scale_alpha(px, m, i);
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

/// 像素的 Alpha 乘上遮罩第 `i` 個樣本(整數精度四捨五入);Alpha 成 0 時整個像素清成 0。
pub fn scale_alpha(px: &mut [u8], mask: &[u8], i: usize) {
    match px.len() {
        4 => px[3] = ((px[3] as u32 * get8(mask, i) as u32 + 127) / 255) as u8,
        8 => {
            let a = u16::from_le_bytes([px[6], px[7]]) as u64;
            let m = (get(mask, i) * 65535.0 + 0.5) as u64;
            px[6..8].copy_from_slice(&(((a * m + 32767) / 65535) as u16).to_le_bytes());
        }
        _ => {
            let a = f32::from_le_bytes([px[12], px[13], px[14], px[15]]) * get(mask, i);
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
pub fn clip_to(selection: &std::sync::Arc<Selection>, offset: gimp_engine::Point, size: gimp_engine::Size, bytes: usize) -> LayerMask {
    let mut data = vec![0u8; (size.w * size.h) as usize];
    selection.fill_mask(gimp_engine::Rect::new(offset.x, offset.y, size.w, size.h), &mut data);
    let mut m = from_pixels(&gimp_engine::extension::PixelBuffer { size, format: gimp_engine::PixelFormat::GRAY8, data }, (false, false, true), bytes);
    m.clip = Some((selection.clone(), offset));
    m
}

/// 浮動圖層移動過就重算裁切遮罩。
pub fn reclip(state: &mut crate::state::State) {
    for l in state.layers.iter_mut().filter(|l| l.floating_of.is_some()) {
        if let Some((sel, at)) = l.mask.as_ref().and_then(|m| m.clip.clone())
            && at != l.offset {
                l.mask = Some(clip_to(&sel, l.offset, l.size, bytes(l)));
                l.generation = crate::state::next_gen();
            }
    }
}

/// 向量遮罩(本專案自己的功能,GIMP 的遮罩不會跟著路徑):遮罩是路徑圍成的區域羽化後在圖層目前位置的取樣。
#[derive(Clone)]
pub struct VectorLink {
    pub path: PathId,
    pub feather: f32,
    /// 算出目前遮罩時的條件;路徑或圖層範圍改變就重算。
    strokes: Vec<PathStroke>,
    at: (gimp_engine::Point, gimp_engine::Size),
    /// 算出的分塊;遮罩被別處改過(作畫、反相)時指標會不同,解除連結。
    tiles: HashMap<TileCoord, TileData>,
}

impl VectorLink {
    /// 記下遮罩 `mask` 是在 `layer` 目前位置由 `strokes` 算出的。
    pub fn new(layer: &Layer, mask: &LayerMask, path: PathId, feather: f32, strokes: Vec<PathStroke>) -> Self {
        Self { path, feather, strokes, at: (layer.offset, layer.size), tiles: mask.tiles.clone() }
    }
}

/// 由路徑算出向量遮罩。路徑沒有圍出任何區域時回 `None`。
pub fn from_path(canvas: gimp_engine::Size, layer: &Layer, path: PathId, feather: f32, strokes: &[PathStroke]) -> Option<LayerMask> {
    let region = crate::path::to_selection(canvas, strokes)?;
    let region = if feather > 0.0 { region.feather(feather)? } else { region };
    let mut mask = create(layer, MaskInit::FromSelection, Some(&region));
    mask.edit = false;
    mask.vector = Some(VectorLink::new(layer, &mask, path, feather, strokes.to_vec()));
    Some(mask)
}

/// 路徑或圖層範圍變了的向量遮罩重算;路徑被刪除或遮罩像素被改過就解除連結。回傳需要重畫的範圍。
pub fn sync_vector(state: &mut crate::state::State) -> Vec<Rect> {
    let (canvas, paths) = (state.size, &state.paths);
    let mut dirty = Vec::new();
    for l in state.layers.iter_mut() {
        let Some((mask, link)) = l.mask.as_ref().and_then(|m| m.vector.as_ref().map(|v| (m, v))) else { continue };
        let Some(path) = paths.iter().find(|p| p.id == link.path) else {
            l.mask.as_mut().expect("checked above").vector = None;
            continue;
        };
        if link.strokes == path.strokes && link.at == (l.offset, l.size) {
            let same = mask.tiles.len() == link.tiles.len() && mask.tiles.iter().all(|(c, t)| link.tiles.get(c).is_some_and(|o| std::sync::Arc::ptr_eq(o, t)));
            if !same {
                l.mask.as_mut().expect("checked above").vector = None;
            }
            continue;
        }
        let flags = (mask.show, mask.edit, mask.apply);
        // 路徑暫時圍不出區域時(編輯到一半)整個遮住,保留連結。
        let next = from_path(canvas, l, link.path, link.feather, &path.strokes).unwrap_or_else(|| {
            let mut empty = create(l, MaskInit::Black, None);
            empty.vector = Some(VectorLink::new(l, &empty, link.path, link.feather, path.strokes.clone()));
            empty
        });
        l.mask = Some(LayerMask { show: flags.0, edit: flags.1, apply: flags.2, ..next });
        l.generation = crate::state::next_gen();
        dirty.push(l.doc_rect());
    }
    dirty
}

/// 向量遮罩的連結存成圖層 parasite(本專案自己的,GIMP 保留但不解讀):`路徑序號 羽化值`。遮罩像素本身照一般遮罩存,
/// 所以 GIMP 開啟時看到同樣的結果。
pub const VECTOR_MASK_PARASITE: &str = "gimp-rust-vector-mask";

/// 存檔用:`extra` 加上每個向量遮罩的連結。
pub fn with_vector_links(state: &crate::state::State, mut extra: Vec<gimp_engine::extension::ExtraBlock>) -> Vec<gimp_engine::extension::ExtraBlock> {
    for l in &state.layers {
        // 智慧型物件的內嵌來源也在這裡寫成圖層的 parasite。
        if let Some(block) = l.link.as_ref().and_then(|k| crate::smart::save_block(k, k.modified(&l.tiles), &crate::layer_pixels(l).data)) {
            extra.push(gimp_engine::extension::ExtraBlock { key: format!("{}{}:{}", crate::xcf::LAYER_PARASITE_KEY, l.id.0, block.key), data: block.data });
        }
        if l.flags.mask_before_effects {
            // parasite 旗標:PERSISTENT。
            extra.push(gimp_engine::extension::ExtraBlock { key: format!("{}{}:{MASK_FIRST_PARASITE}", crate::xcf::LAYER_PARASITE_KEY, l.id.0), data: 1u32.to_be_bytes().to_vec() });
        }
        let Some(link) = l.mask.as_ref().and_then(|m| m.vector.as_ref()) else { continue };
        let Some(index) = state.paths.iter().position(|p| p.id == link.path) else { continue };
        // parasite 旗標:PERSISTENT。
        let data = [&1u32.to_be_bytes()[..], format!("{index} {}", link.feather).as_bytes()].concat();
        extra.push(gimp_engine::extension::ExtraBlock { key: format!("{}{}:{VECTOR_MASK_PARASITE}", crate::xcf::LAYER_PARASITE_KEY, l.id.0), data });
    }
    extra
}

/// 讀檔用:從圖層的保留資料取出連結(取出後不再原樣保留),接到剛載入的遮罩上。
pub fn take_vector_link(layer: &mut Layer, paths: &[gimp_engine::PathInfo], extra: &mut Vec<gimp_engine::extension::ExtraBlock>) {
    let Some(at) = extra.iter().position(|b| b.key == VECTOR_MASK_PARASITE) else { return };
    let block = extra.remove(at);
    let text = String::from_utf8_lossy(block.data.get(4..).unwrap_or_default()).into_owned();
    let mut parts = text.split_whitespace();
    let path = parts.next().and_then(|v| v.parse::<usize>().ok()).and_then(|i| paths.get(i));
    let feather = parts.next().and_then(|v| v.parse::<f32>().ok());
    let (Some(path), Some(feather)) = (path, feather) else { return };
    if let Some(mask) = &layer.mask {
        let link = VectorLink::new(layer, mask, path.id, feather, path.strokes.clone());
        layer.mask.as_mut().expect("checked above").vector = Some(link);
    }
}

/// 效果堆疊要依遮罩後的形狀算時,回傳目前的遮罩分塊。檢視遮罩(`show`)時照舊。
pub(crate) fn masking_effects(layer: &Layer) -> Option<&std::collections::HashMap<TileCoord, TileData>> {
    layer.mask.as_ref().filter(|m| layer.flags.mask_before_effects && m.apply && !m.show).map(|m| &m.tiles)
}

/// 把圖層遮罩併進像素、拿掉遮罩(效果堆疊的輸入)。
pub(crate) fn bake_mask(layer: &mut Layer) {
    let Some(mask) = layer.mask.take() else { return };
    let whole = full_tile(bytes(layer));
    let coords: Vec<TileCoord> = layer.tiles.keys().copied().collect();
    for c in coords {
        if mask.tiles.get(&c).is_some_and(|m| m[..] == whole[..]) {
            continue;
        }
        match composite_tile(layer, &mask, c, layer.tiles.get(&c).map(|t| &t[..])) {
            Some(t) => layer.tiles.insert(c, t.into()),
            None => layer.tiles.remove(&c),
        };
    }
}

const MASK_FIRST_PARASITE: &str = "gimp-rust-mask-before-effects";

/// 讀檔用:取出「遮罩先於效果」的記號。
pub(crate) fn take_mask_first(layer: &mut Layer, extra: &mut Vec<gimp_engine::extension::ExtraBlock>) {
    if let Some(at) = extra.iter().position(|b| b.key == MASK_FIRST_PARASITE) {
        extra.remove(at);
        layer.flags.mask_before_effects = true;
    }
}

/// 合成用的分塊:`show` 時是遮罩的灰階(不透明),否則是 Alpha 乘過遮罩的圖層分塊;完全透明的分塊回 `None`。
/// 停用的遮罩(`apply == false`)不影響圖層,除非 `show`。
pub fn composite_tile(layer: &Layer, mask: &LayerMask, coord: TileCoord, tile: Option<&[u8]>) -> Option<Vec<u8>> {
    let bpp = layer.bpp;
    let m = mask.tiles.get(&coord);
    if mask.show {
        let zero = vec![0u8; T * bytes(layer)];
        let m = m.map_or(&zero[..], |m| &m[..]);
        let mut out = vec![0u8; T * bpp];
        for (i, px) in out.chunks_exact_mut(bpp).enumerate() {
            match bpp {
                4 => {
                    let v = get8(m, i);
                    px.copy_from_slice(&[v, v, v, 255]);
                }
                8 => {
                    let w = ((get(m, i) * 65535.0 + 0.5) as u16).to_le_bytes();
                    for c in 0..3 {
                        px[c * 2..c * 2 + 2].copy_from_slice(&w);
                    }
                    px[6..8].copy_from_slice(&65535u16.to_le_bytes());
                }
                _ => {
                    let f = get(m, i).to_le_bytes();
                    for c in 0..3 {
                        px[c * 4..c * 4 + 4].copy_from_slice(&f);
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
    let one = full_tile(bytes(layer));
    if m[..] != one[..] {
        for (i, px) in out.chunks_exact_mut(bpp).enumerate() {
            scale_alpha(px, m, i);
        }
    }
    Some(out)
}

/// 把選取範圍內的遮罩值設成 `value`(沒有選取時整個遮罩);回傳改變的文件範圍。
pub fn fill(layer: &mut Layer, value: u8, selection: Option<&Selection>) -> Result<Rect> {
    let local = layer.local_rect();
    let offset = layer.offset;
    let n = bytes(layer);
    let mask = layer.mask.as_mut().ok_or_else(|| EngineError::NotAllowed("the layer has no mask".into()))?;
    for c in Layer::coords_in(local) {
        let tr = Layer::tile_rect(c);
        let part = crate::apply::intersect(tr, local);
        let mut tile = mask.tiles.get(&c).map_or_else(|| vec![0u8; T * n], |t| t.to_vec());
        let mut row = vec![255u8; part.w as usize];
        for y in part.y..part.y + part.h as i32 {
            if let Some(s) = selection {
                s.fill_mask(Rect::new(part.x + offset.x, y + offset.y, part.w, 1), &mut row);
            }
            let at = (y - tr.y) as usize * STORE_TILE as usize + (part.x - tr.x) as usize;
            for (i, &w) in row.iter().enumerate() {
                if n == 1 {
                    let d = &mut tile[at + i];
                    *d = ((*d as u32 * (255 - w as u32) + value as u32 * w as u32 + 127) / 255) as u8;
                } else {
                    let (d, w) = (get(&tile, at + i), w as f32 / 255.0);
                    put(&mut tile, at + i, d + (value as f32 / 255.0 - d) * w);
                }
            }
        }
        if !any_set(&tile) {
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
        mask.tiles.get(&TileCoord { tx: lx.div_euclid(t), ty: ly.div_euclid(t) }).map_or(0, |m| get8(m, (ly.rem_euclid(t) * t + lx.rem_euclid(t)) as usize))
    }))
}

/// 圖層遮罩的像素(灰階,文件精度;與圖層同大),沒有遮罩為 `None`。
pub fn pixels(layer: &Layer) -> Option<gimp_engine::extension::PixelBuffer> {
    let mask = layer.mask.as_ref()?;
    let (w, h, n) = (layer.size.w as usize, layer.size.h as usize, bytes(layer));
    let mut data = vec![0u8; w * h * n];
    let t = STORE_TILE as usize;
    for (c, tile) in &mask.tiles {
        let (x0, y0) = (c.tx as usize * t, c.ty as usize * t);
        for y in y0..(y0 + t).min(h) {
            let len = (x0 + t).min(w).saturating_sub(x0) * n;
            let (d, s) = ((y * w + x0) * n, (y - y0) * t * n);
            data[d..d + len].copy_from_slice(&tile[s..s + len]);
        }
    }
    Some(gimp_engine::extension::PixelBuffer { size: layer.size, format: gray_format(n), data })
}

/// 灰階緩衝區(任一精度)變成 `bytes` 位元組樣本的圖層遮罩;`state` = (顯示, 編輯, 有作用)。
pub fn from_pixels(buf: &gimp_engine::extension::PixelBuffer, state: (bool, bool, bool), bytes: usize) -> LayerMask {
    let (w, h) = (buf.size.w as usize, buf.size.h as usize);
    let t = STORE_TILE as usize;
    let from = match buf.format.precision {
        Precision::U8 => 1,
        Precision::U16 => 2,
        _ => 4,
    };
    let sample = |i: usize| match from {
        1 => buf.data[i] as f32 / 255.0,
        2 => u16::from_le_bytes([buf.data[i * 2], buf.data[i * 2 + 1]]) as f32 / 65535.0,
        _ => f32::from_le_bytes([buf.data[i * 4], buf.data[i * 4 + 1], buf.data[i * 4 + 2], buf.data[i * 4 + 3]]),
    };
    let mut tiles = HashMap::new();
    for ty in 0..h.div_ceil(t) {
        for tx in 0..w.div_ceil(t) {
            let mut tile = vec![0u8; T * bytes];
            for y in ty * t..((ty + 1) * t).min(h) {
                let len = ((tx + 1) * t).min(w) - tx * t;
                let (d, s) = ((y - ty * t) * t, y * w + tx * t);
                if from == bytes {
                    tile[d * bytes..(d + len) * bytes].copy_from_slice(&buf.data[s * bytes..(s + len) * bytes]);
                } else {
                    (0..len).for_each(|i| put(&mut tile, d + i, sample(s + i)));
                }
            }
            if any_set(&tile) {
                tiles.insert(TileCoord { tx: tx as i32, ty: ty as i32 }, TileData::from(tile));
            }
        }
    }
    LayerMask { tiles, show: state.0, edit: state.1, apply: state.2, clip: None, vector: None }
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
            // 濾鏡遮罩一律 8 位元,替身也是(`alone` 的 bpp 是 4)。
            (alone.offset, alone.mask) = (layer.offset, Some(from_pixels(e.mask.as_deref()?, (false, false, true), 1)));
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

/// 遮罩替身圖層換回遮罩(取紅色分量,精度跟著替身)。
fn mask_of(ml: &Layer, (show, edit, apply): (bool, bool, bool)) -> LayerMask {
    let tiles = ml.tiles.iter().map(|(c, t)| (*c, red(t))).filter(|(_, v)| any_set(v)).map(|(c, v)| (c, TileData::from(v))).collect();
    LayerMask { tiles, show, edit, apply, clip: None, vector: None }
}

fn red(tile: &[u8]) -> Vec<u8> {
    let bpp = tile.len() / T;
    tile.chunks_exact(bpp).flat_map(|p| p[..bpp / 4].to_vec()).collect()
}

fn as_layer(layer: &Layer) -> Option<Layer> {
    let mask = layer.mask.as_ref()?;
    let mut ml = Layer::new(layer.id, "mask".into(), layer.size);
    ml.offset = layer.offset;
    (ml.bpp, ml.raw) = (layer.bpp, layer.raw);
    let n = bytes(layer);
    let opaque = full_tile(n);
    let (w, h) = (layer.size.w as i32, layer.size.h as i32);
    let t = STORE_TILE as i32;
    for c in Layer::coords_in(layer.local_rect()) {
        let mut tile = vec![0u8; T * layer.bpp];
        let m = mask.tiles.get(&c);
        for y in 0..t.min(h - c.ty * t) {
            for x in 0..t.min(w - c.tx * t) {
                let i = (y * t + x) as usize;
                let px = &mut tile[i * 4 * n..(i + 1) * 4 * n];
                if let Some(m) = m {
                    for c in 0..3 {
                        px[c * n..(c + 1) * n].copy_from_slice(&m[i * n..(i + 1) * n]);
                    }
                }
                px[3 * n..].copy_from_slice(&opaque[i * n..(i + 1) * n]);
            }
        }
        ml.tiles.insert(c, TileData::from(tile));
    }
    Some(ml)
}

/// 文件精度的遮罩替身(填色、漸層等直接在上面運算)。
pub fn stand_in_native(layer: &Layer) -> Option<Layer> {
    as_layer(layer)
}

/// 筆劃與 Warp 用的 8 位元替身(遮罩當成 RGBA8 圖層);寫回時沒改到的像素保留原精度,見 `sync_tiles`。
pub fn stand_in(layer: &Layer) -> Option<Layer> {
    let mut ml = as_layer(layer)?;
    let n = bytes(layer);
    if n > 1 {
        (ml.bpp, ml.raw) = (4, false);
        for t in ml.tiles.values_mut() {
            let red = red(t);
            let narrow: Vec<u8> = (0..T).flat_map(|i| {
                let v = get8(&red, i);
                [v, v, v, 255]
            }).collect();
            *t = TileData::from(narrow);
        }
    }
    Some(ml)
}

/// 顏色在遮罩上的值:亮度(Rec. 709,對儲存值)× Alpha,存成 RGBA8 的 [v, v, v, 255 × Alpha]。
/// 筆劃的顏色 Alpha 留在 Alpha 位置,印章會依它把遮罩值混向 v。
pub fn gray_u8(c: gimp_engine::Rgba) -> [u8; 4] {
    let v = ((0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    [v, v, v, (c.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8]
}

/// 把替身圖層在 `area`(圖層座標)內的分塊寫回遮罩。8 位元替身寫回較高精度的遮罩時,量化值沒變的像素保留原值。
pub fn sync_tiles(layer: &mut Layer, stand_in: &Layer, area: Rect) {
    let n = bytes(layer);
    let Some(mask) = layer.mask.as_mut() else { return };
    for c in Layer::coords_in(area) {
        let v: Option<Vec<u8>> = stand_in.tiles.get(&c).map(|t| {
            let new = red(t);
            if new.len() == T * n {
                return new;
            }
            let mut out = mask.tiles.get(&c).map_or_else(|| vec![0u8; T * n], |t| t.to_vec());
            for (i, &v) in new.iter().enumerate() {
                if get8(&out, i) != v {
                    put(&mut out, i, v as f32 / 255.0);
                }
            }
            out
        });
        match v {
            Some(v) if any_set(&v) => {
                mask.tiles.insert(c, TileData::from(v));
            }
            _ => {
                mask.tiles.remove(&c);
            }
        }
    }
    layer.generation = crate::state::next_gen();
}
