//! 裁切影像。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimpimage-crop.c` 的 `gimp_image_crop`。
//!
//! 對齊的部分:新畫布是 `rect`;所有圖層(含被鎖定的)平移 `(-x, -y)`;選取遮罩縮放成新畫布(新增的區域未選取);
//! `delete_pixels` 時,內容沒有鎖定的圖層裁到新畫布,完全在外的圖層被刪除;Undo 標籤「Crop Image」/「Resize Image」。
//! 參考線也照 `gimp_image_crop` / `gimp_image_resize` 搬移:位置減去 `(x, y)`,落在 `[0, 新邊長]` 之外的移除。
//! 未對齊:取樣點、通道與路徑(我們沒有);群組圖層、文字圖層不存在。

use gimp_engine::{DocId, EngineError, Orientation, Point, Rect, Result, Size, TileCoord};

use crate::apply::Work;
use crate::flip::read_run;
use crate::state::{Layer, TileData, STORE_TILE};

/// 單邊上限,避免放大成無法顯示的畫布。
const MAX_SIDE: u32 = 262_144;

pub fn crop_image(work: &mut Work, doc: DocId, rect: Rect, delete_pixels: bool) -> Result<()> {
    if rect.w < 1 || rect.h < 1 {
        return Err(EngineError::NotAllowed("the crop rectangle is empty".into()));
    }
    if rect.w > MAX_SIDE || rect.h > MAX_SIDE {
        return Err(EngineError::NotAllowed("the image would be too large".into()));
    }
    let _ = doc;
    let (w, h) = (rect.w as i32, rect.h as i32);
    work.state.size = Size { w: rect.w, h: rect.h };
    work.state.selection = work.state.selection.take().and_then(|s| s.cropped(rect)).map(std::sync::Arc::new);
    crate::channel::map_all(&mut work.state.channels, |s| s.cropped(rect));
    crate::path::map_all(&mut work.state.paths, |p| (p.0 - rect.x as f32, p.1 - rect.y as f32));
    work.selection_changed = true;

    let mut removed = Vec::new();
    for layer in &mut work.state.layers {
        layer.offset = Point { x: layer.offset.x.saturating_sub(rect.x), y: layer.offset.y.saturating_sub(rect.y) };
        layer.generation = crate::state::next_gen();
        if !delete_pixels || layer.locked {
            continue;
        }
        // 圖層與新畫布相交的部分(文件座標 = 新座標)。
        let (off, size) = (layer.offset, layer.size);
        let x0 = off.x.clamp(0, w);
        let y0 = off.y.clamp(0, h);
        let x1 = off.x.saturating_add(size.w as i32).clamp(0, w);
        let y1 = off.y.saturating_add(size.h as i32).clamp(0, h);
        if x1 > x0 && y1 > y0 {
            let keep = Rect::new(x0 - off.x, y0 - off.y, (x1 - x0) as u32, (y1 - y0) as u32);
            crate::layermask::both(layer, |l, _| {
                resize_layer(l, keep);
                Ok(())
            })?;
        } else {
            removed.push(layer.id);
        }
    }
    for id in removed {
        work.state.layers.retain(|l| l.id != id);
        if work.state.active == Some(id) {
            work.state.active = work.state.layers.first().map(|l| l.id);
        }
    }
    for g in &mut work.state.guides {
        g.position = g.position.saturating_sub(match g.orientation {
            Orientation::Horizontal => rect.y,
            Orientation::Vertical => rect.x,
        });
    }
    work.state.guides.retain(|g| {
        let max = match g.orientation {
            Orientation::Horizontal => h,
            Orientation::Vertical => w,
        };
        (0..=max).contains(&g.position)
    });
    // `gimp_image_crop`:移到新原點,落在新畫布外(超過邊長才算,同 GIMP 的 `> width`)的取樣點移除。
    for p in &mut work.state.sample_points {
        (p.x, p.y) = (p.x - rect.x, p.y - rect.y);
    }
    work.state.sample_points.retain(|p| (0..=w).contains(&p.x) && (0..=h).contains(&p.y));
    work.resized = true;
    work.cropped = Some(rect);
    work.mark_dirty(Rect::new(0, 0, rect.w, rect.h));
    work.mark_structure();
    Ok(())
}

