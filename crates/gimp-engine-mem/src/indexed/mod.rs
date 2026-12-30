//! 索引色影像:圖層仍以 RGBA8 儲存,文件多一張色表;每個命令之後把改過的像素對回色表(Alpha 二值化)。
//!
//! 移植自 GIMP(GPL-3.0-or-later)`app/core/gimpimage-convert-indexed.c`:中位切割(`select_colors_rgb`、
//! `median_cut_rgb`、`find_split_candidate`、`update_box_rgb`、`compute_color_rgb`、`snap_to_black_and_white`)、
//! 顏色數不超過上限時原樣使用、網頁 / 黑白 / 自訂色表、不抖色 / 定位抖色 / Floyd-Steinberg(含少滲色)、
//! `make_remap_table`。CIE Lab 用 D50(同 babl)。
//! 未對齊:灰階影像走同一條 RGB 路徑(GIMP 另有灰階量化);文字圖層一律量化;沒有色彩描述檔轉換。

mod data;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use gimp_engine::command::{IndexedDither, IndexedPalette};

use data::{DITHER, WEB};

type Rgb = [u8; 3];
/// 量化用的 Lab 格:L×2.55,a、b 位移縮放到 0..255。
type Cell = [i32; 3];

const LOW_A: f64 = -86.181;
const LOW_B: f64 = -107.858;
const HIGH_A: f64 = 98.237;
const HIGH_B: f64 = 94.480;
const SCALE: [i64; 3] = [13, 24, 26];

fn to_linear(v: f64) -> f64 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(v: f64) -> f64 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// D50 白點(Bradford 調適的 sRGB 矩陣)。
const WHITE: [f64; 3] = [0.964_20, 1.0, 0.824_91];

/// `rgb_to_unshifted_lin`
fn cell(c: Rgb) -> Cell {
    let [r, g, b] = c.map(|v| to_linear(v as f64 / 255.0));
    let xyz = [
        0.436_074_7 * r + 0.385_064_9 * g + 0.143_080_4 * b,
        0.222_504_5 * r + 0.716_878_6 * g + 0.060_616_9 * b,
        0.013_932_2 * r + 0.097_104_5 * g + 0.714_173_3 * b,
    ];
    let [fx, fy, fz] = std::array::from_fn(|i| {
        let t = xyz[i] / WHITE[i];
        if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 }
    });
    let (l, a, b) = (116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz));
    [l * 2.55, (a - LOW_A) * 255.0 / (HIGH_A - LOW_A), (b - LOW_B) * 255.0 / (HIGH_B - LOW_B)].map(|v| (v.round_ties_even() as i32).clamp(0, 255))
}

/// `lin_to_rgb`
fn cell_to_rgb(c: [f64; 3]) -> Rgb {
    let l = c[0] / 2.55;
    let a = c[1] / (255.0 / (HIGH_A - LOW_A)) + LOW_A;
    let b = c[2] / (255.0 / (HIGH_B - LOW_B)) + LOW_B;
    let fy = (l + 16.0) / 116.0;
    let f = [fy + a / 500.0, fy, fy - b / 200.0];
    let [x, y, z] = std::array::from_fn(|i| {
        let t3 = f[i] * f[i] * f[i];
        WHITE[i] * if t3 > 216.0 / 24389.0 { t3 } else { (116.0 * f[i] - 16.0) * 27.0 / 24389.0 }
    });
    [
        3.133_856_1 * x - 1.616_866_7 * y - 0.490_614_6 * z,
        -0.978_768_4 * x + 1.916_141_5 * y + 0.033_454_0 * z,
        0.071_945_3 * x - 0.228_991_4 * y + 1.405_242_7 * z,
    ]
    .map(|v| (from_linear(v.max(0.0)) * 255.0).clamp(0.0, 255.0).round_ties_even() as u8)
}

/// 色表與最近色的快取。
#[derive(Debug)]
pub(crate) struct Colormap {
    pub colors: Vec<Rgb>,
    cells: Vec<Cell>,
    cache: Mutex<HashMap<Cell, u8>>,
}

impl Colormap {
    pub fn new(colors: Vec<Rgb>) -> Arc<Self> {
        let cells = colors.iter().map(|&c| cell(c)).collect();
        Arc::new(Self { colors, cells, cache: Mutex::default() })
    }

