//! Kaleidoscope、Lens Distortion、Selective Gaussian Blur。
//!
//! 移植自 GEGL:`operations/common/mirrors.c`(GIMP 的 *Distorts / Kaleidoscope*)、
//! `common-gpl3+/lens-distortion.c`、`common-gpl3+/gaussian-blur-selective.c`(GPL-3.0-or-later)。
//! 未對齊:Kaleidoscope 沒有 Expand 與「不裁到輸入大小」(圖層大小不變);Lens Distortion 沒有背景色(超出的部分透明);
//! Selective Gaussian 沒有第二張輸入圖(以自己當比較依據,同 GIMP 沒指定 aux 時)。

use gimp_engine::extension::Args;
use gimp_engine::Rect;

use super::more::{sample, Sampler};
use super::{arg, bool_param, float_param, info, int_param, pixelwise, premultiply, unpremultiply, Abyss, NbhdProc, TileFn, Win};
use crate::colorprocs::Space;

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
        // `get_effective_area`(整數矩形,修剪量截斷)。
        let (bx, by) = ((tx * w as f64) as i32, (ty * h as f64) as i32);
        let (bw, bh) = (w - bx, h - by);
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
                if x < 0 || y < 0 || x >= win.layer.w as i64 || y >= win.layer.h as i64 {
                    continue;
                }
                let p = premultiply(win.raw(x as i32, y as i32));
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
                ],
            ),
            margin: whole,
            space: |_| Space::Linear,
            build: lens_distortion,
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
    fn folding_repeats_the_first_wedge_mirrored() {
        // Four mirrors: 45° wedges. A point at 60° reads the one at 30°.
        let at = |deg: f64| (10.0 * deg.to_radians().cos(), 10.0 * deg.to_radians().sin());
        let (x, y) = at(60.0);
        let q = fold(x, y, 0.0, 0.0, 4.0, (0.0, 0.0), (0.0, 0.0));
        let want = at(30.0);
        assert!((q.0 - want.0).abs() < 1e-9 && (q.1 - want.1).abs() < 1e-9, "{q:?}");
    }
}
