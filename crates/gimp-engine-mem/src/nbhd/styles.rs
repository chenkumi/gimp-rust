//! 圖層樣式類濾鏡:Bevel and Emboss、Satin、Pattern Stroke。
//!
//! 這三個是本專案自己的設計,GIMP 沒有對應的圖層樣式,也不追求和 Photoshop 逐像素相同。
//! 共同做法:由圖層的 alpha 求「到邊緣的帶號距離」(圖層內為正),再依距離決定效果。圖層矩形外視為透明,
//! 所以填滿整個圖層的內容在圖層邊緣也有效果。

use super::more::string_param;
use super::*;
use gimp_engine::pattern::Pattern;
use std::sync::{Arc, OnceLock};

static PATTERNS: OnceLock<fn() -> Vec<Arc<Pattern>>> = OnceLock::new();

/// 由應用層登記可用圖樣的來源;Pattern Stroke 依名稱取用。
pub fn set_pattern_source(source: fn() -> Vec<Arc<Pattern>>) {
    PATTERNS.set(source).ok();
}

/// `values`(w × h)的 alpha 平面裡,每個像素到最近「目標」像素的歐氏距離平方(Felzenszwalb–Huttenlocher)。
fn distance_squared(target: &[bool], w: usize, h: usize) -> Vec<f32> {
    const FAR: f32 = 1.0e12;
    fn line(f: &[f32], out: &mut [f32], v: &mut [usize], z: &mut [f32]) {
        let n = f.len();
        let mut k = 0;
        (v[0], z[0], z[1]) = (0, -f32::INFINITY, f32::INFINITY);
        for q in 1..n {
            loop {
                let p = v[k];
                let s = ((f[q] + (q * q) as f32) - (f[p] + (p * p) as f32)) / (2 * q - 2 * p) as f32;
                if s <= z[k] && k > 0 {
                    k -= 1;
                    continue;
                }
                k += 1;
                (v[k], z[k], z[k + 1]) = (q, s, f32::INFINITY);
                break;
            }
        }
        k = 0;
        for (q, o) in out.iter_mut().enumerate() {
            while z[k + 1] < q as f32 {
                k += 1;
            }
            let d = q as f32 - v[k] as f32;
            *o = d * d + f[v[k]];
        }
    }
    let n = w.max(h);
    let (mut f, mut out, mut v, mut z) = (vec![0.0f32; n], vec![0.0f32; n], vec![0usize; n], vec![0.0f32; n + 1]);
    let mut grid: Vec<f32> = target.iter().map(|&t| if t { 0.0 } else { FAR }).collect();
    for x in 0..w {
        for y in 0..h {
            f[y] = grid[y * w + x];
        }
        line(&f[..h], &mut out[..h], &mut v, &mut z);
        for y in 0..h {
            grid[y * w + x] = out[y];
        }
    }
    for row in grid.chunks_exact_mut(w) {
        f[..w].copy_from_slice(row);
        line(&f[..w], row, &mut v, &mut z);
    }
    grid
}

/// 矩形內每個像素的 alpha(圖層外是 0)。
fn alpha_plane(win: &Win, plane: Rect) -> Vec<f32> {
    let mut v = Vec::with_capacity((plane.w * plane.h) as usize);
    for y in plane.y..plane.y + plane.h as i32 {
        for x in plane.x..plane.x + plane.w as i32 {
            v.push(win.get(x, y, Abyss::None)[3]);
        }
    }
    v
}

/// 到形狀邊緣的帶號距離,圖層內為正。邊緣落在相鄰兩像素中間。
fn signed_distance(alpha: &[f32], w: usize, h: usize) -> Vec<f32> {
    let inside: Vec<bool> = alpha.iter().map(|&a| a >= 0.5).collect();
    let outside: Vec<bool> = inside.iter().map(|&i| !i).collect();
    let (to_outside, to_inside) = (distance_squared(&outside, w, h), distance_squared(&inside, w, h));
    (0..alpha.len()).map(|i| if inside[i] { to_outside[i].sqrt() - 0.5 } else { 0.5 - to_inside[i].sqrt() }).collect()
}

