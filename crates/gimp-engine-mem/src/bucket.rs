//! 油漆桶填充。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimpdrawable-bucket-fill.c` 的 `gimp_drawable_get_bucket_fill_buffer`
//! (以種子求相連區域,和模糊選取同一個 `gimp_pickable_contiguous_region_by_seed`,再與選取範圍相乘)與
//! `gimp_drawable_bucket_fill`(以 Normal 模式疊上顏色);「填滿整個選取」是 `gimp_drawable_edit_fill`。
//!
//! 圖樣填充(`GIMP_FILL_PATTERN`)以影像原點為平鋪起點。
//!
//! 未對齊:只有 Normal 模式、沒有線稿填充。羽化(GIMP 只給線稿填充)在這裡也用於相似色。選取遮罩只有畫布大小,所以圖層超出畫布的部分在依相似顏色
//! 填充時不會填到。

use std::sync::Arc;

use gimp_engine::command::{PaintMode, WandOptions};
use gimp_engine::{EngineError, LayerId, Point, Rect, Result, TileCoord};
use rayon::prelude::*;

use crate::apply::intersect;
use crate::flip::paste_mode;
use crate::selection::{FlatPixels, LayerPixels, Selection};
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

/// 把 `color`(一個像素的儲存位元組:非預乘 RGBA8 或小端 RGBA16,alpha 已含不透明度)填進圖層。`at = None` 填整個選取範圍(沒有選取 = 整個圖層)。
/// 回傳改變的文件範圍;沒有任何像素要填時回傳 `None`。
pub fn bucket_fill(
    state: &mut State,
    id: LayerId,
    at: Option<Point>,
    also: &[Point],
    color: &[u8],
    options: &WandOptions,
    mode: PaintMode,
) -> Result<Option<Rect>> {
    fill_with(state, id, at, also, Source::Color(color), options, mode)
}

/// [`bucket_fill`],內容可以是圖樣。
pub fn fill_with(
    state: &mut State,
    id: LayerId,
    at: Option<Point>,
    also: &[Point],
    source: Source,
    options: &WandOptions,
    mode: PaintMode,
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
