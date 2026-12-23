//! Filters / Artistic 的 Oilify、Cartoon、Cubism。
//!
//! 移植自 GEGL(GPL-3.0-or-later):`operations/common-gpl3+/oilify.c`、`cartoon.c`、`cubism.c`;
//! 亂數整數範圍照 GLib `grand.c` 的 `g_rand_int_range`。
//! 未對齊:Oilify 沒有兩張 aux 圖(逐點調整半徑與指數);Cubism 的背景固定透明(GIMP 預設),種子預設 0(GEGL 是隨機);
//! Cartoon 的高斯一律用截斷 FIR。

use std::sync::OnceLock;

use gimp_engine::extension::Args;
use gimp_engine::Rect;
use rayon::prelude::*;

use super::more::{blur_plane, gauss_kernel};
use super::{arg, bool_param, float_param, info, int_param, pixelwise, unpremultiply, Abyss, NbhdProc, TileFn, Win};
use crate::colorprocs::{eotf, oetf, Space};
use crate::gegl_random::GRand;

/// babl 的線性 RGB → Y。
fn luminance(p: [f32; 4]) -> f32 {
    0.222_488_4 * p[0] + 0.716_903_7 * p[1] + 0.060_607_91 * p[2]
}

fn oilify(args: &Args) -> TileFn {
    let radius = arg(args, "mask-radius", 4.0).clamp(1.0, 100.0) as i32;
    let exponent = arg(args, "exponent", 8.0).clamp(1.0, 20.0) as i32;
    let levels = arg(args, "intensities", 128.0).clamp(8.0, 256.0) as usize;
    let intensity_mode = arg(args, "use-inten", 1.0) != 0.0;
    pixelwise(move |win, x, y| {
        let top = (levels - 1) as f32;
        let mut count = [[0u32; 4]; 256];
        let mut sum = [[0.0f32; 4]; 256];
        for i in -radius..=radius {
            for j in -radius..=radius {
                if i * i + j * j > radius * radius {
                    continue;
                }
                let p = win.get(x + i, y + j, Abyss::Clamp).map(|v| v.clamp(0.0, 1.0));
                if intensity_mode {
                    let bin = (luminance(p).clamp(0.0, 1.0) * top) as usize;
                    count[bin][0] += 1;
                    for c in 0..4 {
                        sum[bin][c] += p[c];
                    }
                } else {
                    for c in 0..4 {
                        count[(p[c] * top) as usize][c] += 1;
                    }
                }
            }
        }
        if intensity_mode {
            let most = count[..levels].iter().map(|c| c[0]).max().unwrap_or(0).max(1);
            let (mut color, mut div) = ([0.0f32; 4], 0.0f32);
            for bin in 0..levels {
                let n = count[bin][0];
                if n > 0 {
                    let weight = (n as f32 / most as f32).powi(exponent);
                    let mult = weight / n as f32;
                    div += weight;
                    for c in 0..4 {
                        color[c] += mult * sum[bin][c];
                    }
                }
            }
            color.map(|v| v / div)
        } else {
            std::array::from_fn(|c| {
                let most = count[..levels].iter().map(|b| b[c]).max().unwrap_or(0).max(1);
                let (mut total, mut div) = (0.0f32, 0.0f32);
                for (bin, n) in count[..levels].iter().enumerate() {
                    if n[c] > 0 {
                        let weight = (n[c] as f32 / most as f32).powi(exponent);
                        total += weight * bin as f32;
                        div += weight;
                    }
                }
                total / top / div
            })
        }
    })
}

/// 整個圖層的線性亮度(預乘)與 alpha;兩次模糊共用。
fn luma_plane(win: &Win) -> Vec<[f32; 4]> {
    win.px
        .par_iter()
        .map(|p| {
            let v = luminance([eotf(p[0]), eotf(p[1]), eotf(p[2]), p[3]]) * p[3];
            [v, v, v, p[3]]
        })
        .collect()
}