fn blur_plane(values: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if sigma <= 0.0 {
        return values.to_vec();
    }
    // 邊緣以外取最近的值。呼叫端已在分塊的工作執行緒裡,這裡不再開執行緒。
    let k = super::more::gauss_kernel(sigma as f64);
    let r = k.len() / 2;
    let wide = w + 2 * r;
    let mut padded = Vec::with_capacity(wide * (h + 2 * r));
    for j in 0..h + 2 * r {
        let row = &values[j.saturating_sub(r).min(h - 1) * w..][..w];
        padded.extend((0..wide).map(|i| row[i.saturating_sub(r).min(w - 1)]));
    }
    super::more::convolve_valid(&padded, wide, &k)
}

/// 輸出矩形往外擴 `r` 像素。
fn around(out: Rect, r: i32) -> Rect {
    Rect::new(out.x - r, out.y - r, out.w + 2 * r as u32, out.h + 2 * r as u32)
}

fn color_or(args: &Args, name: &str, fallback: [f32; 4]) -> [f32; 4] {
    if args.contains_key(name) { linear_color(args, name) } else { fallback }
}

/// 顏色參數的 sRGB 原值(在非線性空間運算的濾鏡用)。
fn encoded_or(args: &Args, name: &str, fallback: [f32; 4]) -> [f32; 4] {
    match args.get(name) {
        Some(Value::Color(c)) => [c.r, c.g, c.b, c.a],
        _ => fallback,
    }
}

fn mix(a: [f32; 4], color: [f32; 4], amount: f32) -> [f32; 4] {
    std::array::from_fn(|k| if k == 3 { a[3] } else { a[k] + (color[k] - a[k]) * amount })
}

/// `top` 蓋在 `bottom` 上(兩者都是未預乘)。
fn over(top: [f32; 4], bottom: [f32; 4]) -> [f32; 4] {
    let a = top[3] + bottom[3] * (1.0 - top[3]);
    if a <= 0.0 {
        return [0.0; 4];
    }
    std::array::from_fn(|k| if k == 3 { a } else { (top[k] * top[3] + bottom[k] * bottom[3] * (1.0 - top[3])) / a })
}

// ───────────── Bevel and Emboss ─────────────

const INNER_BEVEL: i64 = 0;
const OUTER_BEVEL: i64 = 1;
const EMBOSS: i64 = 2;

fn bevel_size(args: &Args) -> f32 {
    arg(args, "size", 10.0).clamp(1.0, 200.0) as f32
}

fn bevel_soften(args: &Args) -> f32 {
    arg(args, "soften", 1.0).clamp(0.0, 20.0) as f32
}

fn bevel_margin(args: &Args) -> u32 {
    (bevel_size(args) + 4.0 * bevel_soften(args)).ceil() as u32 + 3
}

/// 由距離做出高度(像素),取高度場的法線在光源水平方向上的分量:朝光的面上高光色,背光的面上陰影色。
/// 兩側用同一個比例,所以亮暗對稱;光源越高(`altitude` 越大)對比越小。在 sRGB 值上混色,亮部不會衝白。
fn bevel(args: &Args) -> TileFn {
    let style = arg(args, "style", 0.0) as i64;
    let (size, soften) = (bevel_size(args), bevel_soften(args));
    let depth = arg(args, "depth", 100.0).clamp(1.0, 1000.0) as f32 / 100.0;
    let angle = (arg(args, "angle", 135.0) as f32).to_radians();
    let altitude = (arg(args, "altitude", 30.0).clamp(1.0, 89.0) as f32).to_radians();
    let highlight = encoded_or(args, "highlight-color", [1.0, 1.0, 1.0, 1.0]);
    let shadow = encoded_or(args, "shadow-color", [0.0, 0.0, 0.0, 1.0]);
    let high = arg(args, "highlight-opacity", 0.75).clamp(0.0, 1.0) as f32;
    let low = arg(args, "shadow-opacity", 0.75).clamp(0.0, 1.0) as f32;
    let light = [angle.cos() * altitude.cos(), -angle.sin() * altitude.cos()];
    let reach = bevel_margin(args) as i32;
    Box::new(move |win, out| {
        let plane = around(out, reach);
        let (w, h) = (plane.w as usize, plane.h as usize);
        let alpha = alpha_plane(win, plane);
        let distance = signed_distance(&alpha, w, h);
        let height: Vec<f32> = distance
            .iter()
            .map(|&d| {
                let t = match style {
                    INNER_BEVEL => d / size,
                    OUTER_BEVEL => (d + size) / size,
                    EMBOSS => (d + size / 2.0) / size,
                    // Pillow:邊緣是凹槽,往兩側升起。
                    _ => d.abs() / (size / 2.0),
                };
                t.clamp(0.0, 1.0) * size * depth
            })
            .collect();
        let height = blur_plane(&height, w, h, soften);
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                let at = (y - plane.y) as usize * w + (x - plane.x) as usize;
                let dx = (height[at + 1] - height[at - 1]) / 2.0;
                let dy = (height[at + w] - height[at - w]) / 2.0;
                let lit = (-dx * light[0] - dy * light[1]) / (dx * dx + dy * dy + 1.0).sqrt();
                let face = (lit.abs() * 1.6).min(1.0);
                let (color, amount) = if lit >= 0.0 { (highlight, face * high * highlight[3]) } else { (shadow, face * low * shadow[3]) };
                let p = win.get(x, y, Abyss::None);
                let shaded = mix(p, color, amount);
                v.push(if style == INNER_BEVEL { shaded } else { over(shaded, [color[0], color[1], color[2], amount * (1.0 - p[3])]) });
            }
        }
        v
    })
}

