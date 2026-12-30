//! Kaleidoscope、Lens Distortion、Selective Gaussian Blur、Wind。
//!
//! 移植自 GEGL:`operations/common/mirrors.c`(GIMP 的 *Distorts / Kaleidoscope*)、
//! `common-gpl3+/lens-distortion.c`、`common-gpl3+/gaussian-blur-selective.c`、`common-gpl3+/wind.c`
//!(GPL-3.0-or-later)。
//! 未對齊:Kaleidoscope 沒有 Expand 與「不裁到輸入大小」(圖層大小不變);Lens Distortion 沒有背景色(超出的部分透明);
//! Selective Gaussian 沒有第二張輸入圖(以自己當比較依據,同 GIMP 沒指定 aux 時)。

use std::sync::OnceLock;

use gimp_engine::extension::{Args, ParamSpec, ParamType};
use gimp_engine::{Rect, Value};

use super::more::{sample, Sampler};
use super::{arg, bool_param, float_param, info, int_param, pixelwise, premultiply, unpremultiply, Abyss, NbhdProc, TileFn, Win};
use crate::colorprocs::{convert, Space};
use crate::gegl_random::GeglRandom;

/// `calc_undistorted_coords`:點折回第一個扇形。
fn fold(wx: f64, wy: f64, angle1: f64, angle2: f64, segments: f64, center: (f64, f64), offset: (f64, f64)) -> (f64, f64) {
    let (dx, dy) = (wx - center.0, wy - center.1);
    let r = (dx * dx + dy * dy).sqrt();
    if r == 0.0 {
        // GEGL 這時不寫輸出,座標停在 0。
        return (0.0, 0.0);
    }
    let width = std::f64::consts::PI / segments;
    let mut angle = dy.atan2(dx) - angle1 - angle2;
    if angle < 0.0 {
        angle = std::f64::consts::TAU - angle.abs() % std::f64::consts::TAU;
    }
    let turns = (angle / width).ceil() - 1.0;
    angle -= turns * width;
    if turns as i64 % 2 == 1 {
        angle = width - angle;
    }
    angle += angle1;
    (r * angle.cos() + offset.0, r * angle.sin() + offset.1)
}

fn mirrors(args: &Args) -> TileFn {
    let (mirror, result) = (arg(args, "m-angle", 0.0).to_radians(), arg(args, "r-angle", 0.0).to_radians());
    let segments = arg(args, "n-segs", 6.0).clamp(2.0, 24.0).floor();
    let (cx, cy) = (arg(args, "c-x", 0.5), arg(args, "c-y", 0.5));
    let (ox, oy) = (arg(args, "o-x", 0.0), arg(args, "o-y", 0.0));
    let (tx, ty) = (arg(args, "trim-x", 0.0), arg(args, "trim-y", 0.0));
    let scale = arg(args, "input-scale", 100.0).max(0.1) / 100.0;
    let warp = arg(args, "warp", 1.0) != 0.0;
    pixelwise(move |win, x, y| {
        let (w, h) = (win.layer.w as i32, win.layer.h as i32);
        // `get_effective_area`:整數矩形的 `x += xt`、`width = width - xt` 各自截斷(256 − 12.8 是 243,不是 256 − 12)。
        let (xt, yt) = (tx * w as f64, ty * h as f64);
        let (bx, by) = (xt as i32, yt as i32);
        let (bw, bh) = ((w as f64 - xt) as i32, (h as f64 - yt) as i32);
        let (bx, by, bw, bh) = (bx as f64, by as f64, bw as f64, bh as f64);
        let offset = (ox * (bw - bx) + bx, oy * (bh - by) + by);
        let (px, py) = fold(x as f64 + 0.01, y as f64 - 0.01, mirror, result, segments, (cx * w as f64, cy * h as f64), (offset.0 * scale, offset.1 * scale));
        let mut px = bx + (px - bx) / scale;
        let mut py = by + (py - by) / scale;
        if warp {
            let (dx, dy) = (px - bx, py - by);
            let (over_x, over_y) = ((dx / bw).ceil(), (dy / bh).ceil());
            if px <= bx {
                px = if (over_x % 2.0).abs() < 1.0 { bx - dx % bw } else { bx + bw + dx % bw };
            }
            if py <= by {
                py = if (over_y % 2.0).abs() < 1.0 { by + dy % bh } else { by + bh - dy % bh };
            }
            if px >= bx + bw {
                px = if (over_x % 2.0).abs() < 1.0 { bx + bw - dx % bw } else { bx + dx % bw };
            }
            if py >= by + bh {
                py = if (over_y % 2.0).abs() < 1.0 { by + bh - dy % bh } else { by + dy % bh };
            }
        } else {
            if px < 0.0 {
                px = 0.0;
            }
            if py < 0.0 {
                py = 0.0;
            }
            if px >= w as f64 {
                px = w as f64 - 1.0;
            }
            if py >= h as f64 {
                py = h as f64 - 1.0;
            }
        }
        sample(win, px, py, Sampler::Linear, Abyss::None)
    })
}

