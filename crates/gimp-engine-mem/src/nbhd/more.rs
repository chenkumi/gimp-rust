//! Filters 選單的第二批 GEGL 運算:Noise(Hurl、Pick、Spread、HSV Noise、CIE lch Noise)、Enhance(High Pass、Noise Reduction)、
//! Blur(Mean Curvature Blur、Circular / Zoom Motion Blur)、Distorts(Ripple、Waves、Whirl and Pinch、Spherize、Polar Coordinates)、
//! Light and Shadow(Vignette、Drop Shadow、Long Shadow)。框架同 `nbhd.rs`。
//!
//! 移植自 GEGL(LGPL-3.0-or-later / GPL-3.0-or-later,依各檔授權)`operations/common/`:`noise-hurl.c`、`noise-pick.c`、`noise-spread.c`、
//! `noise-hsv.c`、`noise-cie-lch.c`、`high-pass.c`、`noise-reduction.c`、`mean-curvature-blur.c`、`spherize.c`、`vignette.c`、`dropshadow.c`、
//! `long-shadow.c`;`operations/common-gpl3+/`:`motion-blur-circular.c`、`motion-blur-zoom.c`、`ripple.c`、`waves.c`、`whirl-pinch.c`、
//! `polar-coordinates.c`。取樣座標用 GEGL 的約定(像素 i 的中心是 i + ½;Ripple、Whirl 傳整數座標,所以和 GEGL 一樣有半個像素的位移)。
//!
//! 未對齊(寫在這裡,不默默簡化):
//! - 亂數:`gegl_random` 的數列沒有移植(GIMP 預設種子是隨機的,沒有可重現的輸出可對照),用 `nbhd.rs` 的 splitmix64 雜湊;
//!   分佈與取用的順序照原始碼。
//! - 取樣器:Cubic 是 GEGL 預設的 B = 0.5、C = 0.25;Nohalo / Lohalo 見 `halo.rs`(Whirl and Pinch 與 Polar Coordinates 在 GEGL 固定用
//!   Nohalo)。取樣都在預乘的線性值上內插。
//! - 色彩:HSV 假設 babl 的 `HSVA` 以非線性 R'G'B' 為基底(沒有 babl 原始碼可核對)。Vignette / Drop Shadow / Long Shadow 的顏色
//!   視為非線性(sRGB)值,再轉成線性運算;選單目前只用預設的黑色。
//! - Noise Reduction:原始碼預設走 `INPLACE` 的路徑(原地更新、視窗只從右下縮小),結果會隨分塊而不同、分塊邊緣少做幾次迭代;
//!   這裡走同檔案 `#ifndef INPLACE` 的雙緩衝路徑(每次迭代只讀上一次的結果),與分塊無關。
//! - 輸出範圍不會長大(Drop Shadow、Long Shadow 在 GEGL 會擴大圖層範圍,這裡裁在圖層內);Drop Shadow 的位移四捨五入成整數像素
//!   (GEGL 的 `translate` 會內插),負的 Grow radius 當作侵蝕(median-blur 負半徑的百分位補數),High Pass 的標準差上限 200。
//! - Long Shadow:不是 GEGL 的螢幕投影掃描(1/16 像素的螢幕解析度),而是對每個像素沿反方向逐列取樣、沿次軸線性內插取 alpha 的最大值
//!   (乘上淡出);沒有 Fading (fixed rate)(GEGL 也把它關掉了)。有限長度的最後一列只乘 `shadow_remainder`,不和相鄰列混合。
//!   Infinite / Fading 每像素成本與圖層大小成正比,大圖會慢。
//! - Vignette 的 `midx`、`midy` 與原始碼一樣截成整數;Ripple 的 Tileable 照原始碼。

use super::*;
use crate::gegl_random::GeglRandom;

/// 要整個圖層當窗口的運算用的邊界(會被裁到圖層範圍)。
const WHOLE: u32 = 1 << 20;

/// GEGL 的 `seed` 屬性建出的 `GeglRandom`;亂數依圖層內座標取。
fn seed_of(args: &Args) -> GeglRandom {
    GeglRandom::new(arg(args, "seed", 0.0) as u32)
}

fn color_param(name: &str, label: &str) -> ParamSpec {
    ParamSpec {
        name: name.into(),
        label: label.into(),
        ty: ParamType::Color,
        default: Some(Value::Color(gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 })),
        range: None,
    }
}

pub(super) fn string_param(name: &str, label: &str, default: &str) -> ParamSpec {
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::String, default: Some(Value::String(default.into())), range: None }
}

/// 顏色參數(預設黑色)→ 線性、**非**預乘的 RGBA。
fn color_arg(args: &Args, name: &str) -> [f32; 4] {
    match args.get(name) {
        Some(Value::Color(c)) => [crate::colorprocs::eotf(c.r), crate::colorprocs::eotf(c.g), crate::colorprocs::eotf(c.b), c.a],
        _ => [0.0, 0.0, 0.0, 1.0],
    }
}

// ───────────────────────── Noise ─────────────────────────

/// `noise-hurl.c`:每個像素從 `repeat − 1` 往 0 試,第一次 `隨機 ≤ pct-random` 就把 RGB 換成隨機值(alpha 不動)。
fn noise_hurl(args: &Args) -> TileFn {
    let pct = arg(args, "pct-random", 50.0) as f32;
    let repeat = arg(args, "repeat", 1.0).max(1.0) as u32;
    let seed = seed_of(args);
    pixelwise(move |win, x, y| {
        let mut p = win.raw(x, y);
        let (lx, ly) = (x - win.layer.x, y - win.layer.y);
        let (index, total) = (lx + win.layer.w as i32 * ly, win.layer.w as i32 * win.layer.h as i32);
        for cnt in (0..repeat as i32).rev() {
            let n = 4i32.wrapping_mul(index.wrapping_add(cnt.wrapping_mul(total)));
            if seed.float(lx, ly, n) * 100.0 <= pct {
                p[0] = seed.float(lx, ly, n.wrapping_add(1));
                p[1] = seed.float(lx, ly, n.wrapping_add(2));
                p[2] = seed.float(lx, ly, n.wrapping_add(3));
                break;
            }
        }
        p
    })
}

/// `noise-pick.c`:重複 `repeat` 次,每次以 `pct-random` 的機率往 3×3 鄰域的隨機一格移動,最後取那個位置的像素(夾邊)。
fn noise_pick(args: &Args) -> TileFn {
    let pct = arg(args, "pct-random", 50.0) as f32;
    let repeat = arg(args, "repeat", 1.0).max(1.0) as u32;
    let seed = seed_of(args);
    pixelwise(move |win, x, y| {
        let (mut px, mut py) = (x, y);
        for r in 0..repeat {
            let rand = seed.int(px - win.layer.x, py - win.layer.y, r as i32);
            // `RAND_UINT_TO_FLOAT`:只用低 16 位元。
            let p = (rand & 0xffff) as f32 * 0.000_015_259_021_896_696_421_75 * 100.0;
            if p <= pct {
                let r2 = (rand % 9) as i32;
                px += r2 % 3 - 1;
                py += r2 / 3 - 1;
            }
        }
        win.get(px, py, Abyss::Clamp)
    })
}

/// `noise-slur.c`:重複 `repeat` 次,每次以 `pct-random` 的機率往上移一列,其中 1/10 再偏左、1/10 偏右,最後取那個位置的像素(夾邊)。
fn noise_slur(args: &Args) -> TileFn {
    let pct = arg(args, "pct-random", 50.0) as f32;
    let repeat = arg(args, "repeat", 1.0).max(1.0) as u32;
    let seed = seed_of(args);
    pixelwise(move |win, x, y| {
        let (mut px, mut py) = (x, y);
        for r in 0..repeat {
            let rand = seed.int(px - win.layer.x, py - win.layer.y, r as i32);
            if (rand & 0xffff) as f32 * 0.000_015_259_021_896_696_421_75 * 100.0 <= pct {
                py -= 1;
                match rand % 10 {
                    0 => px -= 1,
                    9 => px += 1,
                    _ => {}
                }
            }
        }
        win.get(px, py, Abyss::Clamp)
    })
}

/// `video-degradation.c` 的九種 RGB 圖樣:寬、高、每格保留的通道。
const VIDEO_PATTERNS: [(usize, usize, &str); 9] = [
    (2, 6, "010212102021"),
    (4, 12, "001100110022002211221122110011002200220022112211"),
    (1, 3, "012"),
    (1, 6, "001122"),
    (2, 12, "010102021212101020202121"),
    (3, 3, "012201120"),
    (6, 6, "001122001122220011220011112200112200"),
    (6, 18, "220000222002222222222112221111111111001111000110000000000220002222222222112222111221111111111001110000000000"),
    (5, 15, "012001112001222001200111220122000122011122012200011201122201120001120112220"),
];

/// `video-degradation.c`:每個像素只留圖樣指定的通道,`additive` 時再加回原色(上限 1)。
fn video_degradation(args: &Args) -> TileFn {
    let pattern = (arg(args, "pattern", 3.0) as usize).min(8);
    let additive = arg(args, "additive", 1.0) != 0.0;
    let rotated = arg(args, "rotated", 0.0) != 0.0;
    pixelwise(move |win, x, y| {
        let (w, h, cells) = VIDEO_PATTERNS[pattern];
        let (col, row) = if rotated { (y.rem_euclid(w as i32), x.rem_euclid(h as i32)) } else { (x.rem_euclid(w as i32), y.rem_euclid(h as i32)) };
        let keep = (cells.as_bytes()[row as usize * w + col as usize] - b'0') as usize;
        let mut p = win.raw(x, y);
        for (b, v) in p.iter_mut().take(3).enumerate() {
            let only = if b == keep { *v } else { 0.0 };
            *v = if additive { (only + *v).min(1.0) } else { only };
        }
        p
    })
}

/// `noise-spread.c`:從距離(±amount,各軸)與角度隨機的位置取像素;`amount` 先換成 `(amount + 1) / 2`。
fn noise_spread(args: &Args) -> TileFn {
    let ax = (arg(args, "amount-x", 5.0).max(0.0) as i32 + 1) / 2;
    let ay = (arg(args, "amount-y", 5.0).max(0.0) as i32 + 1) / 2;
    let seed = seed_of(args);
    pixelwise(move |win, x, y| {
        let (lx, ly) = (x - win.layer.x, y - win.layer.y);
        let range = |n: i32, amount: i32| if amount > 0 { -amount + (seed.int(lx, ly, n) % (2 * amount as u32 + 1)) as i32 } else { 0 };
        let (xd, yd) = (range(0, ax), range(1, ay));
        let angle = -std::f64::consts::PI + seed.float(lx, ly, 2) as f64 * std::f64::consts::TAU;
        let sx = x + (angle.sin() * xd as f64).floor() as i32;
        let sy = y + (angle.cos() * yd as f64).floor() as i32;
        win.get(sx, sy, Abyss::Clamp)
    })
}

/// `noise-hsv.c` / `noise-cie-lch.c` 共用的 `randomize_value`:取 `holdness` 個隨機值的最小者,正負隨機,以 `fmod(rand_max · r, steps)` 位移。
#[allow(clippy::too_many_arguments)]
fn randomize(now: f32, (min, max): (f32, f32), wraps: bool, rand_max: f32, holdness: u32, steps: f32, seed: GeglRandom, x: i32, y: i32, n: i32) -> f32 {
    let mut r = seed.float(x, y, n);
    let mut n = n.wrapping_add(1);
    for _ in 1..holdness {
        r = r.min(seed.float(x, y, n));
        n = n.wrapping_add(1);
    }
    let flag = if seed.float(x, y, n) < 0.5 { -1.0 } else { 1.0 };
    let mut v = now + flag * ((rand_max * r) % steps);
    if v < min {
        v = if wraps { v + steps } else { min };
    }
    if max < v {
        v = if wraps { v - steps } else { max };
    }
    v
}

/// babl 的 HSV(色相 0..1)。
fn rgb_to_hsv(rgb: [f32; 3]) -> [f32; 3] {
    let (max, min) = (rgb[0].max(rgb[1]).max(rgb[2]), rgb[0].min(rgb[1]).min(rgb[2]));
    let d = max - min;
    if d == 0.0 {
        return [0.0, 0.0, max];
    }
    let h = if rgb[0] == max {
        (rgb[1] - rgb[2]) / d
    } else if rgb[1] == max {
        2.0 + (rgb[2] - rgb[0]) / d
    } else {
        4.0 + (rgb[0] - rgb[1]) / d
    } / 6.0;
    [if h < 0.0 { h + 1.0 } else { h }, d / max, max]
}