// ───────────── Satin ─────────────

fn satin_offset(args: &Args) -> (i32, i32) {
    let angle = (arg(args, "angle", 19.0) as f32).to_radians();
    let distance = arg(args, "distance", 11.0).clamp(0.0, 250.0) as f32;
    ((angle.cos() * distance).round() as i32, (-angle.sin() * distance).round() as i32)
}

fn satin_sigma(args: &Args) -> f32 {
    arg(args, "size", 14.0).clamp(0.0, 250.0) as f32 / 3.0
}

fn satin_margin(args: &Args) -> u32 {
    let (dx, dy) = satin_offset(args);
    dx.unsigned_abs().max(dy.unsigned_abs()) + (4.0 * satin_sigma(args)).ceil() as u32 + 1
}

/// 模糊後的形狀往兩個相反方向各移一份,兩者的差就是波紋;只塗在圖層有像素的地方。
fn satin(args: &Args) -> TileFn {
    let (dx, dy) = satin_offset(args);
    let sigma = satin_sigma(args);
    let color = color_or(args, "color", [1.0, 1.0, 1.0, 1.0]);
    let opacity = arg(args, "opacity", 0.8).clamp(0.0, 1.0) as f32;
    let invert = arg(args, "invert", 0.0) != 0.0;
    let reach = satin_margin(args) as i32;
    Box::new(move |win, out| {
        let plane = around(out, reach);
        let (w, h) = (plane.w as usize, plane.h as usize);
        let soft = blur_plane(&alpha_plane(win, plane), w, h, sigma);
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                let at = |x: i32, y: i32| soft[(y - plane.y) as usize * w + (x - plane.x) as usize];
                let wave = (at(x + dx, y + dy) - at(x - dx, y - dy)).abs().min(1.0);
                let amount = if invert { 1.0 - wave } else { wave } * opacity * color[3];
                v.push(mix(win.get(x, y, Abyss::None), color, amount));
            }
        }
        v
    })
}

// ───────────── Pattern Stroke ─────────────

fn stroke_width(args: &Args) -> f32 {
    arg(args, "width", 6.0).clamp(1.0, 200.0) as f32
}

fn stroke_margin(args: &Args) -> u32 {
    stroke_width(args).ceil() as u32 + 3
}

