//! Apply Canvas、Glass Tile、SLIC、Waterpixels。
//!
//! 移植自 GEGL(LGPL-3.0-or-later / GPL-3.0-or-later,依各檔授權):`operations/common-gpl3+/texturize-canvas.c`
//! (紋理表抽成 `canvas.bin`,每格是值 × 255)、`tile-glass.c`、`common/slic.c`、`waterpixels.c`、`watershed-transform.c`。
//! 未對齊:Glass Tile 把整個圖層當一塊處理(GEGL 的結果隨處理分塊略有不同);Waterpixels 的亂數填色種子固定 0
//! (GEGL 隨機),梯度前的高斯用截斷 FIR,平滑度上限 100(GEGL 1000)。

use std::collections::VecDeque;
use std::sync::OnceLock;

use gimp_engine::extension::{Args, ParamSpec};
use rayon::prelude::*;

use super::more::{blur_plane, gauss_kernel};
use super::{arg, float_param, info, int_param, lab_to_rgb, pixelwise, premultiply, rgb_to_lab, unpremultiply, NbhdProc, TileFn, Win};
use crate::colorprocs::{eotf, oetf, Space};
use crate::gegl_random::GeglRandom;

fn whole(_: &Args) -> u32 {
    1 << 20
}

/// 整層只算一次,各分塊從結果取值。
pub(super) fn image(compute: impl Fn(&Win) -> Vec<[f32; 4]> + Send + Sync + 'static) -> TileFn {
    let done: OnceLock<Vec<[f32; 4]>> = OnceLock::new();
    pixelwise(move |win, x, y| {
        let l = win.layer;
        // 另開執行緒:池裡的其他工作都在等這個 `OnceLock`,留在池裡的話 `compute` 裡的平行化沒有執行緒可用。
        done.get_or_init(|| std::thread::scope(|scope| scope.spawn(|| compute(win)).join().expect("the filter panicked")))[(y - l.y) as usize * l.w as usize + (x - l.x) as usize]
    })
}

// ───────────── Apply Canvas ─────────────

const CANVAS: &[u8] = include_bytes!("canvas.bin");

fn apply_canvas(args: &Args) -> TileFn {
    let (xm, ym, offset) = match arg(args, "direction", 0.0) as i64 {
        1 => (-1, 128, 127),
        2 => (128, 1, 0),
        3 => (128, -1, 127),
        _ => (1, 128, 0),
    };
    let mult = arg(args, "depth", 4.0) as f32 * 0.25;
    pixelwise(move |win, x, y| {
        let at = ((x - win.layer.x) & 127) * xm + ((y - win.layer.y) & 127) * ym + offset;
        let texture = mult * (CANVAS[at as usize] as i8) as f32 / 255.0;
        let p = win.raw(x, y);
        [(texture + p[0]).clamp(0.0, 1.0), (texture + p[1]).clamp(0.0, 1.0), (texture + p[2]).clamp(0.0, 1.0), p[3]]
    })
}

// ───────────── Glass Tile ─────────────

/// 一個軸上:座標屬於哪一塊(中心 `m`)與離中心的偏移。
fn tile_of(at: i32, tile: i32) -> (i32, i32) {
    let (half, odd) = (tile / 2, tile % 2);
    let m = (at + half + odd).div_euclid(tile) * tile;
    (m, at - m)
}

fn glass_tile(args: &Args) -> TileFn {
    let tw = arg(args, "tile-width", 25.0).clamp(5.0, 500.0) as i32;
    let th = arg(args, "tile-height", 25.0).clamp(5.0, 500.0) as i32;
    pixelwise(move |win, x, y| {
        let l = win.layer;
        let w = l.w as i32;
        let half = tw / 2;
        let right = (2 * (w % tw) + half).abs().min(tw - 2);
        let width = half + w + right;
        let (xm, xo) = tile_of(x - l.x, tw);
        let (ym, yo) = tile_of(y - l.y, th);
        let mut sx = xm + 2 * xo;
        if sx + half + 1 > width {
            sx = xm + xo;
        }
        let sy = ym + 2 * yo;
        win.raw(l.x + sx.clamp(0, w - 1), l.y + sy.clamp(0, l.h as i32 - 1))
    })
}

// ───────────── SLIC ─────────────