/// Catmull-Rom 的四個權重。
fn catmull(d: f64) -> [f64; 4] {
    [((-0.5 * d + 1.0) * d - 0.5) * d, (1.5 * d - 2.5) * d * d + 1.0, ((-1.5 * d + 2.0) * d + 0.5) * d, (0.5 * d - 0.5) * d * d]
}

fn lens_distortion(args: &Args) -> TileFn {
    let (main, edge, zoom) = (arg(args, "main", 0.0), arg(args, "edge", 0.0), arg(args, "zoom", 0.0));
    let (shift_x, shift_y, brighten) = (arg(args, "x-shift", 0.0), arg(args, "y-shift", 0.0), arg(args, "brighten", 0.0));
    // 圖層以外取樣到的顏色;GEGL 的預設是 "none"(透明)。
    let background = match args.get("bg-color") {
        Some(Value::Color(c)) => {
            let rgb = convert([c.r, c.g, c.b], Space::NonLinear, Space::Linear);
            premultiply([rgb[0], rgb[1], rgb[2], c.a])
        }
        _ => [0.0; 4],
    };
    pixelwise(move |win, x, y| {
        let (w, h) = (win.layer.w as f64, win.layer.h as f64);
        let norm = 4.0 / (w * w + h * h);
        let (cx, cy) = (w * (100.0 + shift_x) / 200.0, h * (100.0 + shift_y) / 200.0);
        let (ox, oy) = (x as f64 - cx, y as f64 - cy);
        let r2 = (ox * ox + oy * oy) * norm;
        let mag = r2 * main / 200.0 + r2 * r2 * edge / 200.0;
        let mult = 2f64.powf(-zoom / 100.0) * (1.0 + mag);
        let (sx, sy) = (cx + mult * ox, cy + mult * oy);
        // 輸入是 scRGB,亮度調整用近似的 gamma。
        let bright = (1.0 + mag * (-brighten / 10.0)).max(0.0).powf(2.4);
        let (ix, iy) = (sx.floor(), sy.floor());
        let (wx, wy) = (catmull(sx - ix), catmull(sy - iy));
        let mut sum = [0.0f64; 4];
        for (j, ky) in wy.iter().enumerate() {
            let y = iy as i64 - 1 + j as i64;
            for (i, kx) in wx.iter().enumerate() {
                let x = ix as i64 - 1 + i as i64;
                let p = if x < 0 || y < 0 || x >= win.layer.w as i64 || y >= win.layer.h as i64 { background } else { premultiply(win.raw(x as i32, y as i32)) };
                for c in 0..4 {
                    sum[c] += p[c] as f64 * kx * ky;
                }
            }
        }
        unpremultiply(std::array::from_fn(|c| (sum[c] * if c == 3 { 1.0 } else { bright }).clamp(0.0, 1.0) as f32))
    })
}

