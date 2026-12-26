//! Blinds、Small Tiles、Retinex。
//!
//! 移植自 GIMP(GPL-3.0-or-later)`plug-ins/common/{blinds,tile-small,contrast-retinex}.c`,8 位元非線性值。
//! 與原版的差異:Blinds 的背景色是參數 `bg-color`(原版用目前背景色);Small Tiles 的翻轉只有
//! 「全部 / 交錯」,沒有指定單一磚的 Explicit 模式。

use super::plugins::{planar, PluginProc};
use super::*;

fn number(args: &Args, name: &str, default: f64) -> f64 {
    match args.get(name) {
        Some(Value::Float(v)) => *v,
        Some(Value::Int(v)) => *v as f64,
        _ => default,
    }
}

fn flag(args: &Args, name: &str, default: bool) -> bool {
    match args.get(name) {
        Some(Value::Bool(v)) => *v,
        _ => default,
    }
}

/// `blindsapply`:一列的每個位置取自哪裡;`None` 是背景。
fn blind_map(len: usize, angle: f64, segments: usize) -> Vec<Option<usize>> {
    let mut widths = Vec::with_capacity(segments);
    let mut available = len;
    for i in 0..segments {
        widths.push(available / (segments - i));
        available -= widths[i];
    }
    let mut map = vec![None; len];
    let mut at = 0;
    for &w in &widths {
        if w > 0 {
            map[at + w / 2] = Some(at + w / 2);
        }
        at += w;
    }
    let shrink = 1.0 - (angle * 2.0 * std::f64::consts::PI / 360.0).cos().abs();
    let mut at = 0;
    for &w in &widths {
        let half = w / 2;
        for i in 0..half {
            let dx = (shrink * (half - i % half) as f64) as usize;
            map[at + i + dx] = Some(at + i);
            let right = at + w - (i + 1) - w % 2;
            map[right - dx] = Some(right);
        }
        at += w;
    }
    map
}

fn blinds(args: &Args) -> TileFn {
    let angle = number(args, "angle-displacement", 30.0).clamp(0.0, 90.0);
    let segments = number(args, "num-segments", 3.0).clamp(1.0, 1024.0) as usize;
    let vertical = matches!(args.get("orientation"), Some(Value::Int(1)));
    let transparent = flag(args, "bg-transparent", false);
    let bg = match args.get("bg-color") {
        Some(Value::Color(c)) => [c.r, c.g, c.b, if transparent { 0.0 } else { c.a }],
        _ => [1.0, 1.0, 1.0, if transparent { 0.0 } else { 1.0 }],
    }
    .map(|v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    planar(move |img, w, h| {
        let source = img.clone();
        // `vertical` 沿每一列收縮;`horizontal` 把同樣的對應用在列序上。
        let map = blind_map(if vertical { w } else { h }, angle, segments);
        for y in 0..h {
            for x in 0..w {
                let from = if vertical { map[x].map(|sx| y * w + sx) } else { map[y].map(|sy| sy * w + x) };
                img[y * w + x] = from.map_or(bg, |i| source[i]);
            }
        }
    })
}

fn small_tiles(args: &Args) -> TileFn {
    let tiles = number(args, "num-tiles", 2.0).clamp(2.0, 6.0) as usize;
    let (horizontal, vertical) = (flag(args, "horizontal", false), flag(args, "vertical", false));
    let alternate = matches!(args.get("tiles"), Some(Value::Int(1)));
    let opacity = number(args, "opacity", 100.0).clamp(0.0, 100.0) as u32;
    planar(move |img, w, h| {
        let source = img.clone();
        let rnd = 1.0 - 1.0 / tiles as f64 + 0.01;
        for y in 0..h {
            for x in 0..w {
                let (row, col) = (y * tiles / h, x * tiles / w);
                let flip = !alternate || (row + col) % 2 == 0;
                let px = if flip && horizontal { (((w - x - 1) as f64 + rnd) * tiles as f64) as usize % w } else { x * tiles % w };
                let py = if flip && vertical { (((h - y - 1) as f64 + rnd) * tiles as f64) as usize % h } else { y * tiles % h };
                let mut p = source[py * w + px];
                p[3] = (u32::from(p[3]) * opacity / 100) as u8;
                img[y * w + x] = p;
            }
        }
    })
}

/// `gausssmooth`:Young–van Vliet 遞迴高斯(一條線,就地)。
fn smooth(line: &mut [f32], sigma: f32) {
    let q = if sigma >= 2.5 {
        0.98711 * sigma - 0.96330
    } else if sigma >= 0.5 {
        (3.97156 - 4.14554 * (1.0 - 0.26891 * f64::from(sigma)).sqrt()) as f32
    } else {
        0.114_770_5
    };
    let (q, q2, q3) = (f64::from(q), f64::from(q * q), f64::from(q * q * q));
    let b = [
        (1.57825 + 2.44413 * q + 1.4281 * q2 + 0.422205 * q3) as f32,
        (2.44413 * q + 2.85619 * q2 + 1.26661 * q3) as f32,
        (-(1.4281 * q2 + 1.26661 * q3)) as f32,
        (0.422205 * q3) as f32,
    ];
    let gain = 1.0 - (b[1] + b[2] + b[3]) / b[0];
    let n = line.len();
    let mut w1 = vec![line[0]; n + 3];
    for i in 0..n {
        w1[i + 3] = gain * line[i] + (b[1] * w1[i + 2] + b[2] * w1[i + 1] + b[3] * w1[i]) / b[0];
    }
    let mut w2 = vec![w1[n + 2]; n + 3];
    for i in (0..n).rev() {
        line[i] = gain * w1[i + 3] + (b[1] * w2[i + 1] + b[2] * w2[i + 2] + b[3] * w2[i + 3]) / b[0];
        w2[i] = line[i];
    }
}

/// `retinex_scales_distribution`。
fn scales(count: usize, mode: i64, scale: f64) -> Vec<f32> {
    let s = scale as f32;
    match count {
        0 => Vec::new(),
        1 => vec![(scale as i64 / 2) as f32],
        2 => vec![(scale as i64 / 2) as f32, s],
        _ => {
            let step = if mode == 0 { s / count as f32 } else { (scale - 2.0).ln() as f32 / count as f32 };
            (0..count)
                .map(|i| {
                    let e = 10f64.powf(f64::from(i as f32 * step) / 10f64.ln()) as f32;
                    match mode {
                        0 => 2.0 + i as f32 * step,
                        1 => 2.0 + e,
                        _ => s - e,
                    }
                })
                .collect()
        }
    }
}

fn retinex(args: &Args) -> TileFn {
    let scale = number(args, "scale", 240.0).clamp(16.0, 250.0);
    let count = number(args, "nscales", 3.0).clamp(0.0, 8.0) as usize;
    let mode = number(args, "scales-mode", 0.0) as i64;
    let cvar = number(args, "cvar", 1.2).clamp(0.0, 4.0) as f32;
    planar(move |img, w, h| {
        let sigmas = scales(count, mode, scale);
        let weight = 1.0 / sigmas.len().max(1) as f32;
        let mut sum = vec![[0f32; 3]; w * h];
        for channel in 0..3 {
            // 每個尺度都接著上一個尺度的輸出再濾(原版的 `in` 沒有重設)。
            let mut plane: Vec<f32> = img.iter().map(|p| f32::from(p[channel]) + 1.0).collect();
            for &sigma in &sigmas {
                for row in plane.chunks_exact_mut(w) {
                    smooth(row, sigma);
                }
                let mut column = vec![0f32; h];
                for x in 0..w {
                    for y in 0..h {
                        column[y] = plane[y * w + x];
                    }
                    smooth(&mut column, sigma);
                    for y in 0..h {
                        plane[y * w + x] = column[y];
                    }
                }
                for ((s, p), &blurred) in sum.iter_mut().zip(img.iter()).zip(&plane) {
                    s[channel] += weight * (f32::from(p[channel]) + 1.0).ln() - weight * blurred.ln();
                }
            }
        }
        for (s, p) in sum.iter_mut().zip(img.iter()) {
            let total = (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2]) + 3.0).ln();
            for c in 0..3 {
                s[c] *= (128.0 * (f32::from(p[c]) + 1.0)).ln() - total;
            }
        }
        // `compute_mean_var`:除數含 alpha 色版(`gimp_drawable_has_alpha` 時 4)。
        let size = (w * h * 4) as f32;
        let mean = sum.iter().flatten().sum::<f32>() / size;
        let square = sum.iter().flatten().map(|v| v * v).sum::<f32>() / size;
        let var = (square - mean * mean).max(0.0).sqrt();
        let (low, high) = (mean - cvar * var, mean + cvar * var);
        let range = if high > low { high - low } else { 1.0 };
        for (s, p) in sum.iter().zip(img.iter_mut()) {
            for c in 0..3 {
                p[c] = (255.0 * (s[c] - low) / range).clamp(0.0, 255.0) as u8;
            }
        }
    })
}