/// 圖層縮成 `keep`(圖層座標;可超出舊範圍,超出的部分透明):大小換成 `keep` 的大小,位移加上 `keep` 的左上角。
pub fn resize_layer(layer: &mut Layer, keep: Rect) {
    let t = STORE_TILE as i32;
    let new_local = Rect::new(0, 0, keep.w, keep.h);
    let mut tiles = std::collections::HashMap::new();
    let bpp = layer.bpp;
    let mut run = vec![0u8; STORE_TILE as usize * bpp];
    for c in Layer::coords_in(new_local) {
        let tr = Layer::tile_rect(c);
        let x_end = (tr.x + t).min(keep.w as i32);
        let y_end = (tr.y + t).min(keep.h as i32);
        let n = (x_end - tr.x) as usize;
        let mut data = vec![0u8; (t * t) as usize * bpp];
        for y in tr.y..y_end {
            read_run(&layer.tiles, keep.x + tr.x, keep.y + y, &mut run[..n * bpp], bpp);
            let row = ((y - tr.y) * t) as usize * bpp;
            data[row..row + n * bpp].copy_from_slice(&run[..n * bpp]);
        }
        if data.iter().any(|&b| b != 0) {
            tiles.insert(TileCoord { tx: c.tx, ty: c.ty }, TileData::from(data));
        }
    }
    layer.tiles = tiles;
    layer.offset = Point { x: layer.offset.x + keep.x, y: layer.offset.y + keep.y };
    layer.size = Size { w: keep.w, h: keep.h };
    layer.generation = crate::state::next_gen();
}

/// 把 `keep`(圖層座標)以外的像素填成 `px`。
pub fn fill_outside(layer: &mut Layer, keep: Rect, px: &[u8]) {
    let bpp = layer.bpp;
    let t = STORE_TILE as i32;
    let (w, h) = (layer.size.w as i32, layer.size.h as i32);
    let (x0, y0) = (keep.x.max(0), keep.y.max(0));
    let (x1, y1) = (keep.x.saturating_add(keep.w as i32).min(w), keep.y.saturating_add(keep.h as i32).min(h));
    for c in Layer::coords_in(layer.local_rect()) {
        let (ox, oy) = (c.tx * t, c.ty * t);
        // 整塊都在舊範圍內的不用寫。
        if ox >= x0 && oy >= y0 && (ox + t).min(w) <= x1 && (oy + t).min(h) <= y1 {
            continue;
        }
        let tile = layer.tile_for_write(c);
        for ly in 0..t.min(h - oy) {
            for lx in 0..t.min(w - ox) {
                let (x, y) = (ox + lx, oy + ly);
                if x < x0 || y < y0 || x >= x1 || y >= y1 {
                    let i = ((ly * t + lx) as usize) * bpp;
                    tile[i..i + bpp].copy_from_slice(px);
                }
            }
        }
    }
}

/// 讓沒有 Alpha 色版的圖層變回不透明:Alpha 為 0 的像素填 `px`(一個不透明像素的儲存位元組,背景色),
/// 其餘 Alpha 不到滿的把 Alpha 設成滿(顏色不動)。未配置的分塊(= 全透明)也補上。
pub fn make_opaque(layer: &mut Layer, px: &[u8]) {
    let bpp = layer.bpp;
    let alpha = bpp / 4; // Alpha 是每個像素最後的 1/4 個位元組(8 位元 1 個、16 位元 2 個、浮點 4 個)
    let full: &[u8] = &px[bpp - alpha..];
    let t = STORE_TILE as i32;
    let (w, h) = (layer.size.w as i32, layer.size.h as i32);
    for c in Layer::coords_in(layer.local_rect()) {
        let (ox, oy) = (c.tx * t, c.ty * t);
        let tile = layer.tile_for_write(c);
        for ly in 0..t.min(h - oy) {
            for lx in 0..t.min(w - ox) {
                let i = ((ly * t + lx) as usize) * bpp;
                let a = &mut tile[i + bpp - alpha..i + bpp];
                if a.iter().all(|&b| b == 0) {
                    tile[i..i + bpp].copy_from_slice(px);
                } else if *a != *full {
                    a.copy_from_slice(full);
                }
            }
        }
    }
}