fn selective_gaussian(args: &Args) -> TileFn {
    let radius = arg(args, "blur-radius", 5.0).max(1.0);
    let delta = arg(args, "max-delta", 0.2) as f32;
    let r = radius as i32;
    let weights: Vec<f32> = (-r..=r).flat_map(|y| (-r..=r).map(move |x| (-0.5 * (x * x + y * y) as f64 / radius).exp() as f32)).collect();
    Box::new(move |win: &Win, out: Rect| {
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                let center = win.raw(x, y);
                let (mut sum, mut count) = ([0.0f32; 3], [0.0f32; 3]);
                let mut at = 0;
                for dy in -r..=r {
                    for dx in -r..=r {
                        let p = win.get(x + dx, y + dy, Abyss::Clamp);
                        let weight = weights[at] * p[3];
                        at += 1;
                        for b in 0..3 {
                            if (center[b] - p[b]).abs() <= delta {
                                sum[b] += weight * p[b];
                                count[b] += weight;
                            }
                        }
                    }
                }
                let rgb: [f32; 3] = std::array::from_fn(|b| if count[b] != 0.0 { sum[b] / count[b] } else { center[b] });
                v.push([rgb[0], rgb[1], rgb[2], center[3]]);
            }
        }
        v
    })
}

/// `threshold_exceeded`;`edge`:0 兩邊、1 前緣、2 後緣。
fn exceeds(a: [f32; 4], b: [f32; 4], edge: u8, threshold: u32) -> bool {
    let sum: f32 = (0..4)
        .map(|c| {
            let d = b[c] - a[c];
            match edge {
                0 => d.abs(),
                1 => -d,
                _ => d,
            }
        })
        .sum();
    (sum / 4.0) as f64 > threshold as f64 / 200.0
}

/// `render_wind_row`:`row` 已依風向排好;`at(j)` 是第 j 個像素取亂數用的座標。
/// GEGL 在出血迴圈裡的 `int_range(0, 1) != 0` 恆為假,所以不會提早中斷。
fn wind_row(row: &mut [[f32; 4]], rand: &GeglRandom, x: i32, y: i32, edge: u8, threshold: u32, strength: u32) {
    let len = row.len();
    if len <= 3 {
        return;
    }
    let end = len - 3;
    for j in 0..end {
        if !exceeds(row[j], row[j + 3], edge, threshold) {
            continue;
        }
        let x = x + j as i32;
        let start = j + 3;
        let (mut blend, target) = (row[j], row[start]);
        let longest = if !rand.int(x, y, 0).is_multiple_of(3) { strength } else { 4 * strength };
        let length = 1 + (longest as f32 * rand.float(x, y, 1)) as usize;
        let mut amount: [f32; 4] = std::array::from_fn(|c| target[c] - blend[c]);
        let mut denominator = 2.0 / (length * length + length) as f64;
        let mut n = length;
        for i in start..(start + length).min(end) {
            for c in 0..4 {
                blend[c] = (blend[c] as f64 + amount[c] as f64 * n as f64 * denominator).clamp(0.0, 1.0) as f32;
                row[i][c] = (blend[c] * 2.0 + row[i][c]) / 3.0;
            }
            if exceeds(row[i], row[i + 3], 0, threshold) {
                amount = std::array::from_fn(|c| row[i + 3][c] - blend[c]);
                denominator = 2.0 / (n * n + n) as f64;
            }
            n -= 1;
        }
    }
}

/// `render_blast_row`;回傳是否要跳過下面幾列。
fn blast_row(row: &mut [[f32; 4]], rand: &GeglRandom, mut x: i32, y: i32, edge: u8, threshold: u32, strength: u32) -> bool {
    let mut skip = false;
    let end = row.len().saturating_sub(1);
    let mut j = 0;
    while j < end {
        if exceeds(row[j], row[j + 1], edge, threshold) {
            let weight = rand.int(x, y, 0) % 10;
            let factor = if weight > 5 { 2 } else if weight > 3 { 3 } else { 4 };
            let value = rand.int(x, y, 1) % factor;
            // `case 3 … case 0` 逐層往下累加。
            let length = strength as usize * (value as usize + 1);
            let stop = (j + length).min(end);
            let from = row[j];
            row[j..stop].fill(from);
            j = stop.max(j + 1) - 1;
            skip |= rand.int(x, y, 2) % 10 > 7;
        }
        x += 1;
        j += 1;
    }
    skip
}

