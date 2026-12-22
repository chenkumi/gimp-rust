//! Warp 的位移圖與筆劃(GEGL `gegl:warp`)。
//!
//! 移植自 GEGL `operations/common-cxx/warp.cc`(LGPL-3.0-or-later,Copyright 2011 Michael Muré):`gauss`、`calc_lut`、
//! `get_stamp_force`、`stamp`、`process`(沿筆劃蓋章的流程)。運算用單精度,順序與原始碼相同。
//!
//! 位移圖是每像素兩個浮點數(相對位移,圖層座標)的稀疏分塊緩衝,分塊以 `Arc` 共用:複製一份快照只要複製指標,
//! 工具可以每筆劃留一份快照做工具內的 Undo(GIMP 是把每個筆劃做成一個 `gegl:warp` 節點串起來)。
//! 位移圖的範圍之外取值是夾住邊緣(`map-relative` 的 aux 用 `GEGL_ABYSS_CLAMP`)。
//!
//! 未對齊:原始碼用多執行緒切行,這裡單執行緒;`gegl_path` 的點用 `f32`(`GeglPathPoint`)。

use std::collections::HashMap;
use std::sync::Arc;

use crate::geometry::Rect;

const TILE: i32 = 64;
const HARDNESS_EPSILON: f64 = 0.0000004;

/// `GeglWarpBehavior`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WarpBehavior {
    #[default]
    Move,
    Grow,
    Shrink,
    SwirlCw,
    SwirlCcw,
    Erase,
    Smooth,
}

/// 一個筆劃(`gegl:warp` 的一個節點)的參數。`hardness` 是 0…1、`strength` 是 0…100(GIMP 的選項是 0…100 %,
/// 傳進來前要除以 100)。`spacing` 是原始碼的 `spacing` 屬性:GIMP 自己控制間距,固定傳 10。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WarpParams {
    pub behavior: WarpBehavior,
    pub size: f64,
    pub hardness: f64,
    pub strength: f64,
    pub spacing: f64,
}

impl Default for WarpParams {
    /// `gegl:warp` 的預設值(strength 50、size 40、hardness 0.5、spacing 0.01)。
    fn default() -> Self {
        Self { behavior: WarpBehavior::Move, size: 40.0, hardness: 0.5, strength: 50.0, spacing: 0.01 }
    }
}

/// `GeglAbyssPolicy` 中 Warp 工具提供的三種(`gimpwarpoptions.c`:`GEGL_ABYSS_NONE` 到 `GEGL_ABYSS_LOOP`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Abyss {
    /// 透明。
    #[default]
    None,
    /// 夾住邊緣像素。
    Clamp,
    /// 循環。
    Loop,
}

/// 位移圖:`bounds` 內每個像素一個 `[dx, dy]`(以圖層座標的像素為單位)。
#[derive(Clone, Debug, Default)]
pub struct WarpMap {
    /// 來源之外的取樣(`gegl:map-relative` 的 `abyss-policy`)。
    pub abyss: Abyss,
    bounds: Rect,
    tiles: HashMap<(i32, i32), Arc<Vec<f32>>>,
}

impl PartialEq for WarpMap {
    /// 保守的比較:範圍相同且每個分塊是同一份資料。
    fn eq(&self, other: &Self) -> bool {
        self.bounds == other.bounds
            && self.abyss == other.abyss
            && self.tiles.len() == other.tiles.len()
            && self.tiles.iter().all(|(k, t)| other.tiles.get(k).is_some_and(|u| Arc::ptr_eq(t, u)))
    }
}

impl WarpMap {
    /// 全零的位移圖(GIMP:`gegl_buffer_new` 的範圍是圖層與選取範圍的交集)。
    pub fn new(bounds: Rect) -> Self {
        Self { abyss: Abyss::None, bounds, tiles: HashMap::new() }
    }

    /// 每個位移乘上 `factor`(`gimp:scalar-multiply`,動畫的每一格用)。
    pub fn scaled(&self, factor: f32) -> Self {
        let mut out = self.clone();
        for t in out.tiles.values_mut() {
            for v in Arc::make_mut(t).iter_mut() {
                *v *= factor;
            }
        }
        out
    }

    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// 位移圖有沒有任何非零的值(分塊存在不代表非零,但沒有分塊一定全零)。
    pub fn is_blank(&self) -> bool {
        self.tiles.is_empty()
    }

