//! Seamless Clone:把剪貼簿貼到圖層上,沿貼上圖的輪廓量「底圖 − 貼上圖」的色差,用均值座標內插到內部再加回去。
//!
//! 移植自 GEGL(GPL-3.0-or-later):`seamless-clone/sc-outline.c`(`gegl_sc_outline_find`、`walk_cw`)、
//! `sc-sample.c`(階層式取樣與權重,含第一個權重除以距離、其餘除以距離平方)、`sc-context.c`
//! (輪廓點直接取色差;輪廓要全部在底圖上);在 `R'G'B'A float` 計算,輪廓內一律不透明。
//! GIMP 端是 `app/tools/gimpseamlessclonetool.c`。
//!
//! 未對齊:GEGL 在輪廓內做 Delaunay 細分後線性內插;這裡用 8 px 方格(整格在內部才內插,其餘逐點計算)。
//! `max-refine-scale` 因此沒有作用,不提供。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gimp_engine::{EngineError, Point, Rect, Result};

use crate::clone::{perceptual, read, store};
use crate::selection::Selection;
use crate::state::{Layer, STORE_TILE};

const BASE_POINTS: usize = 16;
const CELL: i32 = 8;
/// 北起順時針的八個方向。
const STEPS: [(i32, i32); 8] = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)];

/// 一個要算權重的像素:輪廓點的索引與權重(已除以總和)。
type Weights = Vec<(u32, f32)>;

pub(crate) struct Context {
    w: i32,
    h: i32,
    inside: Vec<bool>,
    outline: Vec<(i32, i32)>,
    /// 像素索引 → 權重。
    samples: HashMap<usize, Weights>,
    /// 整格在內部的方格(左上角),內部用四角雙線性內插。
    cells: Vec<(i32, i32)>,
}

fn find_outline(w: i32, h: i32, opaque: impl Fn(i32, i32) -> bool) -> Result<Vec<(i32, i32)>> {
    let at = |p: (i32, i32)| p.0 >= 0 && p.1 >= 0 && p.0 < w && p.1 < h && opaque(p.0, p.1);
    let step = |p: (i32, i32), d: usize| (p.0 + STEPS[d].0, p.1 + STEPS[d].1);
    let first = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).find(|&p| at(p) && (0..8).any(|d| at(step(p, d))));
    let Some(first) = first else {
        return Err(EngineError::NotAllowed("the foreground does not contain opaque parts".into()));
    };
    // 回傳下一點與走過去的方向:從來向順時針找第一個不透明點。
    let walk = |p: (i32, i32), from: usize| {
        let mut d = (from + 5) % 8;
        while !at(step(p, d)) {
            d = (d + 1) % 8;
        }
        (step(p, d), d)
    };
    let mut outline = vec![first];
    let (mut next, mut dir) = walk(first, 2);
    while next != first && outline.len() <= (w * h) as usize * 4 {
        outline.push(next);
        (next, dir) = walk(next, dir);
    }
    if outline.len() < 3 {
        return Err(EngineError::NotAllowed("the foreground is too small to use".into()));
    }
    Ok(outline)
}