fn hsv_to_rgb(hsv: [f32; 3]) -> [f32; 3] {
    let [h, s, v] = hsv;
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

/// 兩個 Noise 運算共用的 `n` 起點:與像素位置有關、與分塊無關(`(3 · holdness + 4) · (x + 圖層寬 · y)`)。
fn noise_base(win: &Win, holdness: u32, x: i32, y: i32) -> i32 {
    (3 * holdness as i32 + 4).wrapping_mul(x.wrapping_add((win.layer.w as i32).wrapping_mul(y)))
}

/// `noise-hsv.c`:色相(去飽和的像素不動)、飽和度(飽和度 0 的像素先給隨機色相)、明度各自隨機位移。
fn noise_hsv(args: &Args) -> TileFn {
    let hold = arg(args, "holdness", 2.0).clamp(1.0, 8.0) as u32;
    let (hue_d, sat_d, val_d) = (arg(args, "hue-distance", 3.0) as f32, arg(args, "saturation-distance", 0.04) as f32, arg(args, "value-distance", 0.04) as f32);
    let seed = seed_of(args);
    pixelwise(move |win, x, y| {
        let p = win.raw(x, y);
        let [mut h, mut s, mut v] = rgb_to_hsv([p[0], p[1], p[2]]);
        let (x, y) = (x - win.layer.x, y - win.layer.y);
        let n0 = noise_base(win, hold, x, y);
        if hue_d > 0.0 && s > 0.0 {
            h = randomize(h, (0.0, 1.0), true, hue_d / 360.0, hold, 1.0, seed, x, y, n0);
        }
        let n1 = n0.wrapping_add(hold as i32 + 1);
        if sat_d > 0.0 {
            if s == 0.0 {
                h = seed.float(x, y, n1);
            }
            s = randomize(s, (0.0, 1.0), false, sat_d, hold, 1.0, seed, x, y, n1.wrapping_add(1));
        }
        let n2 = n1.wrapping_add(hold as i32 + 2);
        if val_d > 0.0 {
            v = randomize(v, (0.0, 1.0), false, val_d, hold, 1.0, seed, x, y, n2);
        }
        let rgb = hsv_to_rgb([h, s, v]);
        [rgb[0], rgb[1], rgb[2], p[3]]
    })
}

/// `noise-cie-lch.c`:同上,在 CIE LCH(ab)(線性 RGB → D50 Lab)裡;`steps` 是 `max − min + 0.5`(原始碼如此)。
fn noise_cie_lch(args: &Args) -> TileFn {
    let hold = arg(args, "holdness", 2.0).clamp(1.0, 8.0) as u32;
    let (l_d, c_d, h_d) = (arg(args, "lightness-distance", 40.0) as f32, arg(args, "chroma-distance", 40.0) as f32, arg(args, "hue-distance", 3.0) as f32);
    let seed = seed_of(args);
    pixelwise(move |win, x, y| {
        let p = win.raw(x, y);
        let lab = rgb_to_lab([p[0], p[1], p[2]]);
        let (mut l, mut c) = (lab[0], lab[1].hypot(lab[2]));
        let mut h = lab[2].atan2(lab[1]).to_degrees();
        if h < 0.0 {
            h += 360.0;
        }
        let (x, y) = (x - win.layer.x, y - win.layer.y);
        let n0 = noise_base(win, hold, x, y);
        if h_d > 0.0 && c > 0.0 {
            h = randomize(h, (0.0, 359.0), true, h_d, hold, 359.5, seed, x, y, n0);
        }
        let n1 = n0.wrapping_add(hold as i32 + 1);
        if c_d > 0.0 {
            if c == 0.0 {
                h = seed.float(x, y, n1) * 360.0;
            }
            c = randomize(c, (0.0, 100.0), false, c_d, hold, 100.5, seed, x, y, n1.wrapping_add(1));
        }
        let n2 = n1.wrapping_add(hold as i32 + 2);
        if l_d > 0.0 {
            l = randomize(l, (0.0, 100.0), false, l_d, hold, 100.5, seed, x, y, n2);
        }
        let hr = h.to_radians();
        let rgb = lab_to_rgb([l, c * hr.cos(), c * hr.sin()]);
        [rgb[0], rgb[1], rgb[2], p[3]]
    })
}

// ───────────────────────── 高斯模糊的共用部分 ─────────────────────────

pub(super) fn gauss_kernel(sigma: f64) -> Vec<f32> {
    let radius = (sigma * 4.0).ceil() as i32;
    if radius == 0 {
        return vec![1.0];
    }
    let w: Vec<f64> = (-radius..=radius).map(|i| (-((i * i) as f64) / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f64 = w.iter().sum();
    w.iter().map(|v| (v / sum) as f32).collect()
}

/// 單一色版的可分離卷積,只算核心完全落在來源內的部分:輸出是 `(src_w - 2r) × (src_h - 2r)`(`r` 是核心半徑)。
/// 加總順序和 [`blur_plane`] 相同,結果一致;只算一個色版,所以快很多。
pub(super) fn convolve_valid(src: &[f32], src_w: usize, k: &[f32]) -> Vec<f32> {
    let src_h = src.len() / src_w;
    let (w, h) = (src_w + 1 - k.len(), src_h + 1 - k.len());
    let mut tmp = Vec::with_capacity(w * src_h);
    for row in src.chunks_exact(src_w) {
        tmp.extend(row.windows(k.len()).map(|win| win.iter().zip(k).fold(0.0f32, |s, (v, wt)| s + v * wt)));
    }
    let mut out = vec![0.0f32; w * h];
    for (j, row) in out.chunks_exact_mut(w).enumerate() {
        for (n, wt) in k.iter().enumerate() {
            for (o, v) in row.iter_mut().zip(&tmp[(j + n) * w..][..w]) {
                *o += v * wt;
            }
        }
    }
    out
}

/// 對 `out` 矩形做可分離高斯,來源由 `get` 給(已預乘);回傳預乘結果,列優先。
pub(super) fn blur_plane(get: &dyn Fn(i32, i32) -> [f32; 4], out: Rect, kx: &[f32], ky: &[f32]) -> Vec<[f32; 4]> {
    let (rx, ry) = ((kx.len() / 2) as i32, (ky.len() / 2) as i32);
    let (w, h) = (out.w as usize, out.h as usize + 2 * ry as usize);
    let mut tmp = vec![[0.0f32; 4]; w * h];
    for j in 0..h {
        let y = out.y - ry + j as i32;
        for i in 0..w {
            let x = out.x + i as i32;
            let mut s = [0.0f32; 4];
            for (k, wt) in kx.iter().enumerate() {
                let p = get(x + k as i32 - rx, y);
                for c in 0..4 {
                    s[c] += p[c] * wt;
                }
            }
            tmp[j * w + i] = s;
        }
    }
    let mut v = Vec::with_capacity(w * out.h as usize);
    for j in 0..out.h as usize {
        for i in 0..w {
            let mut s = [0.0f32; 4];
            for (k, wt) in ky.iter().enumerate() {
                let p = tmp[(j + k) * w + i];
                for c in 0..4 {
                    s[c] += p[c] * wt;
                }
            }
            v.push(s);
        }
    }
    v
}

fn pow_signed(v: f32, e: f32) -> f32 {
    if v >= 0.0 { v.powf(e) } else { -(-v).powf(e) }
}

/// `high-pass.c`:blur → invert-gamma → opacity 0.5 → 以感知預乘的 `over` 疊在原圖上 → gamma 0.4545 → −0.5 → × contrast → +0.5 → gamma 2.2。
fn high_pass(args: &Args) -> TileFn {
    let sigma = arg(args, "std-dev", 4.0).max(0.0);
    let contrast = arg(args, "contrast", 1.0) as f32;
    let encoded = crate::args::perceptual(args);
    let whole = std::sync::OnceLock::new();
    Box::new(move |win, out| {
        // `perceptual` 只改模糊用的空間;疊合與之後的 gamma 照舊。
        let blurred: &Vec<[f32; 4]> = whole.get_or_init(|| if encoded { super::encoded_blur(win, sigma as f32) } else { super::layer_blur(win, sigma as f32) });
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for i in 0..(out.w * out.h) as usize {
            let (x, y) = (out.x + (i % out.w as usize) as i32, out.y + (i / out.w as usize) as i32);
            let src = win.raw(x, y);
            let b = unpremultiply(blurred[win.index(x, y)]);
            // invert-gamma(感知空間、非預乘)+ opacity 0.5 → aux(感知預乘)。
            let aux_a = b[3] * 0.5;
            let aux: [f32; 3] = std::array::from_fn(|c| (1.0 - crate::colorprocs::oetf(b[c])) * aux_a);
            let ina = src[3];
            let inp: [f32; 3] = std::array::from_fn(|c| crate::colorprocs::oetf(src[c]) * ina);
            let alpha = aux_a + ina - aux_a * ina;
            let mut px = [0.0f32, 0.0, 0.0, alpha];
            for c in 0..3 {
                let perceptual = aux[c] + inp[c] * (1.0 - aux_a);
                // 之後的 gamma / add / multiply 作用在非預乘的線性值上(與 GIMP 的輸出比對確認)。
                let linear = if alpha > 0.0 { crate::colorprocs::eotf(perceptual / alpha) } else { 0.0 };
                let g = pow_signed(linear, 0.4545);
                let m = (g - 0.5) * contrast + 0.5;
                px[c] = pow_signed(m, 2.2);
            }
            v.push(px);
        }
        v
    })
}

// ───────────────────────── 迭代的 3×3 運算(Mean Curvature Blur、Noise Reduction)─────────────────────────

/// 讀出 `out` 向外 `n` 格的平面(`abyss` 決定圖層外的值),照 GEGL 的做法疊代 `n` 次:第 i 次算 `(w + 2(n−1−i)) × (h + 2(n−1−i))` 格,
/// 結果每次往左上移一格,最後 `(0, 0)` 起的 `w × h` 就是輸出。
fn iterate_3x3(win: &Win, out: Rect, n: u32, abyss: Abyss, step: fn(&[f32], usize, &mut [f32], usize, usize)) -> Vec<[f32; 4]> {
    let stride = (out.w + 2 * n) as usize;
    let rows = (out.h + 2 * n) as usize;
    let mut src = vec![0.0f32; stride * rows * 4];
    for j in 0..rows {
        for i in 0..stride {
            let p = win.get(out.x - n as i32 + i as i32, out.y - n as i32 + j as i32, abyss);
            src[(j * stride + i) * 4..][..4].copy_from_slice(&p);
        }
    }
    let mut dst = vec![0.0f32; stride * rows * 4];
    for it in 0..n as usize {
        let grow = (n as usize - 1 - it) * 2;
        step(&src, stride, &mut dst, out.w as usize + grow, out.h as usize + grow);
        std::mem::swap(&mut src, &mut dst);
    }
    (0..out.h as usize).flat_map(|j| (0..out.w as usize).map(move |i| (i, j))).map(|(i, j)| {
        let o = (j * stride + i) * 4;
        [src[o], src[o + 1], src[o + 2], src[o + 3]]
    }).collect()
}

/// `noise-reduction.c` 的 `process`:同一個緩衝區反覆就地處理,每次範圍縮一圈;輸出取離邊界 `n` 的部分。
fn reduce_noise(win: &Win, out: Rect, n: u32) -> Vec<[f32; 4]> {
    let stride = (out.w + 2 * n) as usize;
    let rows = (out.h + 2 * n) as usize;
    let mut buf = vec![0.0f32; stride * rows * 4];
    for j in 0..rows {
        for i in 0..stride {
            let p = win.get(out.x - n as i32 + i as i32, out.y - n as i32 + j as i32, Abyss::None);
            buf[(j * stride + i) * 4..][..4].copy_from_slice(&p);
        }
    }
    for it in 0..n as usize {
        let grow = (n as usize - 1 - it) * 2;
        noise_reduction_step(&mut buf, stride, out.w as usize + grow, out.h as usize + grow);
    }
    (0..out.h as usize).flat_map(|j| (0..out.w as usize).map(move |i| (i, j))).map(|(i, j)| {
        let o = ((j + n as usize) * stride + i + n as usize) * 4;
        [buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]
    }).collect()
}

/// 8 個鄰居(左上起列優先、不含中心)在 `src` 裡相對中心的偏移(以 f32 計)。
fn neighbour_offsets(stride: usize) -> [isize; 8] {
    let s = stride as isize;
    [-s - 1, -s, -s + 1, -1, 1, s - 1, s, s + 1].map(|o| o * 4)
}

/// `mean-curvature-blur.c` 的 `mean_curvature_flow`:每個顏色通道加 `0.25 · |∇| · 平均曲率`;alpha 照抄。
fn mean_curvature_flow(src: &[f32], stride: usize, dst: &mut [f32], w: usize, h: usize) {
    let o = neighbour_offsets(stride);
    for y in 0..h {
        for x in 0..w {
            let center = ((y + 1) * stride + x + 1) * 4;
            let at = |off: isize, c: usize| src[(center as isize + off) as usize + c] as f64;
            let d = (y * stride + x) * 4;
            for c in 0..3 {
                let (left, right, top, bottom) = (at(o[3], c), at(o[4], c), at(o[1], c), at(o[6], c));
                let (dx, dy) = (right - left, bottom - top);
                let magnitude = (dx * dx + dy * dy).sqrt();
                let cen = src[center + c] as f64;
                dst[d + c] = cen as f32;
                if magnitude != 0.0 {
                    let (dx2, dy2) = (dx * dx, dy * dy);
                    let dxx = right + left - 2.0 * cen;
                    let dyy = bottom + top - 2.0 * cen;
                    let dxy = 0.25 * (at(o[7], c) - at(o[2], c) - at(o[5], c) + at(o[0], c));
                    let n = dx2 * dyy + dy2 * dxx - 2.0 * dx * dy * dxy;
                    let den = (dx2 + dy2).powi(3).sqrt();
                    dst[d + c] += (0.25 * magnitude * (n / den)) as f32;
                }
            }
            dst[d + 3] = src[center + 3];
        }
    }
}

/// `noise-reduction.c` 的 `noise_reduction`:每個通道試著往 8 個鄰居各「抹」一半,只收下不讓任何一軸的二階差變大的,取平均。
/// GEGL 就地更新(`INPLACE`):後面的像素讀到左邊與上面剛算出的值。
fn noise_reduction_step(buf: &mut [f32], stride: usize, w: usize, h: usize) {
    let o = neighbour_offsets(stride);
    let metric = |before: f32, center: f32, after: f32| {
        let m = center * 2.0 - before - after;
        m * m
    };
    for y in 0..h {
        for x in 0..w {
            let center = ((y + 1) * stride + x + 1) * 4;
            for c in 0..3 {
                let at = |off: isize, c: usize| buf[(center as isize + off) as usize + c];
                let cen = buf[center + c];
                let reference: [f32; 4] = std::array::from_fn(|axis| metric(at(o[axis], c), cen, at(o[7 - axis], c)));
                let (mut sum, mut count) = (cen, 1);
                for dir in 0..8 {
                    let value = at(o[dir], c) * 0.5 + cen * 0.5;
                    let valid = (0..4).all(|axis| metric(at(o[axis], c), value, at(o[7 - axis], c)) <= reference[axis]);
                    if valid {
                        sum += value;
                        count += 1;
                    }
                }
                buf[center + c] = sum / count as f32;
            }
        }
    }
}

// ───────────────────────── 放射狀模糊 ─────────────────────────

/// 雙線性取一點(預乘、圖層外透明);座標以截斷取整,與 `get_pixel_color(gint x, …)` 收 `gfloat` 的行為相同。
fn bilinear_trunc(win: &Win, ix: f32, iy: f32) -> [f32; 4] {
    let (dx, dy) = (ix - ix.floor(), iy - iy.floor());
    let get = |x: f32, y: f32| premultiply(win.get(x as i32, y as i32, Abyss::None));
    let (p0, p1, p2, p3) = (get(ix, iy), get(ix + 1.0, iy), get(ix, iy + 1.0), get(ix + 1.0, iy + 1.0));
    std::array::from_fn(|c| {
        let (m0, m1) = (dy * (p2[c] - p0[c]) + p0[c], dy * (p3[c] - p1[c]) + p1[c]);
        dx * (m1 - m0) + m0
    })
}

const NOMINAL_NUM_IT: i32 = 100;

/// `motion-blur-circular.c`:沿以中心為圓心的弧取 `n` 個雙線性取樣平均(`n = max(⌈弧長⌉, 3)`,超過 100 的部分開根號)。
fn motion_blur_circular(args: &Args) -> TileFn {
    let angle = {
        let mut a = arg(args, "angle", 5.0).to_radians();
        while a < 0.0 {
            a += std::f64::consts::TAU;
        }
        a
    };
    let (rx, ry) = (arg(args, "center-x", 0.5), arg(args, "center-y", 0.5));
    pixelwise(move |win, x, y| {
        let l = win.layer;
        let (cx, cy) = (l.x as f64 + rx * l.w as f64, l.y as f64 + ry * l.h as f64);
        let (xr, yr) = (x as f64 - cx, y as f64 - cy);
        let radius = (xr * xr + yr * yr).sqrt();
        let mut n = ((radius * angle * 1.41).ceil() as i32).max(3);
        if n > NOMINAL_NUM_IT {
            n = NOMINAL_NUM_IT + ((n - NOMINAL_NUM_IT) as f64).sqrt() as i32;
        }
        let phi_base = if xr.abs() > 0.00001 {
            let p = (yr / xr).atan();
            if xr < 0.0 { std::f64::consts::PI + p } else { p }
        } else if yr >= 0.0 {
            std::f64::consts::FRAC_PI_2
        } else {
            -std::f64::consts::FRAC_PI_2
        };
        let (phi_start, phi_step) = (phi_base + angle / 2.0, angle / n as f64);
        let (mut sum, mut count) = ([0.0f32; 4], 0);
        for i in 0..n {
            let phi = phi_start - i as f64 * phi_step;
            let (s, c) = ((phi.sin()) as f32, (phi.cos()) as f32);
            // 原始碼的 `gfloat ix = center_x + radius * c_val` 以 `double` 算完才轉 `float`,邊緣取樣算不算在圖內看這個。
            let (ix, iy) = ((cx + radius * f64::from(c)) as f32, (cy + radius * f64::from(s)) as f32);
            if ix >= l.x as f32 && ix < (l.x + l.w as i32) as f32 && iy >= l.y as f32 && iy < (l.y + l.h as i32) as f32 {
                let p = bilinear_trunc(win, ix, iy);
                for k in 0..4 {
                    sum[k] += p[k];
                }
                count += 1;
            }
        }
        if count == 0 {
            premultiply(win.get(x, y, Abyss::None))
        } else {
            sum.map(|v| v / count as f32)
        }
    })
    .into_premultiplied()
}

/// `motion-blur-zoom.c`:沿著指向中心的線段(長度 = 距離 · factor)取 `xy_len` 個雙線性取樣平均。
fn motion_blur_zoom(args: &Args) -> TileFn {
    let factor = arg(args, "factor", 0.1) as f32;
    let (rx, ry) = (arg(args, "center-x", 0.5), arg(args, "center-y", 0.5));
    pixelwise(move |win, x, y| {
        let l = win.layer;
        let (cx, cy) = ((l.x as f64 + rx * l.w as f64) as f32, (l.y as f64 + ry * l.h as f64) as f32);
        let (xs, ys) = (x as f32, y as f32);
        let (xe, ye) = (xs + (cx - xs) * factor, ys + (cy - ys) * factor);
        let dist = (((xe - xs).powi(2) + (ye - ys).powi(2)).sqrt() + 1.0).ceil() as i32;
        let mut len = dist.max(3);
        if len > NOMINAL_NUM_IT {
            len = (NOMINAL_NUM_IT + ((len - NOMINAL_NUM_IT) as f32).sqrt() as i32).min(200);
        }
        let inv = 1.0 / len as f32;
        let (dxx, dyy) = ((xe - xs) * inv, (ye - ys) * inv);
        let (mut ix, mut iy) = (xs, ys);
        let mut sum = [0.0f32; 4];
        for _ in 0..len {
            let p = bilinear_trunc(win, ix, iy);
            for k in 0..4 {
                sum[k] += p[k];
            }
            ix += dxx;
            iy += dyy;
        }
        sum.map(|v| v * inv)
    })
    .into_premultiplied()
}

/// 運算結果是預乘值時,包成輸出前還原的 `TileFn`。
trait IntoPremultiplied {
    fn into_premultiplied(self) -> TileFn;
}

impl IntoPremultiplied for TileFn {
    fn into_premultiplied(self) -> TileFn {
        Box::new(move |win, out| self(win, out).into_iter().map(unpremultiply).collect())
    }
}

// ───────────────────────── 取樣器與扭曲 ─────────────────────────

#[derive(Clone, Copy)]
pub(super) enum Sampler {
    Nearest,
    Linear,
    /// BC 三次(B、C)。
    Cubic(f32, f32),
    /// `crate::halo`(沒有 Jacobian:這些運算呼叫取樣器時 `scale` 是 NULL)。
    NoHalo,
    LoHalo,
}

const CUBIC: Sampler = Sampler::Cubic(0.5, 0.25);

/// `GeglSamplerType`:nearest 0、linear 1、cubic 2、nohalo 3、lohalo 4。
pub(super) fn sampler_of(v: f64) -> Sampler {
    match v as i64 {
        0 => Sampler::Nearest,
        1 => Sampler::Linear,
        3 => Sampler::NoHalo,
        4 => Sampler::LoHalo,
        _ => CUBIC,
    }
}

fn cubic_kernel(x: f32, b: f32, c: f32) -> f32 {
    let ax = x.abs();
    let (x2, x3) = (ax * ax, ax * ax * ax);
    if ax > 2.0 {
        0.0
    } else if ax < 1.0 {
        ((12.0 - 9.0 * b - 6.0 * c) * x3 + (-18.0 + 12.0 * b + 6.0 * c) * x2 + (6.0 - 2.0 * b)) / 6.0
    } else {
        ((-b - 6.0 * c) * x3 + (6.0 * b + 30.0 * c) * x2 + (-12.0 * b - 48.0 * c) * ax + (8.0 * b + 24.0 * c)) / 6.0
    }
}

/// `gegl_sampler_get`:`(x, y)` 是像素邊角座標(像素 i 的中心是 i + ½);在預乘值上內插,回傳非預乘。
pub(super) fn sample(win: &Win, x: f64, y: f64, s: Sampler, abyss: Abyss) -> [f32; 4] {
    let (x, y) = (if x.is_finite() { x } else { 0.0 }, if y.is_finite() { y } else { 0.0 });
    let (fx, fy) = (x - 0.5, y - 0.5);
    let (ix, iy) = (fx.floor() as i32, fy.floor() as i32);
    let (tx, ty) = ((fx - ix as f64) as f32, (fy - iy as f64) as f32);
    let weights = |t: f32, taps: &[i32], kernel: &dyn Fn(f32) -> f32| -> Vec<(i32, f32)> { taps.iter().map(|&i| (i, kernel(t - i as f32))).collect() };
    match s {
        Sampler::Nearest => win.get(x.floor() as i32, y.floor() as i32, abyss),
        Sampler::Linear => {
            let (wx, wy) = (weights(tx, &[0, 1], &|d| 1.0 - d.abs()), weights(ty, &[0, 1], &|d| 1.0 - d.abs()));
            unpremultiply(combine(win, ix, iy, &wx, &wy, abyss))
        }
        Sampler::NoHalo | Sampler::LoHalo => {
            let get = |i: i32, j: i32| premultiply(win.get(i, j, abyss));
            let p = if matches!(s, Sampler::NoHalo) { crate::halo::nohalo(&get, x, y, None) } else { crate::halo::lohalo(&get, x, y, None) };
            unpremultiply(p)
        }
        Sampler::Cubic(b, c) => {
            let (wx, wy) = (weights(tx, &[-1, 0, 1, 2], &|d| cubic_kernel(d, b, c)), weights(ty, &[-1, 0, 1, 2], &|d| cubic_kernel(d, b, c)));
            unpremultiply(combine(win, ix, iy, &wx, &wy, abyss))
        }
    }
}

/// GEGL 的 `gegl_sampler_get` 帶 `scale`(`gegl_sampler_compute_scale` 的結果):`m` 是 `[a, b, c, d]` =
/// `scale->coeff`(來源座標對目的座標的偏微分,列優先)。NoHalo / LoHalo 拿它做面積濾波;linear / cubic 在任一方向
/// 放大率 ≥ 2 時改成超取樣平均(`gegl-sampler-private.h` 的 `_gegl_sampler_box_get`)。
pub(super) fn sample_scaled(win: &Win, x: f64, y: f64, s: Sampler, abyss: Abyss, m: [f64; 4]) -> [f32; 4] {
    let (x, y) = (if x.is_finite() { x } else { 0.0 }, if y.is_finite() { y } else { 0.0 });
    let max = match s {
        Sampler::Nearest => return sample(win, x, y, s, abyss),
        Sampler::Linear => 4,
        Sampler::Cubic(..) => 5,
        Sampler::NoHalo | Sampler::LoHalo => {
            let get = |i: i32, j: i32| premultiply(win.get(i, j, abyss));
            let f = if matches!(s, Sampler::NoHalo) { crate::halo::nohalo } else { crate::halo::lohalo };
            return unpremultiply(f(&get, x, y, Some(m)));
        }
    };
    let [a, b, c, d] = m;
    let (u2, v2) = (a * a + c * c, b * b + d * d);
    if !(u2 >= 4.0 || v2 >= 4.0) {
        return sample(win, x, y, s, abyss);
    }
    let count = |n2: f64| (n2.sqrt().floor() as i64).clamp(1, max);
    let (nu, nv) = (count(u2), count(v2));
    let (udx, udy) = (a / nu as f64, c / nu as f64);
    let (vdx, vdy) = (b / nv as f64, d / nv as f64);
    let (mut x0, mut y0) = (x - (a - udx + b - vdx) / 2.0, y - (c - udy + d - vdy) / 2.0);
    let mut sum = [0.0f32; 4];
    for _ in 0..nv {
        let (mut px, mut py) = (x0, y0);
        for _ in 0..nu {
            let p = premultiply(sample(win, px, py, s, abyss));
            for k in 0..4 {
                sum[k] += p[k];
            }
            px += udx;
            py += udy;
        }
        x0 += vdx;
        y0 += vdy;
    }
    unpremultiply(sum.map(|v| v / (nu * nv) as f32))
}

/// `gegl_sampler_compute_scale`:`unmap` 是目的座標到來源座標,在 (x, y) 四周半個像素處求差。
pub(super) fn compute_scale(unmap: impl Fn(f64, f64) -> (f64, f64), x: f64, y: f64) -> [f64; 4] {
    let diff = |p: (f64, f64), q: (f64, f64)| (p.0 as f32 - q.0 as f32, p.1 as f32 - q.1 as f32);
    let h = diff(unmap(x + 0.5, y), unmap(x - 0.5, y));
    let v = diff(unmap(x, y + 0.5), unmap(x, y - 0.5));
    [h.0 as f64, v.0 as f64, h.1 as f64, v.1 as f64]
}

fn combine(win: &Win, ix: i32, iy: i32, wx: &[(i32, f32)], wy: &[(i32, f32)], abyss: Abyss) -> [f32; 4] {
    let mut sum = [0.0f32; 4];
    for &(j, ky) in wy {
        for &(i, kx) in wx {
            // 超出整數範圍的取樣點(碎形的發散點)權重全是 0、結果透明,同 GIMP;這裡只要索引不溢位。
            let p = premultiply(win.get(ix.saturating_add(i), iy.saturating_add(j), abyss));
            for c in 0..4 {
                sum[c] += p[c] * kx * ky;
            }
        }
    }
    sum
}

fn abyss_of(args: &Args, name: &str, default: f64) -> Abyss {
    Abyss::from_arg(arg(args, name, default))
}

/// IEEE `remainder`(商取最近偶數)。
fn remainder(x: f64, y: f64) -> f64 {
    x - y * (x / y).round_ties_even()
}

/// `ripple.c`:沿 `angle` 方向的波(sine / triangle / sawtooth)把取樣點位移 `shift`。Tileable 時調整週期與角度讓左右、上下接得起來。
fn ripple(args: &Args) -> TileFn {
    let (amplitude0, period0, phi) = (arg(args, "amplitude", 25.0), arg(args, "period", 200.0), arg(args, "phi", 0.0));
    let (angle0, wave, tileable) = (arg(args, "angle", 0.0).to_radians(), arg(args, "wave-type", 0.0) as i64, arg(args, "tileable", 0.0) != 0.0);
    let sampler = sampler_of(arg(args, "sampler-type", 2.0));
    let abyss = abyss_of(args, "abyss-policy", 0.0);
    Box::new(move |win, out| {
        let (mut angle, mut period, mut amplitude) = (angle0, period0, amplitude0);
        if period < 0.0001 {
            period = 1.0;
            amplitude = 0.0;
        }
        if tileable {
            let (w, h) = (win.layer.w as f64, win.layer.h as f64);
            let n = (angle.cos() * w / period).round();
            let m = (angle.sin() * h / period).round();
            let n = if n == 0.0 && m == 0.0 {
                amplitude = 0.0;
                1.0
            } else {
                n
            };
            angle = (m * w).atan2(h * n);
            period = ((h * h * w * w) / (n * n * h * h + m * m * w * w)).sqrt();
        }
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                let nx = x as f64 * angle.cos() - y as f64 * angle.sin();
                let shift = match wave {
                    2 => {
                        let mut lambda = remainder(nx + period / 2.0 - phi * period, period);
                        if lambda < 0.0 {
                            lambda += period;
                        }
                        amplitude * ((lambda / period) * 2.0 - 1.0)
                    }
                    1 => {
                        let mut lambda = remainder(nx + period * 3.0 / 4.0 - phi * period, period);
                        if lambda < 0.0 {
                            lambda += period;
                        }
                        amplitude * (((lambda / period) * 4.0 - 2.0).abs() - 1.0)
                    }
                    _ => amplitude * (std::f64::consts::TAU * nx / period + std::f64::consts::TAU * phi).sin(),
                };
                v.push(sample(win, x as f64 + shift * angle.sin(), y as f64 + shift * angle.cos(), sampler, abyss));
            }
        }
        v
    })
}

/// `waves.c`:以中心為圓心的同心波,位移 `amplitude · sin(2π · r / period + 2π · phi)`;`aspect` 把圓壓成橢圓。
fn waves(args: &Args) -> TileFn {
    let (rx, ry) = (arg(args, "x", 0.5), arg(args, "y", 0.5));
    let (amplitude, period, phi, aspect) = (arg(args, "amplitude", 25.0), arg(args, "period", 100.0), arg(args, "phi", 0.0), arg(args, "aspect", 1.0));
    let sampler = sampler_of(arg(args, "sampler-type", 2.0));
    let abyss = if arg(args, "clamp", 0.0) != 0.0 { Abyss::Clamp } else { Abyss::None };
    let (scale_x, scale_y) = if aspect > 1.0 { (1.0, aspect) } else if aspect < 1.0 { (1.0 / aspect, 1.0) } else { (1.0, 1.0) };
    pixelwise(move |win, x, y| {
        let l = win.layer;
        let (px, py) = (rx * l.w as f64, ry * l.h as f64);
        let (dx, dy) = ((x as f64 - px) * scale_x, (y as f64 - py) * scale_y);
        let radius = if dx == 0.0 && dy == 0.0 { 0.000001 } else { (dx * dx + dy * dy).sqrt() };
        let shift = amplitude * (std::f64::consts::TAU * radius / period + std::f64::consts::TAU * phi).sin();
        let (ux, uy) = (dx / radius, dy / radius);
        sample(win, x as f64 + (shift + ux) / scale_x, y as f64 + (shift + uy) / scale_y, sampler, abyss)
    })
}

/// `whirl-pinch.c` 的 `calc_undistorted_coords`。
#[allow(clippy::too_many_arguments)]
fn whirl_pinch_coords(wx: f64, wy: f64, (cx, cy): (f64, f64), (sx, sy): (f64, f64), whirl: f64, pinch: f64, wpradius: f64) -> (f64, f64) {
    let radius = cx.max(cy);
    let radius2 = radius * radius * wpradius;
    let (mut dx, mut dy) = ((wx - cx) * sx, (wy - cy) * sy);
    let d = dx * dx + dy * dy;
    if d < radius2 && d > 0.0 {
        let dist = (d / wpradius).sqrt() / radius;
        let factor = (std::f64::consts::FRAC_PI_2 * dist).sin().powf(-pinch);
        dx *= factor;
        dy *= factor;
        let f = 1.0 - dist;
        let ang = whirl * f * f;
        let (sina, cosa) = ang.sin_cos();
        ((cosa * dx - sina * dy) / sx + cx, (sina * dx + cosa * dy) / sy + cy)
    } else {
        (wx, wy)
    }
}

/// `whirl-pinch.c`:圓內旋轉(`whirl` 度,越靠近邊緣越小)與收縮 / 膨脹(`pinch`);圓的半徑是 `max(寬, 高) / 2 · √radius`。
/// `scale_y = 寬 / 高`(原始碼如此)。
fn whirl_pinch(args: &Args) -> TileFn {
    let (whirl, pinch, radius) = (arg(args, "whirl", 90.0).to_radians(), arg(args, "pinch", 0.0), arg(args, "radius", 1.0));
    pixelwise(move |win, x, y| {
        let l = win.layer;
        let center = (l.w as f64 / 2.0, l.h as f64 / 2.0);
        let scale = (1.0, l.w as f64 / l.h as f64);
        let unmap = |u, v| whirl_pinch_coords(u, v, center, scale, whirl, pinch, radius);
        let (lx, ly) = ((x - l.x) as f64, (y - l.y) as f64);
        let (ux, uy) = unmap(lx, ly);
        sample_scaled(win, ux + l.x as f64, uy + l.y as f64, Sampler::NoHalo, Abyss::Clamp, compute_scale(unmap, lx, ly))
    })
}

/// `spherize.c`:把影像貼到球冠上(取樣點比像素更靠近中心 = 中間放大;`mode`:0 radial、1 horizontal、2 vertical),`angle-of-view` > 0 時有透視;`amount` < 0 是反向。
fn spherize(args: &Args) -> TileFn {
    let mode = arg(args, "mode", 0.0) as i64;
    let (aov, curvature, amount) = (arg(args, "angle-of-view", 0.0), arg(args, "curvature", 1.0), arg(args, "amount", 1.0));
    let sampler = sampler_of(arg(args, "sampler-type", 1.0));
    const EPS: f64 = 1e-10;
    Box::new(move |win, out| {
        let l = win.layer;
        let nop = curvature.abs() < EPS || amount.abs() < EPS || match mode {
            0 => l.w < 2 || l.h < 2,
            1 => l.w < 2,
            _ => l.h < 2,
        };
        let (cx, cy) = (l.x as f64 + l.w as f64 / 2.0, l.y as f64 + l.h as f64 / 2.0);
        let dx = if mode <= 1 { 2.0 / (l.w as f64 - 1.0) } else { 0.0 };
        let dy = if mode == 0 || mode == 2 { 2.0 / (l.h as f64 - 1.0) } else { 0.0 };
        let coangle2 = (180.0 - aov).max(0.01) * std::f64::consts::PI / 360.0;
        let f = coangle2.tan();
        let sgn = if curvature > 0.0 { 1.0 } else { -1.0 };
        let a = curvature.abs() * coangle2;
        let r = 1.0 / a.sin();
        let p = sgn * r * a.cos();
        let (f2, r2, r_inv, f_p, a_inv) = (f * f, r * r, 1.0 / r, f + p, 1.0 / a);
        let (f_p2, f_pf) = (f_p * f_p, f_p * f);
        let (perspective, inverse, factor) = (aov > EPS, amount < 0.0, amount.abs());
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for j in out.y..out.y + out.h as i32 {
            for i in out.x..out.x + out.w as i32 {
                let (x, y) = (dx * (i as f64 + 0.5 - cx), dy * (j as f64 + 0.5 - cy));
                let d2 = (x * x + y * y) as f32 as f64;
                if !nop && d2 > EPS && d2 < 1.0 - EPS {
                    let d = d2.sqrt();
                    let mut src_d = d;
                    if !inverse {
                        let d2_f2 = d2 + f2;
                        if perspective {
                            src_d = (f_pf - sgn * (d2_f2 * r2 - f_p2 * d2).sqrt()) * d / d2_f2;
                        }
                        src_d = (std::f64::consts::FRAC_PI_2 - (src_d * r_inv).acos()) * a_inv;
                    } else {
                        src_d = r * (std::f64::consts::FRAC_PI_2 - src_d * a).cos();
                        if perspective {
                            src_d = f * src_d / (f_p - sgn * (r2 - src_d * src_d).sqrt());
                        }
                    }
                    if factor < 1.0 {
                        src_d = d + (src_d - d) * factor;
                    }
                    let sx = if dx != 0.0 { cx + src_d * x / (dx * d) } else { i as f64 + 0.5 };
                    let sy = if dy != 0.0 { cy + src_d * y / (dy * d) } else { j as f64 + 0.5 };
                    v.push(sample(win, sx, sy, sampler, Abyss::None));
                } else {
                    v.push(win.raw(i, j));
                }
            }
        }
        v
    })
}

/// `polar-coordinates.c` 的 `calc_undistorted_coords`;回傳取樣座標,落在圖層外是 `None`。
fn polar_coords(args: &Args, (w, h): (u32, u32), wx: f64, wy: f64, (cen_x, cen_y): (f64, f64)) -> Option<(f64, f64)> {
    use std::f64::consts::PI;
    let (circle, angl) = (arg(args, "depth", 100.0), arg(args, "angle", 0.0) / 180.0 * PI);
    let (to_polar, bw, top) = (arg(args, "polar", 1.0) != 0.0, arg(args, "bw", 0.0) != 0.0, arg(args, "top", 1.0) != 0.0);
    let (x2, y2) = (w as f64, h as f64);
    let (xdiff, ydiff) = (x2, y2);
    let (xm, ym) = (xdiff / 2.0, ydiff / 2.0);
    let (x_calc, y_calc);
    if to_polar {
        let phi = if wx >= cen_x {
            if wy > cen_y {
                PI - ((wx - cen_x) / (wy - cen_y)).atan()
            } else if wy < cen_y {
                ((wx - cen_x) / (cen_y - wy)).atan()
            } else {
                PI / 2.0
            }
        } else if wy < cen_y {
            2.0 * PI - ((cen_x - wx) / (cen_y - wy)).atan()
        } else if wy > cen_y {
            PI + ((cen_x - wx) / (wy - cen_y)).atan()
        } else {
            1.5 * PI
        };
        let r = ((wx - cen_x).powi(2) + (wy - cen_y).powi(2)).sqrt();
        let m = if wx != cen_x { ((wy - cen_y) / (wx - cen_x)).abs() } else { 0.0 };
        let (xmax, ymax);
        if m <= y2 / x2 {
            if wx == cen_x {
                xmax = 0.0;
                ymax = cen_y;
            } else {
                xmax = cen_x;
                ymax = m * xmax;
            }
        } else {
            ymax = cen_y;
            xmax = ymax / m;
        }
        let mut rmax = (xmax * xmax + ymax * ymax).sqrt();
        let t = if cen_y < cen_x { cen_y } else { cen_x };
        rmax = (rmax - t) / 100.0 * (100.0 - circle) + t;
        let phi = (phi + angl) % (2.0 * PI);
        x_calc = if bw { x2 - 1.0 - (x2 - 1.0) / (2.0 * PI) * phi } else { (x2 - 1.0) / (2.0 * PI) * phi };
        y_calc = if top { y2 / rmax * r } else { y2 - y2 / rmax * r };
    } else {
        let phi = (2.0 * PI) * (if bw { x2 - wx } else { wx }) / xdiff;
        let phi = (phi + angl) % (2.0 * PI);
        let phi2 = if phi >= 1.5 * PI {
            2.0 * PI - phi
        } else if phi >= PI {
            phi - PI
        } else if phi >= 0.5 * PI {
            PI - phi
        } else {
            phi
        };
        let xx = phi2.tan();
        let m = if xx != 0.0 { 1.0 / xx } else { 0.0 };
        let (xmax, ymax);
        if m <= ydiff / xdiff {
            if phi2 == 0.0 {
                xmax = 0.0;
                ymax = ym;
            } else {
                xmax = xm;
                ymax = m * xmax;
            }
        } else {
            ymax = ym;
            xmax = ymax / m;
        }
        let mut rmax = (xmax * xmax + ymax * ymax).sqrt();
        let t = if ym < xm { ym } else { xm };
        rmax = (rmax - t) / 100.0 * (100.0 - circle) + t;
        let r = if top { rmax * (wy / ydiff) } else { rmax * ((y2 - wy) / ydiff) };
        let (xx, yy) = (r * phi2.sin(), r * phi2.cos());
        if phi >= 1.5 * PI {
            x_calc = xm - xx;
            y_calc = ym - yy;
        } else if phi >= PI {
            x_calc = xm - xx;
            y_calc = ym + yy;
        } else if phi >= 0.5 * PI {
            x_calc = xm + xx;
            y_calc = ym + yy;
        } else {
            x_calc = xm + xx;
            y_calc = ym - yy;
        }
    }
    let (xi, yi) = ((x_calc + 0.5) as i64, (y_calc + 0.5) as i64);
    (xi >= 0 && xi < w as i64 && yi >= 0 && yi < h as i64).then_some((x_calc, y_calc))
}

/// `polar-coordinates.c`:直角 ↔ 極座標。圖層外的結果是透明。
fn polar_coordinates(args: &Args) -> TileFn {
    let args = args.clone();
    pixelwise(move |win, x, y| {
        let l = win.layer;
        let center = if arg(&args, "middle", 1.0) != 0.0 { ((l.w / 2) as f64, (l.h / 2) as f64) } else { (arg(&args, "pole-x", 0.0), arg(&args, "pole-y", 0.0)) };
        match polar_coords(&args, (l.w, l.h), (x - l.x) as f64, (y - l.y) as f64, center) {
            Some((px, py)) => sample(win, px + l.x as f64, py + l.y as f64, Sampler::NoHalo, Abyss::None),
            None => [0.0; 4],
        }
    })
}

// ───────────────────────── Light and Shadow ─────────────────────────

/// `vignette.c`:到中心的距離(依形狀、比例、擠壓、旋轉)經 `radius`、`softness`、`gamma` 變成強度,把像素往顏色混(預乘線性)。
fn vignette(args: &Args) -> TileFn {
    let shape = arg(args, "shape", 0.0) as i64;
    let color = premultiply(color_arg(args, "color"));
    let (radius, softness, gamma) = (arg(args, "radius", 1.2) as f32, arg(args, "softness", 0.8) as f32, (arg(args, "gamma", 2.0) as f32).max(0.0001));
    let (proportion, squeeze) = (arg(args, "proportion", 1.0) as f32, arg(args, "squeeze", 0.0) as f32);
    let (rx, ry, rotation) = (arg(args, "x", 0.5), arg(args, "y", 0.5), arg(args, "rotation", 0.0));
    pixelwise(move |win, x, y| {
        let l = win.layer;
        let aspect_to_scale = |a: f32| {
            if a == 0.0 { 1.0 } else if a > 0.0 { (a * std::f32::consts::FRAC_PI_2).tan() + 1.0 } else { 1.0 / ((-a * std::f32::consts::FRAC_PI_2).tan() + 1.0) }
        };
        let mut scale = l.w as f32 / l.h as f32;
        scale = scale * proportion + 1.0 * (1.0 - proportion);
        scale *= aspect_to_scale(squeeze);
        let mut length = l.w as f32 / 2.0;
        if scale > 1.0 {
            length /= scale;
        }
        let radius0 = radius * (1.0 - softness);
        let mut rdiff = radius - radius0;
        if rdiff.abs() < 0.0001 {
            rdiff = 0.0001;
        }
        let midx = (l.x as f64 + l.w as f64 * rx) as i32;
        let midy = (l.y as f64 + l.h as f64 * ry) as i32;
        let (sint, cost) = ((-rotation * (std::f64::consts::TAU / 360.0)).sin() as f32, (-rotation * (std::f64::consts::TAU / 360.0)).cos() as f32);
        let (fx, fy) = ((x - midx) as f32, (y - midy) as f32);
        let u = cost * fx - sint * fy + midx as f32;
        let v = sint * fx + cost * fy + midy as f32;
        let mut strength = if length == 0.0 {
            0.0
        } else {
            let (du, dv) = ((u - midx as f32).abs(), (v - midy as f32).abs());
            let s = match shape {
                0 => ((u - midx as f32) / scale).hypot(v - midy as f32),
                1 => (du / scale).max(dv),
                2 => du / scale + dv,
                3 => dv,
                _ => du / scale,
            };
            (s / length - radius0) / rdiff
        };
        strength = strength.clamp(0.0, 1.0);
        if gamma > 1.9999 && gamma < 2.0001 {
            strength *= strength;
        } else if gamma != 1.0 {
            strength = strength.powf(gamma);
        }
        let p = premultiply(win.raw(x, y));
        unpremultiply(std::array::from_fn(|c| p[c] * (1.0 - strength) + color[c] * strength))
    })
}

/// 輸出矩形 `r` 平面上每個點的「鄰域最大(或最小)alpha」(`median-blur` 百分位 100 / 0,圖層外 alpha 0)。
fn grown_alpha(win: &Win, r: Rect, grow: i32, shape: i64) -> Vec<f32> {
    let radius = grow.abs();
    let outline: Vec<i32> = (0..=radius)
        .map(|i| match shape {
            0 => radius,
            2 => radius - i,
            _ => (((radius as f64 + 0.5).powi(2) - (i * i) as f64).sqrt()) as i32,
        })
        .collect();
    let mut v = Vec::with_capacity((r.w * r.h) as usize);
    for y in r.y..r.y + r.h as i32 {
        for x in r.x..r.x + r.w as i32 {
            if radius == 0 {
                v.push(win.get(x, y, Abyss::None)[3]);
                continue;
            }
            let mut best = if grow > 0 { 0.0f32 } else { 1.0 };
            for dy in -radius..=radius {
                let w = outline[dy.unsigned_abs() as usize];
                for dx in -w..=w {
                    let a = win.get(x + dx, y + dy, Abyss::None)[3];
                    best = if grow > 0 { best.max(a) } else { best.min(a) };
                }
            }
            v.push(best);
        }
    }
    v
}

fn drop_shadow_margin(args: &Args) -> u32 {
    let blur = (arg(args, "radius", 10.0).max(0.0) * 4.0).ceil() as u32;
    blur + arg(args, "grow-radius", 0.0).abs() as u32 + arg(args, "x", 20.0).abs().max(arg(args, "y", 20.0).abs()).ceil() as u32 + 1
}

/// `dropshadow.c`:輸入的 alpha → 擴張 / 收縮(`grow-radius`、`grow-shape`)→ 以顏色填 → 高斯模糊(σ = `radius`)→ 乘 `opacity` → 位移 (x, y) → 原圖蓋在上面。
fn drop_shadow(args: &Args) -> TileFn {
    let (dx, dy) = (arg(args, "x", 20.0).round() as i32, arg(args, "y", 20.0).round() as i32);
    let sigma = arg(args, "radius", 10.0).max(0.0);
    let (grow, shape) = (arg(args, "grow-radius", 0.0) as i32, arg(args, "grow-shape", 1.0) as i64);
    let color = color_arg(args, "color");
    let opacity = arg(args, "opacity", 0.5) as f32;
    let paint = gradient_paint(args);
    let k = gauss_kernel(sigma);
    Box::new(move |win, out| {
        let r = (k.len() / 2) as i32;
        let shifted = Rect::new(out.x - dx, out.y - dy, out.w, out.h);
        // 模糊要看到的範圍:位移後的輸出矩形再向外 r。
        let plane = Rect::new(shifted.x - r, shifted.y - r, shifted.w + 2 * r as u32, shifted.h + 2 * r as u32);
        let alpha = grown_alpha(win, plane, grow, shape);
        // `plane` 剛好是輸出矩形向外 r,所以卷積的有效範圍就是輸出矩形。
        let blurred = convolve_valid(&alpha, plane.w as usize, &k);
        let mut v = Vec::with_capacity(blurred.len());
        for (i, b) in blurred.iter().enumerate() {
            let (x, y) = (out.x + (i % out.w as usize) as i32, out.y + (i / out.w as usize) as i32);
            let color = paint_or(&paint, color, win, x, y);
            let a = b * color[3] * opacity;
            let shadow = premultiply([color[0], color[1], color[2], a]);
            let top = premultiply(win.raw(x, y));
            v.push(unpremultiply(std::array::from_fn(|c| top[c] + shadow[c] * (1.0 - top[3]))));
        }
        v
    })
}

/// `color-overlay.c`(`srgb` 關閉,線性值):顏色依自己的 alpha 蓋在輸入上,輸入的 alpha 不變。
fn color_overlay(args: &Args) -> TileFn {
    let c = color_arg(args, "value");
    pixelwise(move |win, x, y| {
        let p = win.raw(x, y);
        std::array::from_fn(|k| if k == 3 { p[3] } else { p[k] * (1.0 - c[3]) + c[k] * c[3] })
    })
}

/// 色標字串:每個色標是以空白分隔的數字,色標間用 `;`;第一個數是位置(0..1),最後一個是到下一個色標的中點(0..1)。
fn stops(args: &Args, name: &str, width: usize) -> Vec<Vec<f32>> {
    let Some(Value::String(text)) = args.get(name) else { return Vec::new() };
    text.split(';').map(|s| s.split_whitespace().filter_map(|v| v.parse().ok()).collect::<Vec<f32>>()).filter(|v| v.len() == width).collect()
}

/// 依色標在 `t` 取第 `k` 個值;中點把兩個色標間的一半移到該處。
fn stop_value(stops: &[Vec<f32>], k: usize, t: f32) -> f32 {
    let next = stops.iter().position(|s| s[0] > t).unwrap_or(stops.len());
    if next == 0 || next == stops.len() {
        return stops[next.min(stops.len() - 1)][k];
    }
    let (a, b) = (&stops[next - 1], &stops[next]);
    let (u, mid) = ((t - a[0]) / (b[0] - a[0]), a[a.len() - 1].clamp(0.01, 0.99));
    let u = if u < mid { 0.5 * u / mid } else { 0.5 + 0.5 * (u - mid) / (1.0 - mid) };
    a[k] + (b[k] - a[k]) * u
}

type Paint = Box<dyn Fn(&Win, i32, i32) -> [f32; 4] + Send + Sync>;

/// Photoshop 圖層樣式的漸層(GEGL 與 GIMP 沒有對應的運算,幾何依 Photoshop 合成圖推得):在指定的框(預設整個圖層)內,
/// 依型式算出每個像素的 sRGB 顏色與 alpha。色標之間線性內插,不做 Photoshop 的平滑度曲線。沒有色標時回 `None`。
fn gradient_paint(args: &Args) -> Option<Paint> {
    let colors = stops(args, "colors", 5);
    let alphas = stops(args, "alphas", 3);
    let shape = arg(args, "type", 0.0) as i64;
    let angle = arg(args, "angle", 90.0).to_radians() as f32;
    let scale = (arg(args, "scale", 100.0) / 100.0).max(0.01) as f32;
    let reverse = arg(args, "reverse", 0.0) != 0.0;
    let (ox, oy) = (arg(args, "offset-x", 0.0) as f32 / 100.0, arg(args, "offset-y", 0.0) as f32 / 100.0);
    // 框的參數另外命名:外框借用陰影濾鏡,那裡的 `x`、`y` 是位移。
    let frame = ["frame-x", "frame-y", "frame-width", "frame-height"].map(|name| arg(args, name, 0.0) as f32);
    if colors.is_empty() {
        return None;
    }
    Some(Box::new(move |win, x, y| {
        let [fx, fy, mut w, mut h] = frame;
        if w <= 0.0 || h <= 0.0 {
            (w, h) = (win.layer.w as f32, win.layer.h as f32);
        }
        let dx = x as f32 + 0.5 - (fx + w * (0.5 + ox));
        let dy = y as f32 + 0.5 - (fy + h * (0.5 + oy));
        let (sin, cos) = angle.sin_cos();
        // 漸層軸的長度:通過中心、沿角度的直線被框裁出的長度;`u`、`v` 是沿軸與垂直軸的距離。
        let half = 0.5 * (w / cos.abs().max(1e-6)).min(h / sin.abs().max(1e-6)) * scale;
        let (u, v) = (dx * cos - dy * sin, dx * sin + dy * cos);
        let t = match shape {
            1 => dx.hypot(dy) / half,
            2 => ((-dy).atan2(dx) - angle).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU,
            3 => u.abs() / half,
            4 => (u.abs() + v.abs()) / half,
            _ => 0.5 + u / (2.0 * half),
        }
        .clamp(0.0, 1.0);
        let t = if reverse { 1.0 - t } else { t };
        let a = if alphas.is_empty() { 1.0 } else { stop_value(&alphas, 1, t) };
        std::array::from_fn(|k| if k == 3 { a } else { stop_value(&colors, k + 1, t) })
    }))
}

/// 漸層覆蓋:漸層蓋在圖層上,alpha 不動(在 sRGB 值上混合)。
fn gradient_overlay(args: &Args) -> TileFn {
    let paint = gradient_paint(args);
    pixelwise(move |win, x, y| {
        let p = win.raw(x, y);
        let Some(c) = paint.as_ref().map(|f| f(win, x, y)) else { return p };
        std::array::from_fn(|k| if k == 3 { p[3] } else { p[k] * (1.0 - c[3]) + c[k] * c[3] })
    })
}

/// 外框用漸層上色時的每像素顏色(線性值);沒有色標時用固定顏色。
fn paint_or(paint: &Option<Paint>, solid: [f32; 4], win: &Win, x: i32, y: i32) -> [f32; 4] {
    let Some(f) = paint else { return solid };
    let c = f(win, x, y);
    [crate::colorprocs::eotf(c[0]), crate::colorprocs::eotf(c[1]), crate::colorprocs::eotf(c[2]), c[3]]
}

fn inner_glow_margin(args: &Args) -> u32 {
    let blur = (arg(args, "radius", 7.5).clamp(0.0, 40.0) * 4.0).ceil() as u32;
    blur + arg(args, "grow-radius", 4.0).abs() as u32 + arg(args, "x", 0.0).abs().max(arg(args, "y", 0.0).abs()).ceil() as u32 + 2
}

/// `inner-glow.c`:alpha 向內縮(`median-blur` 百分位 0)→ 高斯模糊 → 位移 → 原圖扣掉它(`src-out`)→ 填色 → 乘不透明度 →
/// 半徑 1 的中值(alpha 取百分位 `cover`)。結果只有光暈本身,由濾鏡的混合模式蓋回圖層。
fn inner_glow(args: &Args) -> TileFn {
    let (dx, dy) = (arg(args, "x", 0.0).round() as i32, arg(args, "y", 0.0).round() as i32);
    let sigma = arg(args, "radius", 7.5).clamp(0.0, 40.0);
    let (grow, shape) = (arg(args, "grow-radius", 4.0).clamp(1.0, 30.0) as i32, arg(args, "grow-shape", 1.0) as i64);
    let color = color_arg(args, "value");
    let opacity = arg(args, "opacity", 1.2).clamp(0.0, 2.0) as f32;
    let cover = arg(args, "cover", 60.0).clamp(50.0, 100.0) / 100.0;
    let paint = gradient_paint(args);
    let outline: Vec<i32> = (0..=grow)
        .map(|i| match shape {
            0 => grow,
            2 => grow - i,
            _ => (((grow as f64 + 0.5).powi(2) - (i * i) as f64).sqrt()) as i32,
        })
        .collect();
    // `gegl:gaussian-blur` 的延伸範圍(約 4σ)。
    let reach = (sigma * 4.0).ceil() as i32 + 1;
    Box::new(move |win, out| {
        let r = reach;
        let wide = Rect::new(out.x - 1, out.y - 1, out.w + 2, out.h + 2);
        let shifted = Rect::new(wide.x - dx, wide.y - dy, wide.w, wide.h);
        let plane = Rect::new(shifted.x - r, shifted.y - r, shifted.w + 2 * r as u32, shifted.h + 2 * r as u32);
        let mut shrunk = Vec::with_capacity((plane.w * plane.h) as usize);
        for y in plane.y..plane.y + plane.h as i32 {
            for x in plane.x..plane.x + plane.w as i32 {
                // 模糊的輸入是中值的結果,範圍就是圖層;外面是透明(`abyss-policy` NONE),所以圖層邊緣也有光暈。
                let l = win.layer;
                let inside = x >= l.x && y >= l.y && x < l.x + l.w as i32 && y < l.y + l.h as i32;
                let mut least = if inside { 1.0f32 } else { 0.0 };
                for oy in -grow..=grow {
                    let w = outline[oy.unsigned_abs() as usize];
                    for ox in -w..=w {
                        least = least.min(if inside { win.get(x + ox, y + oy, Abyss::Clamp)[3] } else { 0.0 });
                    }
                }
                shrunk.push(least);
            }
        }
        let mut soft: Vec<[f32; 4]> = shrunk.iter().map(|&a| [0.0, 0.0, 0.0, a]).collect();
        super::gblur::blur_abyss_none(&mut soft, plane.w as usize, plane.h as usize, sigma as f32, sigma as f32);
        let blurred: Vec<[f32; 4]> = soft
            .chunks_exact(plane.w as usize)
            .skip(r as usize)
            .take(shifted.h as usize)
            .flat_map(|row| row[r as usize..][..shifted.w as usize].iter().copied())
            .collect();
        let glow: Vec<[f32; 4]> = blurred
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let (x, y) = (wide.x + (i % wide.w as usize) as i32, wide.y + (i / wide.w as usize) as i32);
                let p = win.get(x, y, Abyss::None);
                let color = paint_or(&paint, color, win, x, y);
                let a = (p[3] * (1.0 - b[3]) * opacity).clamp(0.0, 1.0);
                std::array::from_fn(|c| if c == 3 { a } else { p[c] * (1.0 - color[3]) + color[c] * color[3] })
            })
            .collect();
        // 中值的百分位:alpha 用 `cover`,顏色用 50%(以 alpha 加權)。
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in 0..out.h as usize {
            for x in 0..out.w as usize {
                let near: [[f32; 4]; 9] = std::array::from_fn(|n| glow[(y + n / 3) * wide.w as usize + x + n % 3]);
                v.push(std::array::from_fn(|c| {
                    let mut items = near.map(|p| (p[c], if c == 3 { 1.0 } else { p[3] }));
                    items.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                    let total: f32 = items.iter().map(|i| i.1).sum();
                    if total <= 0.0 {
                        return 0.0;
                    }
                    let need = total * if c == 3 { cover as f32 } else { 0.5 };
                    let mut sum = 0.0;
                    items.iter().find(|i| {
                        sum += i.1;
                        i.1 > 0.0 && sum >= need
                    })
                    .map_or(items[8].0, |i| i.0)
                }));
            }
        }
        v
    })
}

