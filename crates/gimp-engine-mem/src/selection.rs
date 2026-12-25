//! 選取遮罩:單通道 8 位元,文件座標,稀疏分塊 + Copy-on-Write。
//!
//! - 分塊沿用圖層的儲存分塊尺寸([`STORE_TILE`]),但座標系是**文件**座標,與圖層位移無關。
//! - 沒有分塊的地方一律是 `outside`(0 或 255)。反選與全選因此不必配置整張遮罩。
//! - 整塊都是同一個值的分塊存成 [`MaskTile::Solid`](只有一個位元組),大矩形選取只在邊緣配置資料。
//! - `State` 以 `Option<Arc<Selection>>` 持有:`None` = 沒有選取(寫入不受限);Undo 快照靠 `Arc` 共享,不複製遮罩。
//! - 結果為「全空」的遮罩一律正規化成 `None`(GIMP 的行為:沒有選取 = 全部可編輯)。
//!
//! ## 與 GIMP 對齊的部分
//!
//! 下列行為移植自 GIMP(原始碼為 GPL-3.0-or-later,這些函式是演算法的逐步移植,所以屬於衍生著作):
//! - 橢圓選取的抗鋸齒:`app/gegl/gimp-gegl-mask-combine.cc` 的 `gimp_gegl_mask_combine_ellipse_rect`
//!   (有號距離的近似、列內分段、角落與中線像素的修正),見 [`Selection::ellipse`]。
//! - 魔術棒:`app/core/gimppickable-contiguous-region.cc` 的 `pixel_difference`、`find_contiguous_region`、
//!   `gimp_pickable_contiguous_region_by_color`:顏色差取 RGB 通道最大差(**不含 alpha**),
//!   完全透明的像素預設不選,起點是透明時改比 alpha,抗鋸齒在 1.0 到 1.5 倍門檻之間線性漸層,見 [`Selection::wand`]。
//! - 選取的組合:`gimp_gegl_mask_combine_buffer`:加 = 相加截斷、減 = 相減截斷、交集 = 取小,見 [`Selection::combine`]。

use crate::linear::Light;
use crate::linear;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gimp_engine::command::{BorderStyle, SelectCriterion, SelectionOp, WandOptions};
use gimp_engine::{Point, Rect, Size, TileCoord};

use crate::apply::intersect;
use crate::state::{Layer, STORE_TILE};

const T: i32 = STORE_TILE as i32;
const N: usize = (STORE_TILE * STORE_TILE) as usize;
/// GIMP 的 `EPSILON`。
const EPSILON: f32 = 1e-6;

#[derive(Clone, Debug)]
pub enum MaskTile {
    Solid(u8),
    /// `STORE_TILE`² 個位元組,列優先。
    Data(Arc<[u8]>),
}