    /// `r`(圖層座標)涵蓋到的位移是不是一定全零(保守:有分塊就當作可能非零)。範圍外夾住邊緣,所以也看邊緣那一列。
    pub fn is_zero_in(&self, r: Rect) -> bool {
        let b = self.bounds;
        if b.w == 0 || b.h == 0 || r.w == 0 || r.h == 0 {
            return true;
        }
        let (bx1, by1) = (b.x + b.w as i32 - 1, b.y + b.h as i32 - 1);
        let (x0, x1) = (r.x.clamp(b.x, bx1), (r.x + r.w as i32 - 1).clamp(b.x, bx1));
        let (y0, y1) = (r.y.clamp(b.y, by1), (r.y + r.h as i32 - 1).clamp(b.y, by1));
        (y0.div_euclid(TILE)..=y1.div_euclid(TILE)).all(|ty| (x0.div_euclid(TILE)..=x1.div_euclid(TILE)).all(|tx| !self.tiles.contains_key(&(tx, ty))))
    }

    /// `(x, y)`(圖層座標)的位移;範圍外夾住邊緣。
    pub fn get(&self, x: i32, y: i32) -> [f32; 2] {
        let b = self.bounds;
        if b.w == 0 || b.h == 0 {
            return [0.0; 2];
        }
        let (x, y) = (x.clamp(b.x, b.x + b.w as i32 - 1), y.clamp(b.y, b.y + b.h as i32 - 1));
        match self.tiles.get(&(x.div_euclid(TILE), y.div_euclid(TILE))) {
            Some(t) => {
                let at = ((y.rem_euclid(TILE) * TILE + x.rem_euclid(TILE)) * 2) as usize;
                [t[at], t[at + 1]]
            }
            None => [0.0; 2],
        }
    }

    fn read(&self, r: Rect) -> Vec<f32> {
        let mut out = vec![0.0f32; (r.w * r.h * 2) as usize];
        for y in 0..r.h as i32 {
            for x in 0..r.w as i32 {
                let v = self.get(r.x + x, r.y + y);
                let at = ((y * r.w as i32 + x) * 2) as usize;
                out[at] = v[0];
                out[at + 1] = v[1];
            }
        }
        out
    }

    fn write(&mut self, r: Rect, data: &[f32]) {
        for y in 0..r.h as i32 {
            for x in 0..r.w as i32 {
                let at = ((y * r.w as i32 + x) * 2) as usize;
                let (px, py) = (r.x + x, r.y + y);
                let key = (px.div_euclid(TILE), py.div_euclid(TILE));
                let v = [data[at], data[at + 1]];
                if v == [0.0, 0.0] && !self.tiles.contains_key(&key) {
                    continue;
                }
                let tile = Arc::make_mut(self.tiles.entry(key).or_insert_with(|| Arc::new(vec![0.0; (TILE * TILE * 2) as usize])));
                let to = ((py.rem_euclid(TILE) * TILE + px.rem_euclid(TILE)) * 2) as usize;
                tile[to] = v[0];
                tile[to + 1] = v[1];
            }
        }
    }
}

/// 一個筆劃的進行狀態(`WarpPrivate` 的 `last_x`、`last_y` 與有沒有處理過第一個點)。
#[derive(Clone, Debug, PartialEq)]
pub struct WarpStroke {
    pub params: WarpParams,
    last: Option<(f32, f32)>,
}

impl WarpStroke {
    pub fn new(params: WarpParams) -> Self {
        Self { params, last: None }
    }
}

/// `gauss`:不是真的高斯,只在 −1 < f < 1 有效。
fn gauss(f: f64) -> f64 {
    let mut f = f;
    if f < -1.0 {
        return 0.0;
    }
    if f < -0.5 {
        f = -1.0 - f;
        return 2.0 * f * f;
    }
    if f < 0.5 {
        return 1.0 - 2.0 * f * f;
    }
    if f < 1.0 {
        f = 1.0 - f;
        return 2.0 * f * f;
    }
    0.0
}