fn long_shadow_margin(args: &Args) -> u32 {
    match arg(args, "style", 0.0) as i64 {
        0 | 3 => arg(args, "length", 100.0).max(0.0).ceil() as u32 + 2,
        _ => WHOLE,
    }
}

/// `long-shadow.c`:每個像素往反方向逐列(主軸 1 格)取 alpha 的最大值(次軸線性內插)× 淡出,再和原圖依 `composition` 合成。
/// 角度:0° 向右、90° 向下(影像座標)。style:0 finite、1 infinite、2 fading(`midpoint` 是半衰距離)、3 fading (fixed length)。
fn long_shadow(args: &Args) -> TileFn {
    const EPS: f64 = 1e-6;
    let mut style = arg(args, "style", 0.0) as i64;
    let mut length = arg(args, "length", 100.0).max(0.0);
    let (midpoint, midpoint_rel) = (arg(args, "midpoint", 100.0), arg(args, "midpoint-rel", 0.5));
    let composition = arg(args, "composition", 0.0) as i64;
    let color = color_arg(args, "color");
    let theta = arg(args, "angle", 45.0).to_radians();
    if style == 3 && (length <= EPS || midpoint_rel <= EPS || midpoint_rel >= 1.0 - EPS) {
        if midpoint_rel <= EPS {
            length = 0.0;
        }
        style = 0;
    }
    let (ux, uy) = (theta.cos(), theta.sin());
    let m = ux.abs().max(uy.abs());
    let by_y = uy.abs() >= ux.abs();
    // 主軸每走一格,次軸走 minor_step。
    let (major_sign, minor_step) = if by_y { (uy.signum(), ux / uy.abs()) } else { (ux.signum(), uy / ux.abs()) };
    let proj = m * length;
    let height = proj.ceil() as i32;
    let remainder_w = (1.0 - (height as f64 - proj)) as f32;
    let gamma = if style == 3 { -std::f64::consts::LN_2 / midpoint_rel.ln() } else { 1.0 };
    let rate = if style == 3 { 1.0 / (proj + 1.0) } else if midpoint > EPS { 0.5f64.powf(1.0 / (m * midpoint)) } else { 0.0 };
    Box::new(move |win, out| {
        let alpha_at = |x: i32, y: i32| win.get(x, y, Abyss::None)[3];
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for py in out.y..out.y + out.h as i32 {
            for px in out.x..out.x + out.w as i32 {
                let input = win.raw(px, py);
                let mut shadow = input[3];
                let limit = match style {
                    0 | 3 => height,
                    _ => (win.layer.w.max(win.layer.h) as i32) + 1,
                };
                for k in 1..=limit {
                    let fade = match style {
                        0 => if k == height { remainder_w as f64 } else { 1.0 },
                        3 => (1.0 - (k as f64 * rate).powf(gamma)) * if k == height { remainder_w as f64 } else { 1.0 },
                        2 => rate.powi(k),
                        _ => 1.0,
                    } as f32;
                    if fade <= 1e-6 || shadow >= 1.0 {
                        break;
                    }
                    let along = k as f64 * minor_step;
                    let major = k * major_sign as i32;
                    let a = if by_y {
                        let sx = px as f64 - along;
                        let (x0, t) = (sx.floor() as i32, (sx - sx.floor()) as f32);
                        alpha_at(x0, py - major) * (1.0 - t) + alpha_at(x0 + 1, py - major) * t
                    } else {
                        let sy = py as f64 - along;
                        let (y0, t) = (sy.floor() as i32, (sy - sy.floor()) as f32);
                        alpha_at(px - major, y0) * (1.0 - t) + alpha_at(px - major, y0 + 1) * t
                    };
                    shadow = shadow.max(a * fade);
                }
                v.push(match composition {
                    1 => [color[0], color[1], color[2], shadow * color[3]],
                    2 => [color[0], color[1], color[2], (shadow - input[3]).max(0.0) * color[3]],
                    _ => {
                        let s = (shadow - input[3]) * color[3];
                        if s > 0.0 {
                            let alpha = input[3] + s;
                            std::array::from_fn(|c| if c < 3 { (input[3] * input[c] + s * color[c]) / alpha } else { alpha })
                        } else {
                            input
                        }
                    }
                });
            }
        }
        v
    })
}

