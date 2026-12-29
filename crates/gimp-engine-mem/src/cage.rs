//! 籠形變形:用 Green 座標把「原籠子裡的點」對到「變形後籠子裡的點」,再反過來取樣。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/operations/gimpoperationcagecoefcalc.c`(係數)、
//! `gimpoperationcagetransform.c`(格點三角形光柵化成來源座標圖,`fill-plain-color`)、
//! `gimpcageconfig.c`(`point_inside`、`reverse_cage_if_needed`、邊長比與法向量、外框)。座標是圖層座標。
//! 未對齊:有頂點落在籠外的格點三角形直接略過(GIMP 會把它投向原點後因太大而放棄);
//! 取樣是預乘的雙線性(`gegl:map-absolute` 預設三次)。

use std::sync::{Arc, Mutex};

use gimp_engine::Rect;
use rayon::prelude::*;

use crate::meshwarp::{sampled_size, source_pixels, write_back};
use crate::selection::Selection;
use crate::state::Layer;

type Point = (f64, f64);

/// 原籠子的外框與其中每個整數點的係數(每點 `2 × 頂點數` 個:頂點在前、邊在後)。
pub(crate) struct Coefficients {
    cage: Vec<Point>,
    left: i64,
    top: i64,
    w: i64,
    h: i64,
    values: Vec<f32>,
    inside: Vec<bool>,
}

/// `gimp_cage_config_point_inside`
fn point_inside(cage: &[Point], x: f64, y: f64) -> bool {
    let mut inside = false;
    let mut last = cage[cage.len() - 1];
    for &current in cage {
        if ((current.1 <= y && y < last.1) || (last.1 <= y && y < current.1)) && x < (last.0 - current.0) * (y - current.1) / (last.1 - current.1) + current.0 {
            inside = !inside;
        }
        last = current;
    }
    inside
}

/// 一個點的係數。
fn coefficients_at(cage: &[Point], x: f64, y: f64, out: &mut [f32]) {
    use std::f64::consts::PI;
    let n = cage.len();
    for j in 0..n {
        let (v1, v2) = (cage[j], cage[(j + 1) % n]);
        let a = (v2.0 - v1.0, v2.1 - v1.1);
        let b = (v1.0 - x, v1.1 - y);
        let q = a.0 * a.0 + a.1 * a.1;
        let s = b.0 * b.0 + b.1 * b.1;
        let r = 2.0 * (a.0 * b.0 + a.1 * b.1);
        let ba = b.0 * a.1 - b.1 * a.0;
        let srt = (4.0 * s * q - r * r).sqrt();
        let (l0, l1) = (s.ln(), (s + q + r).ln());
        let a10 = (2.0 * q + r).atan2(srt) / srt - r.atan2(srt) / srt;
        let l10 = l1 - l0;
        let edge = (-q.sqrt() / (4.0 * PI)) * ((4.0 * s - r * r / q) * a10 + (r / (2.0 * q)) * l10 + l1 - 2.0);
        out[j + n] = if edge.is_nan() { 0.0 } else { edge as f32 };
        // `is_on_straight`
        let unit = |v: Point| {
            let l = v.0.hypot(v.1);
            if l > 0.0 { (v.0 / l, v.1 / l) } else { (0.0, 0.0) }
        };
        let (p, e) = (unit((x - v1.0, y - v1.1)), unit(a));
        if (p.0 * e.1 - e.0 * p.1).abs() >= 0.000000001 {
            out[j] += ((ba / (2.0 * PI)) * (l10 / (2.0 * q) - a10 * (2.0 + r / q))) as f32;
            out[(j + 1) % n] -= ((ba / (2.0 * PI)) * (l10 / (2.0 * q) - a10 * (r / q))) as f32;
        }
    }
}

