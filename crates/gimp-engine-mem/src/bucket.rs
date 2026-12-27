//! 油漆桶填充。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimpdrawable-bucket-fill.c` 的 `gimp_drawable_get_bucket_fill_buffer`
//! (以種子求相連區域,和模糊選取同一個 `gimp_pickable_contiguous_region_by_seed`,再與選取範圍相乘)與
//! `gimp_drawable_bucket_fill`(以 Normal 模式疊上顏色);「填滿整個選取」是 `gimp_drawable_edit_fill`。
//!
//! 圖樣填充(`GIMP_FILL_PATTERN`)以影像原點為平鋪起點。
//!
//! 線稿填色見 `lineart.rs`。
//!
//! 未對齊:羽化(GIMP 只給線稿填充)在這裡也用於相似色。選取遮罩只有畫布大小,所以圖層超出畫布的部分在依相似顏色
//! 填充時不會填到。

use std::sync::Arc;

use gimp_engine::command::{PaintMode, WandOptions};
use gimp_engine::{EngineError, LayerId, Point, Rect, Result, TileCoord};
use rayon::prelude::*;

use crate::apply::intersect;
use crate::flip::paste_mode;
use crate::selection::{FlatPixels, LayerPixels, PixelSource, Selection};
use crate::state::{Layer, State, TileData, STORE_TILE};

/// 填入的內容:單一顏色,或對齊影像原點平鋪的圖樣。像素都是儲存位元組(非預乘 RGBA8 或小端 RGBA16,alpha 已含不透明度)。
pub enum Source<'a> {
    Color(&'a [u8]),
    /// `table` 是圖樣每個像素的儲存位元組(`w * h * bpp`)。
    Pattern { w: u32, h: u32, table: &'a [u8] },
}

impl Source<'_> {
    fn at(&self, x: i32, y: i32, bpp: usize) -> &[u8] {
        match self {
            Source::Color(c) => c,
            Source::Pattern { w, h, table } => {
                let (x, y) = (x.rem_euclid(*w as i32) as usize, y.rem_euclid(*h as i32) as usize);
                let i = (y * *w as usize + x) * bpp;
                &table[i..i + bpp]
            }
        }
    }
}

/// 16 位元的顏色位元組是小端序,取高位。
fn high_bytes(c: &[u8]) -> Option<[u8; 3]> {
    match c.len() {
        8 => Some([c[1], c[3], c[5]]),
        4 => Some([c[0], c[1], c[2]]),
        _ => None,
    }
}

/// 線稿填色在羽化之前的區域;不是線稿填色或起點填不到時回 `None`。*Stroke borders* 沿它的邊界描。
pub(crate) fn line_art_mask(state: &State, id: LayerId, at: Point, also: &[Point], color: Option<&[u8]>, options: &WandOptions) -> Option<Selection> {
    let sharp = WandOptions { feather_radius: 0.0, ..*options };
    line_art_region(state, state.layer(id)?, std::iter::once(at).chain(also.iter().copied()), color.and_then(high_bytes), &sharp)
}

/// 線稿填色的區域(文件座標):每個起點填一次再聯集,最後才羽化(`gimp_drawable_get_line_art_fill_buffer`)。
fn line_art_region(state: &State, layer: &Layer, seeds: impl Iterator<Item = Point>, fill: Option<[u8; 3]>, options: &WandOptions) -> Option<Selection> {
    let art = options.line_art?;
    let flat;
    let (mut merged, mut single);
    let chosen = art.source.and_then(|id| state.layer(id));
    let (src, origin): (&mut dyn PixelSource, Point) = if let Some(other) = chosen {
        single = LayerPixels::new(other);
        (&mut single, other.offset)
    } else if options.sample_merged {
        flat = crate::flatten8(state);
        merged = FlatPixels { w: flat.size.w as i32, h: flat.size.h as i32, data: &flat.data };
        (&mut merged, Point { x: 0, y: 0 })
    } else {
        single = LayerPixels::new(layer);
        (&mut single, layer.offset)
    };
    let (w, h) = src.size();
    let closed = crate::lineart::prepare(src, &art, options.select_transparent);
    // 手動封口:作用中圖層上不透明、顏色接近填色的像素(座標換到線稿來源)。
    let barrier: Option<Vec<bool>> = art.fill_as_line_art.zip(fill).map(|(threshold, color)| {
        let mut own = LayerPixels::new(layer);
        let near = |p: [u8; 4]| p[3] == 255 && p[..3].iter().zip(color).all(|(&a, b)| a.abs_diff(b) as f32 / 255.0 <= threshold);
        let (dx, dy) = (origin.x - layer.offset.x, origin.y - layer.offset.y);
        (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| own.get(x + dx, y + dy).is_some_and(near)).collect()
    });
    let mut union: Option<Vec<u8>> = None;
    for at in seeds {
        let (x, y) = (at.x - origin.x, at.y - origin.y);
        if union.as_ref().is_some_and(|u| x >= 0 && y >= 0 && x < w && y < h && u[(y * w + x) as usize] != 0) {
            continue;
        }
        let Some(found) = closed.fill(x, y, art.max_grow, barrier.as_deref()) else { continue };
        match union.as_mut() {
            Some(u) => u.iter_mut().zip(found).for_each(|(a, b)| *a = (*a).max(b)),
            None => union = Some(found),
        }
    }
    let union = union?;
    let area = Rect::new(origin.x, origin.y, w as u32, h as u32);
    let region = Selection::from_rows(state.size, area, |y, x0, out| {
        let row = ((y - origin.y) * w + x0 - origin.x) as usize;
        out.copy_from_slice(&union[row..row + out.len()]);
    })?;
    if options.feather_radius > 0.0 { region.feather(options.feather_radius) } else { Some(region) }
}

