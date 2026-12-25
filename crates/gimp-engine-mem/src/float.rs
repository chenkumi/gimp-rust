//! 浮動選取:把選取的像素剪成一個附著在原圖層上的暫時圖層,之後錨定回去或轉成一般圖層。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimpselection.c` 的 `gimp_selection_float`(剪下選取、清除選取、
//! 建立「Floated Layer」並附著)與 `gimp_selection_extract`(沒有選取時整層)、`app/core/gimplayer-floating-selection.c`
//! 的 `floating_sel_anchor` / `floating_sel_to_layer`。
//!
//! 取消(`cancel`)不在 GIMP:丟掉浮動圖層,附著圖層與選取還原成浮動之前;附著圖層之後被改過就拒絕。
//!
//! 未對齊:
//! - 浮動圖層的混合與合成色彩空間覆寫在錨定時不套用(模式與不透明度會套用)。
//! - 只擋 `layers-actions.c` 停用的圖層動作;繪圖類工具仍可指定其他圖層。由圖層 alpha / 遮罩建立選取不擋,
//!   和其他選取命令一樣先錨定(GIMP 在介面上停用)。
//! - 選取清除後沒有「浮動範圍」的選取外框(GIMP 以浮動圖層的邊界當選取外框)。
//! - 換選別的圖層不會自動錨定;新的選取命令才會(GIMP 的選取工具同樣如此)。

use std::collections::HashMap;

use std::sync::Arc;

use gimp_engine::{DocId, EngineError, LayerId, Point, Rect, Result, Size, TileCoord};
use rayon::prelude::*;

use crate::linear::Light;
use crate::apply::intersect;
use crate::flip::{paste, read_run};
use crate::selection::Selection;
use crate::state::{FloatOrigin, Layer, State, TileData, STORE_TILE};

/// 選取在文件座標某一列的遮罩;沒有選取時整列 255。
fn mask_row(selection: Option<&Selection>, x: i32, y: i32, out: &mut [u8]) {
    match selection {
        Some(s) => s.fill_mask(Rect::new(x, y, out.len() as u32, 1), out),
        None => out.fill(255),
    }
}

pub fn has_floating(state: &State) -> bool {
    state.layers.iter().any(|l| l.floating_of.is_some())
}

/// 浮動圖層 Alpha 過半(GIMP 的 `BOUNDARY_HALF_WAY`)的區域邊界,裁在畫布內。
pub fn outline(state: &State) -> Vec<Vec<Point>> {
    let Some(l) = state.layers.iter().find(|l| l.floating_of.is_some()) else { return Vec::new() };
    let area = intersect(l.doc_rect(), Rect::new(0, 0, state.size.w, state.size.h));
    let t = STORE_TILE as i32;
    let mask = crate::selection::Selection::from_rows(state.size, area, |y, x0, row| {
        let ly = y - l.offset.y;
        for (i, v) in row.iter_mut().enumerate() {
            let lx = x0 + i as i32 - l.offset.x;
            let inside = lx >= 0 && ly >= 0 && lx < l.size.w as i32 && ly < l.size.h as i32;
            let a = inside
                .then(|| l.tiles.get(&TileCoord { tx: lx.div_euclid(t), ty: ly.div_euclid(t) }))
                .flatten()
                .map_or(0.0, |tile| {
                    let at = (ly.rem_euclid(t) * t + lx.rem_euclid(t)) as usize * l.bpp;
                    let p = &tile[at..at + l.bpp];
                    match l.bpp {
                        16 => f32::from_le_bytes([p[12], p[13], p[14], p[15]]),
                        8 => u16::from_le_bytes([p[6], p[7]]) as f32 / 65535.0,
                        _ => p[3] as f32 / 255.0,
                    }
                });
            *v = if a > 0.5 { 255 } else { 0 };
        }
    });
    mask.map(|m| m.outline()).unwrap_or_default()
}

