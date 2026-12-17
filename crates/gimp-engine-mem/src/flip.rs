//! 翻轉圖層像素(不重採樣,只搬移)。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimpdrawable-transform.c` 的 `gimp_drawable_transform_buffer_flip`、
//! `gimp_drawable_transform_cut` / `_paste`,以及 `app/tools/gimptransformtool.c` 的
//! `gimp_transform_tool_check_selected_objects`(拒絕條件)。翻轉軸是範圍的中心,圖層位移不變。
//!
//! 有選取時:範圍是選取外框與圖層的交集;剪下選取的像素(原處 alpha × (1 − 遮罩))、翻轉、以 Normal 疊回去,
//! 並清除選取。未對齊:GIMP 貼回的是浮動選取(可再移動後才定案),這裡沒有浮動選取,直接定案。

use std::collections::HashMap;
use std::sync::Arc;

use gimp_engine::{EngineError, Rect, Result, TileCoord};
use rayon::prelude::*;

use crate::apply::intersect;
use crate::linear;
use crate::selection::Selection;
use crate::state::{Layer, TileData, STORE_TILE};

/// 翻轉一個圖層;回傳改變的文件範圍。
pub fn flip_layer(layer: &mut Layer, selection: Option<&Selection>, horizontal: bool, linear_light: bool) -> Result<Rect> {
    if layer.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    if !layer.visible {
        return Err(EngineError::NotAllowed("layer is not visible".into()));
    }
    // 圖層座標。
    let mut area = layer.local_rect();
    if let Some(s) = selection {
        let b = s.bounds();
        area = intersect(area, Rect::new(b.x - layer.offset.x, b.y - layer.offset.y, b.w, b.h));
        if area.is_empty() {
            return Err(EngineError::NotAllowed("the selection does not intersect the layer".into()));
        }
    }
    let coords: Vec<TileCoord> = Layer::coords_in(area).collect();
    let src = &*layer;
    let done: Vec<(TileCoord, Option<TileData>)> = coords
        .par_iter()
        .filter_map(|&c| flipped_tile(src, c, area, horizontal, selection, linear_light).map(|t| (c, t)))
        .collect();
    for (c, tile) in done {
        match tile {
            Some(t) => layer.tiles.insert(c, t),
            None => layer.tiles.remove(&c),
        };
    }
    Ok(Rect::new(area.x + layer.offset.x, area.y + layer.offset.y, area.w, area.h))
}

/// 讀一段水平像素(圖層座標);沒配置的分塊是透明。
fn read_run(tiles: &HashMap<TileCoord, TileData>, x: i32, y: i32, out: &mut [u8]) {
    let t = STORE_TILE as i32;
    let end = x + (out.len() / 4) as i32;
    let mut at = x;
    while at < end {
        let c = TileCoord { tx: at.div_euclid(t), ty: y.div_euclid(t) };
        let next = end.min((c.tx + 1) * t);
        let dst = &mut out[((at - x) * 4) as usize..((next - x) * 4) as usize];
        match tiles.get(&c) {
            Some(data) => {
                let from = ((y.rem_euclid(t) * t + at.rem_euclid(t)) * 4) as usize;
                dst.copy_from_slice(&data[from..from + dst.len()]);
            }
            None => dst.fill(0),
        }
        at = next;
    }
}

/// 一個儲存分塊翻轉後的內容:`None` = 不必改,`Some(None)` = 整塊透明(保持稀疏)。
fn flipped_tile(
    layer: &Layer,
    c: TileCoord,
    area: Rect,
    horizontal: bool,
    selection: Option<&Selection>,
    linear_light: bool,
) -> Option<Option<TileData>> {
    let t = STORE_TILE as i32;
    let part = intersect(Layer::tile_rect(c), area);
    let n = part.w as usize * 4;
    let mut out = layer.tiles.get(&c).map_or_else(|| vec![0u8; (t * t * 4) as usize], |d| d.to_vec());
    let mut run = vec![0u8; n];
    // 選取時:來源與目的兩列各自的遮罩值。
    let (mut from_mask, mut to_mask) = (vec![0u8; part.w as usize], vec![0u8; part.w as usize]);
    for y in part.y..part.y + part.h as i32 {
        let (sx, sy) = if horizontal {
            (2 * area.x + area.w as i32 - part.x - part.w as i32, y)
        } else {
            (part.x, 2 * area.y + area.h as i32 - 1 - y)
        };
        read_run(&layer.tiles, sx, sy, &mut run);
        if horizontal {
            let px: &mut [[u8; 4]] = as_pixels(&mut run);
            px.reverse();
        }
        let row = (((y - c.ty * t) * t + part.x - c.tx * t) * 4) as usize;
        let dst = &mut out[row..row + n];
        let Some(s) = selection else {
            dst.copy_from_slice(&run);
            continue;
        };
        let doc = |x: i32, y: i32| Rect::new(x + layer.offset.x, y + layer.offset.y, part.w, 1);
        s.fill_mask(doc(sx, sy), &mut from_mask);
        if horizontal {
            from_mask.reverse();
        }
        s.fill_mask(doc(part.x, y), &mut to_mask);
        for ((d, f), (&fm, &tm)) in dst.chunks_exact_mut(4).zip(run.chunks_exact(4)).zip(from_mask.iter().zip(&to_mask)) {
            paste(d, f, fm, tm, linear_light);
        }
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

/// `dst` 先被剪掉 `to_mask` 的部分,再把浮動像素(`float` 乘上 `from_mask`)以 Normal 疊上去(非預乘 RGBA8)。
pub(crate) fn paste(dst: &mut [u8], float: &[u8], from_mask: u8, to_mask: u8, linear_light: bool) {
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
            dst[c] = if linear_light {
                linear::over_straight(dst[c], float[c], a, da, oa)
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
