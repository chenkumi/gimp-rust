//! 墨水工具,移植自 GIMP(GPL-3.0-or-later):`app/paint/gimpink.c`(`ink_pen_ellipse`、`gimp_ink_motion`、
//! `render_blob_line`)與 `gimpink-blob.c`(`gimp_blob_ellipse` / `_square` / `_diamond`、`gimp_blob_convex_union`)。
//! 筆尖是 8 倍次取樣座標裡的凸多邊形;相鄰兩個事件的筆尖取凸包後畫進整筆的覆蓋率(取最大值,constant 模式)。
//!
//! 與 GIMP 的差異:橢圓用 64 邊形逼近;速度以影像像素計(見 `dynamics.rs`);不保留 GIMP 掃描線的首列略過。

use std::collections::HashMap;

use gimp_engine::command::{BrushSettings, InkSettings, InkShape, StrokeSample};
use gimp_engine::{Rect, TileCoord};

use crate::apply::{color_px, intersect, storage_format, union, StrokeTile};
use crate::dynamics::Motion;
use crate::linear::Light;
use crate::selection::Selection;
use crate::state::{Layer, STORE_TILE};

const SUBSAMPLE: f64 = 8.0;

pub(crate) struct Ink {
    settings: InkSettings,
    /// 上一個事件的筆尖(原位置的,次取樣座標;空 = 還沒有)。
    last: Vec<(f64, f64)>,
    motion: Option<Motion>,
}

/// `ink_pen_ellipse`:以 `(x, y)` 為中心的筆尖;`velocity` 是 0..=100,`tilt` 是 -1..=1。
fn nib(s: &InkSettings, (x, y): (f64, f64), pressure: f64, tilt: (f64, f64), velocity: f64) -> Vec<(f64, f64)> {
    let (sens, vs) = (s.size_sensitivity as f64, s.vel_sensitivity as f64);
    let mut size = s.size as f64 * (1.0 + sens * (2.0 * pressure - 1.0));
    let velocity = velocity.max(3.0);
    size = vs * ((4.5 * size) / (1.0 + vs * (2.0 * velocity))) + (1.0 - vs) * size;
    size = size.min(s.size as f64 * (1.0 + sens)).max(1.0 / SUBSAMPLE);
    let tscale = s.tilt_sensitivity as f64 * 10.0;
    let (tc, ts) = (tscale * (s.tilt_angle as f64).to_radians().cos(), tscale * (s.tilt_angle as f64).to_radians().sin());
    let angle = (s.angle as f64).to_radians();
    let ax = s.aspect as f64 * angle.cos() + tilt.0 * tc - tilt.1 * ts;
    let ay = s.aspect as f64 * angle.sin() + tilt.1 * tc + tilt.0 * ts;
    let aspect = ax.hypot(ay);
    let (cos, sin) = if aspect != 0.0 { (ax / aspect, ay / aspect) } else { (angle.cos(), angle.sin()) };
    let aspect = aspect.clamp(1.0, 10.0);
    let radmin = (SUBSAMPLE * size / aspect).max(1.0);
    let (cx, cy) = (x * SUBSAMPLE, y * SUBSAMPLE);
    // 長軸與短軸(中心到邊)。
    let (p, q) = ((radmin * aspect * cos, radmin * aspect * sin), (-radmin * sin, radmin * cos));
    let at = |a: f64, b: f64| (cx + a * p.0 + b * q.0, cy + a * p.1 + b * q.1);
    match s.shape {
        InkShape::Circle => (0..64)
            .map(|i| {
                let t = i as f64 * std::f64::consts::TAU / 64.0;
                at(t.cos(), t.sin())
            })
            .collect(),
        InkShape::Square => vec![at(1.0, 1.0), at(1.0, -1.0), at(-1.0, -1.0), at(-1.0, 1.0)],
        InkShape::Diamond => vec![at(1.0, 0.0), at(0.0, -1.0), at(-1.0, 0.0), at(0.0, 1.0)],
    }
}

/// 凸包(monotone chain)。
fn hull(mut p: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    p.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let cross = |o: (f64, f64), a: (f64, f64), b: (f64, f64)| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let half = |it: &mut dyn Iterator<Item = (f64, f64)>| {
        let mut h: Vec<(f64, f64)> = Vec::new();
        for q in it {
            while h.len() >= 2 && cross(h[h.len() - 2], h[h.len() - 1], q) <= 0.0 {
                h.pop();
            }
            h.push(q);
        }
        h.pop();
        h
    };
    let mut lower = half(&mut p.iter().copied());
    lower.extend(half(&mut p.iter().rev().copied()));
    lower
}

