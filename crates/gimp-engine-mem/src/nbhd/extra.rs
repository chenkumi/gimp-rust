//! 第三批:Checkerboard、Shift、Antialias、Symmetric Nearest Neighbor、Semi-Flatten。
//!
//! 移植自 GEGL `operations/common/checkerboard.c`、`snn-mean.c`(LGPL-3.0-or-later)、`common-gpl3+/shift.c`、
//! `antialias.c`(GPL-3.0-or-later)與 GIMP `app/operations/gimpoperationsemiflatten.c`(GPL-3.0-or-later)。
//!
//! 未對齊:Checkerboard 沒有輸出格式選項;Shift 的種子固定預設 0(GIMP 隨機給);Snn 沒有 mip 層級。

use super::*;
use crate::gegl_random::GeglRandom;

fn color_of(args: &Args, name: &str, default: [f32; 4]) -> [f32; 4] {
    match args.get(name) {
        Some(Value::Color(c)) => [c.r, c.g, c.b, c.a],
        _ => default,
    }
}

fn per_pixel(out: Rect, f: impl Fn(i32, i32) -> [f32; 4]) -> Vec<[f32; 4]> {
    (out.y..out.y + out.h as i32).flat_map(|y| (out.x..out.x + out.w as i32).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect()
}

fn checkerboard(a: &Args) -> TileFn {
    let (w, h) = ((arg(a, "x", 16.0) as i32).max(1), (arg(a, "y", 16.0) as i32).max(1));
    let (ox, oy) = (arg(a, "x-offset", 0.0) as i32, arg(a, "y-offset", 0.0) as i32);
    let colors = [color_of(a, "color1", [0.0, 0.0, 0.0, 1.0]), color_of(a, "color2", [1.0; 4])];
    Box::new(move |_, out| per_pixel(out, |x, y| colors[((x - ox).div_euclid(w) + (y - oy).div_euclid(h)).rem_euclid(2) as usize]))
}

/// 每一列(或行)整條位移 `[-shift, shift]` 的亂數距離。
fn shift(a: &Args) -> TileFn {
    let amount = arg(a, "shift", 5.0).clamp(0.0, 200.0) as u32;
    let vertical = arg(a, "direction", 0.0) as i64 == 1;
    let rand = GeglRandom::new(arg(a, "seed", 0.0) as u32);
    Box::new(move |win, out| {
        per_pixel(out, |x, y| {
            let d = (rand.int(if vertical { x } else { y }, 0, 0) % (2 * amount + 1)) as i32 - amount as i32;
            if vertical { win.get(x, y + d, Abyss::Clamp) } else { win.get(x + d, y, Abyss::Clamp) }
        })
    })
}

/// `extrapolate9`:Scale3X 的 3×3 放大,再用權重 3 5 3 / 5 6 5 / 3 5 3 縮回一個像素。
fn antialias(_: &Args) -> TileFn {
    Box::new(|win, out| {
        per_pixel(out, |x, y| {
            let e = win.get(x, y, Abyss::Clamp);
            if e[3] <= 0.0 {
                return e;
            }
            // 全透明的鄰居當成中心。
            let at = |dx: i32, dy: i32| {
                let p = win.get(x + dx, y + dy, Abyss::Clamp);
                if p[3] == 0.0 { e } else { p }
            };
            let (a, b, c, d) = (at(-1, -1), at(0, -1), at(1, -1), at(-1, 0));
            let (f, g, h, i) = (at(1, 0), at(-1, 1), at(0, 1), at(1, 1));
            if b == h || d == f {
                return e;
            }
            let pick = |cond: bool, p: [f32; 4]| if cond { p } else { e };
            let nine = [
                pick(d == b, d),
                pick((d == b && e != c) || (b == f && e != a), b),
                pick(b == f, f),
                pick((d == b && e != g) || (d == h && e != a), d),
                e,
                pick((b == f && e != i) || (h == f && e != c), f),
                pick(d == h, d),
                pick((d == h && e != i) || (h == f && e != g), h),
                pick(h == f, f),
            ];
            let weight = [3.0, 5.0, 3.0, 5.0, 6.0, 5.0, 3.0, 5.0, 3.0f32];
            std::array::from_fn(|k| nine.iter().zip(weight).map(|(p, w)| p[k] * w).sum::<f32>() / 38.0)
        })
    })
}

fn snn_mean(a: &Args) -> TileFn {
    let radius = arg(a, "radius", 8.0).clamp(0.0, 100.0) as i32;
    let pairs = arg(a, "pairs", 2.0).clamp(1.0, 2.0) as usize;
    Box::new(move |win, out| {
        per_pixel(out, |x, y| {
            let center = win.get(x, y, Abyss::None);
            let (mut sum, mut count) = ([0.0f32; 4], 0);
            for v in -radius..=0 {
                for u in -radius..=(if pairs == 1 { radius } else { 0 }) {
                    let mut selected = center;
                    // 十字上的像素不挑,直接算中心(同原始碼的 `u != 0 && v != 0`)。
                    if u != 0 && v != 0 {
                        let mut best = 1000.0f32;
                        for (dx, dy) in [(u, v), (-u, -v), (-u, v), (u, -v)].into_iter().take(pairs * 2) {
                            let p = win.get(x + dx, y + dy, Abyss::None);
                            let diff = (0..3).map(|k| (p[k] - center[k]) * (p[k] - center[k])).sum::<f32>();
                            if diff < best {
                                (best, selected) = (diff, p);
                            }
                        }
                    }
                    (0..4).for_each(|k| sum[k] += selected[k]);
                    count += 1;
                    if u == 0 && v == 0 {
                        break;
                    }
                }
            }
            sum.map(|s| s / count as f32)
        })
    })
}

/// 半透明的像素疊到指定顏色上變成不透明(全透明與不透明的不動)。
fn semi_flatten(a: &Args) -> TileFn {
    let c = color_of(a, "color", [1.0; 4]);
    let linear = convert([c[0], c[1], c[2]], Space::NonLinear, Space::Linear);
    Box::new(move |win, out| {
        per_pixel(out, |x, y| {
            let p = win.get(x, y, Abyss::None);
            let alpha = p[3];
            if alpha <= 0.0 || alpha >= 1.0 {
                return p;
            }
            let mix = |k: usize| p[k] * alpha + linear[k] * (1.0 - alpha);
            [mix(0), mix(1), mix(2), 1.0]
        })
    })
}

fn color_param(name: &str, label: &str, default: f32) -> ParamSpec {
    let c = gimp_engine::Rgba { r: default, g: default, b: default, a: 1.0 };
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: Some(Value::Color(c)), range: None }
}