impl MaskTile {
    fn at(&self, i: usize) -> u8 {
        match self {
            MaskTile::Solid(v) => *v,
            MaskTile::Data(d) => d[i],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Selection {
    size: Size,
    outside: u8,
    tiles: HashMap<TileCoord, MaskTile>,
    /// 非零像素的緊密外框(文件座標,已裁在文件範圍內)。
    bounds: Rect,
}

impl Selection {
    /// 有配置像素的分塊數(單一值的分塊只佔一個位元組,不算)。
    pub(crate) fn stored_tiles(&self) -> usize {
        self.tiles.values().filter(|t| !matches!(t, MaskTile::Solid(_))).count()
    }
}

/// GIMP 的遮罩組合(`gimp_gegl_mask_combine_buffer`):加 = 相加、減 = 相減(皆截斷在 0..1),交集 = 取小。
fn op_px(op: SelectionOp, a: u8, b: u8) -> u8 {
    match op {
        SelectionOp::Replace => b,
        SelectionOp::Add => a.saturating_add(b),
        SelectionOp::Subtract => a.saturating_sub(b),
        SelectionOp::Intersect => a.min(b),
    }
}

/// 把 0..1 的浮點遮罩值量化成 8 位元。
fn q8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// 逐步組出一個遮罩,`finish` 時正規化並算外框。
struct Builder {
    size: Size,
    outside: u8,
    tiles: HashMap<TileCoord, MaskTile>,
}

impl Builder {
    fn new(size: Size, outside: u8) -> Self {
        Self { size, outside, tiles: HashMap::new() }
    }

    fn set(&mut self, c: TileCoord, t: MaskTile) {
        self.tiles.insert(c, t);
    }

    /// 正規化:相同值的資料分塊變 `Solid`,與 `outside` 相同的分塊丟掉;全空回傳 `None`。
    fn finish(self) -> Option<Selection> {
        let Builder { size, outside, tiles } = self;
        let doc = Rect::new(0, 0, size.w, size.h);
        let mut out = HashMap::new();
        let mut bounds: Option<Rect> = None;
        let mut grow = |r: Rect| {
            bounds = Some(match bounds {
                None => r,
                Some(b) => {
                    let (x0, y0) = (b.x.min(r.x), b.y.min(r.y));
                    let (x1, y1) = ((b.x + b.w as i32).max(r.x + r.w as i32), (b.y + b.h as i32).max(r.y + r.h as i32));
                    Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)
                }
            })
        };
        for (c, t) in tiles {
            let t = match t {
                MaskTile::Data(d) if d.iter().all(|&v| v == d[0]) => MaskTile::Solid(d[0]),
                t => t,
            };
            if let MaskTile::Solid(v) = t {
                if v == outside {
                    continue;
                }
            }
            let tr = intersect(Layer::tile_rect(c), doc);
            if tr.is_empty() {
                continue;
            }
            match &t {
                MaskTile::Solid(v) => {
                    if *v != 0 {
                        grow(tr);
                    }
                }
                MaskTile::Data(d) => {
                    let base = Layer::tile_rect(c);
                    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                    for y in tr.y..tr.y + tr.h as i32 {
                        let row = ((y - base.y) * T) as usize;
                        for x in tr.x..tr.x + tr.w as i32 {
                            if d[row + (x - base.x) as usize] != 0 {
                                x0 = x0.min(x);
                                x1 = x1.max(x);
                                y0 = y0.min(y);
                                y1 = y1.max(y);
                            }
                        }
                    }
                    if x1 >= x0 {
                        grow(Rect::new(x0, y0, (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32));
                    }
                }
            }
            out.insert(c, t);
        }
        if outside != 0 {
            // 範圍外全選:外框是整個文件(被排除的洞不會縮小外框)。
            bounds = Some(doc);
        }
        let bounds = bounds?;
        Some(Selection { size, outside, tiles: out, bounds })
    }
}

impl Selection {
    #[allow(dead_code)]
    pub fn size(&self) -> Size {
        self.size
    }

    /// 非零像素的外框(文件座標)。
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// 配置的分塊數(測試用,證明稀疏)。
    #[allow(dead_code)]
    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    /// 配置了像素資料(非 `Solid`)的分塊數。
    #[allow(dead_code)]
    pub fn data_tile_count(&self) -> usize {
        self.tiles.values().filter(|t| matches!(t, MaskTile::Data(_))).count()
    }

    fn empty(size: Size) -> Self {
        Self { size, outside: 0, tiles: HashMap::new(), bounds: Rect::new(0, 0, 0, 0) }
    }

    /// 全選。
    pub fn all(size: Size) -> Self {
        Self { size, outside: 255, tiles: HashMap::new(), bounds: Rect::new(0, 0, size.w, size.h) }
    }

    fn tile(&self, c: TileCoord) -> MaskTile {
        self.tiles.get(&c).cloned().unwrap_or(MaskTile::Solid(self.outside))
    }

    /// 文件座標 `(x, y)` 的遮罩值。
    pub fn get(&self, x: i32, y: i32) -> u8 {
        let c = TileCoord { tx: x.div_euclid(T), ty: y.div_euclid(T) };
        match self.tiles.get(&c) {
            None => self.outside,
            Some(MaskTile::Solid(v)) => *v,
            Some(MaskTile::Data(d)) => d[(y.rem_euclid(T) * T + x.rem_euclid(T)) as usize],
        }
    }

    /// 把文件座標 `rect` 內的遮罩值複製進 `out`(`rect.w * rect.h` 個位元組,列優先)。
    pub fn fill_mask(&self, rect: Rect, out: &mut [u8]) {
        debug_assert_eq!(out.len(), (rect.w * rect.h) as usize);
        for c in Layer::coords_in(rect) {
            let tr = Layer::tile_rect(c);
            let part = intersect(rect, tr);
            let tile = self.tile(c);
            for y in part.y..part.y + part.h as i32 {
                let dst = ((y - rect.y) as usize) * rect.w as usize + (part.x - rect.x) as usize;
                let n = part.w as usize;
                match &tile {
                    MaskTile::Solid(v) => out[dst..dst + n].fill(*v),
                    MaskTile::Data(d) => {
                        let src = ((y - tr.y) * T + (part.x - tr.x)) as usize;
                        out[dst..dst + n].copy_from_slice(&d[src..src + n]);
                    }
                }
            }
        }
    }

    /// 反選。結果為空時回傳 `None`。
    pub fn invert(&self) -> Option<Selection> {
        let mut b = Builder::new(self.size, 255 - self.outside);
        for (c, t) in &self.tiles {
            b.set(
                *c,
                match t {
                    MaskTile::Solid(v) => MaskTile::Solid(255 - v),
                    MaskTile::Data(d) => MaskTile::Data(d.iter().map(|v| 255 - v).collect::<Vec<u8>>().into()),
                },
            );
        }
        b.finish()
    }

    /// 矩形選取(整數座標,邊緣不抗鋸齒)。完全在內的分塊只存一個位元組。
    pub fn rect(size: Size, r: Rect) -> Option<Selection> {
        let r = intersect(r, Rect::new(0, 0, size.w, size.h));
        if r.is_empty() {
            return None;
        }
        let mut b = Builder::new(size, 0);
        for c in Layer::coords_in(r) {
            let tr = Layer::tile_rect(c);
            let part = intersect(r, tr);
            if part == tr {
                b.set(c, MaskTile::Solid(255));
            } else {
                let mut d = vec![0u8; N];
                for y in part.y..part.y + part.h as i32 {
                    let row = ((y - tr.y) * T + (part.x - tr.x)) as usize;
                    d[row..row + part.w as usize].fill(255);
                }
                b.set(c, MaskTile::Data(d.into()));
            }
        }
        b.finish()
    }

    /// 橢圓選取(內切於 `r`),演算法移植自 GIMP 的 `gimp_gegl_mask_combine_ellipse_rect`(`rx = w/2`、`ry = h/2`)。
    pub fn ellipse(size: Size, r: Rect, antialias: bool) -> Option<Selection> {
        Self::ellipse_rect(size, r, r.w as f64 / 2.0, r.h as f64 / 2.0, antialias)
    }

    /// 圓角矩形 / 橢圓:`rx`、`ry` 是四個角的橢圓半徑(上限為寬高的一半)。半徑趨近 0 時退化成矩形。
    pub fn ellipse_rect(size: Size, r: Rect, rx: f64, ry: f64, antialias: bool) -> Option<Selection> {
        if r.is_empty() {
            return None;
        }
        if rx <= EPSILON as f64 || ry <= EPSILON as f64 {
            return Self::rect(size, r);
        }
        let g = EllipseGeom::new(r, rx, ry);
        Self::from_rows(size, r, move |y, x0, out| {
            let n = out.len() as i32;
            if antialias {
                let v = g.y_to_v(y as f64 + 0.5);
                let u0 = g.v_to_u(v - 0.5);
                let u1 = g.v_to_u(v + 0.5);
                let a = ((g.u_to_x_left(u0).floor() as i32) - x0).clamp(0, n);
                let b = ((g.u_to_x_left(u1).ceil() as i32) - x0).clamp(a, n);
                let a2 = ((g.u_to_x_right(u1).floor() as i32) - x0).clamp(b, n);
                let b2 = ((g.u_to_x_right(u0).ceil() as i32) - x0).clamp(a2, n);
                for i in 0..n {
                    out[i as usize] = if i < a {
                        0
                    } else if i < b || (i >= a2 && i < b2) {
                        q8(g.pixel_value(x0 + i, y) as f32)
                    } else if i < a2 {
                        255
                    } else {
                        0
                    };
                }
            } else {
                let (xl, xr) = g.range(y as f64 + 0.5);
                let a = ((xl - 0.5).ceil() as i32 - x0).clamp(0, n);
                let b = ((xr + 0.5).floor() as i32 - x0).clamp(a, n);
                for i in 0..n {
                    out[i as usize] = if i >= a && i < b { 255 } else { 0 };
                }
            }
        })
    }

    /// 整個遮罩平移 `(dx, dy)`。對應 `gimp_channel_translate`(`app/core/gimpchannel.c`):只保留與畫布相交的部分,
    /// 超出的被裁掉,空出來的地方是 0;位移已是整數(呼叫端用 `SIGNED_ROUND` 取整)。結果為空時回傳 `None`。
    pub fn translate(&self, dx: i32, dy: i32) -> Option<Selection> {
        let b = self.bounds;
        let area = Rect::new(b.x.saturating_add(dx), b.y.saturating_add(dy), b.w, b.h);
        let canvas = Rect::new(0, 0, self.size.w, self.size.h);
        Self::from_rows(self.size, area, |y, x0, out| {
            let sy = y - dy;
            for (i, o) in out.iter_mut().enumerate() {
                let sx = x0 + i as i32 - dx;
                let inside = sx >= canvas.x && sy >= canvas.y && sx < canvas.w as i32 && sy < canvas.h as i32;
                *o = if inside { self.get(sx, sy) } else { 0 };
            }
        })
    }

    /// 以 `m`(文件座標,正向)變形遮罩:目的像素中心反推回來源取樣(`None` 取最近的像素,`Linear` 雙線性,
    /// 其餘與圖層變形相同的取樣器),畫布外為 0,結果只算變形後外框與畫布的交集。結果為空時回傳 `None`。
    pub fn transformed(&self, m: &[f64; 6], interpolation: gimp_engine::Interpolation) -> Option<Selection> {
        self.transformed_into(self.size, m, interpolation)
    }

    /// 投影變形(透視):以 3×3 反矩陣逐像素取樣。越過地平線的部分裁掉(呼叫端先檢查整塊不在後面)。
    pub fn warped(&self, m: &crate::transform::Matrix, interpolation: gimp_engine::Interpolation) -> Option<Selection> {
        self.warped_into(self.size, m, interpolation)
    }

    /// `warped` 到另一個畫布大小。
    pub fn warped_into(&self, size: Size, m: &crate::transform::Matrix, interpolation: gimp_engine::Interpolation) -> Option<Selection> {
        use crate::transform as t;
        let b = self.bounds;
        let area = intersect(t::transformed_bounds(m, b), Rect::new(0, 0, size.w, size.h));
        if area.is_empty() {
            return None;
        }
        // 來源座標以遮罩外框左上角為原點:反矩陣的結果再平移 (−x, −y)。
        let [a, b1, c, d, e, f, g, h, i] = t::invert(m)?;
        let (x, y) = (b.x as f64, b.y as f64);
        let inv = [a - x * g, b1 - y * g, c - x * h, d - y * h, e - x * i, f - y * i, g, h, i];
        let values: Vec<u8> = (0..b.h as i32).flat_map(|j| (0..b.w as i32).map(move |k| (k, j))).map(|(k, j)| self.get(b.x + k, b.y + j)).collect();
        let src = t::Source::from_mask(&values, b.w as i32, b.h as i32);
        Self::from_fn(size, area, |x, y| t::render(&src, &inv, x, y, interpolation, crate::linear::Light::Off)[3])
    }

    /// 同 [`Self::transformed`],但結果放在 `size` 大小的畫布上(整張影像旋轉時畫布會變)。
    pub fn transformed_into(&self, size: gimp_engine::Size, m: &[f64; 6], interpolation: gimp_engine::Interpolation) -> Option<Selection> {
        use gimp_engine::Interpolation as I;
        let nearest = interpolation == I::None;
        let det = m[0] * m[3] - m[2] * m[1];
        if !det.is_finite() || det.abs() < 1e-9 {
            return None;
        }
        let inv = [m[3] / det, -m[1] / det, -m[2] / det, m[0] / det, 0.0, 0.0];
        let inv = [inv[0], inv[1], inv[2], inv[3], -(inv[0] * m[4] + inv[2] * m[5]), -(inv[1] * m[4] + inv[3] * m[5])];
        let b = self.bounds;
        let corners = [(b.x, b.y), (b.x + b.w as i32, b.y), (b.x, b.y + b.h as i32), (b.x + b.w as i32, b.y + b.h as i32)].map(|(x, y)| (m[0] * x as f64 + m[2] * y as f64 + m[4], m[1] * x as f64 + m[3] * y as f64 + m[5]));
        let (x0, x1) = corners.iter().fold((f64::MAX, f64::MIN), |a, c| (a.0.min(c.0), a.1.max(c.0)));
        let (y0, y1) = corners.iter().fold((f64::MAX, f64::MIN), |a, c| (a.0.min(c.1), a.1.max(c.1)));
        let canvas = Rect::new(0, 0, size.w, size.h);
        let (x0, y0) = (x0.floor().max(0.0) as i32, y0.floor().max(0.0) as i32);
        let (x1, y1) = ((x1.ceil() as i64).min(size.w as i64) as i32, (y1.ceil() as i64).min(size.h as i64) as i32);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let area = intersect(Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32), canvas);
        if matches!(interpolation, I::Cubic | I::NoHalo | I::LoHalo) {
            // 取樣器要的是連續的來源:取遮罩外框內的值,座標平移到以外框左上角為原點。
            let values: Vec<u8> = (0..b.h as i32).flat_map(|y| (0..b.w as i32).map(move |x| (x, y))).map(|(x, y)| self.get(b.x + x, b.y + y)).collect();
            let src = crate::transform::Source::from_mask(&values, b.w as i32, b.h as i32);
            let inv = [inv[0], inv[1], inv[2], inv[3], inv[4] - b.x as f64, inv[5] - b.y as f64];
            let inv = crate::transform::affine(&inv);
            return Self::from_fn(size, area, |x, y| crate::transform::render(&src, &inv, x, y, interpolation, crate::linear::Light::Off)[3]);
        }
        let at = |x: i32, y: i32| if x >= 0 && y >= 0 && x < size.w as i32 && y < size.h as i32 { self.get(x, y) as f64 } else { 0.0 };
        Self::from_fn(size, area, |x, y| {
            let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
            let (sx, sy) = (inv[0] * cx + inv[2] * cy + inv[4], inv[1] * cx + inv[3] * cy + inv[5]);
            if nearest {
                return at(sx.floor() as i32, sy.floor() as i32) as u8;
            }
            // 雙線性:像素中心在整數 + 0.5。
            let (fx, fy) = (sx - 0.5, sy - 0.5);
            let (ix, iy) = (fx.floor() as i32, fy.floor() as i32);
            let (tx, ty) = (fx - ix as f64, fy - iy as f64);
            let top = at(ix, iy) * (1.0 - tx) + at(ix + 1, iy) * tx;
            let bottom = at(ix, iy + 1) * (1.0 - tx) + at(ix + 1, iy + 1) * tx;
            (top * (1.0 - ty) + bottom * ty + 0.5) as u8
        })
    }

    /// 換成新的畫布 `rect`(舊文件座標,可超出舊畫布):新座標 `(x, y)` 取舊座標 `(x + rect.x, y + rect.y)` 的值,
    /// 舊畫布之外是 0。對應 `gimp_image_crop` 對選取遮罩做的 `gimp_item_resize(..., -x, -y)`。結果為空時回傳 `None`。
    pub fn cropped(&self, rect: Rect) -> Option<Selection> {
        let new_size = Size { w: rect.w, h: rect.h };
        let old = self.size;
        Self::from_rows(new_size, Rect::new(0, 0, rect.w, rect.h), |y, x0, out| {
            let sy = y.saturating_add(rect.y);
            for (i, o) in out.iter_mut().enumerate() {
                let sx = (x0 + i as i32).saturating_add(rect.x);
                let inside = sx >= 0 && sy >= 0 && sx < old.w as i32 && sy < old.h as i32;
                *o = if inside { self.get(sx, sy) } else { 0 };
            }
        })
    }

    /// 在 `area`(文件座標)內逐像素計算遮罩值,範圍外為 0。
    pub fn from_fn(size: Size, area: Rect, mut f: impl FnMut(i32, i32) -> u8) -> Option<Selection> {
        Self::from_rows(size, area, |y, x0, out| {
            for (i, o) in out.iter_mut().enumerate() {
                *o = f(x0 + i as i32, y);
            }
        })
    }

    /// 逐列計算:`row(y, x0, out)` 填入文件座標 `(x0.., y)` 的遮罩值。範圍外為 0。
    /// 以 `base` 為底,換掉 `updates` 的分塊(每塊 `STORE_TILE`² 個位元組);筆劃寫回通道用,只重算動到的分塊。
    pub fn with_tiles(base: Option<&Selection>, size: Size, updates: Vec<(TileCoord, Vec<u8>)>) -> Option<Selection> {
        let mut b = Builder::new(size, base.map_or(0, |s| s.outside));
        if let Some(s) = base {
            b.tiles = s.tiles.clone();
        }
        for (c, d) in updates {
            b.set(c, MaskTile::Data(Arc::from(d)));
        }
        b.finish()
    }

    pub fn from_rows(size: Size, area: Rect, mut row: impl FnMut(i32, i32, &mut [u8])) -> Option<Selection> {
        let area = intersect(area, Rect::new(0, 0, size.w, size.h));
        if area.is_empty() {
            return None;
        }
        let mut b = Builder::new(size, 0);
        for c in Layer::coords_in(area) {
            let tr = Layer::tile_rect(c);
            let part = intersect(area, tr);
            let mut d = vec![0u8; N];
            for y in part.y..part.y + part.h as i32 {
                let off = ((y - tr.y) * T + (part.x - tr.x)) as usize;
                row(y, part.x, &mut d[off..off + part.w as usize]);
            }
            b.set(c, MaskTile::Data(d.into()));
        }
        b.finish()
    }

    /// 把 `new` 以 `op` 合進 `old`(`None` = 沒有選取 = 全空)。結果為空時回傳 `None`。
    pub fn combine(old: Option<&Selection>, op: SelectionOp, new: Option<Selection>) -> Option<Selection> {
        let size = old.map(|s| s.size).or(new.as_ref().map(|s| s.size))?;
        let (empty_old, empty_new);
        let a = match old {
            Some(a) => a,
            None => {
                empty_old = Selection::empty(size);
                &empty_old
            }
        };
        let n = match &new {
            Some(n) => n,
            None => {
                empty_new = Selection::empty(size);
                &empty_new
            }
        };
        if op == SelectionOp::Replace {
            return new;
        }
        let mut b = Builder::new(size, op_px(op, a.outside, n.outside));
        let keys: HashSet<TileCoord> = a.tiles.keys().chain(n.tiles.keys()).copied().collect();
        for c in keys {
            let (ta, tb) = (a.tile(c), n.tile(c));
            let t = match (&ta, &tb) {
                (MaskTile::Solid(x), MaskTile::Solid(y)) => MaskTile::Solid(op_px(op, *x, *y)),
                _ => MaskTile::Data((0..N).map(|i| op_px(op, ta.at(i), tb.at(i))).collect::<Vec<u8>>().into()),
            };
            b.set(c, t);
        }
        b.finish()
    }

    /// 選取邊界的輪廓(虛線框用):遮罩值**大於 0.5**(8 位元為 ≥ 128)的像素視為選中,
    /// 文件範圍外視為未選中(所以貼著文件邊緣的選取也有邊)。
    ///
    /// 對齊 GIMP `gimp_boundary_find`(`GIMP_BOUNDARY_HALF_WAY = 0.5`)找出像素邊緣,
    /// 再依 `gimp_boundary_sort` 把線段串成封閉迴圈。與 GIMP 的差異:
    /// - 不做 `gimp_boundary_simplify`(它有損);這裡只合併共線的頂點,輪廓仍貼齊像素邊緣。
    /// - 只有 `segs_out`(整個外框)語意,沒有 `segs_in`(限制在某範圍內的邊界)。
    ///
    /// 每個迴圈是頂點座標(格點,文件座標),首尾不重複;選中的區域在行進方向的左手邊(螢幕座標、y 向下)。
    /// 對角相接的像素視為不相連(各自一圈)。
    pub fn outline(&self) -> Vec<Vec<Point>> {
        let (w, h) = (self.size.w as i32, self.size.h as i32);
        let on = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && self.get(x, y) >= 128;
        // 有向邊:起點 -> 終點。選中的像素在左手邊。
        let mut edges: Vec<((i32, i32), (i32, i32))> = Vec::new();
        // (x-1,y) 與 (x,y) 之間的垂直邊(位於格線 x)。
        let vert_e = |edges: &mut Vec<_>, x: i32, y: i32, left: bool, right: bool| match (left, right) {
            (false, true) => edges.push(((x, y), (x, y + 1))),
            (true, false) => edges.push(((x, y + 1), (x, y))),
            _ => {}
        };
        let vert = |edges: &mut Vec<_>, x: i32, y: i32| vert_e(edges, x, y, on(x - 1, y), on(x, y));
        // (x,y-1) 與 (x,y) 之間的水平邊(位於格線 y)。
        let horiz_e = |edges: &mut Vec<_>, x: i32, y: i32, above: bool, below: bool| match (above, below) {
            (true, false) => edges.push(((x, y), (x + 1, y))),
            (false, true) => edges.push(((x + 1, y), (x, y))),
            _ => {}
        };
        let horiz = |edges: &mut Vec<_>, x: i32, y: i32| horiz_e(edges, x, y, on(x, y - 1), on(x, y));
        // 文件邊緣:外面視為未選中。
        for y in 0..h {
            vert(&mut edges, 0, y);
            vert(&mut edges, w, y);
        }
        for x in 0..w {
            horiz(&mut edges, x, 0);
            horiz(&mut edges, x, h);
        }
        // 內部:只有至少一側是有配置的分塊時才可能有邊(兩個隱含分塊之間的值相同)。
        // 每條邊由「右 / 下」那個像素所在的分塊負責;分塊右、下緣的邊若鄰塊沒配置,由本塊負責。
        for (&c, tile) in &self.tiles {
            let tr = intersect(Layer::tile_rect(c), Rect::new(0, 0, self.size.w, self.size.h));
            if tr.is_empty() {
                continue;
            }
            let (x0, y0, x1, y1) = (tr.x, tr.y, tr.x + tr.w as i32, tr.y + tr.h as i32);
            let right_absent = !self.tiles.contains_key(&TileCoord { tx: c.tx + 1, ty: c.ty });
            let below_absent = !self.tiles.contains_key(&TileCoord { tx: c.tx, ty: c.ty + 1 });
            let visit = |edges: &mut Vec<_>, x: i32, y: i32| {
                if x > 0 {
                    vert(edges, x, y);
                }
                if y > 0 {
                    horiz(edges, x, y);
                }
                if x == x1 - 1 && x + 1 < w && right_absent {
                    vert(edges, x + 1, y);
                }
                if y == y1 - 1 && y + 1 < h && below_absent {
                    horiz(edges, x, y + 1);
                }
            };
            match tile {
                MaskTile::Data(d) => {
                    // Neighbours inside the tile come straight from its array; only the tile's own border needs `get`.
                    let base = Layer::tile_rect(c);
                    let at = |x: i32, y: i32| d[((y - base.y) * T + (x - base.x)) as usize] >= 128;
                    for y in y0..y1 {
                        for x in x0..x1 {
                            if x > x0 && y > y0 {
                                let cur = at(x, y);
                                vert_e(&mut edges, x, y, at(x - 1, y), cur);
                                horiz_e(&mut edges, x, y, at(x, y - 1), cur);
                                // Right / bottom edges toward an absent neighbour tile (only on the tile's last row / column).
                                if x == x1 - 1 || y == y1 - 1 {
                                    let border = |edges: &mut Vec<_>| {
                                        if x == x1 - 1 && x + 1 < w && right_absent {
                                            vert(edges, x + 1, y);
                                        }
                                        if y == y1 - 1 && y + 1 < h && below_absent {
                                            horiz(edges, x, y + 1);
                                        }
                                    };
                                    border(&mut edges);
                                }
                            } else {
                                visit(&mut edges, x, y);
                            }
                        }
                    }
                }
                // 單一值的分塊,內部沒有邊,只看四周一圈像素。
                MaskTile::Solid(_) => {
                    for x in x0..x1 {
                        visit(&mut edges, x, y0);
                        if y1 - 1 > y0 {
                            visit(&mut edges, x, y1 - 1);
                        }
                    }
                    for y in y0 + 1..y1 - 1 {
                        visit(&mut edges, x0, y);
                        if x1 - 1 > x0 {
                            visit(&mut edges, x1 - 1, y);
                        }
                    }
                }
            }
        }
        chain_loops(edges)
    }

    /// 由圖層 alpha 產生(圖層可有位移,超出圖層的部分為 0)。
    pub fn from_layer_alpha(size: Size, layer: &Layer) -> Option<Selection> {
        let mut px = LayerPixels::new(layer);
        Self::from_fn(size, layer.doc_rect(), move |x, y| px.get(x - layer.offset.x, y - layer.offset.y).map_or(0, |p| p[3]))
    }

    /// 魔術棒,行為對齊 GIMP 的「模糊選取」(`gimp_channel_select_fuzzy`)與「依顏色選取」。
    ///
    /// `src` 是被取樣的像素(圖層,或 `sample_merged` 時的整張合成影像),`origin` 是 `src` 左上角在文件中的位置,
    /// `at` 是文件座標的起點。選項見 [`WandOptions`]。
    pub fn wand(size: Size, src: &mut dyn PixelSource, origin: Point, at: Point, o: &WandOptions) -> Option<Selection> {
        let found = Self::region(size, src, origin, at, o)?;
        if o.feather_radius > 0.0 { found.feather(o.feather_radius) } else { Some(found) }
    }

    /// 羽化:高斯模糊,σ = 半徑 / 3.5,畫布邊緣以邊緣值延伸。依 GIMP(GPL-3.0-or-later)
    /// `app/gegl/gimp-gegl-apply-operation.c` 的 `gimp_gegl_apply_feather`(`edge_lock`)。
    /// 未對齊:GEGL 較大的 σ 用 IIR 近似,這裡一律是截在 3σ 的卷積。
    pub fn feather(&self, radius: f32) -> Option<Selection> {
        let sigma = radius / 3.5;
        let k = (3.0 * sigma).ceil() as i32;
        let b = self.bounds;
        let grown = Rect::new(b.x - k, b.y - k, b.w + 2 * k as u32, b.h + 2 * k as u32);
        let area = intersect(grown, Rect::new(0, 0, self.size.w, self.size.h));
        let weights: Vec<f32> = (-k..=k).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
        let total: f32 = weights.iter().sum();
        let (w, h) = (area.w as usize, area.h as usize);
        let mut mask = vec![0u8; w * h];
        self.fill_mask(area, &mut mask);
        // 兩次一維:先橫向,轉置後再「橫向」一次。中間值用 16 位元,避免兩次取整。
        let wide: Vec<u16> = mask.iter().map(|&v| v as u16 * 257).collect();
        drop(mask);
        let across = blur_rows(&wide, w, &weights, total);
        let turned = transpose(&across, w);
        let done = blur_rows(&turned, h, &weights, total);
        Self::from_rows(self.size, area, |y, x0, out| {
            let (x, y) = ((x0 - area.x) as usize, (y - area.y) as usize);
            for (i, o) in out.iter_mut().enumerate() {
                *o = ((done[(x + i) * h + y] as u32 + 128) / 257) as u8;
            }
        })
    }

    /// 向外擴張:每個像素取圓形視窗內的最大值。依 GIMP(GPL-3.0-or-later)
    /// `app/operations/gimpoperationgrow.c`(視窗形狀為其中的 `compute_border`)。
    pub fn grow(&self, radius: u32) -> Option<Selection> {
        self.morph(radius, false, false)
    }

    /// 向內收縮:每個像素取圓形視窗內的最小值。`edge_lock` = 畫布外視為與邊緣相同,否則視為未選取。
    /// 依 `app/operations/gimpoperationshrink.c`。
    pub fn shrink(&self, radius: u32, edge_lock: bool) -> Option<Selection> {
        self.morph(radius, true, edge_lock)
    }

    /// *Select > Border*(`gimp_channel_border`,`app/operations/gimpoperationborder.c`)。
    /// 硬邊與羽化:找出「值 >= 50% 且八鄰域有 < 50%」的過渡像素,再對每個過渡像素蓋上橢圓視窗(`dist < 1`,
    /// 偏移 `n` 取 `n - 0.5`),取最大值;硬邊視窗內為 1,羽化為 `1 - sqrt(dist)`。半徑 1 直接輸出過渡像素。
    /// 平滑:`grow(r) - shrink(r + 1)`(半徑 1:自己減 `shrink(1)`)。`edge_lock` = 畫布外視為已選取。
    /// 與 GIMP 的差異:GIMP 的一般路徑在 `edge_lock` 時會把畫布底邊外的過渡列複製一份(演算法的暫存列),
    /// 這裡畫布外一律沒有過渡像素。半徑 0 清空選取(GIMP 同)。
    pub fn border(&self, radius: u32, style: BorderStyle, edge_lock: bool) -> Option<Selection> {
        if radius == 0 || self.bounds.is_empty() {
            return None;
        }
        let r = radius as i32;
        let canvas = Rect::new(0, 0, self.size.w, self.size.h);
        if style == BorderStyle::Smooth {
            let grown = if radius == 1 { Some(self.clone()) } else { self.grow(radius) }?;
            let shrunk = self.shrink(if radius == 1 { 1 } else { radius + 1 }, edge_lock);
            let area = grown.bounds;
            let mut inner = vec![0u8; (area.w * area.h) as usize];
            if let Some(s) = &shrunk {
                s.fill_mask(area, &mut inner);
            }
            return Self::from_rows(self.size, area, |y, x0, row| {
                grown.fill_mask(Rect::new(x0, y, row.len() as u32, 1), row);
                let at = (y - area.y) as usize * area.w as usize + (x0 - area.x) as usize;
                row.iter_mut().zip(&inner[at..]).for_each(|(v, s)| *v = v.saturating_sub(*s));
            });
        }
        let b = self.bounds;
        let area = intersect(canvas, Rect::new(b.x - r, b.y - r, b.w + 2 * r as u32, b.h + 2 * r as u32));
        let (w, h) = (area.w as i32, area.h as i32);
        let mut mask = vec![0u8; (w * h) as usize];
        self.fill_mask(area, &mut mask);
        let selected = |x: i32, y: i32| -> bool {
            if x < 0 || y < 0 || x >= w || y >= h {
                // 範圍外:畫布外依 edge_lock,畫布內(範圍外)本來就是 0。
                let (cx, cy) = (x + area.x, y + area.y);
                return edge_lock && (cx < 0 || cy < 0 || cx >= canvas.w as i32 || cy >= canvas.h as i32);
            }
            mask[(y * w + x) as usize] >= 128
        };
        let mut transitions = Vec::new();
        for y in 0..h {
            for x in 0..w {
                if selected(x, y) && (-1..=1).any(|dy| (-1..=1).any(|dx| (dx, dy) != (0, 0) && !selected(x + dx, y + dy))) {
                    transitions.push((x, y));
                }
            }
        }
        let mut out = vec![0u8; (w * h) as usize];
        if radius == 1 {
            for &(x, y) in &transitions {
                out[(y * w + x) as usize] = 255;
            }
        } else {
            let off = |n: i32| if n == 0 { 0.0 } else { (n.abs() as f64) - 0.5 };
            let rr = (r * r) as f64;
            let mut density = vec![0u8; ((2 * r + 1) * (2 * r + 1)) as usize];
            for dy in -r..=r {
                for dx in -r..=r {
                    let dist = (off(dx).powi(2) + off(dy).powi(2)) / rr;
                    if dist < 1.0 {
                        let a = if style == BorderStyle::Feathered { 1.0 - dist.sqrt() } else { 1.0 };
                        density[((dy + r) * (2 * r + 1) + dx + r) as usize] = (a * 255.0).round() as u8;
                    }
                }
            }
            for &(tx, ty) in &transitions {
                for dy in (-r).max(-ty)..=r.min(h - 1 - ty) {
                    for dx in (-r).max(-tx)..=r.min(w - 1 - tx) {
                        let d = density[((dy + r) * (2 * r + 1) + dx + r) as usize];
                        let o = &mut out[((ty + dy) * w + tx + dx) as usize];
                        *o = (*o).max(d);
                    }
                }
            }
        }
        Self::from_rows(self.size, area, |y, x0, row| {
            let at = (y - area.y) as usize * w as usize + (x0 - area.x) as usize;
            row.copy_from_slice(&out[at..at + row.len()]);
        })
    }

    /// *Select > Sharpen*(`gimp_channel_sharpen`:門檻 0.5,即 >= 128 全選、其餘不選)。
    pub fn sharpen(&self) -> Option<Selection> {
        let b = self.bounds;
        // 外框以外的值是 0;`outside` 非零時外框就是整張畫布。
        Self::from_rows(self.size, b, |y, x0, row| {
            self.fill_mask(Rect::new(x0, y, row.len() as u32, 1), row);
            row.iter_mut().for_each(|v| *v = if *v >= 128 { 255 } else { 0 });
        })
    }

    /// *Select > Remove Holes*(`gimp_channel_flood`,`gimpoperationflood.c`):在選取外框內,每個像素的新值是
    /// 「從外框邊緣走到它的所有四鄰接路徑中,路徑上最大值的最小值」(水位),所以被選取包住的低值區被補起來,
    /// 通到外框邊緣的不補。
    pub fn remove_holes(&self) -> Option<Selection> {
        let a = self.bounds;
        if a.is_empty() {
            return None;
        }
        let (w, h) = (a.w as usize, a.h as usize);
        let mut ground = vec![0u8; w * h];
        self.fill_mask(a, &mut ground);
        let mut water = vec![255u8; w * h];
        // 以水位分桶的最小優先佇列。
        let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); 256];
        let mut done = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                if x == 0 || y == 0 || x == w - 1 || y == h - 1 {
                    let i = y * w + x;
                    water[i] = ground[i];
                    buckets[ground[i] as usize].push(i);
                }
            }
        }
        for level in 0..256 {
            while let Some(i) = buckets[level].pop() {
                if done[i] || water[i] as usize != level {
                    continue;
                }
                done[i] = true;
                let (x, y) = (i % w, i / w);
                let mut visit = |n: usize| {
                    let v = ground[n].max(level as u8);
                    if !done[n] && v < water[n] {
                        water[n] = v;
                        buckets[v as usize].push(n);
                    }
                };
                if x > 0 { visit(i - 1); }
                if x + 1 < w { visit(i + 1); }
                if y > 0 { visit(i - w); }
                if y + 1 < h { visit(i + w); }
            }
        }
        Self::from_rows(self.size, a, |y, x0, row| {
            let at = (y - a.y) as usize * w + (x0 - a.x) as usize;
            row.copy_from_slice(&water[at..at + row.len()]);
        })
    }

    fn morph(&self, radius: u32, shrink: bool, edge_lock: bool) -> Option<Selection> {
        let r = radius.min(self.size.w.max(self.size.h)) as i32;
        if r == 0 {
            return Some(self.clone());
        }
        let b = self.bounds;
        let grown = Rect::new(b.x - r - 1, b.y - r - 1, b.w + 2 * r as u32 + 2, b.h + 2 * r as u32 + 2);
        let area = intersect(grown, Rect::new(0, 0, self.size.w, self.size.h));
        let (w, h) = (area.w as usize, area.h as usize);
        let mut mask = vec![0u8; w * h];
        self.fill_mask(area, &mut mask);
        // 收縮 = 反相後取最大值再反相。
        if shrink {
            mask.par_iter_mut().for_each(|v| *v = 255 - *v);
        }
        // 範圍外的值(反相後):收縮且畫布外算未選取 = 255。範圍邊緣若不是畫布邊緣,值本來就是未選取,兩種延伸相同。
        let outside = (shrink && !edge_lock).then_some(255);
        let mut out = max_in_disc(&mask, w, h, r as usize, outside);
        if shrink {
            out.par_iter_mut().for_each(|v| *v = 255 - *v);
        }
        Self::from_rows(self.size, area, |y, x0, row| {
            let at = (y - area.y) as usize * w + (x0 - area.x) as usize;
            row.copy_from_slice(&out[at..at + row.len()]);
        })
    }

    fn region(size: Size, src: &mut dyn PixelSource, origin: Point, at: Point, o: &WandOptions) -> Option<Selection> {
        let (sx, sy) = (at.x - origin.x, at.y - origin.y);
        let start = src.get(sx, sy)?; // 起點在範圍外 = 空遮罩
        // 起點不是完全透明時,不選透明區域(GIMP:`select_transparent` 只在起點 alpha 為 0 時有效)。
        let select_transparent = o.select_transparent && start[3] == 0;
        let mut threshold = o.threshold / 255.0;
        let (w, h) = src.size();
        let diff = |src: &mut dyn PixelSource, x: i32, y: i32, th: f32| {
            src.get(x, y).map_or(0.0, |p| pixel_difference(start, p, o.antialias, th, select_transparent, o.criterion))
        };

        if !o.contiguous {
            // 依顏色選取:門檻加 EPSILON,容許轉換誤差(GIMP issue #1554)。
            threshold += EPSILON;
            let area = Rect::new(origin.x, origin.y, w as u32, h as u32);
            // 逐列平行(GIMP 同:`gegl_parallel_distribute_area`);不能分身的來源循序讀。
            let area = intersect(area, Rect::new(0, 0, size.w, size.h));
            if area.is_empty() || src.fork().is_none() {
                return Self::from_fn(size, area, |x, y| q8(diff(src, x - origin.x, y - origin.y, threshold)));
            }
            let shared: &dyn PixelSource = src;
            let mut mask = vec![0u8; area.w as usize * area.h as usize];
            mask.par_chunks_mut(area.w as usize).enumerate().for_each_init(
                || shared.fork().expect("forkable"),
                |own, (j, row)| {
                    let y = area.y + j as i32 - origin.y;
                    for (i, v) in row.iter_mut().enumerate() {
                        *v = q8(diff(own.as_mut(), area.x + i as i32 - origin.x, y, threshold));
                    }
                },
            );
            return Self::from_rows(size, area, |y, x0, row| {
                let at = (y - area.y) as usize * area.w as usize + (x0 - area.x) as usize;
                row.copy_from_slice(&mask[at..at + row.len()]);
            });
        }

        // 相連區域:與 GIMP 的 `find_contiguous_region` 相同,從種子往外擴張所有差異 > 0 的像素,
        // 遮罩值就是該像素的差異值(抗鋸齒時 1.0 到 1.5 倍門檻之間是漸層)。預設四鄰接,可選八鄰接。
        if diff(src, sx, sy, threshold) == 0.0 {
            return None;
        }
        let idx = |x: i32, y: i32| (y as usize) * (w as usize) + x as usize;
        let mut vals = vec![0u8; (w as usize) * (h as usize)];
        let mut seen = vec![0u64; vals.len().div_ceil(64)];
        let is_seen = |seen: &[u64], x: i32, y: i32| seen[idx(x, y) / 64] >> (idx(x, y) % 64) & 1 == 1;
        // 每個像素的差異只算一次(擴張時同一個像素會被問好幾次):0 = 還沒算,1 = 不選,`0x100 | 遮罩值` = 選。
        // 相鄰像素常是同一個顏色,再記住上一個顏色的結果。
        let mut known = vec![0u16; vals.len()];
        let mut last: Option<([u8; 4], u16)> = None;
        let mut look = |src: &mut dyn PixelSource, x: i32, y: i32| -> u16 {
            let i = idx(x, y);
            if known[i] == 0 {
                let p = src.get(x, y);
                known[i] = match (p, last) {
                    (Some(p), Some((q, v))) if p == q => v,
                    _ => {
                        let d = p.map_or(0.0, |p| pixel_difference(start, p, o.antialias, threshold, select_transparent, o.criterion));
                        let v = if d > 0.0 { 0x100 | q8(d) as u16 } else { 1 };
                        last = p.map(|p| (p, v));
                        v
                    }
                };
            }
            known[i]
        };
        let (mut bx0, mut by0, mut bx1, mut by1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        let mut stack = vec![(sx, sy)];
        while let Some((x, y)) = stack.pop() {
            if x < 0 || y < 0 || x >= w || y >= h || is_seen(&seen, x, y) || look(src, x, y) < 0x100 {
                continue;
            }
            let (mut l, mut r) = (x, x);
            while l > 0 && !is_seen(&seen, l - 1, y) && look(src, l - 1, y) >= 0x100 {
                l -= 1;
            }
            while r < w - 1 && !is_seen(&seen, r + 1, y) && look(src, r + 1, y) >= 0x100 {
                r += 1;
            }
            for xx in l..=r {
                let i = idx(xx, y);
                vals[i] = look(src, xx, y) as u8;
                seen[i / 64] |= 1 << (i % 64);
            }
            bx0 = bx0.min(l);
            bx1 = bx1.max(r);
            by0 = by0.min(y);
            by1 = by1.max(y);
            let (ql, qr) = if o.diagonal { ((l - 1).max(0), (r + 1).min(w - 1)) } else { (l, r) };
            for ny in [y - 1, y + 1] {
                if ny < 0 || ny >= h {
                    continue;
                }
                let mut run = false;
                for xx in ql..=qr {
                    let ok = !is_seen(&seen, xx, ny) && look(src, xx, ny) >= 0x100;
                    if ok && !run {
                        stack.push((xx, ny));
                    }
                    run = ok;
                }
            }
        }
        if bx1 < bx0 {
            return None;
        }
        let area = Rect::new(bx0 + origin.x, by0 + origin.y, (bx1 - bx0 + 1) as u32, (by1 - by0 + 1) as u32);
        Self::from_fn(size, area, |x, y| {
            let (lx, ly) = (x - origin.x, y - origin.y);
            if lx < 0 || ly < 0 || lx >= w || ly >= h {
                0
            } else {
                vals[idx(lx, ly)]
            }
        })
    }
}