/// 凸多邊形(次取樣座標)在 `area`(像素)上的覆蓋率 0..=1,列優先。
fn coverage(poly: &[(f64, f64)], area: Rect) -> Vec<f32> {
    let sub = SUBSAMPLE as i64;
    let mut out = vec![0.0f32; area.w as usize * area.h as usize];
    for row in 0..area.h as i64 {
        for k in 0..sub {
            let y = (((area.y as i64 + row) * sub + k) as f64) + 0.5;
            let (mut l, mut r) = (f64::MAX, f64::MIN);
            for i in 0..poly.len() {
                let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                if (a.1 <= y) != (b.1 <= y) {
                    let x = a.0 + (b.0 - a.0) * (y - a.1) / (b.1 - a.1);
                    (l, r) = (l.min(x), r.max(x));
                }
            }
            if l >= r {
                continue;
            }
            let (l, r) = (l.round() as i64, r.round() as i64);
            let first = l.div_euclid(sub).max(area.x as i64);
            let end = (r + sub - 1).div_euclid(sub).min(area.x as i64 + area.w as i64);
            for px in first..end {
                let n = (r.min((px + 1) * sub) - l.max(px * sub)).max(0);
                out[(row * area.w as i64 + px - area.x as i64) as usize] += n as f32 / (sub * sub) as f32;
            }
        }
    }
    out
}

impl Ink {
    pub fn new(settings: InkSettings) -> Self {
        Self { settings, last: Vec::new(), motion: None }
    }

    /// 一個指標事件(`pos` 圖層座標)。回傳改到的範圍(圖層座標)。
    #[allow(clippy::too_many_arguments)]
    pub fn motion(
        &mut self,
        layer: &mut Layer,
        tiles: &mut HashMap<TileCoord, StrokeTile>,
        pos: (f32, f32),
        sample: &StrokeSample,
        brush: &BrushSettings,
        sel: Option<&Selection>,
        light: Light,
    ) -> Option<Rect> {
        let pressure = sample.pressure.clamp(0.0, 1.0);
        let first = self.motion.is_none();
        let m = match self.motion {
            None => Motion::begin(pos, sample.time_ms, pressure, sample.tilt),
            Some(m) => m.next(pos, sample.time_ms, pressure, sample.tilt),
        };
        let mut kept = m;
        kept.zoom = brush.view_zoom;
        self.motion = Some(kept);
        // 第一個筆尖的速度固定是 100(`gimp_ink_motion`)。
        let velocity = if first { 100.0 } else { m.velocity as f64 * 100.0 };
        let off = layer.offset;
        let mirror = brush.mirror;
        let (ax, ay) = (mirror.x - off.x as f64, mirror.y - off.y as f64);
        let (x, y) = (pos.0 as f64, pos.1 as f64);
        // NSH 的傾斜是度(-90..90),GIMP 的 xtilt / ytilt 是 -1..1。
        let tilt = (sample.tilt.0 as f64 / 90.0, sample.tilt.1 as f64 / 90.0);
        let base = nib(&self.settings, (x, y), pressure as f64, tilt, velocity);
        // 對稱繪畫(`gimpink.c` 用 `gimp_symmetry_get_matrix` 變換筆尖):每個複本是一個剛體變換,
        // 上一個事件與這一個事件的筆尖用同一個變換再取凸包。
        let mut dirty = None;
        for (_, at, (angle, reflect)) in mirror.copies((x, y), (ax, ay), (layer.size.w as f64, layer.size.h as f64)) {
            // 反射的複本轉 `+angle`,沒有反射的轉 `-angle`(同筆刷遮罩的 `brush 角度 - angle`)。
            let (sin, cos) = (if reflect { angle } else { -angle }).to_radians().sin_cos();
            let points = self.last.iter().chain(&base).map(|&(px, py)| {
                let (vx, vy) = (px - x * SUBSAMPLE, py - y * SUBSAMPLE);
                let vx = if reflect { -vx } else { vx };
                (at.0 * SUBSAMPLE + cos * vx - sin * vy, at.1 * SUBSAMPLE + sin * vx + cos * vy)
            });
            dirty = union(dirty, paint(layer, tiles, &hull(points.collect()), brush, sel, light));
        }
        self.last = base;
        dirty
    }
}

