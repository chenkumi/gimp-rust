//! 影像與圖層的翻轉、旋轉(90° 的倍數,像素只搬移、不重採樣)。
//!
//! 移植自 GIMP(GPL-3.0-or-later):
//! - `app/core/gimpimage-flip.c` 的 `gimp_image_flip` / `gimp_image_flip_guides`:軸是影像中心,參考線位置 `W - p`,
//!   落在 `[0, W]` 之外的移除。
//! - `app/core/gimpimage-rotate.c` 的 `gimp_image_rotate` / `gimp_image_rotate_item_offset` / `gimp_image_rotate_guides`:
//!   90° 與 270° 時畫布寬高對調,解析度不同時 x、y 也對調;圖層新位移 `(H - y - 新寬, x)`(90°)或 `(y, W - x - 新高)`(270°)。
//! - `app/actions/drawable-commands.c` 的 `drawable_flip_cmd_callback` / `drawable_rotate_cmd_callback`
//!   與 `app/core/gimpdrawable-transform.c` 的 `gimp_drawable_transform_rotate_point`:圖層翻轉、旋轉以圖層中心為軸,
//!   不看選取;旋轉後的位移用 `RINT`(四捨六入五成雙)。
//!
//! 路徑的錨點與控制柄跟著變換(`gimp_item_flip` / `gimp_item_rotate` 對路徑的結果),落在畫布外的保留。
//! 取樣點同樣跟著變換(`gimp_image_flip_sample_points` / `gimp_image_rotate_sample_points`)。

use std::sync::Arc;

use gimp_engine::{EngineError, Guide, Orientation, Point, Rect, Result, Rotation, Size, TileCoord};

use crate::apply::Work;
use crate::flip::flip_layer;
use crate::selection::Selection;
use crate::transform::Matrix;
use gimp_engine::command::TransformResize;
use crate::state::{next_gen, Layer, TileData, STORE_TILE};

/// 影像層級的一個變換。
#[derive(Clone, Copy, Debug)]
pub enum ImageOp {
    /// 水平翻轉(左右)。
    FlipH,
    /// 垂直翻轉(上下)。
    FlipV,
    Rot(Rotation),
}

impl ImageOp {
    pub fn from_flip(horizontal: bool) -> Self {
        if horizontal { ImageOp::FlipH } else { ImageOp::FlipV }
    }

    /// 90° 與 270° 會對調寬高。
    fn swaps_axes(self) -> bool {
        matches!(self, ImageOp::Rot(Rotation::Cw90 | Rotation::Ccw90))
    }

    /// 舊影像(`size`)的矩形 `r` 變換後的位置(新影像座標)。圖層位移、選取範圍都走這個。
    fn map_rect(self, size: Size, r: Rect) -> Rect {
        let (w, h) = (size.w as i32, size.h as i32);
        match self {
            ImageOp::FlipH => Rect::new(w - (r.x + r.w as i32), r.y, r.w, r.h),
            ImageOp::FlipV => Rect::new(r.x, h - (r.y + r.h as i32), r.w, r.h),
            ImageOp::Rot(Rotation::Cw90) => Rect::new(h - r.y - r.h as i32, r.x, r.h, r.w),
            ImageOp::Rot(Rotation::Ccw90) => Rect::new(r.y, w - r.x - r.w as i32, r.h, r.w),
            ImageOp::Rot(Rotation::Half) => Rect::new(w - (r.x + r.w as i32), h - (r.y + r.h as i32), r.w, r.h),
        }
    }

    /// 新影像座標 `(x', y')` 的像素來自舊影像的哪一點(`old` 是舊尺寸)。
    fn source_of(self, old: Size, x: i32, y: i32) -> (i32, i32) {
        let (w, h) = (old.w as i32, old.h as i32);
        match self {
            ImageOp::FlipH => (w - 1 - x, y),
            ImageOp::FlipV => (x, h - 1 - y),
            ImageOp::Rot(Rotation::Cw90) => (y, h - 1 - x),
            ImageOp::Rot(Rotation::Ccw90) => (w - 1 - y, x),
            ImageOp::Rot(Rotation::Half) => (w - 1 - x, h - 1 - y),
        }
    }