/// 每一列各自做一維卷積,兩端以端點值延伸。遮罩大多是整片 0 或 255:視窗內全部相同時直接照抄,只有邊緣要算。
fn blur_rows(src: &[u16], len: usize, weights: &[f32], total: f32) -> Vec<u16> {
    let k = weights.len() / 2;
    let mut out = vec![0u16; src.len()];
    out.par_chunks_mut(len).zip(src.par_chunks(len)).for_each(|(dst, row)| {
        // `same_until` = 從 `i - k` 起與它同值的最後位置之後一格。
        let mut same_until = 0;
        for (i, d) in dst.iter_mut().enumerate() {
            let (lo, hi) = (i.saturating_sub(k), (i + k).min(len - 1));
            if same_until <= lo || row[same_until - 1] != row[lo] {
                same_until = lo + 1;
            }
            while same_until <= hi && row[same_until] == row[lo] {
                same_until += 1;
            }
            if same_until > hi {
                *d = row[lo];
                continue;
            }
            let sum: f32 = weights
                .iter()
                .enumerate()
                .map(|(j, w)| w * row[(i + j).saturating_sub(k).min(len - 1)] as f32)
                .sum();
            *d = (sum / total + 0.5) as u16;
        }
    });
    out
}

/// GIMP `compute_border`:水平距離 `dx`(0..=r)處,視窗往上下各延伸幾列。
fn disc_heights(r: usize) -> Vec<usize> {
    (0..=r)
        .map(|dx| {
            let t = if dx == 0 { 0.0 } else { dx as f64 - 0.5 };
            ((r * r) as f64 - t * t).sqrt().round_ties_even() as usize
        })
        .collect()
}