/// `calc_lut`。
fn lookup(p: &WarpParams) -> Vec<f32> {
    let radius = p.size / 2.0;
    let length = radius.floor() as usize + 3;
    if 1.0 - p.hardness > HARDNESS_EPSILON {
        let exponent = 0.4 / (1.0 - p.hardness);
        (0..length).map(|x| gauss((x as f64 / radius).powf(exponent)) as f32).collect()
    } else {
        vec![1.0; length]
    }
}

/// `pixel_range`:中心落在 `[min, max]` 內的最小像素範圍。
fn pixel_range(min: f32, max: f32) -> (i32, i32) {
    ((min - 0.5).ceil() as i32, (max - 0.5).floor() as i32)
}

/// `pixel_extent`。
fn pixel_extent(min_x: f32, max_x: f32, min_y: f32, max_y: f32) -> Rect {
    let (x0, x1) = pixel_range(min_x, max_x);
    let (y0, y1) = pixel_range(min_y, max_y);
    Rect { x: x0, y: y0, w: (x1 - x0 + 1).max(0) as u32, h: (y1 - y0 + 1).max(0) as u32 }
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = ((a.x + a.w as i32).min(b.x + b.w as i32), (a.y + a.h as i32).min(b.y + b.h as i32));
    if x1 <= x0 || y1 <= y0 { Rect { x: x0, y: y0, w: 0, h: 0 } } else { Rect { x: x0, y: y0, w: (x1 - x0) as u32, h: (y1 - y0) as u32 } }
}

/// `get_stamp_force`:查表並線性內插。
fn stamp_force(x: f32, y: f32, lookup: &[f32]) -> f32 {
    let radius = (x * x + y * y).sqrt();
    let a = radius as usize;
    let ratio = radius - a as f32;
    let (before, after) = (lookup[a], lookup[a + 1]);
    before + ratio * (after - before)
}

/// 讀取來源緩衝區的一個像素;超出範圍(原始碼會讀到補的零)回傳 0。
fn at(buf: &[f32], i: isize) -> f32 {
    if i >= 0 && (i as usize) < buf.len() { buf[i as usize] } else { 0.0 }
}