    /// 舊影像座標的一點(連續座標)變換後的位置。
    fn map_point(self, size: Size, p: (f32, f32)) -> (f32, f32) {
        let (w, h) = (size.w as f32, size.h as f32);
        match self {
            ImageOp::FlipH => (w - p.0, p.1),
            ImageOp::FlipV => (p.0, h - p.1),
            ImageOp::Rot(Rotation::Cw90) => (h - p.1, p.0),
            ImageOp::Rot(Rotation::Ccw90) => (p.1, w - p.0),
            ImageOp::Rot(Rotation::Half) => (w - p.0, h - p.1),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ImageOp::FlipH => "Flip Image Horizontally",
            ImageOp::FlipV => "Flip Image Vertically",
            ImageOp::Rot(Rotation::Cw90) => "Rotate Image 90° clockwise",
            ImageOp::Rot(Rotation::Ccw90) => "Rotate Image 90° counter-clockwise",
            ImageOp::Rot(Rotation::Half) => "Rotate Image 180°",
        }
    }
}

/// 參考線跟著影像變換(`gimp_image_flip_guides`、`gimp_image_rotate_guides`);`size` 是變換**前**的影像尺寸。
/// 變換後落在新畫布之外的移除。
pub fn map_guides(guides: &mut Vec<Guide>, op: ImageOp, size: Size) {
    let (w, h) = (size.w as i32, size.h as i32);
    let new = if op.swaps_axes() { Size { w: size.h, h: size.w } } else { size };
    for g in guides.iter_mut() {
        let p = g.position;
        let (orientation, position) = match (op, g.orientation) {
            (ImageOp::FlipH, Orientation::Vertical) => (Orientation::Vertical, w - p),
            (ImageOp::FlipV, Orientation::Horizontal) => (Orientation::Horizontal, h - p),
            (ImageOp::FlipH | ImageOp::FlipV, o) => (o, p),
            (ImageOp::Rot(Rotation::Cw90), Orientation::Horizontal) => (Orientation::Vertical, h - p),
            (ImageOp::Rot(Rotation::Cw90), Orientation::Vertical) => (Orientation::Horizontal, p),
            (ImageOp::Rot(Rotation::Ccw90), Orientation::Horizontal) => (Orientation::Vertical, p),
            (ImageOp::Rot(Rotation::Ccw90), Orientation::Vertical) => (Orientation::Horizontal, w - p),
            (ImageOp::Rot(Rotation::Half), Orientation::Horizontal) => (Orientation::Horizontal, h - p),
            (ImageOp::Rot(Rotation::Half), Orientation::Vertical) => (Orientation::Vertical, w - p),
        };
        g.orientation = orientation;
        g.position = position;
    }
    guides.retain(|g| {
        let max = if g.orientation == Orientation::Horizontal { new.h } else { new.w } as i32;
        (0..=max).contains(&g.position)
    });
}

/// 圖層的像素換成 `size` 大小的 `data`(圖層儲存格式;全零的分塊不配置)。
pub fn set_pixels(layer: &mut Layer, size: Size, data: &[u8]) {
    let bpp = layer.bpp;
    let (w, h) = (size.w as i32, size.h as i32);
    layer.size = size;
    layer.tiles.clear();
    for coord in Layer::coords_in(Rect::new(0, 0, size.w, size.h)) {
        let tr = Layer::tile_rect(coord);
        let (x1, y1) = ((tr.x + tr.w as i32).min(w), (tr.y + tr.h as i32).min(h));
        let n = (x1 - tr.x) as usize * bpp;
        let mut tile = vec![0u8; (STORE_TILE * STORE_TILE) as usize * bpp];
        for y in tr.y..y1 {
            let src = ((y * w + tr.x) as usize) * bpp;
            let dst = ((y - tr.y) as usize * STORE_TILE as usize) * bpp;
            tile[dst..dst + n].copy_from_slice(&data[src..src + n]);
        }
        if tile.iter().any(|&b| b != 0) {
            layer.tiles.insert(TileCoord { tx: coord.tx, ty: coord.ty }, TileData::from(tile));
        }
    }
    layer.generation = next_gen();
}