/// `gegl_sc_sample_list_compute` 與 `gegl_sc_compute_sample_list_weights`。
fn weights(outline: &[(i32, i32)], x: i32, y: i32) -> Weights {
    let n = outline.len();
    let (px, py) = (x as f64, y as f64);
    let point = |i: usize| (outline[i % n].0 as f64, outline[i % n].1 as f64);
    let arm = |i: usize| {
        let (qx, qy) = point(i);
        (px - qx, py - qy, (px - qx).hypot(py - qy))
    };
    let angle = |a: (f64, f64, f64), b: (f64, f64, f64)| ((a.0 * b.0 + a.1 * b.1) / (a.2 * b.2)).acos();

    let mut list: Vec<usize> = Vec::new();
    if n <= BASE_POINTS {
        list.extend(0..n);
    } else {
        // 遞迴改用堆疊;先推後半,取出的順序就和原始碼一樣。
        let mut stack: Vec<(usize, usize, i32)> = (0..BASE_POINTS).rev().map(|i| (i * n / BASE_POINTS, (i + 1) * n / BASE_POINTS, 0)).collect();
        while let Some((a, b, k)) = stack.pop() {
            let (one, two) = (arm(a), arm(b));
            let far = n as f64 / (BASE_POINTS as f64 * 2.5f64.powi(k));
            let enough = one.2 > far && two.2 > far && angle(one, two) < 0.75 * 0.8f64.powi(k);
            if enough || b - a <= 1 {
                list.push(a);
            } else {
                let mid = (a + b) / 2;
                stack.push((mid, b, k + 1));
                stack.push((a, mid, k + 1));
            }
        }
    }

    let m = list.len();
    let mut tangent = vec![0.0; m];
    let mut norm = vec![0.0; m];
    for i in 0..m {
        let (one, two) = (arm(list[i]), arm(list[(i + 1) % m]));
        norm[i] = one.2;
        if one.2 == 0.0 {
            return vec![((list[i] % n) as u32, 1.0)];
        }
        let a = angle(one, two);
        tangent[i] = (if a.is_nan() { 0.0 } else { a } / 2.0).tan().abs();
    }
    let weight: Vec<f64> = (0..m).map(|i| if i == 0 { (tangent[0] + tangent[m - 1]) / norm[0] } else { (tangent[i - 1] + tangent[i]) / (norm[i] * norm[i]) }).collect();
    let total: f64 = weight.iter().sum();
    list.iter().zip(weight).map(|(&i, w)| ((i % n) as u32, (w / total) as f32)).collect()
}