/// 每個像素取圓形視窗內的最大值。`outside` = 影像外的值,`None` 表示沿用邊緣值。
fn max_in_disc(src: &[u8], w: usize, h: usize, r: usize, outside: Option<u8>) -> Vec<u8> {
    let heights = disc_heights(r);
    let beyond = outside.map(|v| vec![v; w]);
    let line = |y: isize| -> &[u8] {
        match &beyond {
            Some(b) if y < 0 || y >= h as isize => b,
            _ => {
                let y = y.clamp(0, h as isize - 1) as usize;
                &src[y * w..(y + 1) * w]
            }
        }
    };
    let mut out = vec![0u8; src.len()];
    out.par_chunks_mut(w).enumerate().for_each(|(y, dst)| {
        // `column[c]` = 本列上下各 `c` 列內的直向最大值,左右各補 `r` 格。
        let pad = |row: &[u8]| {
            let mut v = Vec::with_capacity(w + 2 * r);
            v.extend(std::iter::repeat_n(outside.unwrap_or(row[0]), r));
            v.extend_from_slice(row);
            v.extend(std::iter::repeat_n(outside.unwrap_or(row[w - 1]), r));
            v
        };
        let mut column = vec![pad(line(y as isize))];
        for c in 1..=heights[0] {
            let mut next = column[c - 1].clone();
            for row in [pad(line(y as isize - c as isize)), pad(line((y + c) as isize))] {
                next.iter_mut().zip(&row).for_each(|(n, v)| *n = (*n).max(*v));
            }
            column.push(next);
        }
        for dx in 0..=r {
            let from = &column[heights[dx]];
            for start in [r - dx, r + dx] {
                dst.iter_mut().zip(&from[start..start + w]).for_each(|(d, v)| *d = (*d).max(*v));
            }
        }
    });
    out
}

/// 列優先、每列 `w` 個值的影像轉置。
fn transpose(src: &[u16], w: usize) -> Vec<u16> {
    let h = src.len() / w;
    let mut out = vec![0u16; src.len()];
    out.par_chunks_mut(h).enumerate().for_each(|(x, column)| {
        for (y, v) in column.iter_mut().enumerate() {
            *v = src[y * w + x];
        }
    });
    out
}

/// 把有向邊串成封閉迴圈(對應 `gimp_boundary_sort`),並合併共線的頂點。
/// 一個頂點有兩條出邊時(兩個選中像素只在對角相接),取左轉 = 緊貼選中的像素(在左手邊),所以兩塊各自成圈。
fn chain_loops(edges: Vec<((i32, i32), (i32, i32))>) -> Vec<Vec<Point>> {
    let mut out_of: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, (a, _)) in edges.iter().enumerate() {
        out_of.entry(*a).or_default().push(i);
    }
    let mut used = vec![false; edges.len()];
    let mut loops = Vec::new();
    // 起點順序依座標排序,輸出才是決定性的。
    let mut order: Vec<usize> = (0..edges.len()).collect();
    order.sort_by_key(|&i| (edges[i].0 .1, edges[i].0 .0));
    for s in order {
        if used[s] {
            continue;
        }
        let mut pts: Vec<(i32, i32)> = Vec::new();
        let mut cur = s;
        loop {
            used[cur] = true;
            let (a, b) = edges[cur];
            pts.push(a);
            let d = (b.0 - a.0, b.1 - a.1);
            // 左轉、直行、右轉(螢幕座標 y 向下:朝東時左邊是北)。
            let prefs = [(d.1, -d.0), d, (-d.1, d.0)];
            let next = out_of.get(&b).and_then(|c| {
                prefs.iter().find_map(|p| c.iter().copied().find(|&j| !used[j] && (edges[j].1 .0 - b.0, edges[j].1 .1 - b.1) == *p))
            });
            match next {
                Some(j) => cur = j,
                None => break, // 回到起點(迴圈封閉)
            }
        }
        // 合併共線頂點:只留轉角。
        let n = pts.len();
        let corners: Vec<Point> = (0..n)
            .filter(|&i| {
                let (p, c, q) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
                (c.0 - p.0, c.1 - p.1) != (q.0 - c.0, q.1 - c.1)
            })
            .map(|i| Point { x: pts[i].0, y: pts[i].1 })
            .collect();
        loops.push(corners);
    }
    loops
}

