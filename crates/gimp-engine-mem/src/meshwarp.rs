//! 把四邊形網格的貼圖畫到圖層上(N 點變形的輸出)。
//!
//! 移植自 GEGL(GPL-3.0-or-later):`libs/npd/graphics.c`(`npd_texture_quadrilateral`、
//! `npd_texture_fill_triangle` 的整數掃描線)與 `operations/external/npd.c`(`npd_gegl_process_pixel`:
//! 清空後在線性光以非預乘 alpha 疊上)。
//! 未對齊:GEGL 用三次取樣且不做半像素校正;這裡以像素中心做雙線性,原地不動時影像不會變。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gimp_engine::command::MeshQuad;
use gimp_engine::{Rect, TileCoord};
use rayon::prelude::*;

use crate::clone::{perceptual, read, store};
use crate::selection::Selection;
use crate::state::{Layer, TileData, STORE_TILE};

type Point = (f64, f64);

/// `to` 三角形到 `from` 三角形的仿射。
fn affine(to: [Point; 3], from: [Point; 3]) -> Option<[f64; 6]> {
    let [(x0, y0), (x1, y1), (x2, y2)] = to;
    let det = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
    if det.abs() < 1e-9 {
        return None;
    }
    let solve = |v: [f64; 3]| {
        let a = ((v[1] - v[0]) * (y2 - y0) - (v[2] - v[0]) * (y1 - y0)) / det;
        let b = ((x1 - x0) * (v[2] - v[0]) - (x2 - x0) * (v[1] - v[0])) / det;
        (a, b, v[0] - a * x0 - b * y0)
    };
    let (a, b, c) = solve([from[0].0, from[1].0, from[2].0]);
    let (d, e, f) = solve([from[0].1, from[1].1, from[2].1]);
    Some([a, b, c, d, e, f])
}

/// 每條掃描線的 `(y, 起點, 終點)`(含終點)。
fn spans(p: [(i64, i64); 3], mut line: impl FnMut(i64, i64, i64)) {
    let mut v = p;
    v.sort_by_key(|p| p.1);
    let [(xa, ya), (xb, yb), (xc, yc)] = v;
    let (dxab, dyab, dxbc, dybc, dxac, dyac) = (xb - xa, yb - ya, xc - xb, yc - yb, xc - xa, yc - ya);
    let (mut k, mut l);
    let (dx3, dy3, dx4, dy4);
    if dyab != 0 {
        let left_long = dxab as f64 / dyab as f64 > dxac as f64 / dyac as f64;
        let (dx1, dy1, dx2, dy2);
        if left_long {
            (dx1, dy1, dx2, dy2) = (dxac, dyac, dxab, dyab);
            (dx3, dy3, dx4, dy4) = (dxac, dyac, dxbc, dybc);
        } else {
            (dx1, dy1, dx2, dy2) = (dxab, dyab, dxac, dyac);
            (dx3, dy3, dx4, dy4) = (dxbc, dybc, dxac, dyac);
        }
        (k, l) = (xa * dy1, xa * dy2);
        for y in ya..yb {
            line(y, k / dy1, l / dy2 - 1);
            k += dx1;
            l += dx2;
        }
        if left_long {
            l = xb * dy4;
        } else {
            k = xb * dy3;
        }
    } else if dxab > 0 {
        (dx3, dy3, dx4, dy4) = (dxac, dyac, dxbc, dybc);
        (k, l) = (xa * dy3, xb * dy4);
    } else {
        (dx3, dy3, dx4, dy4) = (dxbc, dybc, dxac, dyac);
        (k, l) = (xb * dy3, xa * dy4);
    }
    for y in yb..yc {
        line(y, k / dy3, l / dy4 - 1);
        k += dx3;
        l += dx4;
    }
}

/// 草稿用的取樣間距:夠大的圖層才用一半解析度,小圖層全解析度本來就快。
pub(crate) fn draft_step(layer: &Layer, draft: bool) -> i64 {
    if draft && u64::from(layer.size.w) * u64::from(layer.size.h) >= 1_000_000 { 2 } else { 1 }
}

