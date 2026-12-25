//! 油漆桶的線稿填色:把線稿二值化、封住缺口,填封閉區域後往線條下方長。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimplineart.c` 的 `gimp_line_art_close` 與其呼叫的
//! `gimp_lineart_denoise`、`gimp_lineart_compute_normals_curvatures`、`gimp_lineart_estimate_strokes_radii`、
//! `gimp_lineart_curvature_extremums`、`gimp_lineart_find_spline_candidates`、`gimp_lineart_discrete_spline`、
//! `gimp_line_art_allow_closure`、`gimp_lineart_line_segment_until_hit`;以及
//! `app/core/gimppickable-contiguous-region.cc` 的 `gimp_pickable_contiguous_region_by_line_art`。
//! 固定參數照 `gimp_line_art_prepare_async_func`。
//!
//! 未對齊:GIMP 在背景預先算好線稿,這裡在填色時才算(同樣的二值圖重複使用上一次的結果);
//! 沒有「把填色顏色當成線稿」(fill color as line art)與「描邊」(stroke borders)。

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use gimp_engine::command::LineArt;

use crate::fcomp::{decode_ext, encode_ext};
use crate::selection::PixelSource;

const MINIMAL_AREA: usize = 5;
const NORMAL_MASK: usize = 5;
const END_POINT_RATE: f32 = 0.85;
const MAX_ANGLE: f32 = 90.0;
const CONNECTIVITY: u32 = 2;
const ROUNDNESS: f32 = 1.0;
const SIGNIFICANT_AREA: i64 = 4;
const MINIMUM_AREA: i64 = 100;

/// 8 鄰(含自己以外)的位移。
const AROUND: [(i32, i32); 8] = [(1, 0), (-1, 0), (0, -1), (0, 1), (1, 1), (-1, -1), (-1, 1), (1, -1)];
/// 邊的方向:+x、−x、+y、−y。
const DELTA: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
const X_PLUS: u8 = 0;
const X_MINUS: u8 = 1;
const Y_PLUS: u8 = 2;
const Y_MINUS: u8 = 3;

/// 二值圖:0 = 背景、1 = 線稿、2 = 封口;檢查封口時另用 4 以上的位元做記號。
#[derive(Clone)]
struct Mask {
    w: i32,
    h: i32,
    v: Vec<u8>,
}

impl Mask {
    fn inside(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && x < self.w && y < self.h
    }

    /// 圖外是 0。
    fn get(&self, x: i32, y: i32) -> u8 {
        if self.inside(x, y) { self.v[(y * self.w + x) as usize] } else { 0 }
    }

    fn set(&mut self, x: i32, y: i32, v: u8) {
        if self.inside(x, y) {
            self.v[(y * self.w + x) as usize] = v;
        }
    }
}

/// 算好的線稿:封口後的二值圖與它的距離圖。
pub(crate) struct Closed {
    mask: Mask,
    dist: Vec<f32>,
}

/// 來源像素 → 二值圖(`gimp_line_art_close` 的前半)。
fn binarize(src: &mut dyn PixelSource, o: &LineArt, select_transparent: bool) -> Mask {
    let (w, h) = src.size();
    let pixels: Vec<[u8; 4]> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| src.get(x, y).unwrap_or([0; 4])).collect();
    // 只有真的有全透明像素時才看 alpha。
    let by_alpha = select_transparent && pixels.iter().any(|p| p[3] == 0);
    let gray: Vec<u8> = if by_alpha {
        pixels.iter().map(|p| p[3]).collect()
    } else {
        let linear: [f32; 256] = std::array::from_fn(|i| decode_ext(i as f32 / 255.0));
        let luma = |p: &[u8; 4]| {
            let y = 0.212_672_9 * linear[p[0] as usize] + 0.715_152_2 * linear[p[1] as usize] + 0.072_175_0 * linear[p[2] as usize];
            (encode_ext(y).clamp(0.0, 1.0) * 255.0).round() as u8
        };
        let values: Vec<u8> = pixels.iter().map(luma).collect();
        let max = values.iter().copied().max().unwrap_or(0);
        values.into_iter().map(|v| max - v).collect()
    };
    let limit = (255.0 * (1.0 - o.threshold)) as u8;
    Mask { w, h, v: gray.into_iter().map(|v| (v > limit) as u8).collect() }
}