/// 把一個多邊形畫進整筆的覆蓋率,再以下筆前的像素重算(`gimp_paint_core_paste`,constant)。
fn paint(
    layer: &mut Layer,
    tiles: &mut HashMap<TileCoord, StrokeTile>,
    poly: &[(f64, f64)],
    brush: &BrushSettings,
    sel: Option<&Selection>,
    light: Light,
) -> Option<Rect> {
    if poly.len() < 3 {
        return None;
    }
    let min = |f: fn(&(f64, f64)) -> f64| poly.iter().map(f).fold(f64::MAX, f64::min) / SUBSAMPLE;
    let max = |f: fn(&(f64, f64)) -> f64| poly.iter().map(f).fold(f64::MIN, f64::max) / SUBSAMPLE;
    let (x0, y0) = (min(|p| p.0).floor() as i32, min(|p| p.1).floor() as i32);
    let (x1, y1) = (max(|p| p.0).ceil() as i32 + 1, max(|p| p.1).ceil() as i32 + 1);
    let area = intersect(Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32), layer.local_rect());
    if area.is_empty() {
        return None;
    }
    let cover = coverage(poly, area);
    let (bpp, off) = (layer.bpp, layer.offset);
    let color = color_px(storage_format(layer.bpp), light, brush.color);
    let src = crate::mode::read(light, &color[..bpp]);
    let opacity = brush.opacity.clamp(0.0, 1.0) * src[3];
    for coord in Layer::coords_in(area) {
        let tr = Layer::tile_rect(coord);
        let part = intersect(area, tr);
        let stroke = tiles.entry(coord).or_insert_with(|| StrokeTile {
            original: layer.tiles.get(&coord).cloned(),
            mask: vec![0; (STORE_TILE * STORE_TILE) as usize],
        });
        let tile = layer.tile_for_write(coord);
        let mut dice = crate::blend::Dice::default();
        for y in part.y..part.y + part.h as i32 {
            for x in part.x..part.x + part.w as i32 {
                let cov = cover[(y - area.y) as usize * area.w as usize + (x - area.x) as usize].min(1.0);
                let k = ((y - tr.y) * STORE_TILE as i32 + (x - tr.x)) as usize;
                let cov = (cov * 65535.0 + 0.5) as u16;
                if cov <= stroke.mask[k] {
                    continue;
                }
                let m = sel.map_or(255, |s| s.get(x + off.x, y + off.y));
                if m == 0 {
                    continue;
                }
                stroke.mask[k] = cov;
                let old = stroke.original.as_ref().map_or([0.0; 4], |t| crate::mode::read(light, &t[k * bpp..k * bpp + bpp]));
                let a = cov as f32 / 65535.0 * opacity * m as f32 / 255.0;
                let roll = brush.mode.blend().map_or(0, |m| dice.roll(m, x, y));
                crate::mode::paint(brush.mode, light, &mut tile[k * bpp..k * bpp + bpp], old, src, a, roll);
            }
        }
    }
    Some(area)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> InkSettings {
        InkSettings::default()
    }

    fn width(p: &[(f64, f64)]) -> f64 {
        let xs = p.iter().map(|q| q.0);
        (xs.clone().fold(f64::MIN, f64::max) - xs.fold(f64::MAX, f64::min)) / SUBSAMPLE
    }

    #[test]
    fn the_nib_shrinks_with_speed_and_grows_with_pressure() {
        // 半徑:壓力 0.5、速度 3(下限):0.8×4.5×16/(1+0.8×6) + 0.2×16 = 13.131。
        let slow = width(&nib(&settings(), (50.0, 50.0), 0.5, (0.0, 0.0), 0.0));
        assert!((slow - 2.0 * 13.131).abs() < 0.05, "{slow}");
        assert!(width(&nib(&settings(), (50.0, 50.0), 0.5, (0.0, 0.0), 100.0)) < slow);
        assert!(width(&nib(&settings(), (50.0, 50.0), 1.0, (0.0, 0.0), 0.0)) > slow);
    }

    #[test]
    fn coverage_counts_subsamples() {
        // 4..12 × 0..8(次取樣):第一個像素蓋一半,第二個像素蓋一半。
        let c = coverage(&[(4.0, 0.0), (12.0, 0.0), (12.0, 8.0), (4.0, 8.0)], Rect::new(0, 0, 3, 1));
        assert_eq!(c, [0.5, 0.5, 0.0]);
    }
}