/// 回傳改動的文件矩形(整個圖層)。`step` 見 [`linear_pixels`]。
pub(crate) fn apply(layer: &mut Layer, quads: &[MeshQuad], selection: Option<&Selection>, step: i64) -> Rect {
    let (w, h) = sampled_size(layer, step);
    let source = source_pixels(layer, step);
    let at = |x: i64, y: i64| if x >= 0 && y >= 0 && x < w && y < h { source[(y * w + x) as usize] } else { [0.0; 4] };
    let mut out = vec![[0.0f32; 4]; source.len()];
    let triangles: Vec<_> = quads
        .iter()
        .flat_map(|quad| [[0, 1, 2], [0, 2, 3]].map(|corners| (quad, corners)))
        .filter_map(|(quad, corners)| {
            let point = |p: (f32, f32)| (p.0 as f64 / step as f64, p.1 as f64 / step as f64);
            let to = corners.map(|i| point(quad.to[i]));
            let m = affine(to, corners.map(|i| point(quad.from[i])))?;
            Some((to.map(|p| (p.0 as i64, p.1 as i64)), m))
        })
        .collect();
    // 依水平帶平行;帶內照三角形的順序疊,結果和逐一畫完全相同。
    const BAND: i64 = 32;
    out.par_chunks_mut((w * BAND).max(1) as usize).enumerate().for_each(|(band, rows)| {
        let (top, bottom) = (band as i64 * BAND, ((band as i64 + 1) * BAND).min(h));
        for &(to, m) in &triangles {
            if to.iter().all(|p| p.1 < top) || to.iter().all(|p| p.1 >= bottom) {
                continue;
            }
            spans(to, |y, first, last| {
                if y < top || y >= bottom {
                    return;
                }
                for x in first.max(0)..=last.min(w - 1) {
                    let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                    let (u, v) = (m[0] * cx + m[1] * cy + m[2] - 0.5, m[3] * cx + m[4] * cy + m[5] - 0.5);
                    // 原地的格子要得到一模一樣的像素,尾數誤差先收掉。
                    let snap = |v: f64| if (v - v.round()).abs() < 1e-6 { v.round() } else { v };
                    let (u, v) = (snap(u), snap(v));
                    let (x0, y0) = (u.floor() as i64, v.floor() as i64);
                    let (fx, fy) = ((u - x0 as f64) as f32, (v - y0 as f64) as f32);
                    let [a, b, c, d] = [at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1)];
                    let s: [f32; 4] = std::array::from_fn(|k| (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy);
                    let dst = &mut rows[((y - top) * w + x) as usize];
                    let alpha = s[3] + dst[3] * (1.0 - s[3]);
                    if alpha > 0.0 {
                        for k in 0..3 {
                            dst[k] = (s[k] * s[3] + dst[k] * dst[3] * (1.0 - s[3])) / alpha;
                        }
                    }
                    dst[3] = alpha;
                }
            });
        }
    });
    write_back(layer, &source, &out, selection, step)
}

/// `step` × `step` 個像素併成一個時的寬高。
pub(crate) fn sampled_size(layer: &Layer, step: i64) -> (i64, i64) {
    ((layer.size.w as i64 + step - 1) / step, (layer.size.h as i64 + step - 1) / step)
}

/// 草稿解碼結果的快取。拖曳中來源不變(交易每次退回起點),分塊是同一批 `Arc`;快取握著它們,指標不會被重用。
struct Decoded {
    step: i64,
    size: (u32, u32),
    raw: bool,
    tiles: HashMap<TileCoord, TileData>,
    pixels: Arc<Vec<[f32; 4]>>,
}

static DECODED: Mutex<Option<Decoded>> = Mutex::new(None);

/// [`linear_pixels`],草稿(`step` > 1)時重用上一次的結果。全解析度不快取:放開時只算一次,不值得佔記憶體。
pub(crate) fn source_pixels(layer: &Layer, step: i64) -> Arc<Vec<[f32; 4]>> {
    if step == 1 {
        return Arc::new(linear_pixels(layer, step));
    }
    let mut cache = DECODED.lock().unwrap();
    let size = (layer.size.w, layer.size.h);
    if let Some(c) = cache.as_ref().filter(|c| {
        (c.step, c.size, c.raw) == (step, size, layer.raw)
            && c.tiles.len() == layer.tiles.len()
            && layer.tiles.iter().all(|(k, t)| c.tiles.get(k).is_some_and(|old| Arc::ptr_eq(old, t)))
    }) {
        return c.pixels.clone();
    }
    let pixels = Arc::new(linear_pixels(layer, step));
    *cache = Some(Decoded { step, size, raw: layer.raw, tiles: layer.tiles.clone(), pixels: pixels.clone() });
    pixels
}