/// 拿掉小於 [`MINIMAL_AREA`] 的 8 連通塊。
fn denoise(m: &mut Mask) {
    let mut seen = vec![false; m.v.len()];
    for start in 0..m.v.len() {
        if m.v[start] == 0 || seen[start] {
            continue;
        }
        seen[start] = true;
        let mut queue = VecDeque::from([(start as i32 % m.w, start as i32 / m.w)]);
        let mut small = Vec::new();
        let mut size = 0;
        while let Some((x, y)) = queue.pop_front() {
            size += 1;
            if size < MINIMAL_AREA {
                small.push((x, y));
            }
            for (dx, dy) in AROUND {
                let (x, y) = (x + dx, y + dy);
                if m.get(x, y) != 0 && !seen[(y * m.w + x) as usize] {
                    seen[(y * m.w + x) as usize] = true;
                    queue.push_back((x, y));
                }
            }
        }
        if size < MINIMAL_AREA {
            small.into_iter().for_each(|(x, y)| m.set(x, y, 0));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Edgel {
    x: i32,
    y: i32,
    dir: u8,
}

/// `gimp_edgelset_next8`:沿著邊界走到下一條邊。
fn next8(m: &Mask, e: Edgel) -> Edgel {
    let at = |dx: i32, dy: i32| m.get(e.x + dx, e.y + dy) != 0;
    let step = |dx: i32, dy: i32, dir: u8| Edgel { x: e.x + dx, y: e.y + dy, dir };
    match e.dir {
        X_PLUS if at(1, 1) => step(1, 1, Y_MINUS),
        X_PLUS if at(0, 1) => step(0, 1, X_PLUS),
        X_PLUS => step(0, 0, Y_PLUS),
        Y_MINUS if at(1, -1) => step(1, -1, X_MINUS),
        Y_MINUS if at(1, 0) => step(1, 0, Y_MINUS),
        Y_MINUS => step(0, 0, X_PLUS),
        X_MINUS if at(-1, -1) => step(-1, -1, Y_PLUS),
        X_MINUS if at(0, -1) => step(0, -1, X_MINUS),
        X_MINUS => step(0, 0, Y_MINUS),
        _ if at(-1, 1) => step(-1, 1, X_PLUS),
        _ if at(-1, 0) => step(-1, 0, Y_PLUS),
        _ => step(0, 0, X_MINUS),
    }
}

fn normal_of(dir: u8) -> (f32, f32) {
    let (x, y) = DELTA[dir as usize];
    (x as f32, y as f32)
}

/// 每個像素的法線、曲率與平滑後的曲率(`gimp_lineart_compute_normals_curvatures`)。
fn normals_curvatures(m: &Mask) -> (Vec<(f32, f32)>, Vec<f32>, Vec<f32>) {
    let n = m.v.len();
    let (mut normals, mut curvatures, mut smoothed) = (vec![(0.0f32, 0.0f32); n], vec![0.0f32; n], vec![0.0f32; n]);
    let mut set = Vec::new();
    if m.w > 1 && m.h > 1 {
        for y in 0..m.h {
            for x in 0..m.w {
                if m.get(x, y) == 0 {
                    continue;
                }
                for dir in [Y_MINUS, Y_PLUS, X_MINUS, X_PLUS] {
                    let (dx, dy) = DELTA[dir as usize];
                    if m.get(x + dx, y + dy) == 0 {
                        set.push(Edgel { x, y, dir });
                    }
                }
            }
        }
    }
    let index: HashMap<Edgel, usize> = set.iter().enumerate().map(|(i, &e)| (e, i)).collect();
    let next: Vec<usize> = set.iter().map(|&e| index[&next8(m, e)]).collect();
    let mut previous = vec![0; set.len()];
    next.iter().enumerate().for_each(|(i, &j)| previous[j] = i);

    // 沿邊界向兩側各看 `count` 條邊(繞一圈碰到一起就停)。
    let neighbours = |i: usize, count: usize, f: &mut dyn FnMut(usize, usize, usize)| {
        let (mut before, mut after) = (previous[i], next[i]);
        for k in 1..=count {
            if after == before {
                break;
            }
            f(k, before, after);
            (before, after) = (previous[before], next[after]);
        }
    };
    let sigma = NORMAL_MASK as f32 * 0.775;
    let smooth_normals: Vec<(f32, f32)> = (0..set.len())
        .map(|i| {
            let mut sum = normal_of(set[i].dir);
            neighbours(i, NORMAL_MASK, &mut |k, a, b| {
                let w = (-((k * k) as f32) / (2.0 * sigma * sigma)).exp();
                for j in [a, b] {
                    let n = normal_of(set[j].dir);
                    sum = (sum.0 + n.0 * w, sum.1 + n.1 * w);
                }
            });
            let len = sum.0.hypot(sum.1);
            if len != 0.0 { (sum.0 / len, sum.1 / len) } else { sum }
        })
        .collect();
    let curve: Vec<f32> = (0..set.len())
        .map(|i| {
            let (a, b) = (smooth_normals[previous[i]], smooth_normals[next[i]]);
            let c = ((b.0 - a.0) * 0.5).hypot((b.1 - a.1) * 0.5);
            if a.0 * b.1 - a.1 * b.0 > 0.0 { c } else { -c }
        })
        .collect();
    for (i, e) in set.iter().enumerate() {
        let p = (e.y * m.w + e.x) as usize;
        let c = curve[i].max(0.0);
        let w = (c * c).max(1e-8);
        normals[p] = (normals[p].0 + w * smooth_normals[i].0, normals[p].1 + w * smooth_normals[i].1);
        curvatures[p] = curvatures[p].max(c);
    }
    for v in &mut normals {
        let angle = v.1.atan2(v.0);
        *v = (angle.cos(), angle.sin());
    }
    for (i, e) in set.iter().enumerate() {
        let (mut sum, mut weights) = (curve[i], 1.0);
        neighbours(i, 5, &mut |k, a, b| {
            let w = (-((k * k) as f32) / 30.0).exp();
            sum += w * curve[a] + w * curve[b];
            weights += 2.0 * w;
        });
        let p = (e.y * m.w + e.x) as usize;
        smoothed[p] = smoothed[p].max(sum / weights);
    }
    (normals, curvatures, smoothed)
}

/// 到最近的背景(含圖外)的歐氏距離。
fn distances(m: &Mask) -> Vec<f32> {
    let inside: Vec<bool> = m.v.iter().map(|&v| v != 0).collect();
    crate::gradient::distances(&inside, m.w as usize, m.h as usize).into_iter().map(|d| d as f32).collect()
}

/// 邊界像素往筆畫中心爬,得到該處的半徑。
fn stroke_radii(m: &Mask) -> Vec<f32> {
    let dist = distances(m);
    let mut out = vec![0.0; m.v.len()];
    for y in 0..m.h {
        for x in 0..m.w {
            let p = (y * m.w + x) as usize;
            if m.v[p] == 0 || dist[p] != 1.0 {
                continue;
            }
            let (mut cx, mut cy, mut d) = (x, y, 1.0f32);
            const ORDER: [(i32, i32); 8] = [(-1, 0), (-1, -1), (-1, 1), (1, 0), (1, -1), (1, 1), (0, -1), (0, 1)];
            while let Some((dx, dy)) = ORDER.into_iter().find(|&(dx, dy)| {
                // GIMP 正上方的鄰居用 `py > 0`(第 0 列不看)。
                let (nx, ny) = (cx + dx, cy + dy);
                m.inside(nx, ny) && !(dx == 0 && dy == -1 && ny == 0) && dist[(ny * m.w + nx) as usize] > d
            }) {
                (cx, cy) = (cx + dx, cy + dy);
                d = dist[(cy * m.w + cx) as usize];
            }
            out[p] = d;
        }
    }
    out
}

/// 每個曲率大的連通塊留一個點。
fn extremums(m: &Mask, curvatures: &mut [f32], smoothed: &[f32]) -> Vec<(i32, i32)> {
    let mut seen = vec![false; curvatures.len()];
    let mut out = Vec::new();
    for start in 0..curvatures.len() {
        if !(curvatures[start] > 0.0) || seen[start] {
            continue;
        }
        seen[start] = true;
        let at = (start as i32 % m.w, start as i32 / m.w);
        let mut queue = VecDeque::from([at]);
        let mut smooth = (0.0, at);
        let mut raw = (curvatures[start], at);
        while let Some((x, y)) = queue.pop_front() {
            let p = (y * m.w + x) as usize;
            let (s, c) = (smoothed[p], curvatures[p]);
            curvatures[p] = 0.0;
            for (dx, dy) in AROUND {
                let (nx, ny) = (x + dx, y + dy);
                if m.inside(nx, ny) {
                    let q = (ny * m.w + nx) as usize;
                    if curvatures[q] > 0.0 && !seen[q] {
                        seen[q] = true;
                        queue.push_back((nx, ny));
                    }
                }
            }
            if s > smooth.0 {
                smooth = (s, (x, y));
            }
            if c > raw.0 {
                raw = (c, (x, y));
            }
        }
        out.push(if smooth.0 > 0.0 { smooth.1 } else { raw.1 });
    }
    out
}

/// 可以用樣條相接的端點對,好的在前。
fn spline_candidates(points: &[(i32, i32)], normal: impl Fn((i32, i32)) -> (f32, f32), max_length: f32) -> Vec<((i32, i32), (i32, i32))> {
    let cos_min = MAX_ANGLE.to_radians().cos();
    let mut order = points.to_vec();
    order.sort_by_key(|p| p.1);
    let mut found = Vec::new();
    for (i, &a) in order.iter().enumerate() {
        for &b in &order[i + 1..] {
            if (b.1 - a.1) as f32 > max_length {
                break;
            }
            let d = ((b.0 - a.0) as f32, (b.1 - a.1) as f32);
            let distance = d.0.hypot(d.1);
            if distance > max_length {
                continue;
            }
            let (n1, n2) = (normal(a), normal(b));
            let near = (1.0 - distance / max_length).max(0.0);
            let along = (((n1.0 * d.0 + n1.1 * d.1) - (n2.0 * d.0 + n2.1 * d.1)) / distance).max(0.0);
            let facing = (-(n1.0 * n2.0 + n1.1 * n2.1) - cos_min).max(0.0);
            let quality = near * along * facing;
            if quality > 0.0 {
                found.push((quality, a, b));
            }
        }
    }
    found.reverse();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.into_iter().map(|(_, a, b)| (a, b)).collect()
}

/// 兩端切線為 `n0`、`n1` 的三次曲線經過的像素。
fn spline(p0: (i32, i32), n0: (f32, f32), p1: (i32, i32), n1: (f32, f32)) -> Vec<(i32, i32)> {
    let axis = |p0: f64, n0: f64, p1: f64, n1: f64| [2.0 * p0 - 2.0 * p1 + n0 - n1, -3.0 * p0 + 3.0 * p1 - 2.0 * n0 + n1, n0, p0];
    let x = axis(p0.0 as f64, n0.0 as f64, p1.0 as f64, n1.0 as f64);
    let y = axis(p0.1 as f64, n0.1 as f64, p1.1 as f64, n1.1 as f64);
    let at = |c: [f64; 4], t: f64| (c[0] * t * t * t + c[1] * t * t + c[2] * t + c[3]).round() as i32;
    let slope = |c: [f64; 4], t: f64| (3.0 * c[0] * t * t + 2.0 * c[1] * t + c[2]).abs() + 1e-8;
    let step = 1.0 / ((p0.0 - p1.0).abs().max((p0.1 - p1.1).abs()) as f64);
    let mut out = vec![p0];
    let mut t = 0.0;
    while t <= 1.0 {
        let p = (at(x, t), at(y, t));
        if out.last() != Some(&p) {
            out.push(p);
        }
        t += step.min(0.75 / slope(x, t).max(slope(y, t)));
    }
    if out.last() != Some(&p1) {
        out.push(p1);
    }
    out
}

/// `gimp_edgel_track_mark`:沿邊界走,在封口像素上記下走過的邊;碰到走過的回傳 `None`。
fn track_mark(m: &mut Mask, start: Edgel, limit: i64) -> Option<i64> {
    let (mut e, mut count) = (start, 1);
    loop {
        e = next8(m, e);
        let v = m.get(e.x, e.y);
        if v & 2 != 0 {
            if v & (4 << e.dir) != 0 {
                return None;
            }
            m.set(e.x, e.y, v | (4 << e.dir));
        }
        if e != start {
            count += 1;
        }
        if e == start || count > limit {
            return Some(count);
        }
    }
}

/// 邊界圍住的面積;沒有封閉的區域是負的。
fn region_area(m: &Mask, start: Edgel) -> i64 {
    let (mut e, mut area) = (start, 0i64);
    loop {
        match e.dir {
            X_PLUS => area -= e.x as i64,
            X_MINUS => area += e.x as i64 - 1,
            _ => {}
        }
        e = next8(m, e);
        if e == start {
            return area;
        }
    }
}

/// `gimp_line_art_allow_closure`:加上 `pixels` 後不會切出太小的區域才接受;極小的區域記在 `fill` 之後塗掉。
fn allow_closure(m: &mut Mask, pixels: &[(i32, i32)], fill: &mut Vec<(i32, i32)>) -> bool {
    for &(x, y) in pixels {
        let v = if m.get(x, y) != 0 { 3 } else { 2 };
        m.set(x, y, v);
    }
    let unmark = |m: &mut Mask| {
        for &(x, y) in pixels {
            let v = m.get(x, y) & 1;
            m.set(x, y, v);
        }
    };
    let limit = 2 * MINIMUM_AREA;
    let mut tiny = Vec::new();
    for &(x, y) in pixels {
        for dir in 0..4u8 {
            let (dx, dy) = DELTA[dir as usize];
            if !m.inside(x, y) || m.get(x + dx, y + dy) != 0 || m.get(x, y) & (4 << dir) != 0 {
                continue;
            }
            let e = Edgel { x, y, dir };
            if track_mark(m, e, limit).is_some_and(|count| count <= limit) {
                let area = region_area(m, e);
                if (SIGNIFICANT_AREA..MINIMUM_AREA).contains(&area) {
                    unmark(m);
                    return false;
                }
                if area > 0 && area < SIGNIFICANT_AREA && m.inside(x + dx, y + dy) {
                    tiny.push((x + dx, y + dy));
                }
            }
        }
    }
    fill.extend(tiny);
    unmark(m);
    true
}

/// 沿法線走到下一條線為止;碰不到就是空的。
fn segment_until_hit(m: &Mask, start: (i32, i32), direction: (f32, f32), size: f32) -> Vec<(i32, i32)> {
    let d = ((direction.0 * size).round(), (direction.1 * size).round());
    let steps = (d.0.abs() as i32).max(d.1.abs() as i32);
    let mut out = Vec::new();
    let mut left = false;
    for t in 0..=steps {
        if steps == 0 {
            break;
        }
        let k = t as f32 / steps as f32;
        let p = ((start.0 as f32 + d.0 * k).round() as i32, (start.1 as f32 + d.1 * k).round() as i32);
        if !m.inside(p.0, p.1) {
            return if left { out } else { Vec::new() };
        }
        let v = m.get(p.0, p.1);
        if left && v != 0 {
            return out;
        }
        left = v == 0;
        out.push(p);
    }
    Vec::new()
}

/// 把線稿的缺口用樣條與直線封起來(`gimp_line_art_close` 的 `automatic_closure` 段)。
fn close(strokes: &Mask, max_gap: u32) -> Mask {
    let (normals, mut curvatures, smoothed) = normals_curvatures(strokes);
    let radii = stroke_radii(strokes);
    let threshold = 1.0 - END_POINT_RATE;
    let clamped = threshold.max(0.25);
    for (i, c) in curvatures.iter_mut().enumerate() {
        *c = if smoothed[i] >= threshold / radii[i].max(1.0) || *c >= clamped { 1.0 } else { 0.0 };
    }
    let keys = extremums(strokes, &mut curvatures, &smoothed);
    let normal = |p: (i32, i32)| normals[(p.1 * strokes.w + p.0) as usize];
    let mut closed = strokes.clone();
    let mut visited: HashMap<(i32, i32), u32> = HashMap::new();
    let mut fill = Vec::new();
    let count = |v: &HashMap<(i32, i32), u32>, p| v.get(&p).copied().unwrap_or(0);

    for (a, b) in spline_candidates(&keys, normal, max_gap as f32) {
        if count(&visited, a) >= CONNECTIVITY || count(&visited, b) >= CONNECTIVITY {
            continue;
        }
        let distance = ((a.0 - b.0) as f32).hypot((a.1 - b.1) as f32) * ROUNDNESS;
        let (n1, n2) = (normal(a), normal(b));
        let curve = spline(a, (n1.0 * distance, n1.1 * distance), b, (n2.0 * distance, n2.1 * distance));
        let transitions = curve.windows(2).filter(|w| (strokes.get(w[0].0, w[0].1) != 0) != (strokes.get(w[1].0, w[1].1) != 0)).count();
        if transitions == 2 && allow_closure(&mut closed, &curve, &mut fill) {
            curve.iter().for_each(|&(x, y)| closed.set(x, y, 2));
            *visited.entry(a).or_default() += 1;
            *visited.entry(b).or_default() += 1;
        }
    }
    for &p in &keys {
        if count(&visited, p) >= CONNECTIVITY {
            continue;
        }
        let segment = segment_until_hit(&closed, p, normal(p), max_gap as f32);
        if !segment.is_empty() && allow_closure(&mut closed, &segment, &mut fill) {
            segment.iter().for_each(|&(x, y)| closed.set(x, y, 2));
            *visited.entry(p).or_default() += 1;
        }
    }
    // `gimp_line_art_simple_fill`:每個極小區域最多塗 SIGNIFICANT_AREA − 1 個像素。
    for start in fill {
        let mut left = SIGNIFICANT_AREA - 1;
        let mut stack = vec![start];
        while let Some((x, y)) = stack.pop() {
            if left <= 0 || !closed.inside(x, y) || closed.get(x, y) != 0 {
                continue;
            }
            closed.set(x, y, 1);
            left -= 1;
            stack.extend(DELTA.iter().map(|&(dx, dy)| (x + dx, y + dy)));
        }
    }
    closed
}

/// 上一次的結果:拖曳填色時每個指標事件都會重算同一張線稿。
static LAST: Mutex<Option<(Vec<u8>, i32, bool, u32, Arc<Closed>)>> = Mutex::new(None);

/// `src` 的線稿(`select_transparent` 同相似色的同名選項)。
pub(crate) fn prepare(src: &mut dyn PixelSource, o: &LineArt, select_transparent: bool) -> Arc<Closed> {
    let mut strokes = binarize(src, o, select_transparent);
    let key = strokes.v.clone();
    if let Some((v, w, closure, gap, closed)) = LAST.lock().unwrap().as_ref()
        && *v == key
        && (*w, *closure, *gap) == (strokes.w, o.closure, o.max_gap)
    {
        return closed.clone();
    }
    denoise(&mut strokes);
    let mask = if o.closure && o.max_gap > 0 { close(&strokes, o.max_gap) } else { strokes };
    let dist = distances(&mask);
    let closed = Arc::new(Closed { mask, dist });
    *LAST.lock().unwrap() = Some((key, closed.mask.w, o.closure, o.max_gap, closed.clone()));
    closed
}

impl Closed {
    /// 從 `(x, y)` 填色的遮罩(0 / 255,來源大小);起點在圖外時回傳 `None`。
    pub(crate) fn fill(&self, x: i32, y: i32, max_grow: u32, barrier: Option<&[bool]>) -> Option<Vec<u8>> {
        let m = &self.mask;
        if !m.inside(x, y) {
            return None;
        }
        let mut out = vec![0u8; m.v.len()];
        // 手動封口的像素和自動封口一樣是 2(`gimp_pickable_contiguous_region_by_line_art`);距離圖不受影響。
        let at = |x: i32, y: i32| match m.get(x, y) {
            0 if barrier.is_some_and(|b| b[(y * m.w + x) as usize]) => 2,
            v => v,
        };
        let start = at(x, y);
        // 點在線上:只填那一點。點在封口上(看不見):從周圍八個像素填。
        if start == 1 {
            out[(y * m.w + x) as usize] = 255;
            return Some(out);
        }
        let seeds: Vec<(i32, i32)> = if start == 0 { vec![(x, y)] } else { AROUND.iter().map(|&(dx, dy)| (x + dx, y + dy)).collect() };
        let mut stack = seeds;
        while let Some((x, y)) = stack.pop() {
            if !m.inside(x, y) || at(x, y) != 0 || out[(y * m.w + x) as usize] != 0 {
                continue;
            }
            out[(y * m.w + x) as usize] = 255;
            stack.extend(DELTA.iter().map(|&(dx, dy)| (x + dx, y + dy)));
        }
        // 往線條下方長(越走離背景越遠),最多 `max_grow` 個像素。
        let filled = |out: &[u8], x: i32, y: i32| m.inside(x, y) && out[(y * m.w + x) as usize] != 0;
        let mut queue = VecDeque::new();
        for y in 0..m.h {
            for x in 0..m.w {
                if self.dist[(y * m.w + x) as usize] == 1.0 && AROUND.iter().any(|&(dx, dy)| filled(&out, x + dx, y + dy)) {
                    queue.push_back((x, y, 1));
                }
            }
        }
        while let Some((x, y, level)) = queue.pop_front() {
            let p = (y * m.w + x) as usize;
            if out[p] == 255 {
                continue;
            }
            out[p] = 255;
            if level >= max_grow {
                continue;
            }
            for (dx, dy) in AROUND {
                let (nx, ny) = (x + dx, y + dy);
                if m.inside(nx, ny) {
                    let q = (ny * m.w + nx) as usize;
                    if out[q] == 0 && self.dist[q] > self.dist[p] {
                        queue.push_back((nx, ny, level + 1));
                    }
                }
            }
        }
        Some(out)
    }
}