/// 沿形狀邊緣的一圈,用圖樣填滿;找不到圖樣時用 `color`。位置:0 外側(墊在圖層下)、1 內側、2 置中。
fn pattern_stroke(args: &Args) -> TileFn {
    let width = stroke_width(args);
    let position = arg(args, "position", 0.0) as i64;
    let scale = arg(args, "scale", 100.0).clamp(10.0, 1000.0) as f32 / 100.0;
    let opacity = arg(args, "opacity", 1.0).clamp(0.0, 1.0) as f32;
    let color = color_or(args, "color", [0.0, 0.0, 0.0, 1.0]);
    let pattern = match args.get("pattern") {
        Some(Value::String(name)) => PATTERNS.get().and_then(|source| source().into_iter().find(|p| p.name == *name)),
        _ => None,
    };
    // 外側的內緣多蓋 1 px,墊在圖層下,反鋸齒的邊緣不會露縫。
    let (from, to) = match position {
        1 => (0.0, width),
        2 => (-width / 2.0, width / 2.0),
        _ => (-width, 1.0),
    };
    let reach = stroke_margin(args) as i32;
    Box::new(move |win, out| {
        let plane = around(out, reach);
        let (w, h) = (plane.w as usize, plane.h as usize);
        let distance = signed_distance(&alpha_plane(win, plane), w, h);
        // 圖樣對齊圖層中心:圖層為了容納外框而對稱長大時,花紋不會跟著移動。
        let l = win.layer;
        let center = (l.x + l.w as i32 / 2, l.y + l.h as i32 / 2);
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                let d = distance[(y - plane.y) as usize * w + (x - plane.x) as usize];
                let cover = (d - from + 0.5).clamp(0.0, 1.0) * (to - d + 0.5).clamp(0.0, 1.0);
                let mut paint = match &pattern {
                    Some(p) => {
                        let at = |v: i32| (v as f32 / scale).floor() as i32;
                        let c = p.at(at(x - center.0), at(y - center.1));
                        let linear = |i: usize| crate::colorprocs::eotf(c[i] as f32 / 255.0);
                        [linear(0), linear(1), linear(2), c[3] as f32 / 255.0]
                    }
                    None => color,
                };
                paint[3] *= cover * opacity;
                let p = win.get(x, y, Abyss::None);
                v.push(match position {
                    1 => mix(p, paint, paint[3]),
                    2 => over(paint, p),
                    _ => over(p, paint),
                });
            }
        }
        v
    })
}

fn colored(name: &str, label: &str, rgb: f32) -> ParamSpec {
    let c = gimp_engine::Rgba { r: rgb, g: rgb, b: rgb, a: 1.0 };
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: Some(Value::Color(c)), range: None }
}

pub(super) fn procedures() -> Vec<NbhdProc> {
    vec![
        NbhdProc {
            info: info(
                "gimp:bevel-emboss",
                &["Light and Shadow", "Bevel and Emboss"],
                vec![
                    int_param("style", "Style", 0, (0.0, 3.0)),
                    float_param("size", "Size", 10.0, (1.0, 200.0)),
                    float_param("depth", "Depth", 100.0, (1.0, 1000.0)),
                    float_param("soften", "Soften", 1.0, (0.0, 20.0)),
                    float_param("angle", "Angle", 135.0, (-360.0, 360.0)),
                    float_param("altitude", "Altitude", 30.0, (1.0, 89.0)),
                    colored("highlight-color", "Highlight color", 1.0),
                    float_param("highlight-opacity", "Highlight opacity", 0.75, (0.0, 1.0)),
                    colored("shadow-color", "Shadow color", 0.0),
                    float_param("shadow-opacity", "Shadow opacity", 0.75, (0.0, 1.0)),
                ],
            ),
            margin: bevel_margin,
            space: |_| Space::NonLinear,
            build: bevel,
        },
        NbhdProc {
            info: info(
                "gimp:satin",
                &["Light and Shadow", "Satin"],
                vec![
                    colored("color", "Color", 1.0),
                    float_param("opacity", "Opacity", 0.8, (0.0, 1.0)),
                    float_param("angle", "Angle", 19.0, (-360.0, 360.0)),
                    float_param("distance", "Distance", 11.0, (0.0, 250.0)),
                    float_param("size", "Size", 14.0, (0.0, 250.0)),
                    bool_param("invert", "Invert", false),
                ],
            ),
            margin: satin_margin,
            space: |_| Space::Linear,
            build: satin,
        },
        NbhdProc {
            info: info(
                "gimp:pattern-stroke",
                &["Light and Shadow", "Pattern Stroke"],
                vec![
                    float_param("width", "Width", 6.0, (1.0, 200.0)),
                    int_param("position", "Position", 0, (0.0, 2.0)),
                    string_param("pattern", "Pattern", ""),
                    float_param("scale", "Scale", 100.0, (10.0, 1000.0)),
                    float_param("opacity", "Opacity", 1.0, (0.0, 1.0)),
                    colored("color", "Color", 0.0),
                ],
            ),
            margin: stroke_margin,
            space: |_| Space::Linear,
            build: pattern_stroke,
        },
    ]
}