struct Cluster {
    center: [f32; 5],
    /// 搜尋窗左上角(邊長固定 2s + 1)。
    window: (i32, i32),
}

fn slic_image(win: &Win, size: i32, compactness: f32, iterations: u32) -> Vec<[f32; 4]> {
    let (w, h) = (win.layer.w as i32, win.layer.h as i32);
    let size = size.min(w.max(h)).max(1);
    let lab: Vec<[f32; 3]> = win.px.par_iter().map(|p| rgb_to_lab([p[0], p[1], p[2]])).collect();
    let count = |length: i32| length / size + i32::from(length % size != 0);
    let start = |length: i32| if length % size != 0 { (length % size) / 2 } else { size / 2 };
    let (nx, ny) = (count(w), count(h));
    let mut clusters: Vec<Cluster> = (0..ny)
        .flat_map(|y| (0..nx).map(move |x| (x, y)))
        .map(|(x, y)| {
            let (cx, cy) = (x * size + start(w), y * size + start(h));
            let p = lab[(cy.clamp(0, h - 1) * w + cx.clamp(0, w - 1)) as usize];
            Cluster { center: [p[0], p[1], p[2], cx as f32, cy as f32], window: (cx - size, cy - size) }
        })
        .collect();
    let side = size * 2 + 1;
    let iterations = if clusters.len() > 1 { iterations } else { 1 };
    let mut labels = vec![0u32; lab.len()];
    for _ in 0..iterations {
        // 邊長 `size` 的格子裡記下窗口蓋到它的群集(依編號順序,距離相同時取先到的)。
        let (bx, by) = (((w - 1) / size + 1) as usize, ((h - 1) / size + 1) as usize);
        let mut bins: Vec<Vec<u32>> = vec![Vec::new(); bx * by];
        for (i, c) in clusters.iter().enumerate() {
            let (x0, y0) = c.window;
            let range = |from: i32, length: i32| (from.max(0) / size)..=((from.saturating_add(side - 1)).min(length - 1).max(0) / size);
            for j in range(y0, h) {
                for k in range(x0, w) {
                    bins[j as usize * bx + k as usize].push(i as u32);
                }
            }
        }
        labels.par_chunks_mut(w as usize).enumerate().for_each(|(y, row)| {
            let y = y as i32;
            for (x, label) in row.iter_mut().enumerate() {
                let x = x as i32;
                let p = lab[(y * w + x) as usize];
                let mut best = (f32::MAX, 0u32);
                for &i in &bins[(y / size) as usize * bx + (x / size) as usize] {
                    let c = &clusters[i as usize];
                    let (x0, y0) = c.window;
                    if x < x0 || y < y0 || x >= x0.saturating_add(side) || y >= y0.saturating_add(side) {
                        continue;
                    }
                    let q = c.center;
                    let color = ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2) + (q[2] - p[2]).powi(2)).sqrt();
                    let space = ((q[3] - x as f32).powi(2) + (q[4] - y as f32).powi(2)).sqrt();
                    let distance = (color * color + compactness * compactness * (space / size as f32).powi(2)).sqrt();
                    if distance < best.0 {
                        best = (distance, i);
                    }
                }
                *label = best.1;
            }
        });
        let mut sums = vec![([0.0f32; 5], 0u64); clusters.len()];
        for (at, &label) in labels.iter().enumerate() {
            let (sum, n) = &mut sums[label as usize];
            let p = lab[at];
            for (s, v) in sum.iter_mut().zip([p[0], p[1], p[2], (at as i32 % w) as f32, (at as i32 / w) as f32]) {
                *s += v;
            }
            *n += 1;
        }
        for (c, (sum, n)) in clusters.iter_mut().zip(sums) {
            c.center = sum.map(|s| s / n as f32);
            c.window = (c.center[3] as i32 - size, c.center[4] as i32 - size);
        }
    }
    let colors: Vec<[f32; 3]> = clusters.iter().map(|c| lab_to_rgb([c.center[0], c.center[1], c.center[2]]).map(|v| v.max(0.0))).collect();
    labels
        .iter()
        .map(|&l| {
            let c = colors[l as usize];
            [c[0], c[1], c[2], 1.0]
        })
        .collect()
}