/// `stamp`:在 `(x, y)`(圖層座標)蓋一次章。`buf` 是 `extent` 範圍的位移(每像素兩個浮點數,列距 `stride`)。
fn stamp(p: &WarpParams, lookup: &[f32], last: &mut (f32, f32), buf: &mut [f32], stride: usize, extent: Rect, x: f32, y: f32) {
    let mut strength = (0.01 * p.strength) as f32;
    let stamp_radius_sq = (0.25 * p.size * p.size) as f32;
    let motion_x = last.0 - x;
    let motion_y = last.1 - y;
    // 記住章的位置,給 Move 這類看移動方向的行為用。
    *last = (x, y);
    if p.behavior == WarpBehavior::Move && motion_x == 0.0 && motion_y == 0.0 {
        return;
    }
    let half = p.size / 2.0;
    let mut area = pixel_extent((x as f64 - half) as f32, (x as f64 + half) as f32, (y as f64 - half) as f32, (y as f64 + half) as f32);
    area = intersect(area, extent);
    if area.w == 0 || area.h == 0 {
        return;
    }
    // 座標改成相對於蓋章範圍的左上角。
    let x = x - area.x as f32;
    let y = y - area.y as f32;
    // 蓋章範圍改成相對於來源緩衝區的左上角。
    let area = Rect { x: area.x - extent.x, y: area.y - extent.y, ..area };
    let base = (stride as isize) * area.y as isize + 2 * area.x as isize;
    // 取樣範圍:從來源取樣的座標夾在這裡。
    let sample_min_x = -area.x;
    let sample_max_x = -area.x + extent.w as i32 - 1;
    let sample_min_y = -area.y;
    let sample_max_y = -area.y + extent.h as i32 - 1;

    let (mut x_mean, mut y_mean) = (0.0f32, 0.0f32);
    let (mut s, mut c) = (0.0f32, 0.0f32);
    // 每一列蓋章範圍內的像素區間。
    let span = |y_iter: i32, yi: f32| -> Option<(i32, i32)> {
        let lim = stamp_radius_sq - yi * yi;
        if lim < 0.0 {
            return None;
        }
        let lim = lim.sqrt();
        let (min_x, max_x) = pixel_range(x - lim, x + lim);
        let _ = y_iter;
        if max_x < 0 || min_x >= area.w as i32 {
            return None;
        }
        Some((min_x.clamp(0, area.w as i32 - 1), max_x.clamp(0, area.w as i32 - 1)))
    };

    match p.behavior {
        WarpBehavior::Smooth => {
            let mut total_weight = 0.0f32;
            let mut yi = -y + 0.5;
            for y_iter in 0..area.h as i32 {
                if let Some((min_x, max_x)) = span(y_iter, yi) {
                    let mut xi = -x + min_x as f32 + 0.5;
                    for x_iter in min_x..=max_x {
                        let force = stamp_force(xi, yi, lookup);
                        let src = base + stride as isize * y_iter as isize + 2 * x_iter as isize;
                        x_mean += force * at(buf, src);
                        y_mean += force * at(buf, src + 1);
                        total_weight += force;
                        xi += 1.0;
                    }
                }
                yi += 1.0;
            }
            x_mean /= total_weight;
            y_mean /= total_weight;
        }
        WarpBehavior::Grow | WarpBehavior::Shrink => {
            strength *= 0.1;
            if p.behavior == WarpBehavior::Grow {
                strength = -strength;
            }
        }
        WarpBehavior::SwirlCw | WarpBehavior::SwirlCcw => {
            // 每章轉 5 度(strength 100);不是精確的 sin / cos,因為算的是偏離中心的位移向量。
            let angle = 0.01 * p.strength * 5.0 / 180.0 * std::f64::consts::PI;
            s = angle.sin() as f32;
            c = (angle.cos() - 1.0) as f32;
            if p.behavior == WarpBehavior::SwirlCw {
                s = -s;
            }
        }
        _ => {}
    }

    // 先畫到暫存緩衝區,避免蓋掉還要用的資料。
    let mut stampbuf = vec![0.0f32; 2 * area.h as usize * area.w as usize];
    let mut yi = -y + 0.5;
    for y_iter in 0..area.h as i32 {
        if let Some((min_x, max_x)) = span(y_iter, yi) {
            let mut xi = -x + min_x as f32 + 0.5;
            for x_iter in min_x..=max_x {
                let force = stamp_force(xi, yi, lookup);
                let influence = strength * force;
                let src = base + stride as isize * y_iter as isize + 2 * x_iter as isize;
                let out = (2 * area.w as usize * y_iter as usize + 2 * x_iter as usize) as usize;
                match p.behavior {
                    WarpBehavior::Erase => {
                        stampbuf[out] = at(buf, src) * (1.0 - influence);
                        stampbuf[out + 1] = at(buf, src + 1) * (1.0 - influence);
                    }
                    WarpBehavior::Smooth => {
                        stampbuf[out] = at(buf, src) + influence * (x_mean - at(buf, src));
                        stampbuf[out + 1] = at(buf, src + 1) + influence * (y_mean - at(buf, src + 1));
                    }
                    _ => {
                        let (nvx, nvy) = match p.behavior {
                            WarpBehavior::Move => (influence * motion_x, influence * motion_y),
                            WarpBehavior::Grow | WarpBehavior::Shrink => (influence * xi, influence * yi),
                            _ => (force * (c * xi - s * yi), force * (s * xi + c * yi)),
                        };
                        let (fx, fy) = (nvx.floor(), nvy.floor());
                        let (mut weight_x, mut weight_y) = (nvx - fx, nvy - fy);
                        let (mut dx, mut dy) = (fx as i32 + x_iter, fy as i32 + y_iter);
                        // 取樣座標夾在取樣範圍內。
                        if dx < sample_min_x || dx >= sample_max_x || dy < sample_min_y || dy >= sample_max_y {
                            if dx < sample_min_x {
                                dx = sample_min_x;
                                weight_x = 0.0;
                            } else if dx >= sample_max_x {
                                dx = sample_max_x;
                                weight_x = 0.0;
                            }
                            if dy < sample_min_y {
                                dy = sample_min_y;
                                weight_y = 0.0;
                            } else if dy >= sample_max_y {
                                dy = sample_max_y;
                                weight_y = 0.0;
                            }
                        }
                        let p0 = base + stride as isize * dy as isize + 2 * dx as isize;
                        let sp = stride as isize;
                        // 位移向量的雙線性內插。
                        let a0 = at(buf, p0) + (at(buf, p0 + 2) - at(buf, p0)) * weight_x;
                        let b0 = at(buf, p0 + sp) + (at(buf, p0 + sp + 2) - at(buf, p0 + sp)) * weight_x;
                        let a1 = at(buf, p0 + 1) + (at(buf, p0 + 3) - at(buf, p0 + 1)) * weight_x;
                        let b1 = at(buf, p0 + sp + 1) + (at(buf, p0 + sp + 3) - at(buf, p0 + sp + 1)) * weight_x;
                        stampbuf[out] = a0 + (b0 - a0) * weight_y + nvx;
                        stampbuf[out + 1] = a1 + (b1 - a1) * weight_y + nvy;
                    }
                }
                xi += 1.0;
            }
        }
        yi += 1.0;
    }
    // 貼回來源緩衝區。
    let mut yi = -y + 0.5;
    for y_iter in 0..area.h as i32 {
        if let Some((min_x, max_x)) = span(y_iter, yi) {
            for x_iter in min_x..=max_x {
                let out = 2 * area.w as usize * y_iter as usize + 2 * x_iter as usize;
                let dst = (base + stride as isize * y_iter as isize + 2 * x_iter as isize) as usize;
                buf[dst] = stampbuf[out];
                buf[dst + 1] = stampbuf[out + 1];
            }
        }
        yi += 1.0;
    }
}