impl Coefficients {
    fn new(cage: &[Point]) -> Self {
        let low = |f: fn(&Point) -> f64| cage.iter().map(f).fold(f64::INFINITY, f64::min);
        let high = |f: fn(&Point) -> f64| cage.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
        let (left, top) = (low(|p| p.0).trunc() as i64, low(|p| p.1).trunc() as i64);
        let (w, h) = ((high(|p| p.0) as i64 - left).max(0), (high(|p| p.1) as i64 - top).max(0));
        let stride = 2 * cage.len();
        let mut values = vec![0.0f32; (w * h) as usize * stride];
        let mut inside = vec![false; (w * h) as usize];
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let rows = (h as usize).div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            for (part, (values, inside)) in values.chunks_mut((rows * w as usize * stride).max(1)).zip(inside.chunks_mut((rows * w as usize).max(1))).enumerate() {
                scope.spawn(move || {
                    for (i, (out, inside)) in values.chunks_mut(stride).zip(inside).enumerate() {
                        let (x, y) = ((left + i as i64 % w) as f64, (top + (part * rows) as i64 + i as i64 / w) as f64);
                        *inside = point_inside(cage, x, y);
                        if *inside {
                            coefficients_at(cage, x, y, out);
                        }
                    }
                });
            }
        });
        Self { cage: cage.to_vec(), left, top, w, h, values, inside }
    }

    /// `gimp_cage_transform_compute_destination`;籠外的點是 `None`。
    fn destinations(&self, dest: &[Point]) -> Vec<Option<Point>> {
        let n = self.cage.len();
        // 邊長比與變形後各邊的法向量。
        let edges: Vec<Point> = (0..n)
            .map(|i| {
                let (s1, s2, d1, d2) = (self.cage[i], self.cage[(i + 1) % n], dest[i], dest[(i + 1) % n]);
                let scale = (d1.0 - d2.0).hypot(d1.1 - d2.1) / (s1.0 - s2.0).hypot(s1.1 - s2.1);
                let normal = (-(d2.1 - d1.1), d2.0 - d1.0);
                let l = normal.0.hypot(normal.1);
                if l > 0.0 && scale.is_finite() { (scale * normal.0 / l, scale * normal.1 / l) } else { (0.0, 0.0) }
            })
            .collect();
        self.values
            .par_chunks(2 * n)
            .zip(&self.inside)
            .map(|(c, &inside)| {
                inside.then(|| {
                    (0..n).fold((0.0, 0.0), |sum, i| {
                        let (vertex, edge) = (c[i] as f64, c[i + n] as f64);
                        (sum.0 + vertex * dest[i].0 + edge * edges[i].0, sum.1 + vertex * dest[i].1 + edge * edges[i].1)
                    })
                })
            })
            .collect()
    }
}

/// `interpolate_source_coords_recurs`:三角形切到一格大小,中心落在裡面的像素記下來源座標。
fn fill_triangle(writes: &mut Vec<(usize, Point)>, size: (i64, i64), s: [Point; 3], d: [Point; 3], depth: u32) {
    let (w, h) = size;
    if d.iter().all(|p| p.0 >= w as f64) || d.iter().all(|p| p.1 >= h as f64) || d.iter().all(|p| p.0 < 0.0) || d.iter().all(|p| p.1 < 0.0) {
        return;
    }
    let xs = d.map(|p| p.0.round_ties_even() as i64);
    let ys = d.map(|p| p.1.round_ties_even() as i64);
    let (xmin, xmax) = (xs.into_iter().min().unwrap_or(0), xs.into_iter().max().unwrap_or(0));
    let (ymin, ymax) = (ys.into_iter().min().unwrap_or(0), ys.into_iter().max().unwrap_or(0));
    if xmin == xmax || ymin == ymax || depth > 5 {
        return;
    }
    if xmax - xmin == 1 && ymax - ymin == 1 {
        let (x, y) = (xmin as f64 + 0.5, ymin as f64 + 0.5);
        let [p1, p2, p3] = d;
        let denom = (p2.0 - p1.0) * p3.1 + (p1.0 - p3.0) * p2.1 + (p3.0 - p2.0) * p1.1;
        let a = ((p2.0 - x) * p3.1 + (x - p3.0) * p2.1 + (p3.0 - p2.0) * y) / denom;
        let b = -((p1.0 - x) * p3.1 + (x - p3.0) * p1.1 + (p3.0 - p1.0) * y) / denom;
        let c = 1.0 - a - b;
        if ((a > 0.0 && b > 0.0 && c > 0.0) || (a < 0.0 && b < 0.0 && c < 0.0)) && xmin >= 0 && ymin >= 0 && xmin < w && ymin < h {
            writes.push(((ymin * w + xmin) as usize, (a * s[0].0 + b * s[1].0 + c * s[2].0, a * s[0].1 + b * s[1].1 + c * s[2].1)));
        }
        return;
    }
    let mid = |p: Point, q: Point| ((p.0 + q.0) / 2.0, (p.1 + q.1) / 2.0);
    let (m1d, m2d, m3d) = (mid(d[0], d[1]), mid(d[1], d[2]), mid(d[2], d[0]));
    let (m1s, m2s, m3s) = (mid(s[0], s[1]), mid(s[1], s[2]), mid(s[2], s[0]));
    fill_triangle(writes, size, [s[0], m1s, m3s], [d[0], m1d, m3d], depth + 1);
    fill_triangle(writes, size, [m1s, s[1], m2s], [m1d, d[1], m2d], depth + 1);
    fill_triangle(writes, size, [m1s, m2s, m3s], [m1d, m2d, m3d], depth + 1);
    fill_triangle(writes, size, [m3s, m2s, s[2]], [m3d, m2d, d[2]], depth + 1);
}