/// 把顏色(一個像素的儲存位元組:非預乘 RGBA8 或小端 RGBA16,alpha 已含不透明度)或圖樣填進圖層。`at = None` 填整個選取範圍(沒有選取 = 整個圖層)。
/// 回傳改變的文件範圍;沒有任何像素要填時回傳 `None`。
pub fn fill_with(
    state: &mut State,
    id: LayerId,
    at: Option<Point>,
    also: &[Point],
    source: Source,
    options: &WandOptions,
    mode: PaintMode,
    // 線稿填色已經算好的區域(描過邊界);`None` = 這裡自己算。
    prepared: Option<Selection>,
) -> Result<Option<Rect>> {
    let light = state.light();
    let layer = state.layer(id).ok_or_else(|| EngineError::NotAllowed("no such layer".into()))?;
    if layer.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    if !layer.visible {
        return Err(EngineError::NotAllowed("layer is not visible".into()));
    }
    // 已經在前面區域裡的起點不用再找(GIMP 拖曳時也是跳過已填的像素)。
    let region = match at {
        Some(first) if options.line_art.is_some() => {
            let fill = match source {
                Source::Color(c) => high_bytes(c),
                _ => None,
            };
            let found = prepared.or_else(|| line_art_region(state, layer, std::iter::once(first).chain(also.iter().copied()), fill, options));
            let Some(found) = found else { return Ok(None) };
            Some(found)
        }
        None => None,
        Some(first) => {
            let flat = options.sample_merged.then(|| crate::flatten8(state));
            let mut union: Option<Selection> = None;
            for &at in std::iter::once(&first).chain(also) {
                if union.as_ref().is_some_and(|u| u.get(at.x, at.y) > 0) {
                    continue;
                }
                let found = match &flat {
                    Some(flat) => {
                        let mut src = FlatPixels { w: flat.size.w as i32, h: flat.size.h as i32, data: &flat.data };
                        Selection::wand(state.size, &mut src, Point { x: 0, y: 0 }, at, options)
                    }
                    None => Selection::wand(state.size, &mut LayerPixels::new(layer), layer.offset, at, options),
                };
                if found.is_some() {
                    union = Selection::combine(union.as_ref(), gimp_engine::command::SelectionOp::Add, found);
                }
            }
            let Some(union) = union else { return Ok(None) };
            Some(union)
        }
    };
    let selection = state.selection.clone();
    // 要處理的範圍(圖層座標)。
    let mut area = layer.local_rect();
    for mask in [region.as_ref(), selection.as_deref()].into_iter().flatten() {
        let b = mask.bounds();
        area = intersect(area, Rect::new(b.x - layer.offset.x, b.y - layer.offset.y, b.w, b.h));
    }
    let bpp = layer.bpp;
    if area.is_empty() || matches!(source, Source::Color(color) if color[bpp - bpp / 4..].iter().all(|&b| b == 0)) {
        return Ok(None);
    }
    let coords: Vec<TileCoord> = Layer::coords_in(area).collect();
    let done: Vec<(TileCoord, TileData, Rect)> = coords
        .par_iter()
        .filter_map(|&c| {
            let t = STORE_TILE as i32;
            let part = intersect(Layer::tile_rect(c), area);
            let tile = Rect::new(c.tx * t + layer.offset.x, c.ty * t + layer.offset.y, STORE_TILE, STORE_TILE);
            let n = (STORE_TILE * STORE_TILE) as usize;
            let mut mask = vec![255u8; n];
            if let Some(r) = &region {
                r.fill_mask(tile, &mut mask);
            }
            if let Some(s) = &selection {
                let mut other = vec![0u8; n];
                s.fill_mask(tile, &mut other);
                for (m, o) in mask.iter_mut().zip(&other) {
                    *m = ((*m as u32 * *o as u32 + 127) / 255) as u8;
                }
            }
            let mut out: Option<Vec<u8>> = None;
            let mut dice = crate::blend::Dice::default();
            for y in part.y..part.y + part.h as i32 {
                for x in part.x..part.x + part.w as i32 {
                    let i = ((y - c.ty * t) * t + x - c.tx * t) as usize;
                    if mask[i] == 0 {
                        continue;
                    }
                    let out = out.get_or_insert_with(|| layer.tiles.get(&c).map_or_else(|| vec![0; n * bpp], |d| d.to_vec()));
                    let roll = mode.blend().map_or(0, |m| dice.roll(m, x, y));
                    paste_mode(&mut out[i * bpp..i * bpp + bpp], source.at(x + layer.offset.x, y + layer.offset.y, bpp), mask[i], mode, light, roll);
                }
            }
            let doc = Rect::new(part.x + layer.offset.x, part.y + layer.offset.y, part.w, part.h);
            out.map(|o| (c, Arc::from(o), doc))
        })
        .collect();
    if done.is_empty() {
        return Ok(None);
    }
    let layer = state.layer_mut(id).expect("checked");
    let mut dirty: Option<Rect> = None;
    for (c, data, rect) in done {
        layer.tiles.insert(c, data);
        dirty = crate::apply::union(dirty, rect);
    }
    Ok(dirty)
}