/// 把圖層像素旋轉 90° 的倍數(位移不動,呼叫端另外設)。
fn rotate_pixels(layer: &mut Layer, rotation: Rotation) {
    let old = layer.size;
    let bpp = layer.bpp;
    let src = crate::layer_pixels(layer).data;
    let new = if rotation == Rotation::Half { old } else { Size { w: old.h, h: old.w } };
    let op = ImageOp::Rot(rotation);
    let mut out = vec![0u8; src.len()];
    for y in 0..new.h as i32 {
        for x in 0..new.w as i32 {
            let (sx, sy) = op.source_of(old, x, y);
            let s = (sy as usize * old.w as usize + sx as usize) * bpp;
            let d = (y as usize * new.w as usize + x as usize) * bpp;
            out[d..d + bpp].copy_from_slice(&src[s..s + bpp]);
        }
    }
    set_pixels(layer, new, &out);
}

/// 隱藏的圖層也要能翻(`flip_layer` 為了翻轉工具拒絕隱藏的圖層)。
fn flip_any(layer: &mut Layer, horizontal: bool) -> Result<Rect> {
    let visible = std::mem::replace(&mut layer.visible, true);
    let r = flip_layer(layer, horizontal);
    layer.visible = visible;
    r
}

/// 影像層級變換:所有圖層、選取、參考線與(90° 時)尺寸、解析度。
pub fn transform_image(work: &mut Work, op: ImageOp) -> Result<()> {
    let old = work.state.size;
    let new = if op.swaps_axes() { Size { w: old.h, h: old.w } } else { old };
    for layer in &mut work.state.layers {
        let target = op.map_rect(old, layer.doc_rect());
        crate::layermask::both(layer, |l, _| {
            match op {
                ImageOp::FlipH => drop(flip_any(l, true)?),
                ImageOp::FlipV => drop(flip_any(l, false)?),
                ImageOp::Rot(r) => rotate_pixels(l, r),
            }
            Ok(())
        })?;
        layer.offset = Point { x: target.x, y: target.y };
        layer.generation = next_gen();
    }
    if let Some(sel) = work.state.selection.take() {
        let area = op.map_rect(old, sel.bounds());
        work.state.selection = Selection::from_fn(new, area, |x, y| {
            let (sx, sy) = op.source_of(old, x, y);
            sel.get(sx, sy)
        })
        .map(Arc::new);
        work.selection_changed = true;
    }
    crate::channel::map_all(&mut work.state.channels, |sel| {
        let area = op.map_rect(old, sel.bounds());
        Selection::from_fn(new, area, |x, y| {
            let (sx, sy) = op.source_of(old, x, y);
            sel.get(sx, sy)
        })
    });
    map_guides(&mut work.state.guides, op, old);
    crate::path::map_all(&mut work.state.paths, |p| op.map_point(old, p));
    // 取樣點:翻轉時落在畫布外的移除(`gimp_image_flip_sample_points`),旋轉不移除(`gimp_image_rotate_sample_points`)。
    for p in &mut work.state.sample_points {
        let (x, y) = op.map_point(old, (p.x as f32, p.y as f32));
        (p.x, p.y) = (x as i32, y as i32);
    }
    if matches!(op, ImageOp::FlipH | ImageOp::FlipV) {
        work.state.sample_points.retain(|p| p.x >= 0 && p.y >= 0 && p.x < old.w as i32 && p.y < old.h as i32);
    }
    if op.swaps_axes() {
        work.state.size = new;
        let r = &mut work.state.resolution;
        std::mem::swap(&mut r.x, &mut r.y);
    }
    work.xform = Some((op, old));
    work.resized = true;
    work.mark_dirty(Rect::new(0, 0, new.w, new.h));
    work.mark_structure();
    Ok(())
}