fn slic(args: &Args) -> TileFn {
    let size = arg(args, "cluster-size", 32.0).max(2.0) as i32;
    let compactness = arg(args, "compactness", 20.0).clamp(1.0, 40.0) as f32;
    let iterations = arg(args, "iterations", 1.0).clamp(1.0, 30.0) as u32;
    image(move |win| slic_image(win, size, compactness, iterations))
}

// ───────────── Waterpixels ─────────────

/// `gegl:image-gradient` 的強度(非線性值上的中央差,取三個通道最大),轉成分水嶺用的 `Y u8`。
fn gradient_of(rgb: &[[f32; 4]], w: usize, h: usize) -> Vec<f32> {
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let at = |x: usize, y: usize| rgb[y * w + x];
            let (l, r) = (at(x.saturating_sub(1), y), at((x + 1).min(w - 1), y));
            let (u, d) = (at(x, y.saturating_sub(1)), at(x, (y + 1).min(h - 1)));
            (0..3).map(|c| (l[c] - r[c]).hypot(u[c] - d[c])).fold(0.0, f32::max)
        })
        .collect()
}

/// `watershed-transform.c`:有標籤且鄰著空白的像素先入列,之後依梯度(低者先、同級先進先出)向八鄰擴散。
fn watershed(labels: &mut [u32], priority: &[u8], w: usize, h: usize) {
    const NONE: u32 = u32::MAX;
    let neighbours = move |at: usize| {
        let (x, y) = ((at % w) as isize, (at / w) as isize);
        [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)].into_iter().filter_map(move |(dx, dy)| {
            let (a, b) = (x + dx, y + dy);
            (a >= 0 && b >= 0 && a < w as isize && b < h as isize).then(|| b as usize * w + a as usize)
        })
    };
    let mut queues: Vec<VecDeque<usize>> = vec![VecDeque::new(); 256];
    let mut lowest = 256;
    for at in 0..labels.len() {
        if labels[at] != NONE && neighbours(at).any(|n| labels[n] == NONE) {
            let level = priority[at] as usize;
            queues[level].push_back(at);
            lowest = lowest.min(level);
        }
    }
    while lowest < 256 {
        let Some(at) = queues[lowest].pop_front() else {
            lowest += 1;
            continue;
        };
        let label = labels[at];
        for n in neighbours(at) {
            if labels[n] == NONE {
                labels[n] = label;
                let level = priority[n] as usize;
                queues[level].push_back(n);
                lowest = lowest.min(level);
            }
        }
    }
}