/// 把 `layer` 上選取的像素剪成浮動圖層(放在它正上方並設為作用中);回傳改變的文件範圍。
/// 沒有選取時整個圖層。呼叫端負責清除選取。
pub fn float_selection(
    state: &mut State,
    doc: DocId,
    layer: LayerId,
    new_id: LayerId,
    selection: Option<&Arc<Selection>>,
    light: Light,
    cut_image: bool,
) -> Result<Rect> {
    let selection_arc = selection.cloned();
    let selection = selection.map(|s| &**s);
    if has_floating(state) {
        return Err(EngineError::NotAllowed("a floating selection already exists".into()));
    }
    let src = state.layer(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
    if src.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    let mut area = src.local_rect(); // 圖層座標
    if let Some(s) = selection {
        let b = s.bounds();
        area = intersect(area, Rect::new(b.x - src.offset.x, b.y - src.offset.y, b.w, b.h));
    }
    if area.is_empty() {
        return Err(EngineError::NotAllowed("cannot float selection because the selected region is empty".into()));
    }
    let origin = Point { x: area.x + src.offset.x, y: area.y + src.offset.y };
    let t = STORE_TILE as i32;
    let bpp = src.bpp;

    // 浮動圖層的內容:來源像素,alpha 乘上遮罩。
    let local = Rect::new(0, 0, area.w, area.h);
    let tiles: HashMap<TileCoord, TileData> = Layer::coords_in(local)
        .collect::<Vec<_>>()
        .par_iter()
        .filter_map(|&c| {
            let part = intersect(Layer::tile_rect(c), local);
            let mut tile = vec![0u8; (t * t) as usize * bpp];
            let mut mask = vec![0u8; part.w as usize];
            for y in part.y..part.y + part.h as i32 {
                let row = ((y - c.ty * t) * t + part.x - c.tx * t) as usize * bpp;
                let dst = &mut tile[row..row + part.w as usize * bpp];
                read_run(&src.tiles, part.x + area.x, y + area.y, dst, bpp);
                mask_row(selection, origin.x + part.x, origin.y + y, &mut mask);
                for (p, &m) in dst.chunks_exact_mut(bpp).zip(&mask) {
                    if bpp == 16 {
                        let a = f32::from_le_bytes([p[12], p[13], p[14], p[15]]) * m as f32 / 255.0;
                        if a <= 0.0 {
                            p.fill(0);
                        } else {
                            p[12..16].copy_from_slice(&a.to_le_bytes());
                        }
                        continue;
                    }
                    // alpha 是每像素最後的 1 個(8 位元)或 2 個(16 位元)位元組。
                    let a = if bpp == 8 { u16::from_le_bytes([p[6], p[7]]) as u32 } else { p[3] as u32 };
                    let a = (a * m as u32 + 127) / 255;
                    if a == 0 {
                        p.fill(0);
                    } else if bpp == 8 {
                        p[6..8].copy_from_slice(&(a as u16).to_le_bytes());
                    } else {
                        p[3] = a as u8;
                    }
                }
            }
            tile.iter().any(|&b| b != 0).then(|| (c, TileData::from(tile)))
        })
        .collect();

    // 原處剪掉遮罩的部分(alpha × (1 − 遮罩))。
    let cut: Vec<(TileCoord, Option<TileData>)> = Layer::coords_in(area)
        .filter(|_| cut_image)
        .collect::<Vec<_>>()
        .par_iter()
        .filter_map(|&c| {
            let existing = src.tiles.get(&c)?;
            let part = intersect(Layer::tile_rect(c), area);
            let mut out = existing.to_vec();
            let mut mask = vec![0u8; part.w as usize];
            for y in part.y..part.y + part.h as i32 {
                mask_row(selection, src.offset.x + part.x, src.offset.y + y, &mut mask);
                let row = ((y - c.ty * t) * t + part.x - c.tx * t) as usize * bpp;
                for (px, &m) in out[row..row + part.w as usize * bpp].chunks_exact_mut(bpp).zip(&mask) {
                    paste(px, &[0u8; 16][..bpp], 0, m, light);
                }
            }
            Some((c, (!out.iter().all(|&b| b == 0)).then(|| TileData::from(out))))
        })
        .collect();

    let mut floated = Layer::new(new_id, "Floated Layer".into(), Size { w: area.w, h: area.h });
    floated.bpp = src.bpp;
    floated.raw = src.raw;
    floated.offset = origin;
    floated.tiles = tiles;
    floated.floating_of = Some(layer);
    let rect = floated.doc_rect();

    let target = state.layer_mut(layer).expect("checked");
    let before = target.tiles.clone();
    for (c, tile) in cut {
        match tile {
            Some(d) => target.tiles.insert(c, d),
            None => target.tiles.remove(&c),
        };
    }
    floated.float_origin = Some(Arc::new(FloatOrigin {
        tiles: before,
        target_gen: target.generation,
        selection: selection_arc,
        area: Rect::new(origin.x, origin.y, area.w, area.h),
    }));
    let at = state.index_of(layer).expect("checked");
    state.layers.insert(at, floated);
    state.active = Some(new_id);
    Ok(rect)
}

/// 把浮動圖層疊回它附著的圖層(依浮動圖層的模式與不透明度,`gimp_floating_selection_anchor`)並移除它;回傳改變的文件範圍。
pub fn anchor(state: &mut State, doc: DocId, light: Light) -> Result<Rect> {
    let at = state.layers.iter().position(|l| l.floating_of.is_some()).ok_or_else(no_floating)?;
    let mut floating = state.layers[at].clone();
    // 「Paste Into」的裁切遮罩先乘進浮動像素,落定時選取外的部分才不會蓋上去。
    if let Some(m) = floating.mask.take().filter(|m| m.clip.is_some()) {
        let masked: Vec<(TileCoord, TileData)> = floating
            .tiles
            .iter()
            .filter_map(|(&c, t)| crate::layermask::composite_tile(&floating, &m, c, Some(&t[..])).map(|d| (c, TileData::from(d))))
            .collect();
        floating.tiles = masked.into_iter().collect();
    }
    let target_id = floating.floating_of.expect("found by floating_of");
    let target = state.layer(target_id).ok_or(EngineError::LayerNotFound(doc, target_id))?;
    if target.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    // 目標圖層座標下的重疊範圍;超出目標圖層的部分裁掉。
    let (fo, to) = (floating.offset, target.offset);
    let area = intersect(
        Rect::new(fo.x - to.x, fo.y - to.y, floating.size.w, floating.size.h),
        target.local_rect(),
    );
    let t = STORE_TILE as i32;
    let bpp = target.bpp;
    let opacity = (floating.opacity.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let mode = match floating.blend {
        gimp_engine::BlendMode::Normal | gimp_engine::BlendMode::PassThrough => None,
        m => Some(gimp_engine::command::PaintMode::Blend(m)),
    };
    let done: Vec<(TileCoord, Option<TileData>)> = Layer::coords_in(area)
        .collect::<Vec<_>>()
        .par_iter()
        .filter_map(|&c| {
            let part = intersect(Layer::tile_rect(c), area);
            let mut out = target.tiles.get(&c).map_or_else(|| vec![0u8; (t * t) as usize * bpp], |d| d.to_vec());
            let mut above = vec![0u8; part.w as usize * bpp];
            let mut dice = crate::blend::Dice::default();
            for y in part.y..part.y + part.h as i32 {
                read_run(&floating.tiles, part.x - (fo.x - to.x), y - (fo.y - to.y), &mut above, bpp);
                let row = ((y - c.ty * t) * t + part.x - c.tx * t) as usize * bpp;
                for (i, (px, f)) in out[row..row + above.len()].chunks_exact_mut(bpp).zip(above.chunks_exact(bpp)).enumerate() {
                    match mode {
                        None => paste(px, f, opacity, 0, light),
                        Some(mode) => {
                            let roll = mode.blend().map_or(0, |m| dice.roll(m, part.x + i as i32, y));
                            crate::mode::clipped(mode, light, px, f, opacity as f32 / 255.0, roll)
                        }
                    }
                }
            }
            if out.iter().all(|&b| b == 0) {
                return target.tiles.contains_key(&c).then_some((c, None));
            }
            Some((c, Some(TileData::from(out))))
        })
        .collect();
    let dirty = Rect::new(fo.x, fo.y, floating.size.w, floating.size.h);
    let target = state.layer_mut(target_id).expect("checked");
    for (c, tile) in done {
        match tile {
            Some(d) => target.tiles.insert(c, d),
            None => target.tiles.remove(&c),
        };
    }
    state.layers.remove(at);
    state.active = Some(target_id);
    Ok(dirty)
}

/// 浮動圖層變成一般圖層(保留位置與內容)。
pub fn to_layer(state: &mut State) -> Result<Rect> {
    let l = state.layers.iter_mut().find(|l| l.floating_of.is_some()).ok_or_else(no_floating)?;
    l.floating_of = None;
    l.float_origin = None;
    l.mask = l.mask.take().filter(|m| m.clip.is_none());
    l.generation = crate::state::next_gen();
    Ok(l.doc_rect())
}

fn no_floating() -> EngineError {
    EngineError::NotAllowed("there is no floating selection".into())
}

/// 丟掉浮動圖層,附著圖層與選取還原成浮動之前;回傳改變的文件範圍。
pub fn cancel(state: &mut State, doc: DocId) -> Result<Rect> {
    let at = state.layers.iter().position(|l| l.floating_of.is_some()).ok_or_else(no_floating)?;
    let floating = state.layers[at].clone();
    let target_id = floating.floating_of.expect("found by floating_of");
    // 貼上產生的浮動選取沒有來源:取消 = 直接丟掉。
    let Some(origin) = floating.float_origin.clone() else {
        state.layers.remove(at);
        state.active = Some(target_id);
        return Ok(floating.doc_rect());
    };
    let target = state.layer(target_id).ok_or(EngineError::LayerNotFound(doc, target_id))?;
    if target.generation != origin.target_gen {
        return Err(EngineError::NotAllowed("the layer changed after the selection floated; anchor it or use undo".into()));
    }
    state.layer_mut(target_id).expect("checked").tiles = origin.tiles.clone();
    state.layers.remove(at);
    state.active = Some(target_id);
    state.selection = origin.selection.clone();
    Ok(crate::apply::union(Some(origin.area), Some(floating.doc_rect())).expect("not empty"))
}

/// 被移除的圖層若有浮動圖層附著在它上面,浮動圖層改成一般圖層。
pub fn detach_from(state: &mut State, removed: LayerId) {
    for l in state.layers.iter_mut().filter(|l| l.floating_of == Some(removed)) {
        l.floating_of = None;
    }
}