/// 文字內容丟掉,留下像素(`gimp_rasterizable_rasterize`;未對齊:GIMP 3 可以再還原成文字圖層,這裡只能 Undo)。
pub fn rasterize(layer: &mut Layer) {
    if layer.text.is_some() || layer.link.is_some() {
        layer.rasterized = Some(std::sync::Arc::new(crate::state::Rasterized { kind: layer.kind.clone(), text: layer.text.take(), link: layer.link.take(), size: layer.size }));
        layer.kind = gimp_engine::LayerKind::Raster;
        layer.generation = next_gen();
    }
}

/// 參考線跟著任意的仿射變換。
pub fn turn_guides(guides: &mut Vec<Guide>, m: &[f64; 6], old: Size, new: Size) {
    transform_guides(guides, &|x, y| Some((m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])), old, new);
}

/// `gimp_image_transform_guides`:取線上兩點變換,依較接近水平或垂直決定新方向,落在新畫布外(或地平線後)的移除。
fn transform_guides(guides: &mut Vec<Guide>, map: &dyn Fn(f64, f64) -> Option<(f64, f64)>, old: Size, new: Size) {
    guides.retain_mut(|g| {
        let p = g.position as f64;
        let ends = match g.orientation {
            Orientation::Horizontal => (map(0.0, p), map(old.w as f64 / 2.0, p)),
            Orientation::Vertical => (map(p, 0.0), map(p, old.h as f64 / 2.0)),
        };
        let (Some(a), Some(b)) = ends else { return false };
        let (orientation, at, max) = if (b.0 - a.0).abs() >= (b.1 - a.1).abs() {
            (Orientation::Horizontal, b.1.round(), new.h)
        } else {
            (Orientation::Vertical, b.0.round(), new.w)
        };
        (g.orientation, g.position) = (orientation, at as i32);
        (0.0..=max as f64).contains(&at)
    });
}

/// 整張影像繞中心順時針轉 `degrees` 度,畫布取旋轉後的外框(`gimp_image_transform` + `GIMP_TRANSFORM_RESIZE_ADJUST`)。
pub fn rotate_image_by(work: &mut Work, degrees: f32, interpolation: gimp_engine::Interpolation) -> Result<()> {
    if !degrees.is_finite() {
        return Err(EngineError::InvalidArgument { name: "degrees".into(), reason: "not a number".into() });
    }
    if degrees.rem_euclid(360.0) == 0.0 {
        return Ok(());
    }
    let old = work.state.size;
    let (sin, cos) = (degrees as f64).to_radians().sin_cos();
    let (cx, cy) = (old.w as f64 / 2.0, old.h as f64 / 2.0);
    let turn = [cos, sin, -sin, cos, cx - cos * cx + sin * cy, cy - sin * cx - cos * cy];
    transform_image_by(work, &crate::transform::affine(&turn), interpolation, TransformResize::Adjust)
}