    /// `find_best_colors`:Lab 格上加權距離最小的色表項(平手取前面的)。
    fn nearest_cell(&self, at: Cell) -> u8 {
        *self.cache.lock().unwrap().entry(at).or_insert_with(|| {
            let distance = |c: &Cell| (0..3).map(|i| ((at[i] - c[i]) as i64 * SCALE[i]).pow(2)).sum::<i64>();
            self.cells.iter().enumerate().min_by_key(|(_, c)| distance(c)).map_or(0, |(i, _)| i as u8)
        })
    }

    pub fn nearest(&self, c: Rgb) -> u8 {
        // 色表裡的顏色一定對到自己(格子取整後可能和別的顏色同格)。
        self.colors.iter().position(|&m| m == c).map_or_else(|| self.nearest_cell(cell(c)), |i| i as u8)
    }

    /// 把 RGBA8 像素對回色表;Alpha 二值化(`<= 127` 是透明)。
    pub fn snap(&self, rgba: &mut [u8]) {
        let mut last: Option<(Rgb, Rgb)> = None;
        for p in rgba.chunks_exact_mut(4) {
            if p[3] <= 127 {
                p.fill(0);
                continue;
            }
            p[3] = 255;
            let c = [p[0], p[1], p[2]];
            let to = match last {
                Some((from, to)) if from == c => to,
                _ => {
                    let to = self.colors[self.nearest(c) as usize];
                    last = Some((c, to));
                    to
                }
            };
            p[..3].copy_from_slice(&to);
        }
    }
}

// ───────────── 中位切割 ─────────────

struct Box_ {
    cells: Vec<(Cell, u64)>,
    min: Cell,
    max: Cell,
    error: [u64; 3],
    split: Cell,
}

/// `update_box_rgb`:收緊範圍、算各軸誤差與切割位置。
fn update_box(cells: Vec<(Cell, u64)>, cells_remaining: i32) -> Box_ {
    let mut min = [255; 3];
    let mut max = [0; 3];
    let (mut sum, mut total) = ([0u64; 3], 0u64);
    for (c, n) in &cells {
        for i in 0..3 {
            min[i] = min[i].min(c[i]);
            max[i] = max[i].max(c[i]);
            sum[i] += c[i] as u64 * n;
        }
        total += n;
    }
    // `compute_color_lin8`
    let mean: Cell = std::array::from_fn(|i| ((sum[i] + (total >> 1)) / total.max(1)) as i32);
    let error = std::array::from_fn(|i| cells.iter().map(|(c, n)| n * ((mean[i] - c[i]) as i64).pow(2) as u64).sum());
    let dist: Cell = std::array::from_fn(|i| (1 + max[i] - min[i]) * SCALE[i] as i32);
    let mut split: Cell = std::array::from_fn(|i| min[i] + (max[i] - min[i] + 1) / 2);
    let (mut longest, mut second, mut axis) = (0, 0, 0);
    for i in 0..3 {
        if dist[i] >= longest {
            second = longest;
            longest = dist[i];
            axis = i;
        } else if dist[i] >= second {
            second = dist[i];
        }
    }
    let ratio = ((longest + second.max(1) / 2) / second.max(1)).min(cells_remaining + 1);
    if ratio > 2 {
        let at = min[axis] + (max[axis] - min[axis] + ratio / 2) / ratio;
        if at < max[axis] {
            split[axis] = at;
        }
    }
    for i in 0..3 {
        if split[i] == max[i] {
            split[i] = min[i];
        }
    }
    Box_ { cells, min, max, error, split }
}

/// `find_split_candidate`:加權平方誤差最大、而且那一軸還能切的盒子。
fn split_candidate(boxes: &[Box_], desired: usize) -> Option<(usize, usize)> {
    let bias = if desired <= 16 && boxes.len() <= 2 { (3 - boxes.len()) as f64 / (2.0 / 2.66) } else { 1.0 };
    let (mut best, mut which) = (0.0, None);
    for (at, b) in boxes.iter().enumerate() {
        for i in 0..3 {
            let weighted = b.error[i] as f64 * (SCALE[i] * SCALE[i]) as f64 * if i == 0 { bias } else { 1.0 };
            if weighted > best && b.min[i] < b.max[i] {
                (best, which) = (weighted, Some((at, i)));
            }
        }
    }
    which
}