pub(super) fn register(r: &mut gimp_engine::ProcedureRegistry) {
    let color = |name: &str, label: &str| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: Some(Value::Color(gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 })), range: None };
    let plugin = |name: &str, menu: &[&str], params: Vec<ParamSpec>, build: fn(&Args) -> TileFn| {
        let mut info = info(name, menu, params);
        info.effect_capable = false;
        Arc::new(PluginProc { info, build })
    };
    for p in [
        plugin(
            "gimp:blinds",
            &["Distorts", "Blinds"],
            vec![
                int_param("angle-displacement", "Displacement", 30, (0.0, 90.0)),
                int_param("num-segments", "Number of segments", 3, (1.0, 1024.0)),
                int_param("orientation", "Orientation (0 horizontal, 1 vertical)", 0, (0.0, 1.0)),
                bool_param("bg-transparent", "Transparent", false),
                color("bg-color", "Background color"),
            ],
            blinds,
        ),
        plugin(
            "gimp:small-tiles",
            &["Map", "Small Tiles"],
            vec![
                int_param("num-tiles", "Tiles per side", 2, (2.0, 6.0)),
                bool_param("horizontal", "Flip horizontally", false),
                bool_param("vertical", "Flip vertically", false),
                int_param("tiles", "Tiles to flip (0 all, 1 alternate)", 0, (0.0, 1.0)),
                int_param("opacity", "Opacity", 100, (0.0, 100.0)),
            ],
            small_tiles,
        ),
        plugin(
            "gimp:retinex",
            &["Enhance", "Retinex"],
            vec![
                int_param("scale", "Scale", 240, (16.0, 250.0)),
                int_param("nscales", "Scale division", 3, (0.0, 8.0)),
                int_param("scales-mode", "Level (0 uniform, 1 low, 2 high)", 0, (0.0, 2.0)),
                float_param("cvar", "Dynamic", 1.2, (0.0, 4.0)),
            ],
            retinex,
        ),
    ] {
        r.register(p).expect("unique");
    }
}
