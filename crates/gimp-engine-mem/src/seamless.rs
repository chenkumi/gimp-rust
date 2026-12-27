//! Seamless Clone:把剪貼簿貼到圖層上,沿貼上圖的輪廓量「底圖 − 貼上圖」的色差,用均值座標內插到內部再加回去。
//!
//! 移植自 GEGL(GPL-3.0-or-later):`seamless-clone/sc-outline.c`(`gegl_sc_outline_find`、`walk_cw`)、
//! `sc-sample.c`(階層式取樣與權重,含第一個權重除以距離、其餘除以距離平方)、`sc-context.c`
//! (輪廓點直接取色差;輪廓要全部在底圖上);在 `R'G'B'A float` 計算,輪廓內一律不透明。
//! GIMP 端是 `app/tools/gimpseamlessclonetool.c`。
//!
//! 內部的網格同 `gegl_sc_make_fine_mesh`:輪廓的受限 Delaunay 三角化加 Ruppert 細分(最小角 30°,最多加
//! `max-refine-scale × 輪廓點數` 個頂點),頂點算均值座標、三角形內線性內插。三角化用 `spade`(GEGL 用 poly2tri-c,
//! 插入頂點的順序不同,網格不逐點相同)。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gimp_engine::{EngineError, Point, Rect, Result};
use spade::{AngleLimit, ConstrainedDelaunayTriangulation, Point2, RefinementParameters, Triangulation};

use crate::clone::{perceptual, read, store};
use crate::selection::Selection;
use crate::state::{Layer, STORE_TILE};

const BASE_POINTS: usize = 16;
/// 北起順時針的八個方向。
const STEPS: [(i32, i32); 8] = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)];

/// 一個要算權重的像素:輪廓點的索引與權重(已除以總和)。
type Weights = Vec<(u32, f32)>;

pub(crate) struct Context {
    w: i32,
    h: i32,
    inside: Vec<bool>,
    outline: Vec<(i32, i32)>,
    /// 網格頂點的權重。
    vertices: Vec<Weights>,
    /// 輪廓內(不含輪廓)的像素:所在三角形的三個頂點與重心座標。
    pixels: Vec<(usize, [u32; 3], [f32; 3])>,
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
fn weights(outline: &[(i32, i32)], px: f64, py: f64) -> Weights {
    let n = outline.len();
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
    fn new(w: i32, h: i32, pixels: &[[f32; 4]], refine: u32) -> Result<Self> {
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
        let (positions, faces) = mesh(&outline, refine)?;
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let vertices = std::thread::scope(|s| {
            let jobs: Vec<_> = positions
                .chunks(positions.len().div_ceil(threads).max(1))
                .map(|chunk| {
                    let outline = &outline;
                    s.spawn(move || chunk.iter().map(|p| weights(outline, p.0, p.1)).collect::<Vec<_>>())
                })
                .collect();
            jobs.into_iter().flat_map(|j| j.join().expect("weights")).collect()
        });
        let mut wanted: Vec<bool> = inside.iter().zip(&edge).map(|(&i, &e)| i && !e).collect();
        let mut located = Vec::new();
        for face in faces {
            let [a, b, c] = face.map(|i| positions[i as usize]);
            let area = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
            if area == 0.0 {
                continue;
            }
            let (x0, x1) = (a.0.min(b.0).min(c.0).ceil().max(0.0) as i32, a.0.max(b.0).max(c.0).floor().min((w - 1) as f64) as i32);
            let (y0, y1) = (a.1.min(b.1).min(c.1).ceil().max(0.0) as i32, a.1.max(b.1).max(c.1).floor().min((h - 1) as f64) as i32);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let i = (y * w + x) as usize;
                    if !wanted[i] {
                        continue;
                    }
                    let (px, py) = (x as f64, y as f64);
                    let u = ((b.0 - px) * (c.1 - py) - (b.1 - py) * (c.0 - px)) / area;
                    let v = ((c.0 - px) * (a.1 - py) - (c.1 - py) * (a.0 - px)) / area;
                    if u >= -1e-9 && v >= -1e-9 && u + v <= 1.0 + 1e-9 {
                        wanted[i] = false;
                        located.push((i, face, [u as f32, v as f32, (1.0 - u - v) as f32]));
                    }
                }
            }
        }
        // 網格沒蓋到的像素(輪廓自我接觸時約束邊會缺)直接用自己的權重。
        let mut vertices: Vec<Weights> = vertices;
        for i in (0..wanted.len()).filter(|&i| wanted[i]) {
            let k = vertices.len() as u32;
            vertices.push(weights(&outline, (i as i32 % w) as f64, (i as i32 / w) as f64));
            located.push((i, [k; 3], [1.0, 0.0, 0.0]));
        }
        Ok(Self { w, h, inside, outline, vertices, pixels: located })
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
        let values: Vec<[f32; 3]> = self
            .vertices
            .iter()
            .map(|list| {
                let mut sum = [0.0; 3];
                for &(k, weight) in list {
                    for c in 0..3 {
                        sum[c] += boundary[k as usize][c] * weight;
                    }
                }
                sum
            })
            .collect();
        for &(i, face, bary) in &self.pixels {
            diff[i] = std::array::from_fn(|c| (0..3).map(|k| values[face[k] as usize][c] * bary[k]).sum());
        }
        Some(diff)
    }
}