// ───────────────────────── 橢圓幾何(移植自 GIMP) ─────────────────────────

/// 橢圓 / 圓角矩形的座標轉換與距離近似,逐式對應 `gimp_gegl_mask_combine_ellipse_rect` 內的 lambda。
/// `(u, v)` 座標系原點在最近的橢圓角的圓心,正方向朝外。
struct EllipseGeom {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
}

impl EllipseGeom {
    fn new(r: Rect, rx: f64, ry: f64) -> Self {
        let (left, top) = (r.x, r.y);
        let (right, bottom) = (r.x + r.w as i32, r.y + r.h as i32);
        Self {
            left,
            right,
            top,
            bottom,
            cx: (left + right) as f64 / 2.0,
            cy: (top + bottom) as f64 / 2.0,
            rx: rx.min(r.w as f64 / 2.0),
            ry: ry.min(r.h as f64 / 2.0),
        }
    }

    fn x_to_u(&self, x: f64) -> f64 {
        if x < self.cx {
            (self.left as f64 + self.rx) - x
        } else {
            x - (self.right as f64 - self.rx)
        }
    }

    fn y_to_v(&self, y: f64) -> f64 {
        if y < self.cy {
            (self.top as f64 + self.ry) - y
        } else {
            y - (self.bottom as f64 - self.ry)
        }
    }

    fn u_to_x_left(&self, u: f64) -> f64 {
        (self.left as f64 + self.rx) - u
    }

    fn u_to_x_right(&self, u: f64) -> f64 {
        (self.right as f64 - self.rx) + u
    }

    /// 水平線與橢圓的交點。
    fn v_to_u(&self, v: f64) -> f64 {
        if v > 0.0 {
            (self.rx * self.rx - (self.rx * v / self.ry).powi(2)).max(0.0).sqrt()
        } else {
            self.rx
        }
    }

    /// 垂直線與橢圓的交點。
    fn u_to_v(&self, u: f64) -> f64 {
        if u > 0.0 {
            (self.ry * self.ry - (self.ry * u / self.rx).powi(2)).max(0.0).sqrt()
        } else {
            self.ry
        }
    }

    /// 點 `(u, v)` 到橢圓周的有號距離近似(內正外負),以沿最近點方向的像素截面長度為單位。
    /// 做法(見 GIMP bug #147836):過該點的水平與垂直線與橢圓交於 A、B,取線段 AB 上離 P 最近的 C,
    /// 再求 PC 與橢圓的交點 Q,距離就是 P 到 Q。
    fn distance(&self, u: f64, v: f64) -> f64 {
        let (rx, ry) = (self.rx, self.ry);
        let u = u.max(0.0);
        let mut v = v.max(0.0);
        let mut du = self.v_to_u(v) - u;
        let mut dv = self.u_to_v(u) - v;
        let norm = du * du + dv * dv;
        if norm == 0.0 {
            return 0.0; // 恰好在橢圓上(GIMP 在此會除以 0)
        }
        let t = du * du / norm;
        du *= 1.0 - t;
        dv *= t;
        v *= rx / ry;
        dv *= rx / ry;
        let a = du * du + dv * dv;
        let b = u * du + v * dv;
        let c = u * u + v * v - rx * rx;
        if a <= EPSILON as f64 {
            return 0.0;
        }
        let root = (b * b - a * c).max(0.0).sqrt();
        let t = if c < 0.0 { (-b + root) / a } else { (-b - root) / a };
        dv *= ry / rx;
        let mut d = ((du * t).powi(2) + (dv * t).powi(2)).sqrt();
        if c > 0.0 {
            d = -d;
        }
        // C 的巨集 MIN(a, b) = (a < b) ? a : b,遇到 NaN 回傳 b。
        let (p, q) = (du / dv, dv / du);
        let m = if p < q { p } else { q };
        d / (m * m + 1.0).sqrt()
    }

    /// 像素 `(x, y)` 的抗鋸齒值(0..1):用像素中心到橢圓周的距離近似覆蓋率,再修正角落與中線上的像素。
    fn pixel_value(&self, x: i32, y: i32) -> f64 {
        let u = self.x_to_u(x as f64 + 0.5);
        let v = self.y_to_v(y as f64 + 0.5);
        let mut d = (0.5 + self.distance(u, v)).clamp(0.0, 1.0);
        // 橢圓角的水平 / 垂直邊界
        if u < 0.5 {
            d = d * (0.5 + u) + (0.5 - u);
        }
        if v < 0.5 {
            d = d * (0.5 + v) + (0.5 - v);
        }
        // 左右對稱的兩個角落在同一個像素內相交
        if x == (self.right - 1) - (x - self.left) {
            d = 2.0 * d - 1.0;
        }
        if y == (self.bottom - 1) - (y - self.top) {
            d = 2.0 * d - 1.0;
        }
        d
    }

    /// 非抗鋸齒:在 `y`(像素中心的 y)那一列,橢圓的左右邊界。
    fn range(&self, y: f64) -> (f64, f64) {
        let u = self.v_to_u(self.y_to_v(y));
        (self.u_to_x_left(u), self.u_to_x_right(u))
    }
}

// ───────────────────────── 魔術棒:像素差異(移植自 GIMP) ─────────────────────────

/// 兩個顏色的差異,0..1。對應 GIMP `pixel_difference`(`gimppickable-contiguous-region.cc`):
/// - 候選像素完全透明、且不是「選透明區域」模式 → 永遠不選(0)。
/// - 「選透明區域」模式(起點完全透明)→ 只比 alpha,不管比對準則。
/// - 否則依準則取差值:Composite = RGB 各通道差的最大值,**不含 alpha**(顏色是非預乘、非線性的 R'G'B');
///   色相是環狀的,其中一邊沒有彩度時視為差異無限大。
/// - 抗鋸齒且門檻 > 0:差異在門檻內 = 1,到 1.5 倍門檻線性降到 0;否則超過門檻就是 0。
fn pixel_difference(col1: [u8; 4], col2: [u8; 4], antialias: bool, threshold: f32, select_transparent: bool, criterion: SelectCriterion) -> f32 {
    use SelectCriterion as C;
    if !select_transparent && col2[3] == 0 {
        return 0.0;
    }
    let v = |p: [u8; 4]| p.map(|c| c as f32 / 255.0);
    let (a, b) = (v(col1), v(col2));
    let d = |i: usize| (a[i] - b[i]).abs();
    // 環狀色相(`turn` = 一圈);`grey` = 彩度低到色相沒有意義。
    let hue = |h1: f32, c1: f32, h2: f32, c2: f32, turn: f32, grey: f32| match (c1 > grey, c2 > grey) {
        (true, true) => {
            let diff = (h1 - h2).abs() / turn;
            diff.min(1.0 - diff)
        }
        (false, false) => 0.0,
        _ => 10.0,
    };
    let hsv = |p: [f32; 4]| crate::colorprocs::rgb_to_hsv([p[0], p[1], p[2]]);
    // LCH(ab):babl 的 `CIE LCH(ab)`,由線性 RGB 換成 D50 的 Lab 再轉極座標。
    let lch = |p: [f32; 4]| {
        let [l, a, b] = crate::nbhd::rgb_to_lab([p[0], p[1], p[2]].map(crate::fcomp::decode));
        [l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0)]
    };
    let max = if select_transparent {
        d(3)
    } else {
        match criterion {
            C::Composite => d(0).max(d(1)).max(d(2)),
            C::Red => d(0),
            C::Green => d(1),
            C::Blue => d(2),
            C::Alpha => d(3),
            C::HsvHue => {
                let (x, y) = (hsv(a), hsv(b));
                hue(x[0], x[1], y[0], y[1], 1.0, f32::EPSILON)
            }
            C::HsvSaturation => (hsv(a)[1] - hsv(b)[1]).abs(),
            C::HsvValue => (hsv(a)[2] - hsv(b)[2]).abs(),
            C::LchLightness => (lch(a)[0] - lch(b)[0]).abs() / 100.0,
            C::LchChroma => (lch(a)[1] - lch(b)[1]).abs() / 100.0,
            C::LchHue => {
                let (x, y) = (lch(a), lch(b));
                // GIMP 的灰色門檻是 100 × EPSILON;這裡取 0.01,容許單精度矩陣換算讓灰色殘留的彩度。
                hue(x[2], x[1], y[2], y[1], 360.0, 0.01)
            }
        }
    };
    if antialias && threshold > 0.0 {
        let aa = 1.5 - (max / threshold);
        if aa <= 0.0 {
            0.0
        } else if aa < 0.5 {
            aa * 2.0
        } else {
            1.0
        }
    } else if max > threshold {
        0.0
    } else {
        1.0
    }
}

/// 魔術棒取樣的像素來源。座標是來源自己的座標(左上為原點),超出範圍回傳 `None`。
pub trait PixelSource: Sync {
    fn size(&self) -> (i32, i32);
    fn get(&mut self, x: i32, y: i32) -> Option<[u8; 4]>;
    /// 給另一條執行緒用的同一個來源(快取各自獨立);`None` = 只能循序讀。
    fn fork(&self) -> Option<Box<dyn PixelSource + '_>> {
        None
    }
}

/// 每 `step`×`step` 個文件像素取格子中央的一個,給低解析度預覽用。
pub struct Sampled<'a> {
    pub inner: &'a mut dyn PixelSource,
    /// `inner` 左上角的文件座標。
    pub origin: Point,
    /// 起點(文件座標)與它所在的取樣格:那一格取起點本身的像素,種子顏色才會是使用者點到的。
    pub at: Point,
    pub seed: Point,
    pub step: i32,
    pub size: Size,
}

impl PixelSource for Sampled<'_> {
    fn size(&self) -> (i32, i32) {
        (self.size.w as i32, self.size.h as i32)
    }

    fn get(&mut self, x: i32, y: i32) -> Option<[u8; 4]> {
        if x < 0 || y < 0 || x >= self.size.w as i32 || y >= self.size.h as i32 {
            return None;
        }
        let at = if (x, y) == (self.seed.x, self.seed.y) {
            self.at
        } else {
            Point { x: x * self.step + self.step / 2, y: y * self.step + self.step / 2 }
        };
        self.inner.get(at.x - self.origin.x, at.y - self.origin.y)
    }
}

/// 以圖層座標讀像素,快取最近一個分塊(掃描線演算法的存取有很好的區域性)。
pub struct LayerPixels<'a> {
    layer: &'a Layer,
    cached: Option<(TileCoord, Option<&'a [u8]>)>,
}

impl<'a> LayerPixels<'a> {
    pub fn new(layer: &'a Layer) -> Self {
        Self { layer, cached: None }
    }
}

impl PixelSource for LayerPixels<'_> {
    fn fork(&self) -> Option<Box<dyn PixelSource + '_>> {
        Some(Box::new(LayerPixels::new(self.layer)))
    }

    fn size(&self) -> (i32, i32) {
        (self.layer.size.w as i32, self.layer.size.h as i32)
    }

    fn get(&mut self, x: i32, y: i32) -> Option<[u8; 4]> {
        if x < 0 || y < 0 || x >= self.layer.size.w as i32 || y >= self.layer.size.h as i32 {
            return None;
        }
        let c = TileCoord { tx: x.div_euclid(T), ty: y.div_euclid(T) };
        let tile = match self.cached {
            Some((cc, t)) if cc == c => t,
            _ => {
                let t = self.layer.tiles.get(&c).map(|t| &t[..]);
                self.cached = Some((c, t));
                t
            }
        };
        Some(match tile {
            None => [0; 4],
            Some(t) => {
                let bpp = self.layer.bpp;
                let i = (y.rem_euclid(T) * T + x.rem_euclid(T)) as usize * bpp;
                crate::px8(&t[i..i + bpp], self.layer.raw)
            }
        })
    }
}

/// 整張合成影像(`sample_merged`):緊密排列的非預乘 RGBA8。
pub struct FlatPixels<'a> {
    pub w: i32,
    pub h: i32,
    pub data: &'a [u8],
}