/// `plane` 高斯模糊後的非線性(Y')值;分成橫條平行算。
fn blurred_luma(plane: &[[f32; 4]], layer: Rect, mask_radius: f64) -> Vec<f32> {
    let radius = mask_radius.abs() + 1.0;
    let std = (-(radius * radius) / (2.0 * (1.0f64 / 255.0).ln())).sqrt();
    let k = gauss_kernel(std);
    let (w, h) = (layer.w as i32, layer.h as i32);
    let get = |x: i32, y: i32| plane[((y - layer.y).clamp(0, h - 1) * w + (x - layer.x).clamp(0, w - 1)) as usize];
    const STRIP: u32 = 128;
    (0..layer.h.div_ceil(STRIP))
        .into_par_iter()
        .flat_map_iter(|i| {
            let part = Rect::new(layer.x, layer.y + (i * STRIP) as i32, layer.w, STRIP.min(layer.h - i * STRIP));
            blur_plane(&get, part, &k, &k).into_iter().map(|p| oetf(unpremultiply(p)[0]))
        })
        .collect()
}

/// 直方圖找出讓 `pct-black` 比例的像素變黑的斜率。
fn ramp(fine: &[f32], coarse: &[f32], pct_black: f64) -> f64 {
    let mut hist = [0usize; 100];
    let mut count = 0;
    for (&a, &b) in fine.iter().zip(coarse) {
        if b != 0.0 {
            let diff = a as f64 / b as f64;
            if (0.0..1.0).contains(&diff) {
                hist[(diff * 100.0) as usize] += 1;
                count += 1;
            }
        }
    }
    if pct_black == 0.0 || count == 0 {
        return 1.0;
    }
    let mut sum = 0;
    for (i, n) in hist.iter().enumerate() {
        sum += n;
        if sum as f64 / count as f64 > pct_black {
            return 1.0 - i as f64 / 100.0;
        }
    }
    0.0
}

fn cartoon(args: &Args) -> TileFn {
    let mask_radius = arg(args, "mask-radius", 7.0);
    let pct_black = arg(args, "pct-black", 0.2);
    let done: OnceLock<(Vec<f32>, Vec<f32>, f64)> = OnceLock::new();
    Box::new(move |win: &Win, out: Rect| {
        let (fine, coarse, ramp) = done.get_or_init(|| {
            // 整層窗口:`win.px` 就是整個圖層。
            let plane = luma_plane(win);
            let (fine, coarse) = (blurred_luma(&plane, win.layer, 1.0), blurred_luma(&plane, win.layer, mask_radius));
            let ramp = ramp(&fine, &coarse, pct_black);
            (fine, coarse, ramp)
        });
        let w = win.layer.w as i32;
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                let at = ((y - win.layer.y) * w + x - win.layer.x) as usize;
                let (g1, g2) = (fine[at] as f64, coarse[at] as f64);
                let mut mult = 0.0;
                if g2 != 0.0 {
                    let diff = g1 / g2;
                    mult = if diff >= 1.0 {
                        1.0
                    } else if *ramp == 0.0 {
                        0.0
                    } else {
                        (ramp - ramp.min(1.0 - diff)) / ramp
                    };
                }
                let [r, g, b, a] = win.raw(x, y);
                // Y'CbCr(BT.601):只換掉 Y'。
                let cb = -0.168_736 * r - 0.331_264 * g + 0.5 * b;
                let cr = 0.5 * r - 0.418_688 * g - 0.081_312 * b;
                let luma = (g1 * mult).clamp(0.0, 1.0) as f32;
                v.push([luma + 1.402 * cr, luma - 0.344_136 * cb - 0.714_136 * cr, luma + 1.772 * cb, a].map(|c| c.clamp(0.0, 1.0)));
            }
        }
        v
    })
}

/// `g_rand_int_range(rand, 0, dist)`。
fn below(rand: &mut GRand, dist: u32) -> u32 {
    let mut leftover = (0x8000_0000u32 % dist) * 2;
    if leftover >= dist {
        leftover -= dist;
    }
    let max = 0xffff_ffff - leftover;
    loop {
        let r = rand.int();
        if r <= max {
            return r % dist;
        }
    }
}

fn between(rand: &mut GRand, begin: f64, end: f64) -> f64 {
    let r = rand.double();
    r * end - (r - 1.0) * begin
}