/// 輪廓的受限 Delaunay 三角化與細分:回傳頂點位置與三角形。
fn mesh(outline: &[(i32, i32)], refine: u32) -> Result<(Vec<(f64, f64)>, Vec<[u32; 3]>)> {
    let failed = |_| EngineError::NotAllowed("the outline cannot be triangulated".into());
    let mut cdt = ConstrainedDelaunayTriangulation::<Point2<f64>>::new();
    let handles = outline.iter().map(|&(x, y)| cdt.insert(Point2::new(x as f64, y as f64))).collect::<std::result::Result<Vec<_>, _>>().map_err(failed)?;
    for (i, &from) in handles.iter().enumerate() {
        let to = handles[(i + 1) % handles.len()];
        // 斜向的像素鏈可能交叉:交叉的那條不加約束。
        if from != to && cdt.can_add_constraint(from, to) {
            cdt.add_constraint(from, to);
        }
    }
    cdt.refine(
        RefinementParameters::<f64>::new()
            .exclude_outer_faces(true)
            .with_angle_limit(AngleLimit::from_deg(30.0))
            .with_max_additional_vertices(refine as usize * outline.len()),
    );
    let positions = cdt.vertices().map(|v| (v.position().x, v.position().y)).collect();
    let faces = cdt.inner_faces().map(|f| f.vertices().map(|v| v.fix().index() as u32)).collect();
    Ok((positions, faces))
}

/// 上一次貼上圖的輪廓、網格與權重(依貼上圖層的世代與細分程度);拖曳時只有色差要重算。
static CACHE: Mutex<Option<((u64, u32), Arc<(Context, Vec<[f32; 4]>)>)>> = Mutex::new(None);

fn prepared(paste: &Layer, refine: u32) -> Result<Arc<(Context, Vec<[f32; 4]>)>> {
    let mut cache = CACHE.lock().unwrap();
    if let Some((_, data)) = cache.as_ref().filter(|(k, _)| *k == (paste.generation, refine)) {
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
    let data = Arc::new((Context::new(w, h, &pixels, refine)?, pixels));
    *cache = Some(((paste.generation, refine), data.clone()));
    Ok(data)
}

/// 把 `paste` 置中在文件座標 `center`,無縫貼到 `layer` 上(限圖層範圍與選取)。回傳改動的文件矩形。
pub(crate) fn apply(layer: &mut Layer, paste: &Layer, center: Point, refine: u32, selection: Option<&Selection>) -> Result<Rect> {
    let data = prepared(paste, refine)?;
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
        let context = Context::new(40, 30, &pixels, 5).unwrap();
        assert_eq!(context.outline.len(), 2 * (40 + 30) - 4);
        // 每個內部像素都有三角形;細分讓頂點比輪廓多,關掉細分就沒有多的頂點。
        assert_eq!(context.pixels.len(), 38 * 28);
        assert!(context.vertices.len() > context.outline.len());
        assert_eq!(Context::new(40, 30, &pixels, 0).unwrap().vertices.len(), context.outline.len());
        let diff = context.differences(&pixels, |_, _| Some([0.7, 0.7, 0.7, 1.0])).unwrap();
        assert!(diff.iter().all(|d| (d[0] - 0.5).abs() < 1e-4));
        assert!(context.differences(&pixels, |x, _| (x > 0).then_some([0.7; 4])).is_none());
    }

    #[test]
    fn transparent_paste_is_refused() {
        assert!(Context::new(8, 8, &[[0.0; 4]; 64], 5).is_err());
    }
}
