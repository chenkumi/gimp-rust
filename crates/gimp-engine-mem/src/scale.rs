//! 影像與圖層縮放(*Image > Scale Image*、*Layer > Scale Layer*)。
//!
//! 移植自 GIMP(GPL-3.0-or-later):
//! - `app/core/gimpimage-scale.c` 的 `gimp_image_scale`:所有圖層(含遮罩)、選取、通道、路徑、參考線、取樣點一起縮放;
//!   縮到寬或高為 0 的圖層移除。
//! - `app/core/gimpitem.c` 的 `gimp_item_scale_by_factors`(新位移與大小 = `SIGNED_ROUND(比例 × 邊)`)與
//!   `gimp_item_scale_by_origin`(`local_origin`:圖層中心不動)。
//! - `app/gegl/gimp-gegl-apply-operation.c` 的 `gimp_gegl_apply_scale`:來源之外夾住邊緣像素。
//!
//! 未對齊:重採樣沿用圖層變形的取樣器(縮到一半以下時用格狀平均),不是 `gegl:scale-ratio` 本身;選取與通道
//! 一律雙線性(GIMP 用同一個內插選項);文字圖層縮放後變成一般圖層;群組不能單獨用「Scale Layer」。

use std::collections::HashMap;
use std::sync::Arc;

use gimp_engine::warp::Abyss;
use gimp_engine::{EngineError, Interpolation, LayerId, LayerKind, Orientation, Point, Rect, Result, Size, TileCoord};
use rayon::prelude::*;

use crate::apply::Work;
use crate::linear::Light;
use crate::selection::Selection;
use crate::state::{next_gen, Layer, TileData, STORE_TILE};
use crate::transform::{read_source, render};

const MAX_SIDE: u32 = 262_144;
/// 一個圖層縮放後的像素數上限(與圖層變形相同量級)。
const MAX_AREA: u64 = 1 << 28;

fn check(size: Size) -> Result<()> {
    if size.w < 1 || size.h < 1 || size.w > MAX_SIDE || size.h > MAX_SIDE || size.w as u64 * size.h as u64 > MAX_AREA {
        return Err(EngineError::NotAllowed("the size is out of range".into()));
    }
    Ok(())
}

/// 圖層的像素重採樣成 `size`(位移由呼叫端設)。
fn scale_pixels(layer: &mut Layer, size: Size, interpolation: Interpolation, light: Light) {
    let old = layer.size;
    if old == size {
        return;
    }
    let mut src = read_source(layer, layer.local_rect(), None, light);
    src.abyss = Abyss::Clamp;
    let (sx, sy) = (old.w as f64 / size.w as f64, old.h as f64 / size.h as f64);
    let to_source = crate::transform::affine(&[sx, 0.0, 0.0, sy, 0.0, 0.0]);
    let bpp = layer.bpp;
    let t = STORE_TILE as i32;
    let coords: Vec<TileCoord> = if layer.tiles.is_empty() { vec![] } else { Layer::coords_in(Rect::new(0, 0, size.w, size.h)).collect() };
    let tiles: HashMap<TileCoord, TileData> = coords
        .par_iter()
        .filter_map(|&c| {
            let r = Layer::tile_rect(c);
            let mut tile = vec![0u8; (t * t) as usize * bpp];
            for y in r.y..(r.y + t).min(size.h as i32) {
                for x in r.x..(r.x + t).min(size.w as i32) {
                    let p = render(&src, &to_source, x, y, interpolation, light);
                    let at = ((y - r.y) * t + x - r.x) as usize * bpp;
                    tile[at..at + bpp].copy_from_slice(&p[..bpp]);
                }
            }
            tile.iter().any(|&b| b != 0).then(|| (c, TileData::from(tile)))
        })
        .collect();
    layer.tiles = tiles;
    layer.size = size;
    layer.generation = next_gen();
}

/// 圖層(連同遮罩)縮放到 `size`、放在 `offset`。文字圖層變成一般圖層(文字參數不再對得上像素)。
fn scale_one(layer: &mut Layer, size: Size, offset: Point, interpolation: Interpolation, light: Light) -> Result<()> {
    let changed = layer.size != size;
    crate::layermask::both(layer, |l, is_mask| {
        scale_pixels(l, size, interpolation, if is_mask { Light::Off } else { light });
        Ok(())
    })?;
    layer.offset = offset;
    layer.generation = next_gen();
    if changed && layer.kind == LayerKind::Text {
        layer.kind = LayerKind::Raster;
        layer.text = None;
    }
    Ok(())
}