/// `gimp_image_transform`:所有圖層、遮罩、選取、通道、路徑、參考線與取樣點跟著 `matrix`(正向)走。
/// 圖層一律取變形後的外框;`resize` 決定畫布,選取與通道跟著畫布。
pub fn transform_image_by(work: &mut Work, matrix: &Matrix, interpolation: gimp_engine::Interpolation, resize: TransformResize) -> Result<()> {
    let past = || EngineError::NotAllowed("the transformation goes past the horizon".into());
    let old = work.state.size;
    let canvas = Rect::new(0, 0, old.w, old.h);
    if crate::transform::polygon(matrix, canvas).is_empty() {
        return Err(past());
    }
    let bounds = match resize {
        TransformResize::Adjust => crate::transform::transformed_bounds(matrix, canvas),
        TransformResize::Clip => canvas,
        resize => {
            let (w, h) = (old.w as f64, old.h as f64);
            let corners = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| crate::transform::map(matrix, x, y));
            let [Some(a), Some(b), Some(c), Some(d)] = corners else { return Err(past()) };
            crate::transform_resize::boundary(canvas, [a, b, c, d], resize)
        }
    };
    let new = Size { w: bounds.w, h: bounds.h };
    if new.w as u64 * new.h as u64 > 1 << 29 {
        return Err(EngineError::NotAllowed("the transformed image is too large".into()));
    }
    // 平移到新畫布:x′ − bx(分子減去 bx·w)。
    let mut full = *matrix;
    for (row, origin) in [(0, bounds.x as f64), (1, bounds.y as f64)] {
        full[row] -= origin * full[6];
        full[row + 2] -= origin * full[7];
        full[row + 4] -= origin * full[8];
    }
    let point = |x: f64, y: f64| crate::transform::map(&full, x, y);
    // 路徑不裁切:有點越過地平線就整個拒絕。
    let behind = std::cell::Cell::new(false);
    crate::path::map_all(&mut work.state.paths, |p| {
        point(p.0 as f64, p.1 as f64).map_or_else(
            || {
                behind.set(true);
                p
            },
            |q| (q.0 as f32, q.1 as f32),
        )
    });
    if behind.get() {
        return Err(past());
    }
    let affine = (full[6] == 0.0 && full[7] == 0.0).then(|| [full[0], full[1], full[2], full[3], full[4], full[5]].map(|v| v / full[8]));
    let light = work.state.light();
    for layer in &mut work.state.layers {
        rasterize(layer);
        // GIMP 連鎖定與隱藏的圖層一起轉。
        let (locked, visible) = (std::mem::replace(&mut layer.locked, false), std::mem::replace(&mut layer.visible, true));
        let done = crate::layermask::both(layer, |l, is_mask| {
            let light = if is_mask { crate::linear::Light::Off } else { light };
            crate::transform::transform_layer(l, None, &full, interpolation, light, None, Default::default()).map(drop)
        });
        (layer.locked, layer.visible) = (locked, visible);
        done?;
        layer.generation = next_gen();
    }
    let warp = |sel: &Selection| match affine {
        Some(m) => sel.transformed_into(new, &m, interpolation),
        None => sel.warped_into(new, &full, interpolation),
    };
    if let Some(sel) = work.state.selection.take() {
        work.state.selection = warp(&sel).map(Arc::new);
        work.selection_changed = true;
    }
    crate::channel::map_all(&mut work.state.channels, warp);
    transform_guides(&mut work.state.guides, &point, old, new);
    work.state.sample_points.retain_mut(|p| {
        let Some(q) = point(p.x as f64, p.y as f64) else { return false };
        (p.x, p.y) = (q.0.round() as i32, q.1.round() as i32);
        p.x >= 0 && p.y >= 0 && p.x < new.w as i32 && p.y < new.h as i32
    });
    work.state.size = new;
    work.turned = affine.map(|m| (m, old, new));
    work.resized = true;
    work.mark_dirty(Rect::new(0, 0, new.w, new.h));
    work.mark_structure();
    Ok(())
}

/// Layer > Transform > Flip:整個圖層、不看選取,軸是圖層中心(位移不變)。
pub fn flip_whole_layer(layer: &mut Layer, horizontal: bool) -> Result<Rect> {
    if layer.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    flip_any(layer, horizontal)
}

/// Layer > Transform > Rotate:整個圖層、不看選取,繞圖層中心轉;回傳變動的文件範圍(轉前轉後的聯集)。
pub fn rotate_whole_layer(layer: &mut Layer, rotation: Rotation) -> Result<Rect> {
    if layer.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    let before = layer.doc_rect();
    let (ox, oy) = (layer.offset.x as f64, layer.offset.y as f64);
    let (w, h) = (layer.size.w as f64, layer.size.h as f64);
    let (cx, cy) = (ox + w / 2.0, oy + h / 2.0);
    // `gimp_drawable_transform_rotate_point`:取舊圖層的一個角,轉後就是新圖層的左上角。
    let rint = f64::round_ties_even;
    let (nx, ny) = match rotation {
        Rotation::Cw90 => (rint(cx - (oy + h) + cy), rint(cy + ox - cx)),
        Rotation::Half => (rint(cx - ((ox + w) - cx)), rint(cy - ((oy + h) - cy))),
        Rotation::Ccw90 => (rint(cx + oy - cy), rint(cy - (ox + w) + cx)),
    };
    rotate_pixels(layer, rotation);
    layer.offset = Point { x: nx as i32, y: ny as i32 };
    let after = layer.doc_rect();
    Ok(crate::apply::union(Some(before), after).expect("a layer has an area"))
}