fn waterpixels_image(win: &Win, size: i32, smoothness: f64, regularization: i32, random: bool) -> Vec<[f32; 4]> {
    let (w, h) = (win.layer.w as usize, win.layer.h as usize);
    // 窗口是非線性值;模糊在線性預乘上做。
    let smoothed: Vec<[f32; 4]> = if smoothness > 0.0 {
        let linear: Vec<[f32; 4]> = win.px.par_iter().map(|p| premultiply([eotf(p[0]), eotf(p[1]), eotf(p[2]), p[3]])).collect();
        let k = gauss_kernel(smoothness);
        let get = |x: i32, y: i32| linear[y.clamp(0, h as i32 - 1) as usize * w + x.clamp(0, w as i32 - 1) as usize];
        const BAND: usize = 256;
        let bands: Vec<Vec<[f32; 4]>> = (0..h.div_ceil(BAND))
            .into_par_iter()
            .map(|b| blur_plane(&get, gimp_engine::Rect::new(0, (b * BAND) as i32, w as u32, BAND.min(h - b * BAND) as u32), &k, &k))
            .collect();
        bands
            .into_par_iter()
            .flatten_iter()
            .map(|p| {
                let q = unpremultiply(p);
                [oetf(q[0]), oetf(q[1]), oetf(q[2]), q[3]]
            })
            .collect()
    } else {
        win.px.to_vec()
    };
    let mut gradient = gradient_of(&smoothed, w, h);
    let size = size as usize;
    let (nx, ny) = (w.div_ceil(size), h.div_ceil(size));
    let mut labels = vec![u32::MAX; w * h];
    for cy in 0..ny {
        for cx in 0..nx {
            let (x0, y0) = (cx * size + size / 6, cy * size + size / 6);
            let (x1, y1) = ((x0 + size * 2 / 3).min(w), (y0 + size * 2 / 3).min(h));
            let mut best = (f32::MAX, 0, 0);
            for y in y0..y1 {
                for x in x0..x1 {
                    if gradient[y * w + x] < best.0 {
                        best = (gradient[y * w + x], x, y);
                    }
                }
            }
            labels[best.2 * w + best.1] = (cy * nx + cx) as u32;
        }
    }
    if regularization > 0 {
        for (i, g) in gradient.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            let center = |v: usize| (v / size * size + size / 2) as f64;
            let distance = (x as f64 - center(x)).hypot(y as f64 - center(y)) / size as f64;
            *g = (*g as f64 + regularization as f64 * 2.0 * distance / size as f64) as f32;
        }
    }
    let priority: Vec<u8> = gradient.iter().map(|g| (g.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
    watershed(&mut labels, &priority, w, h);
    let cells = nx * ny;
    let colors: Vec<[f32; 3]> = if random {
        let r = GeglRandom::new(0);
        (0..cells)
            .map(|i| {
                let (x, y) = ((i % nx * size + size / 2) as i32, (i / nx * size + size / 2) as i32);
                std::array::from_fn(|c| r.float(x + c as i32, y + c as i32, 0))
            })
            .collect()
    } else {
        let mut sums = vec![([0.0f32; 3], 0u64); cells];
        for (p, &l) in win.px.iter().zip(&labels) {
            let Some((sum, n)) = sums.get_mut(l as usize) else { continue };
            for c in 0..3 {
                sum[c] += p[c];
            }
            *n += 1;
        }
        sums.into_iter().map(|(sum, n)| sum.map(|s| s / n.max(1) as f32)).collect()
    };
    labels
        .iter()
        .map(|&l| {
            let c = colors.get(l as usize).copied().unwrap_or_default();
            [c[0], c[1], c[2], 1.0]
        })
        .collect()
}

fn waterpixels(args: &Args) -> TileFn {
    let size = arg(args, "size", 32.0).max(8.0) as i32;
    let smoothness = arg(args, "smoothness", 1.0).clamp(0.0, 100.0);
    let regularization = arg(args, "regularization", 0.0).clamp(0.0, 50.0) as i32;
    let random = arg(args, "fill", 0.0) as i64 == 1;
    image(move |win| waterpixels_image(win, size, smoothness, regularization, random))
}

fn op(name: &str, menu: &[&str], params: Vec<ParamSpec>, margin: fn(&Args) -> u32, space: fn(&Args) -> Space, build: fn(&Args) -> TileFn) -> NbhdProc {
    NbhdProc { info: info(name, menu, params), margin, space, build }
}

pub(super) fn procs() -> Vec<NbhdProc> {
    let linear: fn(&Args) -> Space = |_| Space::Linear;
    let encoded: fn(&Args) -> Space = |_| Space::NonLinear;
    vec![
        op("gimp:apply-canvas", &["Artistic", "Apply Canvas"], vec![int_param("direction", "Direction", 0, (0.0, 3.0)), int_param("depth", "Depth", 4, (1.0, 50.0))], |_| 0, encoded, apply_canvas),
        op("gimp:tile-glass", &["Artistic", "Glass Tile"], vec![int_param("tile-width", "Tile width", 25, (5.0, 500.0)), int_param("tile-height", "Tile height", 25, (5.0, 500.0))], whole, encoded, glass_tile),
        op(
            "gimp:slic",
            &["Artistic", "Simple Linear Iterative Clustering"],
            vec![int_param("cluster-size", "Regions size", 32, (2.0, 1024.0)), int_param("compactness", "Compactness", 20, (1.0, 40.0)), int_param("iterations", "Iterations", 1, (1.0, 30.0))],
            whole,
            linear,
            slic,
        ),
        op(
            "gimp:waterpixels",
            &["Artistic", "Waterpixels"],
            vec![
                int_param("size", "Superpixels size", 32, (8.0, 256.0)),
                float_param("smoothness", "Gradient smoothness", 1.0, (0.0, 100.0)),
                int_param("regularization", "Spatial regularization", 0, (0.0, 50.0)),
                int_param("fill", "Superpixels color", 0, (0.0, 1.0)),
            ],
            whole,
            encoded,
            waterpixels,
        ),
    ]
}
