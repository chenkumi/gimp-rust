//! Filters / Light and Shadow 的 Bloom、Supernova、Lens Flare。
//!
//! 移植自 GEGL(GPL-3.0-or-later):`operations/common/bloom.c`、`common-gpl3+/supernova.c`、`common-gpl3+/lens-flare.c`。
//! 未對齊:Supernova 的 GIMP 預設種子是隨機的,這裡預設 0(可自己改);Bloom 的高斯一律用精確的截斷 FIR。

use gimp_engine::extension::{Args, ParamSpec, ParamType};
use gimp_engine::{Rect, Value};

use super::more::{blur_plane, gauss_kernel};
use super::{arg, bool_param, float_param, info, int_param, pixelwise, premultiply, unpremultiply, Abyss, NbhdProc, TileFn, Win};
use crate::colorprocs::{oetf, Space};
use crate::gegl_random::GRand;

/// `bloom.c` 的節點圖:亮度(轉成非線性數值)→ levels → rgb-clip 得到遮罩,原圖乘遮罩後高斯模糊,再加回(或濾色)原圖。
fn bloom(args: &Args) -> TileFn {
    let (threshold, softness) = (arg(args, "threshold", 50.0) as f32, arg(args, "softness", 25.0) as f32);
    let strength = arg(args, "strength", 50.0) as f32 / 100.0;
    let screen = arg(args, "limit-exposure", 0.0) != 0.0;
    let k = gauss_kernel(arg(args, "radius", 10.0));
    let (low, high) = ((threshold - softness) / 100.0, (threshold + softness) / 100.0);
    let range = if high == low { 1e-8 } else { high - low };
    Box::new(move |win: &Win, out: Rect| {
        // 遮罩後的圖先算一次;模糊的每個取樣只查表。
        let r = (k.len() / 2) as i32;
        let (x0, y0, w, h) = (out.x - r, out.y - r, out.w as i32 + 2 * r, out.h as i32 + 2 * r);
        let masked: Vec<[f32; 4]> = (y0..y0 + h)
            .flat_map(|y| (x0..x0 + w).map(move |x| (x, y)))
            .map(|(x, y)| {
                let p = win.get(x, y, Abyss::Clamp);
                let v = oetf(0.222_488_4 * p[0] + 0.716_903_7 * p[1] + 0.060_607_91 * p[2]);
                let m = ((v - low) / range * strength).clamp(0.0, strength);
                premultiply([p[0] * m, p[1] * m, p[2] * m, p[3]])
            })
            .collect();
        let get = |x: i32, y: i32| masked[((y - y0) * w + (x - x0)) as usize];
        let glow = blur_plane(&get, out, &k, &k);
        let mut i = 0;
        let mut v = Vec::with_capacity(glow.len());
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                let p = win.raw(x, y);
                let g = glow[i];
                i += 1;
                v.push(if screen {
                    let a = premultiply(p);
                    unpremultiply(std::array::from_fn(|c| a[c] + g[c] - a[c] * g[c]))
                } else {
                    let g = unpremultiply(g);
                    [p[0] + g[0], p[1] + g[1], p[2] + g[2], p[3]]
                });
            }
        }
        v
    })
}

fn bloom_margin(a: &Args) -> u32 {
    (arg(a, "radius", 10.0) * 4.0).ceil() as u32
}