/// `convert_segment`:多邊形一邊在各掃描線上的最左、最右(超取樣座標)。
fn segment(from: (i32, i32), to: (i32, i32), offset: i32, min: &mut [i32], max: &mut [i32]) {
    let ((mut x1, mut y1), (mut x2, mut y2)) = (from, to);
    if y1 > y2 {
        std::mem::swap(&mut x1, &mut x2);
        std::mem::swap(&mut y1, &mut y2);
    }
    if y2 == y1 {
        return;
    }
    let step = (x2 - x1) as f64 / (y2 - y1) as f64;
    let mut x = x1 as f64 + 0.5 * step;
    for y in y1..y2 {
        let Some(at) = usize::try_from(y - offset).ok().filter(|&i| i < min.len()) else { continue };
        if x < min[at] as f64 {
            min[at] = x as i32;
        }
        if x > max[at] as f64 {
            max[at] = x as i32;
        }
        x += step;
    }
}

const SS: i32 = 4;

/// `fill_poly_color`:超取樣覆蓋率乘上沿第一邊的漸層,疊到 `dst`(w×h,非預乘)。
fn fill(points: &[(i32, i32); 4], color: [f32; 4], dst: &mut [[f32; 4]], w: i32, h: i32) {
    let (s, e) = (points[0], points[1]);
    let dist = (((e.0 - s.0) as f64).powi(2) + ((e.1 - s.1) as f64).powi(2)).sqrt();
    let (ood, unit) = if dist > 0.0 { (1.0 / dist, [(e.0 - s.0) as f64 / dist, (e.1 - s.1) as f64 / dist]) } else { (0.0, [0.0; 2]) };
    let min_x = points.iter().map(|p| p.0).min().unwrap_or(0);
    let max_x = points.iter().map(|p| p.0).max().unwrap_or(0);
    let min_y = points.iter().map(|p| p.1).min().unwrap_or(0);
    let max_y = points.iter().map(|p| p.1).max().unwrap_or(0);
    let (size_x, size_y) = (((max_x - min_x) * SS) as usize, ((max_y - min_y) * SS) as usize);
    let mut left = vec![max_x * SS; size_y];
    let mut right = vec![min_x * SS; size_y];
    for i in 0..4 {
        let (a, b) = (points[(i + 3) % 4], points[i]);
        segment((a.0 * SS, a.1 * SS), (b.0 * SS, b.1 * SS), min_y * SS, &mut left, &mut right);
    }
    let mut vals = vec![0u32; size_x];
    for i in 0..size_y {
        if i % SS as usize == 0 {
            vals.fill(0);
        }
        for j in left[i]..right[i] {
            if let Some(v) = usize::try_from(j - min_x * SS).ok().and_then(|x| vals.get_mut(x)) {
                *v += 1;
            }
        }
        if (i + 1) % SS as usize != 0 {
            continue;
        }
        let y = i as i32 / SS + min_y;
        if y < 0 || y >= h {
            continue;
        }
        let yy = i as f64 / SS as f64 + min_y as f64;
        for (column, cell) in vals.chunks(SS as usize).enumerate() {
            let x = column as i32 + min_x;
            let val = cell.iter().sum::<u32>() as f64 / (SS * SS) as f64;
            if x < 0 || x >= w || val <= 0.0 {
                continue;
            }
            let blend = if ood == 0.0 { 1.0 } else { ((unit[0] * (x as f64 - s.0 as f64) + unit[1] * (yy - s.1 as f64)) * ood).clamp(0.2, 1.0) };
            let alpha = (val * blend) as f32;
            let p = &mut dst[(y * w + x) as usize];
            *p = std::array::from_fn(|c| color[c] * alpha + p[c] * (1.0 - alpha));
        }
    }
}