impl PixelSource for FlatPixels<'_> {
    fn fork(&self) -> Option<Box<dyn PixelSource + '_>> {
        Some(Box::new(FlatPixels { w: self.w, h: self.h, data: self.data }))
    }

    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    fn get(&mut self, x: i32, y: i32) -> Option<[u8; 4]> {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return None;
        }
        let i = ((y * self.w + x) * 4) as usize;
        Some([self.data[i], self.data[i + 1], self.data[i + 2], self.data[i + 3]])
    }
}

// ───────────────────────── 寫入時依遮罩混合 ─────────────────────────

/// 以遮罩值 `m`(0–255)在 `old` 與 `new` 之間混合(非預乘 RGBA8,用預乘值內插,所以半透明邊緣的顏色是對的)。
/// `light` 時顏色在線性光下內插(GIMP 的 `REPLACE` 模式,`gimp-layer-modes.c`)。
pub fn blend_px(old: [u8; 4], new: [u8; 4], m: u8, light: Light) -> [u8; 4] {
    if m == 255 {
        return new;
    }
    if m == 0 {
        return old;
    }
    let (m, ao, an) = (m as u32, old[3] as u32, new[3] as u32);
    let a = (ao * (255 - m) + an * m + 127) / 255;
    if a == 0 {
        return [0; 4];
    }
    let mut out = [0u8; 4];
    out[3] = a as u8;
    for c in 0..3 {
        if light.on() {
            out[c] = linear::mix(light, old[c], new[c], ao * (255 - m), an * m);
            continue;
        }
        let num = old[c] as u32 * ao * (255 - m) + new[c] as u32 * an * m;
        out[c] = ((num + 255 * a / 2) / (255 * a)).min(255) as u8;
    }
    out
}

/// `blend_px` 的 16 位元版(RGBA16 非預乘,`mask` 仍是 0–255)。
pub fn blend_px16(old: [u16; 4], new: [u16; 4], m: u8, light: Light) -> [u16; 4] {
    if m == 255 {
        return new;
    }
    if m == 0 {
        return old;
    }
    let (m, ao, an) = (m as u64, old[3] as u64, new[3] as u64);
    let a = (ao * (255 - m) + an * m + 127) / 255;
    if a == 0 {
        return [0; 4];
    }
    let mut out = [0u16; 4];
    out[3] = a as u16;
    for c in 0..3 {
        out[c] = if light.on() {
            linear::mix16(light, old[c], new[c], ao * (255 - m), an * m)
        } else {
            let num = old[c] as u64 * ao * (255 - m) + new[c] as u64 * an * m;
            ((num + 255 * a / 2) / (255 * a)).min(65535) as u16
        };
    }
    out
}

/// `blend_tile` 的 16 位元版:分塊是 `N` 個像素 × 8 位元組。
pub fn blend_tile16(old: Option<&[u8]>, new: &[u8], mask: &[u8], light: Light) -> Vec<u8> {
    if mask.iter().all(|&m| m == 255) {
        return new.to_vec();
    }
    let mut out = match old {
        Some(o) => o.to_vec(),
        None => vec![0u8; N * 8],
    };
    let px = |d: &[u8]| -> [u16; 4] { std::array::from_fn(|c| u16::from_le_bytes([d[c * 2], d[c * 2 + 1]])) };
    for (i, &m) in mask.iter().enumerate() {
        if m == 0 {
            continue;
        }
        let p = i * 8;
        let r = blend_px16(px(&out[p..p + 8]), px(&new[p..p + 8]), m, light);
        for c in 0..4 {
            out[p + c * 2..p + c * 2 + 2].copy_from_slice(&r[c].to_le_bytes());
        }
    }
    out
}

/// `blend_px` 的 32 位元浮點版(線性、非預乘 RGBA f32):顏色依 alpha 加權在線性值上內插。
pub fn blend_px_f32(o: [f32; 4], n: [f32; 4], m: u8) -> [f32; 4] {
    let t = m as f32 / 255.0;
    let a = o[3] * (1.0 - t) + n[3] * t;
    if a <= 0.0 {
        return [0.0; 4];
    }
    let c = |c: usize| (o[c] * o[3] * (1.0 - t) + n[c] * n[3] * t) / a;
    [c(0), c(1), c(2), a]
}