/// `select_colors_rgb`
fn median_cut(histogram: Vec<(Cell, u64)>, desired: usize) -> Vec<Rgb> {
    let mut boxes = vec![update_box(histogram, desired as i32)];
    while boxes.len() < desired {
        let Some((at, axis)) = split_candidate(&boxes, desired) else { break };
        let at_value = boxes[at].split[axis];
        let (low, high): (Vec<_>, Vec<_>) = std::mem::take(&mut boxes[at].cells).into_iter().partition(|(c, _)| c[axis] <= at_value);
        let remaining = desired as i32 - boxes.len() as i32 - 1;
        boxes[at] = update_box(low, remaining);
        boxes.push(update_box(high, remaining));
    }
    // `compute_color_rgb`
    boxes
        .iter()
        .map(|b| {
            let total: u64 = b.cells.iter().map(|c| c.1).sum();
            if total == 0 {
                return [0; 3];
            }
            cell_to_rgb(std::array::from_fn(|i| b.cells.iter().map(|(c, n)| c[i] as u64 * n).sum::<u64>() as f64 / total as f64))
        })
        .collect()
}

/// `snap_to_black_and_white`
fn snap_black_white(colors: &mut [Rgb], desired: usize, had_black: bool, had_white: bool) {
    if desired <= 2 {
        return;
    }
    for (had, target) in [(had_white, [255u8; 3]), (had_black, [0u8; 3])] {
        let distance = |c: &Rgb| (0..3).map(|i| (c[i] as i32 - target[i] as i32).pow(2)).sum::<i32>();
        if let Some(c) = colors.iter_mut().min_by_key(|c| distance(c)).filter(|c| had && distance(c) < 128 * 128) {
            *c = target;
        }
    }
}

// ───────────── 轉換 ─────────────

/// 一個圖層的 RGBA8 像素與它在影像上的位置。
pub(crate) struct Plane {
    pub w: usize,
    pub h: usize,
    pub offset: (i32, i32),
    pub rgba: Vec<u8>,
    /// 文字圖層在沒有要求時不抖色(`dither_text_layers`)。
    pub dither: bool,
}

fn transparent(alpha: u8, x: i32, y: i32, dither_alpha: bool) -> bool {
    if dither_alpha { alpha < DITHER[(x & 31) as usize][(y & 31) as usize] } else { alpha <= 127 }
}

/// 產生色表(`generate_histogram_rgb` + `median_cut_pass1_rgb` + `color_quicksort`)。
fn generate(planes: &[Plane], desired: usize, dither_alpha: bool) -> (Vec<Rgb>, bool) {
    let mut exact: BTreeMap<Rgb, ()> = BTreeMap::new();
    let mut histogram: BTreeMap<Cell, u64> = BTreeMap::new();
    let (mut had_black, mut had_white) = (false, false);
    for plane in planes {
        for (i, p) in plane.rgba.chunks_exact(4).enumerate() {
            if transparent(p[3], (i % plane.w) as i32, (i / plane.w) as i32, dither_alpha) {
                continue;
            }
            let c = [p[0], p[1], p[2]];
            had_black |= c == [0; 3];
            had_white |= c == [255; 3];
            if exact.len() <= desired {
                exact.insert(c, ());
            }
            *histogram.entry(cell(c)).or_insert(0) += 1;
        }
    }
    // 顏色數不超過上限:原樣使用,不抖色。
    let (mut colors, lossless) = if exact.len() <= desired {
        (exact.into_keys().collect(), true)
    } else {
        let mut colors = median_cut(histogram.into_iter().collect(), desired);
        snap_black_white(&mut colors, desired, had_black, had_white);
        (colors, false)
    };
    // `GIMP_RGB_LUMINANCE`
    let luminance = |c: &Rgb| 0.222_488_40 * c[0] as f64 + 0.716_903_69 * c[1] as f64 + 0.060_607_91 * c[2] as f64;
    colors.sort_by(|a: &Rgb, b: &Rgb| luminance(a).total_cmp(&luminance(b)));
    if colors.is_empty() {
        colors.push([0; 3]);
    }
    (colors, lossless)
}

/// `init_error_limit` 之後的 `error_limit_16`
fn limit(error: i32, controlled: bool) -> i32 {
    const STEP: i32 = 24 * 256;
    if !controlled {
        return error.clamp(-192 * 256, 192 * 256);
    }
    let (sign, v) = (error.signum(), error.abs());
    sign * if v < STEP { v } else if v < STEP * 2 { (v - STEP) / 2 + STEP } else { STEP * 2 }
}

