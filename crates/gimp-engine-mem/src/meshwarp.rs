//! 把四邊形網格的貼圖畫到圖層上(N 點變形的輸出)。
//!
//! 移植自 GEGL(GPL-3.0-or-later):`libs/npd/graphics.c`(`npd_texture_quadrilateral`、
//! `npd_texture_fill_triangle` 的整數掃描線)與 `operations/external/npd.c`(`npd_gegl_process_pixel`:
//! 清空後在線性光以非預乘 alpha 疊上)。
//! 未對齊:GEGL 用三次取樣且不做半像素校正;這裡以像素中心做雙線性,原地不動時影像不會變。

use gimp_engine::command::MeshQuad;
use gimp_engine::Rect;

use crate::clone::{perceptual, read, store};
use crate::selection::Selection;
use crate::state::{Layer, STORE_TILE};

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

/// 回傳改動的文件矩形(整個圖層)。
pub(crate) fn apply(layer: &mut Layer, quads: &[MeshQuad], selection: Option<&Selection>) -> Rect {
    let (w, h) = (layer.size.w as i64, layer.size.h as i64);
    let source = linear_pixels(layer);
    let at = |x: i64, y: i64| if x >= 0 && y >= 0 && x < w && y < h { source[(y * w + x) as usize] } else { [0.0; 4] };
    let mut out = vec![[0.0f32; 4]; source.len()];
    for quad in quads {
        for corners in [[0, 1, 2], [0, 2, 3]] {
            let point = |p: (f32, f32)| (p.0 as f64, p.1 as f64);
            let to = corners.map(|i| point(quad.to[i]));
            let Some(m) = affine(to, corners.map(|i| point(quad.from[i]))) else { continue };
            spans(to.map(|p| (p.0 as i64, p.1 as i64)), |y, first, last| {
                if y < 0 || y >= h {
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
                    let dst = &mut out[(y * w + x) as usize];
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
    }
    write_back(layer, &source, &out, selection)
}

/// 整個圖層的像素:線性光、非預乘。
pub(crate) fn linear_pixels(layer: &Layer) -> Vec<[f32; 4]> {
    let (w, h, bpp) = (layer.size.w as i64, layer.size.h as i64, layer.bpp);
    (0..w * h)
        .map(|i| {
            let mut px = [0; 16];
            read(layer, (i % w) as i32, (i / w) as i32, &mut px[..bpp]);
            let p = perceptual(&px[..bpp], layer.raw);
            [crate::fcomp::decode_ext(p[0]), crate::fcomp::decode_ext(p[1]), crate::fcomp::decode_ext(p[2]), p[3]]
        })
        .collect()
}

/// 把 `out`(同 [`linear_pixels`] 的格式)寫回圖層,依選取值和原本的 `source` 混合。回傳改動的文件矩形。
pub(crate) fn write_back(layer: &mut Layer, source: &[[f32; 4]], out: &[[f32; 4]], selection: Option<&Selection>) -> Rect {
    let (w, h, bpp, raw, off) = (layer.size.w as i64, layer.size.h as i64, layer.bpp, layer.raw, layer.offset);
    let area = Rect { x: 0, y: 0, w: w as u32, h: h as u32 };
    for coord in Layer::coords_in(area) {
        let tr = Layer::tile_rect(coord);
        let tile = layer.tile_for_write(coord);
        for y in tr.y.max(0)..(tr.y + tr.h as i32).min(h as i32) {
            for x in tr.x.max(0)..(tr.x + tr.w as i32).min(w as i32) {
                let k = selection.map_or(1.0, |s| s.get(x + off.x, y + off.y) as f32 / 255.0);
                if k <= 0.0 {
                    continue;
                }
                let i = (y as i64 * w + x as i64) as usize;
                let at = ((y - tr.y) * STORE_TILE as i32 + (x - tr.x)) as usize * bpp;
                let (mut new, old) = (out[i], source[i]);
                if k < 1.0 {
                    let a = old[3] + (new[3] - old[3]) * k;
                    for c in 0..3 {
                        let (o, n) = (old[c] * old[3], new[c] * new[3]);
                        new[c] = if a > 0.0 { (o + (n - o) * k) / a } else { 0.0 };
                    }
                    new[3] = a;
                }
                let encoded = [crate::fcomp::encode_ext(new[0]), crate::fcomp::encode_ext(new[1]), crate::fcomp::encode_ext(new[2]), new[3]];
                store(encoded, raw, &mut tile[at..at + bpp]);
            }
        }
    }
    Rect { x: off.x, y: off.y, ..area }
}