/// `blend_tile` 的 32 位元浮點版:線性、非預乘的 RGBA f32,顏色依 alpha 加權在線性值上內插(`mask` 仍是 0–255)。
pub fn blend_tile_f32(old: Option<&[u8]>, new: &[u8], mask: &[u8]) -> Vec<u8> {
    if mask.iter().all(|&m| m == 255) {
        return new.to_vec();
    }
    let mut out = match old {
        Some(o) => o.to_vec(),
        None => vec![0u8; N * 16],
    };
    let px = |d: &[u8]| -> [f32; 4] { std::array::from_fn(|c| f32::from_le_bytes([d[c * 4], d[c * 4 + 1], d[c * 4 + 2], d[c * 4 + 3]])) };
    for (i, &m) in mask.iter().enumerate() {
        if m == 0 {
            continue;
        }
        let p = i * 16;
        let r = blend_px_f32(px(&out[p..p + 16]), px(&new[p..p + 16]), m);
        for (c, v) in r.iter().enumerate() {
            out[p + c * 4..p + c * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    out
}

/// 一整個儲存分塊的混合:`mask` 是這個分塊覆蓋的文件範圍內的遮罩(`N` 個位元組)。
/// `old = None` 視為全透明。全部為 255 時直接回傳 `new`,全部為 0 時回傳 `old`。
pub fn blend_tile(old: Option<&[u8]>, new: &[u8], mask: &[u8], light: Light) -> Vec<u8> {
    if mask.iter().all(|&m| m == 255) {
        return new.to_vec();
    }
    let mut out = match old {
        Some(o) => o.to_vec(),
        None => vec![0u8; N * 4],
    };
    for (i, &m) in mask.iter().enumerate() {
        if m == 0 {
            continue;
        }
        let p = i * 4;
        let r = blend_px([out[p], out[p + 1], out[p + 2], out[p + 3]], [new[p], new[p + 1], new[p + 2], new[p + 3]], m, light);
        out[p..p + 4].copy_from_slice(&r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SZ: Size = Size { w: 1000, h: 800 };

    fn opts(threshold: f32) -> WandOptions {
        WandOptions { threshold, antialias: false, ..WandOptions::default() }
    }

    #[test]
    fn each_select_criterion_compares_only_its_component() {
        use SelectCriterion as C;
        // `gimppickable-contiguous-region.cc` `pixel_difference`。
        let hit = |a: [u8; 4], b: [u8; 4], c| pixel_difference(a, b, false, 15.0 / 255.0, false, c) == 1.0;
        let (red, dark_red, green, grey) = ([200, 0, 0, 255], [100, 0, 0, 255], [0, 200, 0, 255], [128, 128, 128, 255]);
        assert!(!hit(red, dark_red, C::Composite));
        assert!(hit(red, dark_red, C::Green) && !hit(red, dark_red, C::Red));
        assert!(hit(red, dark_red, C::HsvHue) && !hit(red, green, C::HsvHue));
        assert!(hit(red, green, C::HsvValue) && hit(red, green, C::HsvSaturation));
        // 沒有彩度的一邊:色相差異無限大;兩邊都是灰色:沒有差異。
        assert!(!hit(red, grey, C::HsvHue) && !hit(red, grey, C::LchHue));
        assert!(hit(grey, [250, 250, 250, 255], C::HsvHue) && hit(grey, [250, 250, 250, 255], C::LchHue));
        assert!(hit(red, dark_red, C::LchHue) && !hit(red, dark_red, C::LchLightness) && !hit(red, dark_red, C::LchChroma));
        assert!(hit(red, green, C::Alpha) && !hit(red, [200, 0, 0, 100], C::Alpha));
    }

    fn wand_layer(l: &Layer, at: Point, o: &WandOptions) -> Option<Selection> {
        Selection::wand(SZ, &mut LayerPixels::new(l), l.offset, at, o)
    }

    // ── 矩形 / 組合 ──

    #[test]
    fn rect_stores_only_the_edge_tiles_as_data() {
        let s = Selection::rect(SZ, Rect::new(10, 10, 900, 700)).unwrap();
        assert_eq!(s.bounds(), Rect::new(10, 10, 900, 700));
        assert!(s.data_tile_count() < s.tile_count(), "interior tiles must be Solid");
        assert_eq!((s.get(10, 10), s.get(9, 10), s.get(909, 709), s.get(910, 709)), (255, 0, 255, 0));
        assert_eq!(s.get(500, 400), 255);
    }

    #[test]
    fn rect_is_clipped_to_the_document() {
        let s = Selection::rect(SZ, Rect::new(-50, -50, 100, 100)).unwrap();
        assert_eq!(s.bounds(), Rect::new(0, 0, 50, 50));
        assert!(Selection::rect(SZ, Rect::new(2000, 2000, 10, 10)).is_none());
    }

    #[test]
    fn combining_follows_gimps_clamped_arithmetic_not_probabilistic_union() {
        // GIMP:加 = 相加截斷、減 = 相減截斷、交集 = 取小。對半透明值,這和 a+b-ab 之類的公式不同。
        assert_eq!(op_px(SelectionOp::Add, 128, 200), 255);
        assert_eq!(op_px(SelectionOp::Add, 100, 50), 150);
        assert_eq!(op_px(SelectionOp::Subtract, 200, 50), 150);
        assert_eq!(op_px(SelectionOp::Subtract, 50, 200), 0);
        assert_eq!(op_px(SelectionOp::Intersect, 128, 200), 128);
        assert_eq!(op_px(SelectionOp::Replace, 128, 7), 7);
    }

    #[test]
    fn add_subtract_intersect_follow_set_algebra() {
        let a = Selection::rect(SZ, Rect::new(0, 0, 100, 100));
        let b = Selection::rect(SZ, Rect::new(50, 50, 100, 100));
        let add = Selection::combine(a.as_ref(), SelectionOp::Add, b.clone()).unwrap();
        let sub = Selection::combine(a.as_ref(), SelectionOp::Subtract, b.clone()).unwrap();
        let int = Selection::combine(a.as_ref(), SelectionOp::Intersect, b.clone()).unwrap();
        assert_eq!((add.get(10, 10), add.get(120, 120), add.get(60, 60), add.get(200, 200)), (255, 255, 255, 0));
        assert_eq!((sub.get(10, 10), sub.get(60, 60), sub.get(120, 120)), (255, 0, 0));
        assert_eq!((int.get(10, 10), int.get(60, 60), int.get(120, 120)), (0, 255, 0));
        assert_eq!(int.bounds(), Rect::new(50, 50, 50, 50));
        assert_eq!(Selection::combine(None, SelectionOp::Add, b.clone()).unwrap().bounds(), b.as_ref().unwrap().bounds());
        assert!(Selection::combine(None, SelectionOp::Subtract, b.clone()).is_none());
        assert!(Selection::combine(None, SelectionOp::Intersect, b).is_none());
    }

    #[test]
    fn subtracting_everything_leaves_no_selection() {
        let a = Selection::rect(SZ, Rect::new(10, 10, 50, 50));
        let all = Some(Selection::all(SZ));
        assert!(Selection::combine(a.as_ref(), SelectionOp::Subtract, all).is_none());
    }

    #[test]
    fn by_color_selects_every_matching_pixel_across_tiles() {
        let size = Size { w: 700, h: 600 };
        let red = |x: i32, y: i32| (x * 7 + y * 13) % 31 == 0;
        let data: Vec<u8> = (0..600).flat_map(|y| (0..700).map(move |x| (x, y))).flat_map(|(x, y)| if red(x, y) { [255, 0, 0, 255] } else { [0, 0, 255, 255] }).collect();
        let mut src = FlatPixels { w: 700, h: 600, data: &data };
        let o = WandOptions { contiguous: false, ..opts(10.0) };
        let s = Selection::wand(size, &mut src, Point { x: 0, y: 0 }, Point { x: 0, y: 0 }, &o).unwrap();
        for y in 0..600 {
            for x in 0..700 {
                assert_eq!(s.get(x, y), if red(x, y) { 255 } else { 0 }, "at {x}, {y}");
            }
        }
    }

    #[test]
    fn invert_is_an_involution_and_keeps_memory_sparse() {
        let a = Selection::rect(SZ, Rect::new(100, 100, 300, 300)).unwrap();
        let inv = a.invert().unwrap();
        assert_eq!((inv.get(150, 150), inv.get(10, 10), inv.get(900, 700)), (0, 255, 255));
        assert_eq!(inv.bounds(), Rect::new(0, 0, SZ.w, SZ.h));
        let back = inv.invert().unwrap();
        assert_eq!(back.bounds(), a.bounds());
        for (x, y) in [(150, 150), (99, 150), (399, 399), (400, 400), (700, 500)] {
            assert_eq!(back.get(x, y), a.get(x, y));
        }
        assert!(Selection::all(SZ).invert().is_none(), "inverting everything selects nothing");
    }

    #[test]
    fn fill_mask_matches_get_across_tile_boundaries() {
        let s = Selection::ellipse(SZ, Rect::new(200, 100, 500, 400), true).unwrap();
        let r = Rect::new(250, 90, 300, 300);
        let mut buf = vec![0u8; (r.w * r.h) as usize];
        s.fill_mask(r, &mut buf);
        for y in (0..r.h as i32).step_by(7) {
            for x in (0..r.w as i32).step_by(5) {
                assert_eq!(buf[(y as u32 * r.w + x as u32) as usize], s.get(r.x + x, r.y + y));
            }
        }
    }

    // ── 橢圓(GIMP 演算法) ──

    #[test]
    fn ellipse_has_full_centre_empty_corners_and_a_partial_rim() {
        let s = Selection::ellipse(SZ, Rect::new(100, 100, 200, 100), true).unwrap();
        assert_eq!(s.get(200, 150), 255, "centre");
        assert_eq!(s.get(100, 100), 0, "bounding-box corner");
        let rim: Vec<u8> = (100..300).map(|x| s.get(x, 150)).filter(|v| *v > 0 && *v < 255).collect();
        assert!(!rim.is_empty(), "an antialiased ellipse has partial pixels on its rim");
        assert_eq!(s.bounds(), Rect::new(100, 100, 200, 100));
    }

    #[test]
    fn ellipse_is_exactly_symmetric_about_both_axes() {
        // GIMP 對左右 / 上下對稱的像素做了特別修正,所以結果是嚴格對稱的(不只是接近)。
        for (w, h) in [(200u32, 100u32), (201, 101), (64, 64), (7, 5), (2, 2), (1, 1), (33, 90)] {
            let r = Rect::new(40, 30, w, h);
            let s = Selection::ellipse(SZ, r, true);
            let Some(s) = s else { continue };
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    let (px, py) = (r.x + x, r.y + y);
                    let mirror_x = r.x + (w as i32 - 1 - x);
                    let mirror_y = r.y + (h as i32 - 1 - y);
                    assert_eq!(s.get(px, py), s.get(mirror_x, py), "{w}x{h}: left/right at ({x},{y})");
                    assert_eq!(s.get(px, py), s.get(px, mirror_y), "{w}x{h}: top/bottom at ({x},{y})");
                }
            }
        }
    }

    #[test]
    fn ellipse_area_matches_the_analytic_area() {
        for (w, h) in [(200u32, 100u32), (51, 51), (300, 40)] {
            let r = Rect::new(100, 100, w, h);
            let s = Selection::ellipse(SZ, r, true).unwrap();
            let area: f64 = (r.y..r.y + h as i32).flat_map(|y| (r.x..r.x + w as i32).map(move |x| (x, y))).map(|(x, y)| s.get(x, y) as f64 / 255.0).sum();
            let expect = std::f64::consts::PI * (w as f64 / 2.0) * (h as f64 / 2.0);
            assert!((area - expect).abs() / expect < 0.01, "{w}x{h}: area {area:.1} vs {expect:.1}");
        }
    }

    #[test]
    fn aliased_ellipse_selects_exactly_the_pixels_whose_centres_are_inside() {
        let r = Rect::new(100, 100, 40, 30);
        let s = Selection::ellipse(SZ, r, false).unwrap();
        let (cx, cy, a, b) = (120.0, 115.0, 20.0, 15.0);
        for y in r.y..r.y + r.h as i32 {
            for x in r.x..r.x + r.w as i32 {
                let inside = ((x as f64 + 0.5 - cx) / a).powi(2) + ((y as f64 + 0.5 - cy) / b).powi(2) <= 1.0;
                let v = s.get(x, y);
                assert!(v == 0 || v == 255, "aliased edges are hard");
                // 邊界上的像素允許差一個(GIMP 以列為單位取整)。
                let boundary = (((x as f64 + 0.5 - cx) / a).powi(2) + ((y as f64 + 0.5 - cy) / b).powi(2) - 1.0).abs() < 0.08;
                if !boundary {
                    assert_eq!(v == 255, inside, "({x},{y})");
                }
            }
        }
    }

    #[test]
    fn degenerate_ellipse_radius_falls_back_to_a_rectangle() {
        let s = Selection::ellipse_rect(SZ, Rect::new(10, 10, 30, 20), 0.0, 0.0, true).unwrap();
        assert_eq!((s.get(10, 10), s.get(39, 29), s.get(40, 29)), (255, 255, 0));
    }

    // ── 魔術棒(GIMP 行為) ──

    #[test]
    fn pixel_difference_ignores_alpha_and_uses_the_largest_rgb_channel_difference() {
        let th = 15.0 / 255.0;
        // 只差 alpha(都不是透明):視為相同顏色。
        assert_eq!(pixel_difference([200, 100, 50, 255], [200, 100, 50, 128], false, th, false, SelectCriterion::Composite), 1.0);
        // 最大通道差恰好等於門檻 → 選;多 1 → 不選。
        assert_eq!(pixel_difference([100, 100, 100, 255], [115, 100, 100, 255], false, th, false, SelectCriterion::Composite), 1.0);
        assert_eq!(pixel_difference([100, 100, 100, 255], [116, 100, 100, 255], false, th, false, SelectCriterion::Composite), 0.0);
        // 候選像素完全透明 → 永遠不選(除非是選透明模式)。
        assert_eq!(pixel_difference([0, 0, 0, 255], [0, 0, 0, 0], false, th, false, SelectCriterion::Composite), 0.0);
        // 選透明模式:只比 alpha。
        assert_eq!(pixel_difference([0, 0, 0, 0], [255, 255, 255, 0], false, th, true, SelectCriterion::Composite), 1.0);
        assert_eq!(pixel_difference([0, 0, 0, 0], [255, 255, 255, 40], false, th, true, SelectCriterion::Composite), 0.0);
    }

    #[test]
    fn antialiased_difference_ramps_linearly_between_one_and_one_and_a_half_thresholds() {
        let th = 20.0 / 255.0;
        let at = |d: u8| pixel_difference([100, 0, 0, 255], [100 + d, 0, 0, 255], true, th, false, SelectCriterion::Composite);
        assert_eq!(at(0), 1.0);
        assert_eq!(at(20), 1.0, "up to the threshold: fully selected");
        assert!((at(25) - 0.5).abs() < 1e-5, "1.25x threshold is half selected, got {}", at(25));
        assert!((at(28) - 0.2).abs() < 1e-5, "1.4x threshold, got {}", at(28));
        assert_eq!(at(30), 0.0, "1.5x threshold and beyond: not selected");
        assert_eq!(at(60), 0.0);
        // 門檻為 0 時抗鋸齒不生效,只選完全相同的顏色。
        assert_eq!(pixel_difference([100, 0, 0, 255], [101, 0, 0, 255], true, 0.0, false, SelectCriterion::Composite), 0.0);
    }

    /// 在圖層上畫一個 100×100 的紅色方塊,背景透明,圖層左上角位移 (30, 20)。
    fn layer_with_square() -> Layer {
        let mut l = Layer::new(gimp_engine::LayerId(1), "l".into(), SZ);
        l.offset = Point { x: 30, y: 20 };
        paint(&mut l, Rect::new(100, 100, 100, 100), [255, 0, 0, 255]);
        l
    }

    fn paint(l: &mut Layer, r: Rect, rgba: [u8; 4]) {
        for y in r.y..r.y + r.h as i32 {
            for x in r.x..r.x + r.w as i32 {
                let t = l.tile_for_write(TileCoord { tx: x / T, ty: y / T });
                let i = (((y % T) * T + (x % T)) * 4) as usize;
                t[i..i + 4].copy_from_slice(&rgba);
            }
        }
    }

    #[test]
    fn wand_selects_the_connected_region_and_respects_layer_offset() {
        let l = layer_with_square();
        // 方塊在文件座標 (130..230, 120..220)。
        let sq = wand_layer(&l, Point { x: 150, y: 150 }, &opts(15.0)).unwrap();
        assert_eq!(sq.bounds(), Rect::new(130, 120, 100, 100));
        assert_eq!((sq.get(130, 120), sq.get(229, 219), sq.get(129, 120), sq.get(230, 220)), (255, 255, 0, 0));
        // 起點是完全透明的背景:預設「選透明區域」開啟,所以選出背景(方塊是洞)。
        let bg = wand_layer(&l, Point { x: 600, y: 600 }, &opts(15.0)).unwrap();
        assert_eq!((bg.get(600, 600), bg.get(150, 150)), (255, 0));
        // 種子在圖層外 = 沒有東西。
        assert!(wand_layer(&l, Point { x: 5, y: 5 }, &opts(15.0)).is_none());
    }

    #[test]
    fn wand_never_selects_transparent_pixels_when_the_start_is_opaque_or_the_option_is_off() {
        let l = layer_with_square();
        // 非常大的門檻也不會把透明背景包進來(起點不透明)。
        let big = wand_layer(&l, Point { x: 150, y: 150 }, &opts(255.0)).unwrap();
        assert_eq!(big.bounds(), Rect::new(130, 120, 100, 100));
        // 起點透明但關掉「選透明區域」:什麼都選不到(透明像素永遠不選,起點自己也是)。
        let off = WandOptions { select_transparent: false, ..opts(15.0) };
        assert!(wand_layer(&l, Point { x: 600, y: 600 }, &off).is_none());
    }

    #[test]
    fn wand_contiguous_stops_at_a_gap_but_global_mode_crosses_it() {
        let mut l = layer_with_square();
        paint(&mut l, Rect::new(400, 100, 40, 40), [255, 0, 0, 255]);
        let near_only = wand_layer(&l, Point { x: 150, y: 150 }, &opts(10.0)).unwrap();
        assert_eq!(near_only.get(450, 130), 0);
        let global = WandOptions { contiguous: false, ..opts(10.0) };
        let both = wand_layer(&l, Point { x: 150, y: 150 }, &global).unwrap();
        assert_eq!((both.get(150, 150), both.get(450, 130), both.get(300, 300)), (255, 255, 0));
    }

    #[test]
    fn wand_diagonal_neighbours_option_connects_corner_touching_pixels() {
        let mut l = Layer::new(gimp_engine::LayerId(1), "l".into(), SZ);
        paint(&mut l, Rect::new(10, 10, 5, 5), [9, 9, 9, 255]);
        paint(&mut l, Rect::new(15, 15, 5, 5), [9, 9, 9, 255]); // 只在一個角相接
        let four = wand_layer(&l, Point { x: 12, y: 12 }, &opts(5.0)).unwrap();
        assert_eq!((four.get(12, 12), four.get(17, 17)), (255, 0));
        let eight = wand_layer(&l, Point { x: 12, y: 12 }, &WandOptions { diagonal: true, ..opts(5.0) }).unwrap();
        assert_eq!((eight.get(12, 12), eight.get(17, 17)), (255, 255));
    }

    #[test]
    fn wand_threshold_decides_which_shades_belong() {
        let mut l = Layer::new(gimp_engine::LayerId(1), "l".into(), SZ);
        paint(&mut l, Rect::new(0, 0, 50, 50), [100, 100, 100, 255]);
        paint(&mut l, Rect::new(50, 0, 50, 50), [120, 120, 120, 255]);
        let tight = wand_layer(&l, Point { x: 10, y: 10 }, &opts(5.0)).unwrap();
        let loose = wand_layer(&l, Point { x: 10, y: 10 }, &opts(25.0)).unwrap();
        assert_eq!((tight.get(10, 10), tight.get(70, 10)), (255, 0));
        assert_eq!((loose.get(10, 10), loose.get(70, 10)), (255, 255));
        // 差 20,門檻剛好 20 → 選;19 → 不選。
        assert_eq!(wand_layer(&l, Point { x: 10, y: 10 }, &opts(20.0)).unwrap().get(70, 10), 255);
        assert_eq!(wand_layer(&l, Point { x: 10, y: 10 }, &opts(19.0)).unwrap().get(70, 10), 0);
    }

    #[test]
    fn wand_antialias_makes_a_soft_edge_around_the_threshold() {
        // 一條漸層:每個像素比前一個亮 1,從 100 到 160。
        let mut l = Layer::new(gimp_engine::LayerId(1), "l".into(), SZ);
        for i in 0..61 {
            paint(&mut l, Rect::new(i, 0, 1, 10), [100 + i as u8, 100 + i as u8, 100 + i as u8, 255]);
        }
        let aa = WandOptions { antialias: true, ..opts(20.0) };
        let s = wand_layer(&l, Point { x: 0, y: 5 }, &aa).unwrap();
        assert_eq!(s.get(20, 5), 255, "within the threshold");
        assert!(s.get(25, 5) > 100 && s.get(25, 5) < 160, "1.25x threshold ≈ half: {}", s.get(25, 5));
        assert!(s.get(28, 5) > 0 && s.get(28, 5) < s.get(25, 5), "the ramp falls off");
        assert_eq!(s.get(31, 5), 0, "beyond 1.5x threshold");
        // 沒有抗鋸齒時是硬邊。
        let hard = wand_layer(&l, Point { x: 0, y: 5 }, &opts(20.0)).unwrap();
        assert_eq!((hard.get(20, 5), hard.get(21, 5)), (255, 0));
    }

    #[test]
    fn wand_started_on_transparent_selects_by_alpha_only() {
        let mut l = Layer::new(gimp_engine::LayerId(1), "l".into(), SZ);
        // 全透明背景(顏色任意)上有一個半透明方塊。
        paint(&mut l, Rect::new(10, 10, 20, 20), [50, 60, 70, 128]);
        let s = wand_layer(&l, Point { x: 500, y: 500 }, &opts(15.0)).unwrap();
        assert_eq!((s.get(500, 500), s.get(15, 15)), (255, 0), "the half-transparent square is not 'transparent'");
    }

    #[test]
    fn wand_can_sample_a_flattened_image() {
        let mut data = vec![0u8; 20 * 10 * 4];
        for y in 0..10 {
            for x in 0..20 {
                let i = (y * 20 + x) * 4;
                let v = if x < 10 { [10, 20, 30, 255] } else { [200, 20, 30, 255] };
                data[i..i + 4].copy_from_slice(&v);
            }
        }
        let mut src = FlatPixels { w: 20, h: 10, data: &data };
        let s = Selection::wand(SZ, &mut src, Point { x: 0, y: 0 }, Point { x: 3, y: 3 }, &opts(10.0)).unwrap();
        assert_eq!((s.get(3, 3), s.get(15, 3)), (255, 0));
        assert_eq!(s.bounds(), Rect::new(0, 0, 10, 10));
    }

    #[test]
    fn from_layer_alpha_copies_alpha_with_offset() {
        let l = layer_with_square();
        let s = Selection::from_layer_alpha(SZ, &l).unwrap();
        assert_eq!(s.bounds(), Rect::new(130, 120, 100, 100));
        assert_eq!((s.get(130, 120), s.get(129, 120)), (255, 0));
    }

    // ── 輪廓 ──

    fn p(x: i32, y: i32) -> Point {
        Point { x, y }
    }

    /// 迴圈的有號面積(鞋帶公式)。y 向下、選中在左手邊 => 為負。
    fn area2(l: &[Point]) -> i64 {
        (0..l.len()).map(|i| { let (a, b) = (l[i], l[(i + 1) % l.len()]); a.x as i64 * b.y as i64 - b.x as i64 * a.y as i64 }).sum()
    }

    #[test]
    fn outline_of_a_rect_is_its_four_corners_with_the_selection_on_the_left() {
        let s = Selection::rect(SZ, Rect::new(10, 20, 30, 40)).unwrap();
        let o = s.outline();
        assert_eq!(o.len(), 1);
        let mut corners = o[0].clone();
        corners.sort_by_key(|q| (q.y, q.x));
        assert_eq!(corners, vec![p(10, 20), p(40, 20), p(10, 60), p(40, 60)]);
        assert_eq!(area2(&o[0]), -2 * 30 * 40, "selected area is on the left of the travel direction");
    }

    #[test]
    fn outline_follows_the_half_way_threshold() {
        // 127 不算選中,128 算(GIMP:值大於 0.5)。
        let s = Selection::from_fn(SZ, Rect::new(0, 0, 4, 1), |x, _| [127, 128, 128, 127][x as usize]).unwrap();
        let o = s.outline();
        assert_eq!(o.len(), 1);
        assert_eq!(area2(&o[0]), -2 * 2);
        let none = Selection::from_fn(SZ, Rect::new(0, 0, 4, 4), |_, _| 127).unwrap();
        assert!(none.outline().is_empty());
    }

    #[test]
    fn outline_has_a_hole_loop_for_a_subtracted_region() {
        let a = Selection::rect(SZ, Rect::new(0, 0, 100, 100));
        let hole = Selection::rect(SZ, Rect::new(40, 40, 20, 20));
        let s = Selection::combine(a.as_ref(), SelectionOp::Subtract, hole).unwrap();
        let mut areas: Vec<i64> = s.outline().iter().map(|l| area2(l)).collect();
        areas.sort();
        assert_eq!(areas, vec![-2 * 100 * 100, 2 * 20 * 20], "outer loop encloses, hole runs the other way");
    }

    #[test]
    fn diagonal_touching_pixels_form_two_separate_loops() {
        let s = Selection::from_fn(SZ, Rect::new(0, 0, 2, 2), |x, y| if x == y { 255 } else { 0 }).unwrap();
        let o = s.outline();
        assert_eq!(o.len(), 2, "4-connected: the corner-touching pixels are not joined");
        assert!(o.iter().all(|l| l.len() == 4 && area2(l) == -2));
    }

    #[test]
    fn outline_includes_the_document_border() {
        let s = Selection::all(SZ);
        let o = s.outline();
        assert_eq!(o.len(), 1);
        assert_eq!(area2(&o[0]), -2 * 1000 * 800);
        assert_eq!(o[0].len(), 4);
        // 貼著文件邊緣的選取也一樣
        let corner = Selection::rect(SZ, Rect::new(0, 0, 10, 10)).unwrap().outline();
        assert_eq!(area2(&corner[0]), -200);
    }

    #[test]
    fn outline_works_across_tile_boundaries_and_stays_cheap_for_big_regions() {
        // 跨越多個分塊邊界:矩形的輪廓仍只有四個轉角。
        let s = Selection::rect(Size { w: 8000, h: 6000 }, Rect::new(100, 100, 7000, 5000)).unwrap();
        let o = s.outline();
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].len(), 4);
        assert_eq!(area2(&o[0]), -2 * 7000 * 5000);
        // 橢圓橫跨很多分塊,輪廓是一個封閉迴圈,面積約等於橢圓面積。
        let e = Selection::ellipse(SZ, Rect::new(50, 50, 700, 500), true).unwrap().outline();
        assert_eq!(e.len(), 1);
        let a = -(area2(&e[0]) as f64) / 2.0;
        let expect = std::f64::consts::PI * 350.0 * 250.0;
        assert!((a - expect).abs() / expect < 0.01, "{a} vs {expect}");
    }

    #[test]
    fn outline_is_deterministic() {
        let s = Selection::ellipse(SZ, Rect::new(10, 10, 300, 200), true).unwrap();
        assert_eq!(s.outline(), s.outline());
    }

    #[test]
    fn feathering_softens_the_edge_and_keeps_the_canvas_edge() {
        let size = Size { w: 100, h: 60 };
        // Touches the left, top and bottom canvas edges; only the right side is an edge of the selection.
        let s = Selection::rect(size, Rect::new(0, 0, 50, 60)).unwrap().feather(10.0).unwrap();
        assert_eq!((s.get(0, 0), s.get(20, 59), s.get(70, 30)), (255, 255, 0), "canvas edges stay solid");
        let edge: Vec<u8> = (44..56).map(|x| s.get(x, 30)).collect();
        assert!(edge.windows(2).all(|p| p[0] >= p[1]), "{edge:?}");
        assert!((i32::from(s.get(49, 30)) + i32::from(s.get(50, 30)) - 255).abs() <= 1, "symmetric around the edge: {edge:?}");
        assert!(s.get(45, 30) < 255 && s.get(54, 30) > 0);
    }

    /// GIMP's grow and shrink: a disc window (radius 1 is the 3x3 square), outside the canvas unselected.
    #[test]
    fn grow_and_shrink_use_gimps_disc() {
        assert_eq!(disc_heights(1), [1, 1]);
        assert_eq!(disc_heights(5), [5, 5, 5, 4, 4, 2]);
        let size = Size { w: 100, h: 60 };
        let s = Selection::rect(size, Rect::new(0, 20, 30, 20)).unwrap();
        let grown = s.grow(5).unwrap();
        assert_eq!(grown.bounds(), Rect::new(0, 15, 35, 30));
        // The corner is rounded: straight out 5 pixels, diagonally less.
        assert_eq!((grown.get(34, 30), grown.get(34, 15), grown.get(31, 16)), (255, 0, 255));
        assert_eq!(s.shrink(5, false).unwrap().bounds(), Rect::new(5, 25, 20, 10), "the canvas edge shrinks too");
        assert_eq!(s.shrink(5, true).unwrap().bounds(), Rect::new(0, 25, 25, 10), "edge lock keeps it");
        assert!(s.shrink(10, false).is_none());
    }

    // ── 寫入混合 ──

    #[test]
    fn blend_px_interpolates_in_premultiplied_space() {
        let (old, new) = ([10, 20, 30, 255], [200, 100, 50, 255]);
        assert_eq!(blend_px(old, new, 0, Light::Off), old);
        assert_eq!(blend_px(old, new, 255, Light::Off), new);
        assert_eq!(blend_px([0, 0, 0, 255], [255; 4], 128, Light::Srgb), [188, 188, 188, 255]);
        let mid = blend_px(old, new, 128, Light::Off);
        assert!(mid[0] > 100 && mid[0] < 110 && mid[3] == 255, "{mid:?}");
        let over_clear = blend_px([0, 0, 0, 0], [200, 100, 50, 255], 128, Light::Off);
        assert_eq!(&over_clear[..3], &[200, 100, 50], "colour must not be darkened by the transparent backdrop");
        assert!((over_clear[3] as i32 - 128).abs() <= 1);
    }

    // ── Border / Sharpen / Remove Holes ──

    fn square(x: i32, y: i32, n: u32) -> Selection {
        Selection::rect(SZ, Rect::new(x, y, n, n)).unwrap()
    }

    #[test]
    fn border_hard_keeps_a_ring_reaching_radius_minus_half_either_side() {
        let s = square(20, 20, 10);
        let b = s.border(2, BorderStyle::Hard, false).unwrap();
        // 過渡像素是外圈;視窗 `n - 0.5`:水平偏移 2、垂直偏移 0 或 1 在視窗內,(2,2) 不在。
        assert_eq!((b.get(18, 25), b.get(17, 25)), (255, 0));
        assert_eq!((b.get(22, 25), b.get(23, 25)), (255, 0));
        assert_eq!(b.get(25, 25), 0, "the middle is not part of the border");
        assert_eq!(b.get(18, 18), 0, "the diagonal (2,2) is outside GIMP's window");
        assert_eq!(b.get(19, 19), 255);
        // 半徑 1:只有過渡像素本身。
        let one = s.border(1, BorderStyle::Hard, false).unwrap();
        assert_eq!((one.get(20, 25), one.get(19, 25), one.get(21, 25)), (255, 0, 0));
    }

    #[test]
    fn border_smooth_is_grow_minus_shrink_and_feathered_fades_outwards() {
        let s = square(20, 20, 10);
        let smooth = s.border(2, BorderStyle::Smooth, false).unwrap();
        assert_eq!((smooth.get(18, 25), smooth.get(22, 25), smooth.get(23, 25), smooth.get(25, 25)), (255, 255, 0, 0));
        let f = s.border(4, BorderStyle::Feathered, false).unwrap();
        assert_eq!(f.get(20, 25), 255, "on the edge pixel the density is 1");
        assert!(f.get(18, 25) > 0 && f.get(18, 25) < 255 && f.get(16, 25) < f.get(18, 25), "it fades with distance");
    }

    #[test]
    fn border_edge_lock_decides_whether_the_canvas_edge_counts_as_an_edge() {
        let s = Selection::rect(SZ, Rect::new(0, 100, 50, 50)).unwrap();
        let open = s.border(1, BorderStyle::Hard, false).unwrap();
        let locked = s.border(1, BorderStyle::Hard, true).unwrap();
        assert_eq!(open.get(0, 120), 255, "outside the canvas is unselected, so the left column is an edge");
        assert_eq!(locked.get(0, 120), 0, "with edge lock the canvas edge is not");
        assert_eq!(locked.get(25, 100), 255);
    }

    #[test]
    fn sharpen_thresholds_at_half() {
        let s = square(100, 100, 40).feather(6.0).unwrap();
        let sharp = s.sharpen().unwrap();
        let mut hard = 0;
        for y in 80..160 {
            for x in 80..160 {
                let (a, b) = (s.get(x, y), sharp.get(x, y));
                assert_eq!(b, if a >= 128 { 255 } else { 0 });
                hard += (a > 0 && a < 255) as u32;
            }
        }
        assert!(hard > 0, "the source really had soft edges");
    }

    #[test]
    fn remove_holes_fills_enclosed_holes_only() {
        let ring = Selection::combine(Some(&square(10, 10, 30)), SelectionOp::Subtract, Some(square(20, 20, 10))).unwrap();
        assert_eq!(ring.get(25, 25), 0);
        let filled = ring.remove_holes().unwrap();
        assert_eq!((filled.get(25, 25), filled.get(15, 15)), (255, 255));
        // 開口通到外框邊緣的洞不是洞。
        let notch = Selection::combine(Some(&square(10, 10, 30)), SelectionOp::Subtract, Selection::rect(SZ, Rect::new(20, 10, 10, 15))).unwrap();
        let same = notch.remove_holes().unwrap();
        assert_eq!(same.get(25, 15), 0);
    }
}