impl Context {
    fn new(w: i32, h: i32, pixels: &[[f32; 4]]) -> Result<Self> {
        let outline = find_outline(w, h, |x, y| pixels[(y * w + x) as usize][3] >= 0.5)?;
        // 從外圍(多墊一圈)淹水,淹不到的就是輪廓圍住的部分。
        let (bw, bh) = (w + 2, h + 2);
        let mut blocked = vec![false; (bw * bh) as usize];
        for &(x, y) in &outline {
            blocked[((y + 1) * bw + x + 1) as usize] = true;
        }
        let mut outside = vec![false; blocked.len()];
        let mut stack = vec![0usize];
        outside[0] = true;
        while let Some(i) = stack.pop() {
            let (x, y) = (i as i32 % bw, i as i32 / bw);
            for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                let j = (ny * bw + nx) as usize;
                if nx >= 0 && ny >= 0 && nx < bw && ny < bh && !outside[j] && !blocked[j] {
                    outside[j] = true;
                    stack.push(j);
                }
            }
        }
        let inside: Vec<bool> = (0..w * h).map(|i| !outside[((i / w + 1) * bw + i % w + 1) as usize]).collect();
        let mut edge = vec![false; inside.len()];
        for &(x, y) in &outline {
            edge[(y * w + x) as usize] = true;
        }
        let interior = |x: i32, y: i32| x < w && y < h && inside[(y * w + x) as usize] && !edge[(y * w + x) as usize];
        let mut wanted = vec![false; inside.len()];
        let mut cells = Vec::new();
        for cy in (0..h).step_by(CELL as usize) {
            for cx in (0..w).step_by(CELL as usize) {
                if (0..=CELL).all(|dy| (0..=CELL).all(|dx| interior(cx + dx, cy + dy))) {
                    cells.push((cx, cy));
                    for (dx, dy) in [(0, 0), (CELL, 0), (0, CELL), (CELL, CELL)] {
                        wanted[((cy + dy) * w + cx + dx) as usize] = true;
                    }
                }
            }
        }
        let mut covered = vec![false; inside.len()];
        for &(cx, cy) in &cells {
            for y in cy..cy + CELL {
                for x in cx..cx + CELL {
                    covered[(y * w + x) as usize] = true;
                }
            }
        }
        for i in 0..inside.len() {
            wanted[i] |= inside[i] && !edge[i] && !covered[i];
        }
        let todo: Vec<usize> = (0..wanted.len()).filter(|&i| wanted[i]).collect();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let samples = std::thread::scope(|s| {
            let jobs: Vec<_> = todo
                .chunks(todo.len().div_ceil(threads).max(1))
                .map(|chunk| {
                    let outline = &outline;
                    s.spawn(move || chunk.iter().map(|&i| (i, weights(outline, i as i32 % w, i as i32 / w))).collect::<Vec<_>>())
                })
                .collect();
            jobs.into_iter().flat_map(|j| j.join().expect("weights")).collect()
        });
        Ok(Self { w, h, inside, outline, samples, cells })
    }

    /// 每個內部像素的色差;`below(x, y)` 是輪廓點下面的底圖顏色(貼上圖座標),超出底圖回傳 `None`。
    /// 有輪廓點超出底圖時整個回傳 `None`(GEGL 不算任何像素)。
    fn differences(&self, pixels: &[[f32; 4]], below: impl Fn(i32, i32) -> Option<[f32; 4]>) -> Option<Vec<[f32; 3]>> {
        let w = self.w;
        let mut boundary = Vec::with_capacity(self.outline.len());
        for &(x, y) in &self.outline {
            let bg = below(x, y)?;
            let fg = pixels[(y * w + x) as usize];
            boundary.push([bg[0] - fg[0], bg[1] - fg[1], bg[2] - fg[2]]);
        }
        let mut diff = vec![[0.0f32; 3]; (w * self.h) as usize];
        for (&(x, y), d) in self.outline.iter().zip(&boundary) {
            diff[(y * w + x) as usize] = *d;
        }
        for (&i, list) in &self.samples {
            let mut sum = [0.0; 3];
            for &(k, weight) in list {
                for c in 0..3 {
                    sum[c] += boundary[k as usize][c] * weight;
                }
            }
            diff[i] = sum;
        }
        for &(cx, cy) in &self.cells {
            let corner = |dx: i32, dy: i32| diff[((cy + dy) * w + cx + dx) as usize];
            let [a, b, c, d] = [corner(0, 0), corner(CELL, 0), corner(0, CELL), corner(CELL, CELL)];
            for dy in 0..CELL {
                for dx in 0..CELL {
                    let (u, v) = (dx as f32 / CELL as f32, dy as f32 / CELL as f32);
                    diff[((cy + dy) * w + cx + dx) as usize] = std::array::from_fn(|k| (a[k] * (1.0 - u) + b[k] * u) * (1.0 - v) + (c[k] * (1.0 - u) + d[k] * u) * v);
                }
            }
        }
        Some(diff)
    }
}

/// 上一次貼上圖的輪廓與權重(依貼上圖層的世代);拖曳時只有色差要重算。
static CACHE: Mutex<Option<(u64, Arc<(Context, Vec<[f32; 4]>)>)>> = Mutex::new(None);

fn prepared(paste: &Layer) -> Result<Arc<(Context, Vec<[f32; 4]>)>> {
    let mut cache = CACHE.lock().unwrap();
    if let Some((key, data)) = cache.as_ref().filter(|(k, _)| *k == paste.generation) {
        debug_assert_eq!(*key, paste.generation);
        return Ok(data.clone());
    }
    let (w, h, bpp) = (paste.size.w as i32, paste.size.h as i32, paste.bpp);
    let pixels: Vec<[f32; 4]> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| {
            let mut px = [0; 16];
            read(paste, x, y, &mut px[..bpp]);
            perceptual(&px[..bpp], paste.raw)
        })
        .collect();
    let data = Arc::new((Context::new(w, h, &pixels)?, pixels));
    *cache = Some((paste.generation, data.clone()));
    Ok(data)
}