fn whole(_: &Args) -> u32 {
    WHOLE
}

pub(super) fn procs() -> Vec<NbhdProc> {
    let seed = || int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0));
    let sampler = |default: i64| int_param("sampler-type", "Resampling method", default, (0.0, 4.0));
    vec![
        NbhdProc {
            info: info("gimp:noise-hurl", &["Noise", "Hurl"], vec![float_param("pct-random", "Randomization (%)", 50.0, (0.0, 100.0)), int_param("repeat", "Repeat", 1, (1.0, 100.0)), seed()]),
            margin: |_| 0,
            space: |_| Space::NonLinear,
            build: noise_hurl,
        },
        NbhdProc {
            info: info("gimp:noise-pick", &["Noise", "Pick"], vec![float_param("pct-random", "Randomization (%)", 50.0, (0.0, 100.0)), int_param("repeat", "Repeat", 1, (1.0, 100.0)), seed()]),
            margin: |a| arg(a, "repeat", 1.0).max(1.0) as u32,
            space: |_| Space::Stored,
            build: noise_pick,
        },
        NbhdProc {
            info: info("gegl:noise-slur", &["Noise", "Slur"], vec![float_param("pct-random", "Randomization (%)", 50.0, (0.0, 100.0)), int_param("repeat", "Repeat", 1, (1.0, 100.0)), seed()]),
            margin: |a| arg(a, "repeat", 1.0).max(1.0) as u32,
            space: |_| Space::Stored,
            build: noise_slur,
        },
        NbhdProc {
            info: info("gegl:video-degradation", &["Distorts", "Video Degradation"], vec![int_param("pattern", "Pattern", 3, (0.0, 8.0)), bool_param("additive", "Additive", true), bool_param("rotated", "Rotated", false)]),
            margin: |_| 0,
            space: |_| Space::NonLinear,
            build: video_degradation,
        },
        NbhdProc {
            info: info("gimp:noise-spread", &["Noise", "Spread"], vec![int_param("amount-x", "Horizontal", 5, (0.0, 512.0)), int_param("amount-y", "Vertical", 5, (0.0, 512.0)), seed()]),
            margin: |a| (arg(a, "amount-x", 5.0).max(arg(a, "amount-y", 5.0)).max(0.0) as u32).div_ceil(2),
            space: |_| Space::Stored,
            build: noise_spread,
        },
        NbhdProc {
            info: info(
                "gimp:noise-hsv",
                &["Noise", "HSV Noise"],
                vec![
                    int_param("holdness", "Dulling", 2, (1.0, 8.0)),
                    float_param("hue-distance", "Hue", 3.0, (0.0, 180.0)),
                    float_param("saturation-distance", "Saturation", 0.04, (0.0, 1.0)),
                    float_param("value-distance", "Value", 0.04, (0.0, 1.0)),
                    seed(),
                ],
            ),
            margin: |_| 0,
            space: |_| Space::NonLinear,
            build: noise_hsv,
        },
        NbhdProc {
            info: info(
                "gimp:noise-cie-lch",
                &["Noise", "CIE lch Noise"],
                vec![
                    int_param("holdness", "Dulling", 2, (1.0, 8.0)),
                    float_param("lightness-distance", "Lightness", 40.0, (0.0, 100.0)),
                    float_param("chroma-distance", "Chroma", 40.0, (0.0, 100.0)),
                    float_param("hue-distance", "Hue", 3.0, (0.0, 180.0)),
                    seed(),
                ],
            ),
            margin: |_| 0,
            space: |_| Space::Linear,
            build: noise_cie_lch,
        },
        NbhdProc {
            info: info("gimp:high-pass", &["Enhance", "High Pass"], vec![float_param("std-dev", "Standard deviation", 4.0, (0.0, 200.0)), float_param("contrast", "Contrast", 1.0, (0.0, 5.0)), bool_param("perceptual", "Blur in perceptual space", false)]),
            margin: |_| super::WHOLE_LAYER,
            space: |_| Space::Linear,
            build: high_pass,
        },
        NbhdProc {
            info: info("gimp:noise-reduction", &["Enhance", "Noise Reduction"], vec![int_param("iterations", "Strength", 4, (0.0, 32.0))]),
            margin: |a| arg(a, "iterations", 4.0).max(0.0) as u32,
            space: |_| Space::NonLinear,
            build: |a| {
                let n = arg(a, "iterations", 4.0).max(0.0) as u32;
                Box::new(move |win, out| reduce_noise(win, out, n))
            },
        },
        NbhdProc {
            info: info("gimp:mean-curvature-blur", &["Blur", "Mean Curvature Blur"], vec![int_param("iterations", "Iterations", 20, (0.0, 500.0))]),
            margin: |a| arg(a, "iterations", 20.0).max(0.0) as u32,
            space: |_| Space::NonLinear,
            build: |a| {
                let n = arg(a, "iterations", 20.0).max(0.0) as u32;
                Box::new(move |win, out| iterate_3x3(win, out, n, Abyss::Clamp, mean_curvature_flow))
            },
        },
        NbhdProc {
            info: info(
                "gimp:motion-blur-circular",
                &["Blur", "Circular Motion Blur"],
                vec![float_param("center-x", "Center X", 0.5, (0.0, 1.0)), float_param("center-y", "Center Y", 0.5, (0.0, 1.0)), float_param("angle", "Angle", 5.0, (0.0, 360.0))],
            ),
            margin: whole,
            space: |_| Space::Linear,
            build: motion_blur_circular,
        },
        NbhdProc {
            info: info(
                "gimp:motion-blur-zoom",
                &["Blur", "Zoom Motion Blur"],
                vec![float_param("center-x", "Center X", 0.5, (-10.0, 10.0)), float_param("center-y", "Center Y", 0.5, (-10.0, 10.0)), float_param("factor", "Blurring factor", 0.1, (-10.0, 1.0))],
            ),
            margin: whole,
            space: |_| Space::Linear,
            build: motion_blur_zoom,
        },
        NbhdProc {
            info: info(
                "gimp:ripple",
                &["Distorts", "Ripple"],
                vec![
                    float_param("amplitude", "Amplitude", 25.0, (0.0, 1000.0)),
                    float_param("period", "Period", 200.0, (0.0, 1000.0)),
                    float_param("phi", "Phase shift", 0.0, (-1.0, 1.0)),
                    float_param("angle", "Angle", 0.0, (-180.0, 180.0)),
                    sampler(2),
                    int_param("wave-type", "Wave type", 0, (0.0, 2.0)),
                    int_param("abyss-policy", "Abyss policy", 0, (0.0, 4.0)),
                    bool_param("tileable", "Tileable", false),
                ],
            ),
            margin: |a| arg(a, "amplitude", 25.0).max(0.0).ceil() as u32 + 3,
            space: |_| Space::Linear,
            build: ripple,
        },
        NbhdProc {
            info: info(
                "gimp:waves",
                &["Distorts", "Waves"],
                vec![
                    float_param("x", "Center X", 0.5, (-10.0, 10.0)),
                    float_param("y", "Center Y", 0.5, (-10.0, 10.0)),
                    float_param("amplitude", "Amplitude", 25.0, (0.0, 1000.0)),
                    float_param("period", "Period", 100.0, (0.1, 1000.0)),
                    float_param("phi", "Phase shift", 0.0, (-1.0, 1.0)),
                    float_param("aspect", "Aspect ratio", 1.0, (0.1, 10.0)),
                    sampler(2),
                    bool_param("clamp", "Clamp deformation", false),
                ],
            ),
            margin: |a| arg(a, "amplitude", 25.0).max(0.0).ceil() as u32 + 3,
            space: |_| Space::Linear,
            build: waves,
        },
        NbhdProc {
            info: info(
                "gimp:whirl-pinch",
                &["Distorts", "Whirl and Pinch"],
                vec![float_param("whirl", "Whirl", 90.0, (-720.0, 720.0)), float_param("pinch", "Pinch", 0.0, (-1.0, 1.0)), float_param("radius", "Radius", 1.0, (0.0, 2.0))],
            ),
            margin: whole,
            space: |_| Space::Linear,
            build: whirl_pinch,
        },
        NbhdProc {
            info: info(
                "gimp:spherize",
                &["Distorts", "Spherize"],
                vec![
                    int_param("mode", "Mode", 0, (0.0, 2.0)),
                    float_param("angle-of-view", "Angle of view", 0.0, (0.0, 180.0)),
                    float_param("curvature", "Curvature", 1.0, (0.0, 1.0)),
                    float_param("amount", "Amount", 1.0, (-1.0, 1.0)),
                    sampler(1),
                ],
            ),
            margin: whole,
            space: |_| Space::Linear,
            build: spherize,
        },
        NbhdProc {
            info: info(
                "gimp:polar-coordinates",
                &["Distorts", "Polar Coordinates"],
                vec![
                    float_param("depth", "Circle depth in percent", 100.0, (0.0, 100.0)),
                    float_param("angle", "Offset angle", 0.0, (0.0, 360.0)),
                    bool_param("bw", "Map backwards", false),
                    bool_param("top", "Map from top", true),
                    bool_param("polar", "To polar", true),
                    int_param("pole-x", "X", 0, (0.0, 1_000_000.0)),
                    int_param("pole-y", "Y", 0, (0.0, 1_000_000.0)),
                    bool_param("middle", "Choose middle", true),
                ],
            ),
            margin: whole,
            space: |_| Space::Linear,
            build: polar_coordinates,
        },
        NbhdProc {
            info: info(
                "gimp:vignette",
                &["Light and Shadow", "Vignette"],
                vec![
                    int_param("shape", "Shape", 0, (0.0, 4.0)),
                    color_param("color", "Color"),
                    float_param("radius", "Radius", 1.2, (0.0, 3.0)),
                    float_param("softness", "Softness", 0.8, (0.0, 1.0)),
                    float_param("gamma", "Gamma", 2.0, (0.0, 20.0)),
                    float_param("proportion", "Proportion", 1.0, (0.0, 1.0)),
                    float_param("squeeze", "Squeeze", 0.0, (-1.0, 1.0)),
                    float_param("x", "Center X", 0.5, (-10.0, 10.0)),
                    float_param("y", "Center Y", 0.5, (-10.0, 10.0)),
                    float_param("rotation", "Rotation", 0.0, (0.0, 360.0)),
                ],
            ),
            margin: |_| 0,
            space: |_| Space::Linear,
            build: vignette,
        },
        NbhdProc {
            info: info(
                "gimp:drop-shadow",
                &["Light and Shadow", "Drop Shadow"],
                vec![
                    float_param("x", "X", 20.0, (-400.0, 400.0)),
                    float_param("y", "Y", 20.0, (-400.0, 400.0)),
                    float_param("radius", "Blur radius", 10.0, (0.0, 200.0)),
                    int_param("grow-shape", "Grow shape", 1, (0.0, 2.0)),
                    float_param("grow-radius", "Grow radius", 0.0, (-100.0, 100.0)),
                    color_param("color", "Color"),
                    float_param("opacity", "Opacity", 0.5, (0.0, 1.0)),
                ],
            ),
            margin: drop_shadow_margin,
            space: |_| Space::Linear,
            build: drop_shadow,
        },
        NbhdProc {
            info: info("gimp:color-overlay", &["Light and Shadow", "Color Overlay"], vec![color_param("value", "Color")]),
            margin: |_| 0,
            space: |_| Space::Linear,
            build: color_overlay,
        },
        NbhdProc {
            info: info(
                "gimp:gradient-overlay",
                &["Light and Shadow", "Gradient Overlay"],
                vec![
                    string_param("colors", "Color stops", "0 0 0 0 0.5;1 1 1 1 0.5"),
                    string_param("alphas", "Opacity stops", ""),
                    int_param("type", "Shape", 0, (0.0, 4.0)),
                    float_param("angle", "Angle", 90.0, (-360.0, 360.0)),
                    float_param("scale", "Scale", 100.0, (1.0, 1000.0)),
                    bool_param("reverse", "Reverse", false),
                    float_param("offset-x", "Offset X", 0.0, (-1000.0, 1000.0)),
                    float_param("offset-y", "Offset Y", 0.0, (-1000.0, 1000.0)),
                    float_param("frame-x", "Box X", 0.0, (-100000.0, 100000.0)),
                    float_param("frame-y", "Box Y", 0.0, (-100000.0, 100000.0)),
                    float_param("frame-width", "Box width", 0.0, (0.0, 100000.0)),
                    float_param("frame-height", "Box height", 0.0, (0.0, 100000.0)),
                ],
            ),
            margin: |_| 0,
            space: |_| Space::NonLinear,
            build: gradient_overlay,
        },
        NbhdProc {
            info: info(
                "gimp:inner-glow",
                &["Light and Shadow", "Inner Glow"],
                vec![
                    float_param("x", "X", 0.0, (-400.0, 400.0)),
                    float_param("y", "Y", 0.0, (-400.0, 400.0)),
                    float_param("radius", "Blur radius", 7.5, (0.0, 40.0)),
                    int_param("grow-shape", "Grow shape", 1, (0.0, 2.0)),
                    float_param("grow-radius", "Grow radius", 4.0, (1.0, 30.0)),
                    color_param("value", "Color"),
                    float_param("opacity", "Opacity", 1.2, (0.0, 2.0)),
                    float_param("cover", "Cover", 60.0, (50.0, 100.0)),
                ],
            ),
            margin: inner_glow_margin,
            space: |_| Space::Linear,
            build: inner_glow,
        },
        NbhdProc {
            info: info(
                "gimp:long-shadow",
                &["Light and Shadow", "Long Shadow"],
                vec![
                    int_param("style", "Style", 0, (0.0, 3.0)),
                    float_param("angle", "Angle", 45.0, (-180.0, 180.0)),
                    float_param("length", "Length", 100.0, (0.0, 4000.0)),
                    float_param("midpoint", "Midpoint", 100.0, (0.0, 4000.0)),
                    float_param("midpoint-rel", "Midpoint (relative)", 0.5, (0.0, 1.0)),
                    color_param("color", "Color"),
                    int_param("composition", "Composition", 0, (0.0, 2.0)),
                ],
            ),
            margin: long_shadow_margin,
            space: |_| Space::Linear,
            build: long_shadow,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[(&str, f64)]) -> Args {
        list.iter().map(|(k, v)| (k.to_string(), Value::Float(*v))).collect()
    }

    /// 以 `px(x, y)` 產生的 w×h 圖層,整個圖層一個窗口,對全圖算一次。
    fn run(f: &TileFn, w: u32, h: u32, px: impl Fn(i32, i32) -> [f32; 4]) -> Vec<[f32; 4]> {
        let rect = Rect::new(0, 0, w, h);
        let data = (0..h as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).map(|(x, y)| px(x, y)).collect();
        f(&Win { layer: rect, rect, px: Arc::new(data) }, rect)
    }

    fn at(v: &[[f32; 4]], w: u32, x: u32, y: u32) -> [f32; 4] {
        v[(y * w + x) as usize]
    }

    fn ramp(x: i32, _: i32) -> [f32; 4] {
        [x as f32 / 100.0, 0.5, 0.25, 1.0]
    }

    #[test]
    fn hurl_replaces_rgb_only_and_pct_decides_whether() {
        let all = run(&noise_hurl(&args(&[("pct-random", 100.0)])), 8, 8, |_, _| [0.5, 0.5, 0.5, 0.75]);
        assert!(all.iter().all(|p| p[3] == 0.75), "alpha is untouched");
        assert!(all.iter().filter(|p| p[0] != 0.5).count() > 60, "(almost) every pixel is replaced at 100 %");
        let none = run(&noise_hurl(&args(&[("pct-random", 0.0), ("seed", 7.0)])), 8, 8, |_, _| [0.5, 0.5, 0.5, 0.75]);
        assert!(none.iter().all(|p| *p == [0.5, 0.5, 0.5, 0.75]));
    }

    #[test]
    fn pick_takes_a_pixel_from_the_neighbourhood_and_spread_stays_within_its_amount() {
        let pick = run(&noise_pick(&args(&[("pct-random", 100.0), ("repeat", 1.0)])), 20, 4, ramp);
        assert!(pick.iter().enumerate().all(|(i, p)| (p[0] * 100.0 - (i % 20) as f32).abs() <= 1.01), "one repeat moves at most one pixel");
        assert_eq!(run(&noise_pick(&args(&[("pct-random", 0.0)])), 5, 1, ramp), run(&noise_pick(&args(&[("pct-random", 0.0), ("repeat", 3.0)])), 5, 1, ramp));
        // amount 4 → (4 + 1) / 2 = 2 格;amount 0 = 原樣。
        let spread = run(&noise_spread(&args(&[("amount-x", 4.0), ("amount-y", 0.0)])), 30, 3, ramp);
        assert!(spread.iter().enumerate().all(|(i, p)| (p[0] * 100.0 - (i % 30) as f32).abs() <= 2.01));
        assert_eq!(run(&noise_spread(&args(&[("amount-x", 0.0), ("amount-y", 0.0)])), 5, 1, ramp)[3], ramp(3, 0));
    }

    #[test]
    fn hsv_and_lch_noise_with_zero_distance_are_the_identity_and_grey_gets_a_hue() {
        let c = [0.3, 0.6, 0.2, 0.9];
        let hsv = rgb_to_hsv([c[0], c[1], c[2]]);
        let back = hsv_to_rgb(hsv);
        assert!((0..3).all(|i| (back[i] - c[i]).abs() < 1e-6), "{back:?}");
        let zero = noise_hsv(&args(&[("hue-distance", 0.0), ("saturation-distance", 0.0), ("value-distance", 0.0)]));
        assert!(run(&zero, 4, 4, |_, _| c).iter().all(|p| (0..4).all(|i| (p[i] - c[i]).abs() < 1e-6)));
        // 飽和度 0 的灰色:Saturation > 0 時得到隨機色相與飽和度。
        let sat = run(&noise_hsv(&args(&[("hue-distance", 0.0), ("saturation-distance", 0.5), ("value-distance", 0.0)])), 8, 8, |_, _| [0.5, 0.5, 0.5, 1.0]);
        assert!(sat.iter().any(|p| (p[0] - p[1]).abs() > 1e-3));
        let lch_zero = noise_cie_lch(&args(&[("lightness-distance", 0.0), ("chroma-distance", 0.0), ("hue-distance", 0.0)]));
        assert!(run(&lch_zero, 4, 4, |_, _| c).iter().all(|p| (0..4).all(|i| (p[i] - c[i]).abs() < 1e-4)));
        let lch = run(&noise_cie_lch(&args(&[("lightness-distance", 40.0), ("chroma-distance", 0.0), ("hue-distance", 0.0)])), 8, 8, |_, _| c);
        assert!(lch.iter().any(|p| (p[1] - c[1]).abs() > 1e-3), "lightness moves");
    }

    #[test]
    fn high_pass_of_a_flat_area_is_mid_grey_whatever_the_input() {
        // 整層的模糊會記在運算裡,每個影像要各自建立(同一次執行只有一個影像)。
        let f = || high_pass(&args(&[("std-dev", 1.0), ("contrast", 1.0)]));
        let (a, b) = (run(&f(), 9, 9, |_, _| [0.9, 0.9, 0.9, 1.0]), run(&f(), 9, 9, |_, _| [0.1, 0.1, 0.1, 1.0]));
        let mid = crate::colorprocs::eotf(0.5);
        assert!((at(&a, 9, 4, 4)[0] - mid).abs() < 0.01 && (at(&b, 9, 4, 4)[0] - mid).abs() < 0.01, "{:?} {:?}", at(&a, 9, 4, 4), at(&b, 9, 4, 4));
        // 邊緣:亮的一側比暗的一側亮,而且兩側都被拉向中灰。
        let edge = run(&f(), 9, 9, |x, _| if x < 4 { [0.1, 0.1, 0.1, 1.0] } else { [0.9, 0.9, 0.9, 1.0] });
        assert!(at(&edge, 9, 4, 4)[0] > at(&edge, 9, 3, 4)[0]);
    }

    #[test]
    fn mean_curvature_keeps_flat_areas_and_straight_edges_but_rounds_a_spike() {
        let f = mean_curvature_blur_for_test(3);
        let flat = run(&f, 9, 9, |_, _| [0.4, 0.4, 0.4, 1.0]);
        assert!(flat.iter().all(|p| *p == [0.4, 0.4, 0.4, 1.0]));
        let edge = run(&f, 9, 9, |x, _| if x < 4 { [0.0, 0.0, 0.0, 1.0] } else { [1.0, 1.0, 1.0, 1.0] });
        assert!((0..9).all(|x| (at(&edge, 9, x, 4)[0] - if x < 4 { 0.0 } else { 1.0 }).abs() < 1e-6), "a straight edge has zero curvature");
        let corner = run(&f, 9, 9, |x, y| if x < 5 && y < 5 { [1.0, 1.0, 1.0, 1.0] } else { [0.0, 0.0, 0.0, 1.0] });
        assert!(at(&corner, 9, 4, 4)[0] < 1.0, "the convex corner is rounded off");
    }

    fn mean_curvature_blur_for_test(n: u32) -> TileFn {
        Box::new(move |win, out| iterate_3x3(win, out, n, Abyss::Clamp, mean_curvature_flow))
    }

    #[test]
    fn noise_reduction_smears_a_spike_by_the_gegl_rule() {
        let f: TileFn = Box::new(|win, out| reduce_noise(win, out, 1));
        let out = run(&f, 7, 7, |x, y| if (x, y) == (3, 3) { [1.0, 1.0, 1.0, 1.0] } else { [0.0, 0.0, 0.0, 1.0] });
        // 中心:8 個鄰居的一半值 0.5 都不讓二階差變大 → (1 + 8 · 0.5) / 9。
        assert!((at(&out, 7, 3, 3)[0] - 5.0 / 9.0).abs() < 1e-6, "{}", at(&out, 7, 3, 3)[0]);
        assert_eq!(at(&out, 7, 3, 3)[3], 1.0, "alpha is copied");
        // 就地更新:右邊的像素讀到中心剛算出的值;平坦的內部不變。
        let flat = run(&f, 9, 9, |_, _| [0.3, 0.3, 0.3, 1.0]);
        assert!((at(&flat, 9, 4, 4)[0] - 0.3).abs() < 1e-6, "{}", at(&flat, 9, 4, 4)[0]);
    }

    #[test]
    fn radial_blurs_leave_the_centre_and_zero_strength_alone() {
        let img = |x: i32, y: i32| if (x + y) % 2 == 0 { [1.0, 1.0, 1.0, 1.0] } else { [0.0, 0.0, 0.0, 1.0] };
        let circ = run(&motion_blur_circular(&args(&[("angle", 40.0)])), 8, 8, img);
        assert_eq!(at(&circ, 8, 4, 4), img(4, 4), "the centre is on every arc's own point");
        assert!(at(&circ, 8, 0, 0)[0] != 1.0, "far from the centre the checkerboard is blurred");
        let zoom0 = run(&motion_blur_zoom(&args(&[("factor", 0.0)])), 6, 6, img);
        assert!((0..36).all(|i| zoom0[i] == img((i % 6) as i32, (i / 6) as i32)));
        let zoom = run(&motion_blur_zoom(&args(&[("factor", 0.5)])), 8, 8, img);
        assert!(at(&zoom, 8, 0, 0)[0] != 1.0);
    }

    #[test]
    fn ripple_shifts_along_the_wave_and_waves_keep_the_centre() {
        let img = |_: i32, y: i32| [y as f32 / 100.0, 0.0, 0.0, 1.0];
        // 最近鄰、角度 0:out(x, y) = in(x, ⌊y + A · sin(2π x / T)⌋);x = T / 4 時位移 = A。
        let f = ripple(&args(&[("amplitude", 3.0), ("period", 200.0), ("sampler-type", 0.0), ("abyss-policy", 1.0)]));
        let out = run(&f, 100, 20, img);
        assert!((at(&out, 100, 50, 6)[0] - 0.09).abs() < 1e-6, "{}", at(&out, 100, 50, 6)[0]);
        assert_eq!(at(&out, 100, 0, 6)[0], 0.06, "no shift where sin = 0");
        // Waves:中心像素的座標不動。
        let w = run(&waves(&args(&[("amplitude", 5.0), ("period", 10.0), ("sampler-type", 0.0)])), 8, 8, |x, y| [x as f32, y as f32, 0.0, 1.0]);
        assert_eq!(at(&w, 8, 4, 4)[..2], [4.0, 4.0]);
    }

    #[test]
    fn whirl_pinch_rotates_inside_the_circle_only() {
        let (c, s) = ((50.0, 50.0), (1.0, 1.0));
        assert_eq!(whirl_pinch_coords(50.0, 50.0, c, s, 1.0, 0.0, 1.0), (50.0, 50.0), "the centre does not move");
        assert_eq!(whirl_pinch_coords(99.0, 99.0, c, s, 1.0, 0.0, 1.0), (99.0, 99.0), "outside the circle nothing moves");
        // 圓內一點 (r = 25):dist = 0.5,角度 = whirl · (1 − 0.5)²。
        let (x, y) = whirl_pinch_coords(75.0, 50.0, c, s, 2.0, 0.0, 1.0);
        let ang: f64 = 2.0 * 0.25;
        assert!((x - (50.0 + 25.0 * ang.cos())).abs() < 1e-9 && (y - (50.0 + 25.0 * ang.sin())).abs() < 1e-9);
        // pinch > 0 往中心收:factor = sin(π/2 · 0.5)^(−pinch) > 1 → 取樣點離中心更遠。
        let (px, _) = whirl_pinch_coords(75.0, 50.0, c, s, 0.0, 0.5, 1.0);
        assert!(px > 75.0);
    }

    #[test]
    fn spherize_bulges_inside_the_circle_and_does_nothing_at_zero_amount() {
        let img = |x: i32, _: i32| [x as f32 / 20.0, 0.0, 0.0, 1.0];
        let f = spherize(&args(&[("amount", 1.0)]));
        let out = run(&f, 21, 21, img);
        // 軸上離中心 5 格(d = 0.5):取樣點在 2/π · asin(0.5) = ⅓ 處,比自己更靠近中心 = 放大。
        assert!(at(&out, 21, 15, 10)[0] < img(15, 10)[0] - 0.01);
        assert_eq!(at(&out, 21, 10, 10), img(10, 10), "the centre pixel is copied");
        assert_eq!(at(&out, 21, 0, 0), img(0, 0), "outside the unit circle is copied");
        let none = run(&spherize(&args(&[("amount", 0.0)])), 21, 21, img);
        assert_eq!(at(&none, 21, 15, 10), img(15, 10));
    }

    #[test]
    fn polar_coordinates_map_the_documented_points() {
        let a = args(&[]);
        // 100×100、中心 (50, 50):正上方 20 格 → (0, 40);正右方 20 格 → (99 / 2π · π/2, 40)。
        let up = polar_coords(&a, (100, 100), 50.0, 30.0, (50.0, 50.0)).unwrap();
        assert!((up.0 - 0.0).abs() < 1e-9 && (up.1 - 40.0).abs() < 1e-9, "{up:?}");
        let right = polar_coords(&a, (100, 100), 70.0, 50.0, (50.0, 50.0)).unwrap();
        assert!((right.0 - 99.0 / 4.0).abs() < 1e-9 && (right.1 - 40.0).abs() < 1e-9, "{right:?}");
        // 反方向(To polar 關):x 軸 = 角度,y 軸 = 半徑,中心列 (wy = 0) 落在中心。
        let back = args(&[("polar", 0.0)]);
        let c = polar_coords(&back, (100, 100), 0.0, 0.0, (50.0, 50.0)).unwrap();
        assert!((c.0 - 50.0).abs() < 1e-9 && (c.1 - 50.0).abs() < 1e-9, "{c:?}");
    }

    #[test]
    fn vignette_keeps_the_centre_and_darkens_the_corners_by_the_default_shape() {
        let f = vignette(&args(&[]));
        let out = run(&f, 20, 20, |_, _| [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(at(&out, 20, 10, 10), [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(at(&out, 20, 0, 0), [0.0, 0.0, 0.0, 1.0], "corner: strength clamps at 1");
        let mid = at(&out, 20, 10, 2)[0];
        assert!(mid < 1.0 && mid > 0.0, "{mid}");
        // squeeze 與 shape:水平形狀只看 y 距離 → 同一列的亮度相同。
        let h = run(&vignette(&args(&[("shape", 3.0)])), 20, 20, |_, _| [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(at(&h, 20, 3, 5), at(&h, 20, 17, 5));
    }

    #[test]
    fn drop_shadow_offsets_the_alpha_under_the_image() {
        let img = |x: i32, y: i32| if (x, y) == (5, 5) { [1.0, 0.0, 0.0, 1.0] } else { [0.0; 4] };
        let f = drop_shadow(&args(&[("x", 2.0), ("y", 3.0), ("radius", 0.0), ("opacity", 1.0)]));
        let out = run(&f, 15, 15, img);
        assert_eq!(at(&out, 15, 7, 8), [0.0, 0.0, 0.0, 1.0], "shadow at (5 + 2, 5 + 3)");
        assert_eq!(at(&out, 15, 5, 5), img(5, 5), "the image stays on top");
        assert_eq!(at(&out, 15, 8, 8)[3], 0.0);
        // 預設不透明度 0.5;Grow radius 1(圓)把 1 格擴成 3×3 的十字。
        let grown = run(&drop_shadow(&args(&[("x", 2.0), ("y", 3.0), ("radius", 0.0), ("grow-radius", 1.0)])), 15, 15, img);
        assert_eq!(at(&grown, 15, 8, 8)[3], 0.5);
        assert_eq!(at(&grown, 15, 7, 8)[3], 0.5);
    }

    #[test]
    fn long_shadow_extends_along_the_angle_and_fades_by_the_midpoint() {
        let img = |x: i32, y: i32| if (x, y) == (2, 2) { [1.0, 1.0, 1.0, 1.0] } else { [0.0; 4] };
        // 角度 0 = 向右,長度 3:(3..5, 2) 是陰影,(6, 2) 沒有。
        let f = long_shadow(&args(&[("angle", 0.0), ("length", 3.0)]));
        let out = run(&f, 10, 10, img);
        assert_eq!(at(&out, 10, 5, 2), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(at(&out, 10, 6, 2)[3], 0.0);
        assert_eq!(at(&out, 10, 2, 2), img(2, 2), "the image itself is kept");
        // 90° 向下。
        let down = run(&long_shadow(&args(&[("angle", 90.0), ("length", 3.0)])), 10, 10, img);
        assert_eq!(at(&down, 10, 2, 5)[3], 1.0);
        assert_eq!(at(&down, 10, 3, 2)[3], 0.0);
        // Fading:中點 2 → 第 2 格剩一半。
        let fading = run(&long_shadow(&args(&[("angle", 0.0), ("style", 2.0), ("midpoint", 2.0)])), 10, 10, img);
        assert!((at(&fading, 10, 4, 2)[3] - 0.5).abs() < 1e-5, "{}", at(&fading, 10, 4, 2)[3]);
        // Shadow only / minus image:原圖那格在 minus 裡是 0。
        let only = run(&long_shadow(&args(&[("angle", 0.0), ("length", 3.0), ("composition", 1.0)])), 10, 10, img);
        assert_eq!(at(&only, 10, 2, 2)[3], 1.0);
        let minus = run(&long_shadow(&args(&[("angle", 0.0), ("length", 3.0), ("composition", 2.0)])), 10, 10, img);
        assert_eq!(at(&minus, 10, 2, 2)[3], 0.0);
        assert_eq!(at(&minus, 10, 4, 2)[3], 1.0);
    }
}

#[cfg(test)]
mod video_tests {
    use super::*;

    /// 圖樣的每一格都是通道編號,長度等於寬 × 高。
    #[test]
    fn video_patterns_are_complete() {
        assert!(VIDEO_PATTERNS.iter().all(|(w, h, cells)| cells.len() == w * h && cells.bytes().all(|c| (b'0'..=b'2').contains(&c))));
    }
}