/// 每個像素要取樣的來源座標(像素中心是 +0.5)。
fn coordinate_map(size: (i64, i64), cage: &Coefficients, dest: &[Point], fill: bool) -> Vec<Point> {
    let (w, h) = size;
    let mut map: Vec<Point> = (0..w * h).into_par_iter().map(|i| ((i % w) as f64 + 0.5, (i / w) as f64 + 0.5)).collect();
    if fill {
        let plain = (cage.cage[0].0.trunc(), cage.cage[0].1.trunc());
        for y in (cage.top + 1).max(0)..(cage.top + cage.h).min(h) {
            for x in (cage.left + 1).max(0)..(cage.left + cage.w).min(w) {
                if point_inside(&cage.cage, x as f64, y as f64) {
                    map[(y * w + x) as usize] = plain;
                }
            }
        }
    }
    let destination = cage.destinations(dest);
    let at = |x: i64, y: i64| destination[(y * cage.w + x) as usize];
    // 依列分段平行算出要寫的點,再照段落順序寫入:重疊處和逐一填一樣是後寫的勝出。
    let rows = (cage.h - 1).max(0);
    let chunk = (rows / (rayon::current_num_threads() as i64 * 4)).max(1);
    let parts: Vec<Vec<(usize, Point)>> = (0..(rows + chunk - 1) / chunk)
        .into_par_iter()
        .map(|part| {
            let mut writes = Vec::new();
            for y in part * chunk..((part + 1) * chunk).min(rows) {
                for x in 0..cage.w - 1 {
                    if !cage.inside[(y * cage.w + x) as usize] {
                        continue;
                    }
                    let source = |dx: i64, dy: i64| ((cage.left + x + dx) as f64, (cage.top + y + dy) as f64);
                    let (p1, p2, p3, p4) = (at(x, y), at(x, y + 1), at(x + 1, y + 1), at(x + 1, y));
                    if let (Some(p1), Some(p2), Some(p3)) = (p1, p2, p3) {
                        fill_triangle(&mut writes, size, [source(0, 0), source(0, 1), source(1, 1)], [p1, p2, p3], 0);
                    }
                    if let (Some(p1), Some(p3), Some(p4)) = (p1, p3, p4) {
                        fill_triangle(&mut writes, size, [source(0, 0), source(1, 1), source(1, 0)], [p1, p3, p4], 0);
                    }
                }
            }
            writes
        })
        .collect();
    for (i, p) in parts.into_iter().flatten() {
        map[i] = p;
    }
    map
}

/// 上一次的原籠子的係數:拖曳變形點時只有目的地在變。
static CACHE: [Mutex<Option<Arc<Coefficients>>>; 2] = [Mutex::new(None), Mutex::new(None)];