/// 雙線性重採樣遮罩(像素中心對像素中心,邊緣夾住)。
fn scale_mask(sel: &Selection, old: Size, new: Size) -> Option<Selection> {
    let (fx, fy) = (old.w as f64 / new.w as f64, old.h as f64 / new.h as f64);
    let at = |x: f64, y: f64| sel.get((x as i32).clamp(0, old.w as i32 - 1), (y as i32).clamp(0, old.h as i32 - 1)) as f64;
    let b = sel.bounds();
    // 只算受影響的範圍(外擴一格來源像素)。
    let x0 = (((b.x - 1) as f64 / fx).floor() as i32).max(0);
    let y0 = (((b.y - 1) as f64 / fy).floor() as i32).max(0);
    let x1 = (((b.x + b.w as i32 + 1) as f64 / fx).ceil() as i32).min(new.w as i32);
    let y1 = (((b.y + b.h as i32 + 1) as f64 / fy).ceil() as i32).min(new.h as i32);
    let area = Rect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32);
    Selection::from_fn(new, area, |x, y| {
        let (u, v) = ((x as f64 + 0.5) * fx - 0.5, (y as f64 + 0.5) * fy - 0.5);
        let (u0, v0) = (u.floor(), v.floor());
        let (du, dv) = (u - u0, v - v0);
        let top = at(u0, v0) * (1.0 - du) + at(u0 + 1.0, v0) * du;
        let bottom = at(u0, v0 + 1.0) * (1.0 - du) + at(u0 + 1.0, v0 + 1.0) * du;
        (top * (1.0 - dv) + bottom * dv + 0.5) as u8
    })
}

/// 參考線跟著影像縮放(`gimp_image_scale`:整數除法)。
pub fn map_guides(guides: &mut [gimp_engine::Guide], old: Size, new: Size) {
    for g in guides {
        let (o, n) = match g.orientation {
            Orientation::Horizontal => (old.h, new.h),
            Orientation::Vertical => (old.w, new.w),
        };
        g.position = (g.position as i64 * n as i64 / o as i64) as i32;
    }
}

pub fn scale_image(work: &mut Work, new: Size, interpolation: Interpolation) -> Result<()> {
    check(new)?;
    let old = work.state.size;
    if new == old {
        return Ok(());
    }
    let (fw, fh) = (new.w as f64 / old.w as f64, new.h as f64 / old.h as f64);
    let light = work.state.light();
    // `gimp_item_scale_by_factors`:兩邊各自取整,大小為 0 的圖層移除(`SIGNED_ROUND` = 遠離零的四捨五入)。
    let target = |l: &Layer| {
        let (x, y) = ((fw * l.offset.x as f64).round(), (fh * l.offset.y as f64).round());
        let w = (fw * (l.offset.x as f64 + l.size.w as f64)).round() - x;
        let h = (fh * (l.offset.y as f64 + l.size.h as f64)).round() - y;
        (Point { x: x as i32, y: y as i32 }, w.max(0.0) as u64, h.max(0.0) as u64)
    };
    let mut removed = Vec::new();
    for layer in &mut work.state.layers {
        // 群組的範圍由後代決定(`refresh_groups`),空的群組不能因為大小 0 被移除。
        if layer.kind == LayerKind::Group && (layer.size.w == 0 || layer.size.h == 0) {
            continue;
        }
        let (offset, w, h) = target(layer);
        if w == 0 || h == 0 {
            removed.push(layer.id);
            continue;
        }
        let size = Size { w: w.min(u32::MAX as u64) as u32, h: h.min(u32::MAX as u64) as u32 };
        check(size)?;
        scale_one(layer, size, offset, interpolation, light)?;
    }
    work.state.layers.retain(|l| !removed.contains(&l.id));
    if work.state.active.is_some_and(|a| removed.contains(&a)) {
        work.state.active = work.state.layers.first().map(|l| l.id);
    }
    work.state.size = new;
    if let Some(sel) = work.state.selection.take() {
        work.state.selection = scale_mask(&sel, old, new).map(Arc::new);
        work.selection_changed = true;
    }
    crate::channel::map_all(&mut work.state.channels, |s| scale_mask(s, old, new));
    crate::path::map_all(&mut work.state.paths, |p| (p.0 * fw as f32, p.1 * fh as f32));
    map_guides(&mut work.state.guides, old, new);
    for p in &mut work.state.sample_points {
        p.x = (p.x as i64 * new.w as i64 / old.w as i64) as i32;
        p.y = (p.y as i64 * new.h as i64 / old.h as i64) as i32;
    }
    work.scaled = Some((old, new));
    work.resized = true;
    work.mark_dirty(Rect::new(0, 0, new.w, new.h));
    work.mark_structure();
    Ok(())
}

pub fn scale_layer(work: &mut Work, doc: gimp_engine::DocId, layer: LayerId, size: Size, interpolation: Interpolation) -> Result<()> {
    check(size)?;
    let light = work.state.light();
    let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
    if l.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    let before = l.doc_rect();
    // `gimp_item_scale_by_origin` 的 `local_origin`:中心不動,轉 int 時朝零截斷。
    let offset = Point {
        x: (l.offset.x as f64 + (l.size.w as f64 - size.w as f64) / 2.0) as i32,
        y: (l.offset.y as f64 + (l.size.h as f64 - size.h as f64) / 2.0) as i32,
    };
    scale_one(l, size, offset, interpolation, light)?;
    let after = l.doc_rect();
    work.mark_dirty(before);
    work.mark_dirty(after);
    work.mark_structure();
    Ok(())
}