fn cubism(args: &Args) -> TileFn {
    let tile = arg(args, "tile-size", 10.0).clamp(1.0, 256.0);
    let saturation = arg(args, "tile-saturation", 2.5).clamp(0.0, 10.0);
    let seed = arg(args, "seed", 0.0) as u32;
    let done: OnceLock<Vec<[f32; 4]>> = OnceLock::new();
    Box::new(move |win: &Win, out: Rect| {
        let (w, h) = (win.layer.w as i32, win.layer.h as i32);
        let all = done.get_or_init(|| {
            let mut dst = vec![[0.0f32; 4]; (w * h) as usize];
            let mut rand = GRand::new_with_seed(seed);
            let cols = ((w as f64 + tile - 1.0) / tile) as u32;
            let rows = ((h as f64 + tile - 1.0) / tile) as u32;
            let count = (rows + 1) * (cols + 1);
            let mut order: Vec<u32> = (0..count).collect();
            for _ in 0..count * 5 {
                let (a, b) = (below(&mut rand, count), below(&mut rand, count));
                order.swap(a as usize, b as usize);
            }
            for n in order {
                let (i, j) = (n / (cols + 1), n % (cols + 1));
                let x = j as f64 * tile + tile / 4.0 - between(&mut rand, 0.0, tile / 2.0);
                let y = i as f64 * tile + tile / 4.0 - between(&mut rand, 0.0, tile / 2.0);
                let width = (tile + between(&mut rand, -tile / 8.0, tile / 8.0)) * saturation;
                let height = (tile + between(&mut rand, -tile / 8.0, tile / 8.0)) * saturation;
                let theta = between(&mut rand, 0.0, std::f64::consts::TAU);
                let (sin, cos) = theta.sin_cos();
                // 頂點是整數:每一步都往 0 截斷。
                let points = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(sx, sy): (f64, f64)| {
                    let (ox, oy) = ((sx * width / 2.0) as i32 as f64, (sy * height / 2.0) as i32 as f64);
                    let (rx, ry) = ((cos * ox - sin * oy) as i32, (sin * ox + cos * oy) as i32);
                    ((rx as f64 + x) as i32, (ry as f64 + y) as i32)
                });
                let (ix, iy) = ((x.clamp(0.0, (w - 1) as f64)) as i32, (y.clamp(0.0, (h - 1) as f64)) as i32);
                fill(&points, win.raw(win.layer.x + ix, win.layer.y + iy), &mut dst, w, h);
            }
            dst
        });
        (out.y..out.y + out.h as i32)
            .flat_map(|y| (out.x..out.x + out.w as i32).map(move |x| ((y - win.layer.y) * w + x - win.layer.x) as usize))
            .map(|i| all[i])
            .collect()
    })
}

fn whole(_: &Args) -> u32 {
    1 << 20
}

pub(super) fn procs() -> Vec<NbhdProc> {
    vec![
        NbhdProc {
            info: info(
                "gimp:oilify",
                &["Artistic", "Oilify"],
                vec![
                    int_param("mask-radius", "Mask radius", 4, (1.0, 100.0)),
                    int_param("exponent", "Exponent", 8, (1.0, 20.0)),
                    int_param("intensities", "Number of intensities", 128, (8.0, 256.0)),
                    bool_param("use-inten", "Intensity mode", true),
                ],
            ),
            margin: |a| arg(a, "mask-radius", 4.0).clamp(1.0, 100.0) as u32,
            space: |_| Space::Linear,
            build: oilify,
        },
        NbhdProc {
            info: info("gimp:cartoon", &["Artistic", "Cartoon"], vec![float_param("mask-radius", "Mask radius", 7.0, (0.0, 50.0)), float_param("pct-black", "Percent black", 0.2, (0.0, 1.0))]),
            margin: whole,
            space: |_| Space::NonLinear,
            build: cartoon,
        },
        NbhdProc {
            info: info(
                "gimp:cubism",
                &["Artistic", "Cubism"],
                vec![
                    float_param("tile-size", "Tile size", 10.0, (0.0, 256.0)),
                    float_param("tile-saturation", "Tile saturation", 2.5, (0.0, 10.0)),
                    int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0)),
                ],
            ),
            margin: whole,
            space: |_| Space::Linear,
            build: cubism,
        },
    ]
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn flat_colour_survives_oilify_and_cartoon_and_cubism_paints_over_transparency() {
        let rect = Rect::new(0, 0, 40, 40);
        let win = Win { layer: rect, rect, px: Arc::new(vec![[0.5, 0.25, 0.75, 1.0]; 1600]) };
        for f in [oilify(&Args::new()), oilify(&Args::from([("use-inten".to_string(), gimp_engine::Value::Bool(false))])), cartoon(&Args::new())] {
            let p = f(&win, rect)[820];
            assert!((0..4).all(|c| (p[c] - [0.5, 0.25, 0.75, 1.0][c]).abs() < 0.02), "{p:?}");
        }
        let cubes = cubism(&Args::new())(&win, rect);
        assert!(cubes.iter().filter(|p| p[3] > 0.0).count() > 1200);
    }
}