/// 一個圖層重映射成色表索引(`None` = 透明)。
fn remap(plane: &Plane, map: &Colormap, dither: IndexedDither, dither_alpha: bool) -> Vec<Option<u8>> {
    let (w, h) = (plane.w, plane.h);
    let mut out = vec![None; w * h];
    let pixel = |x: usize, y: usize| -> [u8; 4] { plane.rgba[(y * w + x) * 4..][..4].try_into().expect("4 bytes") };
    let at = |x: usize, y: usize| (plane.offset.0 + x as i32, plane.offset.1 + y as i32);
    let fs = matches!(dither, IndexedDither::FloydSteinberg | IndexedDither::FloydSteinbergLowBleed);
    if !fs {
        for y in 0..h {
            for x in 0..w {
                let p = pixel(x, y);
                let (dx, dy) = at(x, y);
                if transparent(p[3], dx, dy, dither_alpha) {
                    continue;
                }
                let c = [p[0], p[1], p[2]];
                let mut index = map.nearest(c);
                if dither == IndexedDither::Positioned {
                    index = positioned(map, c, index, DITHER[(dx & 31) as usize][(dy & 31) as usize]);
                }
                out[y * w + x] = Some(index);
            }
        }
        return out;
    }
    // Floyd-Steinberg:誤差在線性 16 位元上擴散,來回掃描。
    let linear = |c: Rgb| c.map(|v| (to_linear(v as f64 / 255.0) * 65535.0).round() as i32);
    let palette: Vec<[i32; 3]> = map.colors.iter().map(|&c| linear(c)).collect();
    let range: [(i32, i32); 3] = std::array::from_fn(|i| (palette.iter().map(|c| c[i]).min().unwrap_or(0), palette.iter().map(|c| c[i]).max().unwrap_or(0)));
    let controlled = dither == IndexedDither::FloydSteinbergLowBleed;
    // 前後各多一格。
    let mut current = vec![[0i32; 3]; w + 2];
    let mut next = vec![[0i32; 3]; w + 2];
    for y in 0..h {
        let backwards = y % 2 == 1;
        for k in 0..w {
            let x = if backwards { w - 1 - k } else { k };
            let p = pixel(x, y);
            let (dx, dy) = at(x, y);
            if transparent(p[3], dx, dy, dither_alpha) {
                continue;
            }
            let base = linear([p[0], p[1], p[2]]);
            let value: [i32; 3] = std::array::from_fn(|i| (base[i] + limit(current[x + 1][i], controlled)).clamp(range[i].0, range[i].1));
            let back: Rgb = value.map(|v| (from_linear(v as f64 / 65535.0) * 255.0) as u8);
            let index = map.nearest_cell(cell(back));
            out[y * w + x] = Some(index);
            let (ahead, behind) = if backwards { (x, x + 2) } else { (x + 2, x) };
            for i in 0..3 {
                let e = value[i] - palette[index as usize][i];
                current[ahead][i] += (7 * e) >> 4;
                next[behind][i] += (3 * e) >> 4;
                next[x + 1][i] += (5 * e) >> 4;
                next[ahead][i] += e >> 4;
            }
        }
        std::mem::swap(&mut current, &mut next);
        next.fill([0; 3]);
    }
    out
}

/// `median_cut_pass2_fixed_dither_rgb`:在最近色與「往反方向找到的另一色」之間依矩陣選一個。
fn positioned(map: &Colormap, c: Rgb, first: u8, threshold: u8) -> u8 {
    let n = map.colors.len();
    let a = map.colors[first as usize];
    let step: [i32; 3] = std::array::from_fn(|i| c[i] as i32 - a[i] as i32);
    let mut second = if n <= 2 {
        ((first as usize + 1) % n) as u8
    } else {
        let mut value: [i32; 3] = std::array::from_fn(|i| c[i] as i32 + step[i]);
        loop {
            let index = map.nearest_cell(cell(value.map(|v| v.clamp(0, 255) as u8)));
            value = std::array::from_fn(|i| value[i] + step[i]);
            if index != first || value.iter().any(|v| !(0..=255).contains(v)) || step == [0; 3] {
                break index;
            }
        }
    };
    let mut first = first;
    if first > second {
        std::mem::swap(&mut first, &mut second);
    }
    let error = |index: u8| {
        let m = map.colors[index as usize];
        let d = |i: usize| (m[i] as i32 - c[i] as i32).pow(2);
        ((30 * d(0) + 59 * d(1) + 11 * d(2)) as f64).sqrt() as i32
    };
    let (e1, e2) = (error(first), error(second));
    if (e1 != 0 || e2 != 0) && threshold as i32 > 255 * e2 / (e1 + e2).max(1) { second } else { first }
}