/// 回傳改動的文件矩形;少於三個頂點時什麼都不做。
pub(crate) fn apply(layer: &mut Layer, source: &[(f32, f32)], dest: &[(f32, f32)], fill: bool, selection: Option<&Selection>, step: i64) -> Rect {
    let mut from: Vec<Point> = source.iter().map(|p| (p.0 as f64 / step as f64, p.1 as f64 / step as f64)).collect();
    let mut to: Vec<Point> = dest.iter().map(|p| (p.0 as f64 / step as f64, p.1 as f64 / step as f64)).collect();
    if from.len() < 3 || from.len() != to.len() {
        return Rect { x: layer.offset.x, y: layer.offset.y, w: 0, h: 0 };
    }
    // `reverse_cage_if_needed`
    let n = from.len();
    let turn: f64 = (0..n)
        .map(|i| {
            let (a, b, c) = (from[i], from[(i + 1) % n], from[(i + 2) % n]);
            a.0 * (b.1 - c.1) + b.0 * (c.1 - a.1) + c.0 * (a.1 - b.1)
        })
        .sum();
    if turn > 0.0 {
        from.reverse();
        to.reverse();
    }
    let cached = {
        // 草稿和全解析度的籠子大小不同,各留一份:放開再拖時不必重算。
        let mut cache = CACHE[usize::from(step > 1)].lock().unwrap();
        match cache.as_ref().filter(|c| c.cage == from) {
            Some(c) => c.clone(),
            None => {
                let new = Arc::new(Coefficients::new(&from));
                *cache = Some(new.clone());
                new
            }
        }
    };
    let (w, h) = sampled_size(layer, step);
    let pixels = source_pixels(layer, step);
    let at = |x: i64, y: i64| if x >= 0 && y >= 0 && x < w && y < h { pixels[(y * w + x) as usize] } else { [0.0; 4] };
    let out: Vec<[f32; 4]> = coordinate_map((w, h), &cached, &to, fill)
        .par_iter()
        .map(|&(u, v)| {
            let (u, v) = (u - 0.5, v - 0.5);
            let (x, y) = (u.floor() as i64, v.floor() as i64);
            let (fx, fy) = ((u - x as f64) as f32, (v - y as f64) as f32);
            if fx == 0.0 && fy == 0.0 {
                return at(x, y);
            }
            let mut sum = [0.0f32; 4];
            for (dx, dy, k) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
                let p = at(x + dx, y + dy);
                for c in 0..3 {
                    sum[c] += p[c] * p[3] * k;
                }
                sum[3] += p[3] * k;
            }
            if sum[3] > 0.0 {
                for c in 0..3 {
                    sum[c] /= sum[3];
                }
            }
            sum
        })
        .collect();
    write_back(layer, &pixels, &out, selection, step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_the_whole_cage_translates_what_is_inside() {
        let cage = [(10.0, 10.0), (10.0, 40.0), (40.0, 40.0), (40.0, 10.0)];
        let coefficients = Coefficients::new(&cage);
        let moved: Vec<Point> = cage.iter().map(|p| (p.0 + 7.0, p.1 + 3.0)).collect();
        for (i, d) in coefficients.destinations(&moved).iter().enumerate() {
            let Some(d) = d else { continue };
            let (x, y) = ((coefficients.left + i as i64 % coefficients.w) as f64, (coefficients.top + i as i64 / coefficients.w) as f64);
            // 籠邊上的點是奇異點。
            if x > 11.0 && x < 39.0 && y > 11.0 && y < 39.0 {
                assert!((d.0 - x - 7.0).abs() < 0.01 && (d.1 - y - 3.0).abs() < 0.01, "{x},{y} -> {d:?}");
            }
        }
        let map = coordinate_map((60, 60), &coefficients, &moved, false);
        let source = map[(30 * 60 + 30) as usize];
        assert!((source.0 - 23.5).abs() < 0.01 && (source.1 - 27.5).abs() < 0.01, "{source:?}");
    }
}