/// `supernova.c` 的 `gauss`:六個均勻亂數的平均。
fn gauss(rand: &mut GRand) -> f64 {
    (0..6).map(|_| rand.double()).sum::<f64>() / 6.0
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> [f64; 3] {
    let h6 = (h - h.floor()) * 6.0;
    let (i, f) = (h6.floor() as i32, h6 - h6.floor());
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

fn rgb_to_hsv([r, g, b]: [f64; 3]) -> [f64; 3] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if d == 0.0 {
        return [0.0, 0.0, max];
    }
    let h = if r == max { (g - b) / d } else if g == max { 2.0 + (b - r) / d } else { 4.0 + (r - g) / d } / 6.0;
    [if h < 0.0 { h + 1.0 } else { h }, d / max, max]
}

/// 顏色參數的非線性(R'G'B')值。
fn color_of(args: &Args, default: [f64; 3]) -> [f64; 3] {
    match args.get("color") {
        Some(Value::Color(c)) => [c.r as f64, c.g as f64, c.b as f64],
        _ => default,
    }
}

fn supernova(args: &Args) -> TileFn {
    let (cx, cy) = (arg(args, "center-x", 0.5), arg(args, "center-y", 0.5));
    let radius = arg(args, "radius", 20.0).max(1.0);
    let n = arg(args, "spokes-count", 100.0).clamp(1.0, 1024.0) as usize;
    let random_hue = arg(args, "random-hue", 0.0);
    let mut hsv = rgb_to_hsv(color_of(args, [0.0, 0.0, 1.0]));
    let mut rand = GRand::new_with_seed(arg(args, "seed", 0.0) as u32);
    let spokes: Vec<(f64, [f64; 3])> = (0..n)
        .map(|_| {
            let r = gauss(&mut rand);
            hsv[0] += random_hue / 360.0 * (-0.5 + rand.double());
            if hsv[0] < 0.0 {
                hsv[0] += 1.0;
            } else if hsv[0] >= 1.0 {
                hsv[0] -= 1.0;
            }
            (r, hsv_to_rgb(hsv[0], hsv[1], hsv[2]))
        })
        .collect();
    pixelwise(move |win, x, y| {
        let input = win.raw(x, y);
        let u = (x as f64 - cx * win.layer.w as f64) / radius;
        let v = (y as f64 - cy * win.layer.h as f64) / radius;
        let l = (u * u + v * v).sqrt();
        let mut t = (u.atan2(v) / std::f64::consts::TAU + 0.51) * n as f64;
        let mut i = t.floor() as usize;
        t -= i as f64;
        i %= n;
        let next = (i + 1) % n;
        let w1 = spokes[i].0 * (1.0 - t) + spokes[next].0 * t;
        let w1 = w1 * w1;
        let w = 1.0 / (l + 0.001) * 0.9;
        let nova = w.clamp(0.0, 1.0);
        let src_alpha = input[3] as f64;
        let alpha = src_alpha + (1.0 - src_alpha) * nova;
        let ratio = if alpha != 0.0 { nova / alpha } else { 0.0 };
        let c = (w1 * w).clamp(0.0, 1.0);
        let rgb: [f32; 3] = std::array::from_fn(|b| {
            let spoke = spokes[i].1[b] * (1.0 - t) + spokes[next].1[b] * t;
            let color = if w > 1.0 { (spoke * w).clamp(0.0, 1.0) } else { input[b] as f64 * (1.0 - ratio) + spoke * ratio };
            (color + c).clamp(0.0, 1.0) as f32
        });
        [rgb[0], rgb[1], rgb[2], alpha as f32]
    })
}

fn fixpix(pixel: &mut [f32; 4], percent: f32, color: [f32; 3]) {
    for c in 0..3 {
        pixel[c] += (1.0 - pixel[c]) * percent * color[c];
    }
}

/// `lens-flare.c` 的反光:(類型, 大小(影像寬的比例), 位置係數, 顏色)。
#[rustfmt::skip]
const REFLECTIONS: [(u8, f32, f64, [f32; 3]); 19] = [
    (1, 0.027, 0.6699, [0.0, 0.054902, 0.443137]), (1, 0.01, 0.2692, [0.352941, 0.709804, 0.556863]),
    (1, 0.005, -0.0112, [0.219608, 0.549020, 0.415686]), (2, 0.031, 0.6490, [0.035294, 0.113725, 0.074510]),
    (2, 0.015, 0.4696, [0.094118, 0.054902, 0.0]), (2, 0.037, 0.4087, [0.094118, 0.054902, 0.0]),
    (2, 0.022, -0.2003, [0.164706, 0.074510, 0.0]), (2, 0.025, -0.4103, [0.0, 0.035294, 0.066667]),
    (2, 0.058, -0.4503, [0.0, 0.015686, 0.039216]), (2, 0.017, -0.5112, [0.019608, 0.019608, 0.054902]),
    (2, 0.2, -1.496, [0.035294, 0.015686, 0.0]), (2, 0.5, -1.496, [0.035294, 0.015686, 0.0]),
    (3, 0.075, 0.4487, [0.133333, 0.074510, 0.0]), (3, 0.1, 1.0, [0.054902, 0.101961, 0.0]),
    (3, 0.039, -1.301, [0.039216, 0.098039, 0.050980]), (4, 0.19, 1.309, [0.035294, 0.0, 0.066667]),
    (4, 0.195, 1.309, [0.035294, 0.062745, 0.019608]), (4, 0.20, 1.309, [0.066667, 0.015686, 0.0]),
    (4, 0.038, -1.301, [0.066667, 0.015686, 0.0]),
];

fn lens_flare(args: &Args) -> TileFn {
    let (px, py) = (arg(args, "pos-x", 0.5), arg(args, "pos-y", 0.5));
    pixelwise(move |win, x, y| {
        let (w, h) = (win.layer.w as i32, win.layer.h as i32);
        let (cx, cy) = ((px * w as f64) as i32, (py * h as f64) as i32);
        let matt = w as f32;
        let (xh, yh) = (w / 2, h / 2);
        let (dx, dy) = (xh - cx, yh - cy);
        let mut pixel = win.raw(x, y);
        let hyp = ((x - cx) as f32).hypot((y - cy) as f32);
        for (size, color, square) in [(0.0375, [0.937255; 3], true), (0.078125, [0.960784; 3], true), (0.1796875, [1.0, 0.149020, 0.168627], true), (0.3359375, [0.270588, 0.231373, 0.250980], false)] {
            let size = matt * size;
            let mut p = (size - hyp) / size;
            if p > 0.0 {
                if square {
                    p *= p;
                }
                fixpix(&mut pixel, p, color);
            }
        }
        let halo = matt * 0.084375;
        let p = ((hyp - halo) / (halo * 0.07)).abs();
        if p < 1.0 {
            fixpix(&mut pixel, 1.0 - p, [0.313726, 0.058824, 0.015686]);
        }
        for (kind, size, at, color) in REFLECTIONS {
            let size = matt * size;
            let (rx, ry) = ((at * dx as f64 + xh as f64) as i32, (at * dy as f64 + yh as f64) as i32);
            let hyp = ((x - rx) as f32).hypot((y - ry) as f32);
            match kind {
                1 => {
                    let p = (size - hyp) / size;
                    if p > 0.0 {
                        fixpix(&mut pixel, p * p, color);
                    }
                }
                2 => {
                    let p = (size - hyp) / (size * 0.15);
                    if p > 0.0 {
                        fixpix(&mut pixel, p.min(1.0), color);
                    }
                }
                3 => {
                    let mut p = (size - hyp) / (size * 0.12);
                    if p > 0.0 {
                        if p > 1.0 {
                            p = 1.0 - p * 0.12;
                        }
                        fixpix(&mut pixel, p, color);
                    }
                }
                _ => {
                    let p = ((hyp - size) / (size * 0.04)).abs();
                    if p < 1.0 {
                        fixpix(&mut pixel, 1.0 - p, color);
                    }
                }
            }
        }
        pixel
    })
}

pub(super) fn procs() -> Vec<NbhdProc> {
    let blue = ParamSpec { name: "color".into(), label: "Color".into(), ty: ParamType::Color, default: Some(Value::Color(gimp_engine::Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 })), range: None };
    vec![
        NbhdProc {
            info: info(
                "gimp:bloom",
                &["Light and Shadow", "Bloom"],
                vec![
                    float_param("threshold", "Threshold", 50.0, (0.0, 100.0)),
                    float_param("softness", "Softness", 25.0, (0.0, 100.0)),
                    float_param("radius", "Radius", 10.0, (0.0, 1500.0)),
                    float_param("strength", "Strength", 50.0, (0.0, 100.0)),
                    bool_param("limit-exposure", "Limit exposure", false),
                ],
            ),
            margin: bloom_margin,
            space: |_| Space::Linear,
            build: bloom,
        },
        NbhdProc {
            info: info(
                "gimp:supernova",
                &["Light and Shadow", "Supernova"],
                vec![
                    float_param("center-x", "Center X", 0.5, (0.0, 1.0)),
                    float_param("center-y", "Center Y", 0.5, (0.0, 1.0)),
                    int_param("radius", "Radius", 20, (1.0, 1000.0)),
                    int_param("spokes-count", "Number of spokes", 100, (1.0, 1024.0)),
                    int_param("random-hue", "Random hue", 0, (0.0, 360.0)),
                    blue,
                    int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0)),
                ],
            ),
            margin: |_| 0,
            space: |_| Space::NonLinear,
            build: supernova,
        },
        NbhdProc {
            info: info("gimp:lens-flare", &["Light and Shadow", "Lens Flare"], vec![float_param("pos-x", "Center X", 0.5, (0.0, 1.0)), float_param("pos-y", "Center Y", 0.5, (0.0, 1.0))]),
            margin: |_| 0,
            space: |_| Space::NonLinear,
            build: lens_flare,
        },
    ]
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn run(f: &TileFn, px: impl Fn(i32, i32) -> [f32; 4]) -> Vec<[f32; 4]> {
        let rect = Rect::new(0, 0, 32, 32);
        let data = (0..32).flat_map(|y| (0..32).map(move |x| (x, y))).map(|(x, y)| px(x, y)).collect();
        f(&Win { layer: rect, rect, px: Arc::new(data) }, rect)
    }

    fn args(list: &[(&str, f64)]) -> Args {
        list.iter().map(|(k, v)| (k.to_string(), Value::Float(*v))).collect()
    }

    #[test]
    fn bloom_without_strength_is_the_identity_and_dark_pixels_never_glow() {
        let grey = run(&bloom(&args(&[("strength", 0.0)])), |_, _| [0.9, 0.9, 0.9, 1.0]);
        assert!(grey.iter().all(|p| *p == [0.9, 0.9, 0.9, 1.0]));
        let dark = run(&bloom(&args(&[])), |_, _| [0.01, 0.01, 0.01, 1.0]);
        assert!(dark.iter().all(|p| *p == [0.01, 0.01, 0.01, 1.0]), "below threshold - softness");
    }

    #[test]
    fn flare_and_supernova_brighten_their_centre_and_keep_opaque_alpha() {
        let black = |_: i32, _: i32| [0.0, 0.0, 0.0, 1.0];
        for f in [lens_flare(&args(&[])), supernova(&args(&[("radius", 4.0)]))] {
            let out = run(&f, black);
            let centre = out[16 * 32 + 16];
            assert!(centre[0] + centre[1] + centre[2] > 1.0, "{centre:?}");
            assert!(out.iter().all(|p| (p[3] - 1.0).abs() < 1e-6));
        }
    }
}