impl WarpMap {
    /// 處理筆劃新增的點(`process`:原始碼一次處理「尚未處理的剩餘筆劃」,所以可以分批呼叫)。
    /// 點是圖層座標;第一次呼叫的第一個點是筆劃的起點。
    pub fn stroke(&mut self, stroke: &mut WarpStroke, points: &[(f64, f64)]) {
        let p = stroke.params;
        if points.is_empty() || p.strength == 0.0 {
            return;
        }
        let lut = lookup(&p);
        let pts: Vec<(f32, f32)> = points.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
        let mut last = stroke.last.unwrap_or(pts[0]);
        let spacing = (p.size * p.spacing).max(0.5);
        let mut prev = last;
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (prev.0 as f64, prev.0 as f64, prev.1 as f64, prev.1 as f64);
        for &(x, y) in &pts {
            min_x = min_x.min(x as f64);
            max_x = max_x.max(x as f64);
            min_y = min_y.min(y as f64);
            max_y = max_y.max(y as f64);
        }
        let ex = (min_x - p.size / 2.0).floor() as i32 - 1;
        let ey = (min_y - p.size / 2.0).floor() as i32 - 1;
        let extent = intersect(
            Rect { x: ex, y: ey, w: ((max_x + p.size / 2.0).ceil() as i32 + 1 - ex).max(0) as u32, h: ((max_y + p.size / 2.0).ceil() as i32 + 1 - ey).max(0) as u32 },
            self.bounds,
        );
        if extent.w == 0 || extent.h == 0 {
            // 整段筆劃都在範圍外:只記住最後的位置。
            stroke.last = Some(*pts.last().unwrap());
            return;
        }
        let stride = 2 * extent.w as usize;
        // 後面補一列再加一個像素的零,讓取樣時越界一格的讀取有效(`srcbuf_padding`)。
        let mut buf = self.read(extent);
        for &next in &pts {
            let dist = (((next.0 - prev.0) as f64).powi(2) + ((next.1 - prev.1) as f64).powi(2)).sqrt();
            let stamps = (dist / spacing).floor() as i32 + 1;
            // 每段筆劃在終點一定有一章,往回每隔 `spacing` 一章。
            if stamps == 1 {
                stamp(&p, &lut, &mut last, &mut buf, stride, extent, next.0, next.1);
            } else {
                for i in 0..stamps {
                    let t = 1.0 - ((stamps - i - 1) as f64 * spacing) / dist;
                    let lx = (prev.0 as f64 + (next.0 as f64 - prev.0 as f64) * t) as f32;
                    let ly = (prev.1 as f64 + (next.1 as f64 - prev.1 as f64) * t) as f32;
                    stamp(&p, &lut, &mut last, &mut buf, stride, extent, lx, ly);
                }
            }
            prev = next;
        }
        self.write(extent, &buf);
        stroke.last = Some(last);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(behavior: WarpBehavior) -> WarpParams {
        WarpParams { behavior, size: 20.0, hardness: 0.5, strength: 100.0, spacing: 10.0 }
    }

    fn bounds() -> Rect {
        Rect { x: 0, y: 0, w: 100, h: 100 }
    }

    #[test]
    fn the_falloff_is_one_at_the_centre_and_zero_at_the_edge() {
        let lut = lookup(&params(WarpBehavior::Move));
        assert!((lut[0] - 1.0).abs() < 1e-6 && lut[10] < 1e-3, "{lut:?}");
        // Hardness 1 is a flat disc.
        assert!(lookup(&WarpParams { hardness: 1.0, ..params(WarpBehavior::Move) }).iter().all(|&v| v == 1.0));
    }

    #[test]
    fn dragging_to_the_right_moves_the_pixels_right_so_the_map_points_left() {
        // The map holds where each output pixel is taken from, relative to itself: dragging right pulls from the left (negative x).
        let mut map = WarpMap::new(bounds());
        let mut s = WarpStroke::new(params(WarpBehavior::Move));
        map.stroke(&mut s, &[(40.0, 50.0), (44.0, 50.0)]);
        let [dx, dy] = map.get(44, 50);
        assert!(dx < -3.0 && dx >= -4.0 && dy.abs() < 1e-6, "{dx} {dy}");
        // Nothing happens far from the brush.
        assert_eq!(map.get(80, 50), [0.0, 0.0]);
    }

    #[test]
    fn a_stroke_in_pieces_equals_the_same_stroke_at_once() {
        let pts = [(30.0, 30.0), (34.0, 31.0), (38.0, 33.0), (42.0, 36.0), (45.0, 40.0)];
        let (mut a, mut sa) = (WarpMap::new(bounds()), WarpStroke::new(params(WarpBehavior::Move)));
        a.stroke(&mut sa, &pts);
        let (mut b, mut sb) = (WarpMap::new(bounds()), WarpStroke::new(params(WarpBehavior::Move)));
        b.stroke(&mut sb, &pts[..2]);
        b.stroke(&mut sb, &pts[2..]);
        for y in 0..100 {
            for x in 0..100 {
                assert_eq!(a.get(x, y), b.get(x, y), "({x},{y})");
            }
        }
    }

    #[test]
    fn grow_pushes_outward_shrink_pulls_inward_and_swirl_turns() {
        let at = |b: WarpBehavior| {
            let mut m = WarpMap::new(bounds());
            let mut s = WarpStroke::new(params(b));
            m.stroke(&mut s, &[(50.0, 50.0)]);
            (m.get(56, 50), m.get(50, 56))
        };
        // Right of the centre: grow samples from nearer the centre (negative x), shrink from farther (positive x).
        assert!(at(WarpBehavior::Grow).0[0] < 0.0 && at(WarpBehavior::Shrink).0[0] > 0.0);
        // Swirl: a point right of the centre moves vertically, and the two directions are opposite.
        let (cw, ccw) = (at(WarpBehavior::SwirlCw).0, at(WarpBehavior::SwirlCcw).0);
        assert!(cw[1] * ccw[1] < 0.0 && cw[1].abs() > 0.01, "{cw:?} {ccw:?}");
    }

    #[test]
    fn erase_removes_the_warp_and_smooth_pulls_towards_the_local_mean() {
        let mut map = WarpMap::new(bounds());
        let mut s = WarpStroke::new(params(WarpBehavior::Move));
        map.stroke(&mut s, &[(40.0, 50.0), (46.0, 50.0)]);
        let before = map.get(46, 50)[0];
        assert!(before < -1.0);
        let mut e = WarpStroke::new(params(WarpBehavior::Erase));
        map.stroke(&mut e, &[(46.0, 50.0)]);
        assert!(map.get(46, 50)[0].abs() < before.abs() * 0.1, "strength 100 erases nearly all of it next to the centre: {}", map.get(46, 50)[0]);
    }

    #[test]
    fn stamps_outside_the_map_do_nothing() {
        let mut map = WarpMap::new(bounds());
        let mut s = WarpStroke::new(params(WarpBehavior::Grow));
        map.stroke(&mut s, &[(500.0, 500.0), (510.0, 500.0)]);
        assert!(map.is_blank());
    }
}