/// 轉成索引色:把每個圖層的像素換成色表裡的顏色,回傳色表。
pub(crate) fn convert(planes: &mut [Plane], palette: &IndexedPalette, dither: IndexedDither, dither_alpha: bool, remove_unused: bool) -> Option<Arc<Colormap>> {
    let mut dither = dither;
    let (colors, generated) = match palette {
        IndexedPalette::Generate { colors } => {
            let (colors, lossless) = generate(planes, (*colors).clamp(2, 256) as usize, dither_alpha);
            if lossless {
                dither = IndexedDither::None;
            }
            (colors, true)
        }
        IndexedPalette::Web => (WEB.to_vec(), false),
        IndexedPalette::Mono => (vec![[0; 3], [255; 3]], true),
        IndexedPalette::Custom(colors) => (colors.iter().take(256).copied().collect(), false),
    };
    if colors.is_empty() {
        return None;
    }
    let map = Colormap::new(colors);
    let indices: Vec<Vec<Option<u8>>> = planes.iter().map(|p| remap(p, &map, if p.dither { dither } else { IndexedDither::None }, dither_alpha)).collect();
    for (plane, indices) in planes.iter_mut().zip(&indices) {
        for (p, index) in plane.rgba.chunks_exact_mut(4).zip(indices) {
            match index {
                Some(i) => {
                    p[..3].copy_from_slice(&map.colors[*i as usize]);
                    p[3] = 255;
                }
                None => p.fill(0),
            }
        }
    }
    // `make_remap_table`:去掉沒用到與重複的顏色,依使用次數排序(只用在網頁與自訂色表)。
    if generated || !remove_unused {
        return Some(map);
    }
    let mut used: Vec<(u64, Rgb)> = Vec::new();
    for i in indices.iter().flatten().flatten() {
        let c = map.colors[*i as usize];
        match used.iter_mut().find(|u| u.1 == c) {
            Some(u) => u.0 += 1,
            None => used.push((1, c)),
        }
    }
    used.sort_by_key(|u| std::cmp::Reverse(u.0));
    Some(if used.is_empty() { map } else { Colormap::new(used.into_iter().map(|u| u.1).collect()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient() -> Plane {
        let rgba = (0..64 * 64).flat_map(|i| [(i % 64 * 4) as u8, (i / 64 * 4) as u8, 128, 255]).collect();
        Plane { w: 64, h: 64, offset: (0, 0), rgba, dither: true }
    }

    #[test]
    fn lab_cells_round_trip_and_few_colors_are_kept_exactly() {
        for c in [[0, 0, 0], [255, 255, 255], [200, 30, 40], [10, 200, 90]] {
            let back = cell_to_rgb(cell(c).map(|v| v as f64));
            assert!((0..3).all(|i| (back[i] as i32 - c[i] as i32).abs() <= 4), "{c:?} -> {back:?}");
        }
        let mut planes = [Plane { w: 2, h: 1, offset: (0, 0), rgba: vec![10, 20, 30, 255, 200, 100, 0, 100], dither: true }];
        let map = convert(&mut planes, &IndexedPalette::Generate { colors: 256 }, IndexedDither::None, false, true).unwrap();
        assert_eq!(map.colors, vec![[10, 20, 30]]);
        assert_eq!(planes[0].rgba, vec![10, 20, 30, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn every_dither_uses_only_palette_colors() {
        for dither in [IndexedDither::None, IndexedDither::Positioned, IndexedDither::FloydSteinberg, IndexedDither::FloydSteinbergLowBleed] {
            let mut planes = [gradient()];
            let map = convert(&mut planes, &IndexedPalette::Generate { colors: 8 }, dither, false, true).unwrap();
            assert_eq!(map.colors.len(), 8);
            assert!(planes[0].rgba.chunks_exact(4).all(|p| map.colors.contains(&[p[0], p[1], p[2]])), "{dither:?}");
            // 抖色後整體平均仍接近原圖。
            let mean = |i: usize| planes[0].rgba.chunks_exact(4).map(|p| p[i] as u64).sum::<u64>() / 4096;
            assert!((mean(2) as i64 - 128).abs() < 40, "{dither:?}: blue {}", mean(2));
        }
    }
}