fn wind(args: &Args) -> TileFn {
    let blast = arg(args, "style", 0.0) as i64 == 1;
    let direction = arg(args, "direction", 0.0) as i64;
    let edge = arg(args, "edge", 1.0) as u8;
    let threshold = arg(args, "threshold", 10.0) as u32;
    let strength = arg(args, "strength", 10.0).max(1.0) as u32;
    let rand = GeglRandom::new(arg(args, "seed", 0.0) as u32);
    let vertical = direction >= 2;
    let reverse = direction == 0 || direction == 2;
    // 一列的結果與整列(以及被跳過的列)有關,整層算一次後各分塊取用。
    let done: OnceLock<Vec<[f32; 4]>> = OnceLock::new();
    Box::new(move |win: &Win, out: Rect| {
        let all = done.get_or_init(|| {
            let (w, h) = (win.layer.w as usize, win.layer.h as usize);
            let (rows, len) = if vertical { (w, h) } else { (h, w) };
            let index = |row: usize, i: usize| if vertical { i * w + row } else { row * w + i };
            let mut all: Vec<[f32; 4]> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| win.raw(win.layer.x + x as i32, win.layer.y + y as i32)).collect();
            let mut y = 0;
            while y < rows {
                let mut row: Vec<[f32; 4]> = (0..len).map(|i| all[index(y, i)]).collect();
                if reverse {
                    row.reverse();
                }
                // GEGL 傳給亂數的座標:橫向是(第幾個, 列),直向是(欄 + 第幾個, 欄)。
                let x = if vertical { y as i32 } else { 0 };
                let skip = if blast {
                    blast_row(&mut row, &rand, x, y as i32, edge, threshold, strength)
                } else {
                    wind_row(&mut row, &rand, x, y as i32, edge, threshold, strength);
                    false
                };
                if reverse {
                    row.reverse();
                }
                for (i, p) in row.into_iter().enumerate() {
                    all[index(y, i)] = p;
                }
                if skip {
                    y += (rand.int(x, y as i32, 4) % 2 + 1) as usize;
                }
                y += 1;
            }
            all
        });
        let w = win.layer.w as i32;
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
                "gimp:kaleidoscope",
                &["Distorts", "Kaleidoscope"],
                vec![
                    float_param("m-angle", "Mirror rotation", 0.0, (0.0, 180.0)),
                    float_param("r-angle", "Result rotation", 0.0, (0.0, 360.0)),
                    int_param("n-segs", "Mirrors", 6, (2.0, 24.0)),
                    float_param("c-x", "Offset X", 0.5, (0.0, 1.0)),
                    float_param("c-y", "Offset Y", 0.5, (0.0, 1.0)),
                    float_param("o-x", "Center X", 0.0, (-1.0, 1.0)),
                    float_param("o-y", "Center Y", 0.0, (-1.0, 1.0)),
                    float_param("trim-x", "Trim X", 0.0, (0.0, 0.5)),
                    float_param("trim-y", "Trim Y", 0.0, (0.0, 0.5)),
                    float_param("input-scale", "Zoom", 100.0, (0.1, 100.0)),
                    bool_param("warp", "Wrap input", true),
                ],
            ),
            margin: whole,
            space: |_| Space::Linear,
            build: mirrors,
        },
        NbhdProc {
            info: info(
                "gimp:lens-distortion",
                &["Distorts", "Lens Distortion"],
                vec![
                    float_param("main", "Main", 0.0, (-100.0, 100.0)),
                    float_param("edge", "Edge", 0.0, (-100.0, 100.0)),
                    float_param("zoom", "Zoom", 0.0, (-100.0, 100.0)),
                    float_param("x-shift", "Shift X", 0.0, (-100.0, 100.0)),
                    float_param("y-shift", "Shift Y", 0.0, (-100.0, 100.0)),
                    float_param("brighten", "Brighten", 0.0, (-100.0, 100.0)),
                    ParamSpec { name: "bg-color".into(), label: "Background color".into(), ty: ParamType::Color, default: Some(Value::Color(gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 })), range: None },
                ],
            ),
            margin: whole,
            space: |_| Space::Linear,
            build: lens_distortion,
        },
        NbhdProc {
            info: info(
                "gimp:wind",
                &["Distorts", "Wind"],
                vec![
                    int_param("style", "Style", 0, (0.0, 1.0)),
                    int_param("direction", "Direction", 0, (0.0, 3.0)),
                    int_param("edge", "Edge affected", 1, (0.0, 2.0)),
                    int_param("threshold", "Threshold", 10, (0.0, 50.0)),
                    int_param("strength", "Strength", 10, (1.0, 100.0)),
                    int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0)),
                ],
            ),
            margin: whole,
            space: |_| Space::Linear,
            build: wind,
        },
        NbhdProc {
            info: info("gimp:gaussian-blur-selective", &["Blur", "Selective Gaussian Blur"], vec![float_param("blur-radius", "Blur radius", 5.0, (1.0, 100.0)), float_param("max-delta", "Max. delta", 0.2, (0.0, 1.0))]),
            margin: |a| arg(a, "blur-radius", 5.0).max(1.0) as u32,
            space: |_| Space::NonLinear,
            build: selective_gaussian,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untouched_lens_and_flat_colour_are_unchanged() {
        let rect = Rect::new(0, 0, 8, 8);
        let px = |x: i32, y: i32| [x as f32 / 8.0, y as f32 / 8.0, 0.5, 1.0];
        let data: Vec<_> = (0..8).flat_map(|y| (0..8).map(move |x| (x, y))).map(|(x, y)| px(x, y)).collect();
        let win = Win { layer: rect, rect, px: std::sync::Arc::new(data.clone()) };
        let lens = lens_distortion(&Args::new())(&win, rect);
        assert!(lens.iter().zip(&data).all(|(a, b)| (0..4).all(|c| (a[c] - b[c]).abs() < 1e-6)));
        // A selective blur with a zero delta only averages identical values.
        let args = Args::from([("max-delta".to_string(), gimp_engine::Value::Float(0.0))]);
        let blurred = selective_gaussian(&args)(&win, rect);
        assert!(blurred.iter().zip(&data).all(|(a, b)| (0..4).all(|c| (a[c] - b[c]).abs() < 1e-6)));
    }

    #[test]
    fn wind_bleeds_away_from_a_leading_edge_only() {
        // 左邊亮、右邊暗:前緣(`p1 − p2 > 0`),風向右時亮色往右拖。
        let px = |x: usize| if x < 8 { [1.0, 1.0, 1.0, 1.0] } else { [0.0, 0.0, 0.0, 1.0] };
        let mut row: Vec<[f32; 4]> = (0..32).map(px).collect();
        wind_row(&mut row, &GeglRandom::new(0), 0, 0, 1, 10, 10);
        assert!((0..8).all(|x| row[x] == px(x)) && row[8][0] > 0.0, "{:?}", &row[8..12]);
        let mut row: Vec<[f32; 4]> = (0..32).map(px).collect();
        wind_row(&mut row, &GeglRandom::new(0), 0, 0, 2, 10, 10);
        assert!((0..32).all(|x| row[x] == px(x)), "a trailing edge is not there");
    }

    #[test]
    fn folding_repeats_the_first_wedge_mirrored() {
        // Four mirrors: 45° wedges. A point at 60° reads the one at 30°.
        let at = |deg: f64| (10.0 * deg.to_radians().cos(), 10.0 * deg.to_radians().sin());
        let (x, y) = at(60.0);
        let q = fold(x, y, 0.0, 0.0, 4.0, (0.0, 0.0), (0.0, 0.0));
        let want = at(30.0);
        assert!((q.0 - want.0).abs() < 1e-9 && (q.1 - want.1).abs() < 1e-9, "{q:?}");
    }
}