pub(super) fn procs() -> Vec<NbhdProc> {
    vec![
        NbhdProc {
            info: info(
                "gimp:checkerboard",
                &["Render", "Checkerboard"],
                vec![
                    int_param("x", "Width", 16, (1.0, 256.0)),
                    int_param("y", "Height", 16, (1.0, 256.0)),
                    int_param("x-offset", "Offset X", 0, (-128.0, 128.0)),
                    int_param("y-offset", "Offset Y", 0, (-128.0, 128.0)),
                    color_param("color1", "Color 1", 0.0),
                    color_param("color2", "Color 2", 1.0),
                ],
            ),
            margin: |_| 0,
            space: |_| Space::NonLinear,
            build: checkerboard,
        },
        NbhdProc {
            info: info(
                "gimp:shift",
                &["Distorts", "Shift"],
                vec![int_param("shift", "Shift", 5, (0.0, 200.0)), int_param("direction", "Shift direction", 0, (0.0, 1.0)), int_param("seed", "Random seed", 0, (0.0, 1000000.0))],
            ),
            margin: |a| arg(a, "shift", 5.0).clamp(0.0, 200.0) as u32,
            space: |_| Space::Stored,
            build: shift,
        },
        NbhdProc { info: info("gimp:antialias", &["Enhance", "Antialias"], vec![]), margin: |_| 1, space: |_| Space::NonLinear, build: antialias },
        NbhdProc {
            info: info(
                "gimp:snn-mean",
                &["Enhance", "Symmetric Nearest Neighbor"],
                vec![int_param("radius", "Radius", 8, (0.0, 40.0)), int_param("pairs", "Pairs", 2, (1.0, 2.0))],
            ),
            margin: |a| arg(a, "radius", 8.0).clamp(0.0, 100.0) as u32,
            space: |_| Space::Linear,
            build: snn_mean,
        },
        NbhdProc {
            info: info("gimp:semi-flatten", &["Web", "Semi-Flatten"], vec![color_param("color", "Color", 1.0)]),
            margin: |_| 0,
            space: |_| Space::Linear,
            build: semi_flatten,
        },
    ]
}