/// 把 `paste` 置中在文件座標 `center`,無縫貼到 `layer` 上(限圖層範圍與選取)。回傳改動的文件矩形。
pub(crate) fn apply(layer: &mut Layer, paste: &Layer, center: Point, selection: Option<&Selection>) -> Result<Rect> {
    let data = prepared(paste)?;
    let (context, pixels) = &*data;
    let (w, h, bpp, raw, off) = (context.w, context.h, layer.bpp, layer.raw, layer.offset);
    // 貼上圖左上角(圖層座標)。
    let (xoff, yoff) = (center.x - w / 2 - off.x, center.y - h / 2 - off.y);
    let size = layer.size;
    let nothing = Rect { x: off.x, y: off.y, w: 0, h: 0 };
    let Some(diff) = context.differences(pixels, |x, y| {
        let (lx, ly) = (x + xoff, y + yoff);
        (lx >= 0 && ly >= 0 && lx < size.w as i32 && ly < size.h as i32).then(|| {
            let mut px = [0; 16];
            read(layer, lx, ly, &mut px[..bpp]);
            perceptual(&px[..bpp], raw)
        })
    }) else {
        // 拖到一半超出圖層:什麼都不畫,拖回來就有。
        return Ok(nothing);
    };
    let left = xoff.max(0);
    let top = yoff.max(0);
    let right = (xoff + w).min(size.w as i32);
    let bottom = (yoff + h).min(size.h as i32);
    if right <= left || bottom <= top {
        return Ok(nothing);
    }
    let area = Rect { x: left, y: top, w: (right - left) as u32, h: (bottom - top) as u32 };
    for coord in Layer::coords_in(area) {
        let tr = Layer::tile_rect(coord);
        let tile = layer.tile_for_write(coord);
        for y in tr.y.max(top)..(tr.y + tr.h as i32).min(bottom) {
            for x in tr.x.max(left)..(tr.x + tr.w as i32).min(right) {
                let i = ((y - yoff) * w + x - xoff) as usize;
                let k = selection.map_or(1.0, |s| s.get(x + off.x, y + off.y) as f32 / 255.0);
                if !context.inside[i] || k <= 0.0 {
                    continue;
                }
                let at = ((y - tr.y) * STORE_TILE as i32 + (x - tr.x)) as usize * bpp;
                let mut new = [0.0, 0.0, 0.0, 1.0];
                for c in 0..3 {
                    new[c] = pixels[i][c] + diff[i][c];
                }
                if k < 1.0 {
                    let old = perceptual(&tile[at..at + bpp], raw);
                    let a = old[3] + (1.0 - old[3]) * k;
                    for c in 0..3 {
                        let (o, n) = (crate::fcomp::decode_ext(old[c]) * old[3], crate::fcomp::decode_ext(new[c]));
                        new[c] = crate::fcomp::encode_ext(if a > 0.0 { (o + (n - o) * k) / a } else { 0.0 });
                    }
                    new[3] = a;
                }
                store(new, raw, &mut tile[at..at + bpp]);
            }
        }
    }
    Ok(Rect { x: area.x + off.x, y: area.y + off.y, ..area })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_paste_takes_the_colour_around_it() {
        // 貼上圖全是 0.2,底圖全是 0.7:輪廓色差到處都是 0.5,內部(含內插格)也是。
        let pixels = vec![[0.2, 0.2, 0.2, 1.0]; 40 * 30];
        let context = Context::new(40, 30, &pixels).unwrap();
        assert_eq!(context.outline.len(), 2 * (40 + 30) - 4);
        assert!(!context.cells.is_empty());
        let diff = context.differences(&pixels, |_, _| Some([0.7, 0.7, 0.7, 1.0])).unwrap();
        assert!(diff.iter().all(|d| (d[0] - 0.5).abs() < 1e-4));
        assert!(context.differences(&pixels, |x, _| (x > 0).then_some([0.7; 4])).is_none());
    }

    #[test]
    fn transparent_paste_is_refused() {
        assert!(Context::new(8, 8, &[[0.0; 4]; 64]).is_err());
    }
}