/// 整個圖層的像素:線性光、非預乘。`step` > 1 時每格是該區塊的平均(草稿預覽),大小見 [`sampled_size`]。
pub(crate) fn linear_pixels(layer: &Layer, step: i64) -> Vec<[f32; 4]> {
    let (full_w, full_h, bpp) = (layer.size.w as i64, layer.size.h as i64, layer.bpp);
    let (w, h) = sampled_size(layer, step);
    // 8 位元的轉換查表:次方運算逐像素算是這裡的主要耗時。
    let table: Vec<f32> = (0..=255u8).map(|v| crate::fcomp::decode_ext(perceptual(&[v; 4], layer.raw)[0])).collect();
    let one = |x: i64, y: i64| -> [f32; 4] {
        let mut px = [0; 16];
        read(layer, x as i32, y as i32, &mut px[..bpp]);
        if bpp == 4 {
            return [table[px[0] as usize], table[px[1] as usize], table[px[2] as usize], px[3] as f32 / 255.0];
        }
        let p = perceptual(&px[..bpp], layer.raw);
        [crate::fcomp::decode_ext(p[0]), crate::fcomp::decode_ext(p[1]), crate::fcomp::decode_ext(p[2]), p[3]]
    };
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w * step, i / w * step);
            if step == 1 {
                return one(x, y);
            }
            // 顏色依 alpha 加權。
            let (mut sum, mut count) = ([0.0f32; 4], 0.0);
            for sy in y..(y + step).min(full_h) {
                for sx in x..(x + step).min(full_w) {
                    let p = one(sx, sy);
                    for c in 0..3 {
                        sum[c] += p[c] * p[3];
                    }
                    sum[3] += p[3];
                    count += 1.0;
                }
            }
            if sum[3] > 0.0 {
                for c in 0..3 {
                    sum[c] /= sum[3];
                }
            }
            sum[3] /= count;
            sum
        })
        .collect()
}

/// 把 `out`(同 [`linear_pixels`] 的格式與 `step`)寫回圖層,依選取值和原本的 `source` 混合。和 `source` 相同的
/// 像素不動(圖層裡本來就是它;草稿時整個區塊保留原解析度)。回傳實際改動的範圍(文件矩形;沒有改動時是空的)。
pub(crate) fn write_back(layer: &mut Layer, source: &[[f32; 4]], out: &[[f32; 4]], selection: Option<&Selection>, step: i64) -> Rect {
    let (w, h, bpp, raw, off) = (layer.size.w as i64, layer.size.h as i64, layer.bpp, layer.raw, layer.offset);
    let sampled = sampled_size(layer, step).0;
    let coords: Vec<_> = Layer::coords_in(Rect { x: 0, y: 0, w: w as u32, h: h as u32 }).into_iter().collect();
    // 每個分塊在自己的副本上平行改好,再依序放回去;沒改到的分塊不複製。
    let encoded: Vec<_> = coords
        .par_iter()
        .map(|&coord| {
            let tr = Layer::tile_rect(coord);
            let mut copy: Option<Vec<u8>> = None;
            let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            let mut put = |at: usize, x: i32, y: i32, bytes: &[u8; 16]| {
                let tile = copy.get_or_insert_with(|| layer.tiles.get(&coord).map_or_else(|| vec![0; (STORE_TILE * STORE_TILE) as usize * bpp], |t| t.to_vec()));
                tile[at..at + bpp].copy_from_slice(&bytes[..bpp]);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            };
            // 草稿的相鄰像素是同一個值,編碼結果留著重用。
            let mut last = (usize::MAX, [0u8; 16]);
            for y in tr.y.max(0)..(tr.y + tr.h as i32).min(h as i32) {
                for x in tr.x.max(0)..(tr.x + tr.w as i32).min(w as i32) {
                    let i = (y as i64 / step * sampled + x as i64 / step) as usize;
                    let (mut new, old) = (out[i], source[i]);
                    if new == old {
                        continue;
                    }
                    let k = selection.map_or(1.0, |s| s.get(x + off.x, y + off.y) as f32 / 255.0);
                    if k <= 0.0 {
                        continue;
                    }
                    let at = ((y - tr.y) * STORE_TILE as i32 + (x - tr.x)) as usize * bpp;
                    if k >= 1.0 && last.0 == i {
                        put(at, x, y, &last.1);
                        continue;
                    }
                    if k < 1.0 {
                        let a = old[3] + (new[3] - old[3]) * k;
                        for c in 0..3 {
                            let (o, n) = (old[c] * old[3], new[c] * new[3]);
                            new[c] = if a > 0.0 { (o + (n - o) * k) / a } else { 0.0 };
                        }
                        new[3] = a;
                    }
                    let mut bytes = [0u8; 16];
                    store([crate::fcomp::encode_ext(new[0]), crate::fcomp::encode_ext(new[1]), crate::fcomp::encode_ext(new[2]), new[3]], raw, &mut bytes[..bpp]);
                    if k >= 1.0 {
                        last = (i, bytes);
                    }
                    put(at, x, y, &bytes);
                }
            }
            (coord, copy, [x0, y0, x1, y1])
        })
        .collect();
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for (coord, copy, [a, b, c, d]) in encoded {
        if let Some(copy) = copy {
            layer.tile_for_write(coord).copy_from_slice(&copy);
            (x0, y0, x1, y1) = (x0.min(a), y0.min(b), x1.max(c), y1.max(d));
        }
    }
    if x0 > x1 {
        return Rect { x: off.x, y: off.y, w: 0, h: 0 };
    }
    Rect { x: x0 + off.x, y: y0 + off.y, w: (x1 - x0) as u32, h: (y1 - y0) as u32 }
}
