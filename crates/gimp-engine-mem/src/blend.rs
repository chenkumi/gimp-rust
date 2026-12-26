//! 圖層與繪圖模式的混合公式,移植自 GIMP(GPL-3.0-or-later):
//! `app/operations/layer-modes/gimpoperationlayermode-blend.c` 的各個 `gimp_operation_layer_mode_blend_*`,
//! 混合空間照 `gimp-layer-modes.c` 的模式表(線性、感知 / 非線性(這裡都是 sRGB 編碼)、CIE LAB)。
//!
//! 未對齊:8 / 16 位元整數圖層的混合結果先夾到 0..1 再依 alpha 混合(GIMP 在浮點裡混合後才夾);
//!
//! Dissolve、Color erase、Erase、Merge、Split 會改變 alpha([`changes_alpha`]):移植自 `gimpoperationdissolve.c`、
//! `gimpoperationerase.c`、`gimpoperationmerge.c`、`gimpoperationsplit.c`,以及 `gimpoperationlayermode-blend.c` 的
//! `color_erase` 與 `gimpoperationlayermode-composite.c` 的 `clip_to_backdrop_sub`。合成模式照 GIMP 的模式表:
//! Dissolve、Merge 是聯集,Color erase、Erase、Split 只動下方已有的 alpha。

use gimp_engine::BlendMode as M;

use crate::fcomp;
use crate::gegl_random::GRand;
use crate::nbhd::{lab_to_rgb, rgb_to_lab};

/// `EPSILON` / `SAFE_DIV_MIN`。
const EPS: f32 = 1e-6;
/// 線性 sRGB 的亮度係數(`babl_space_get_rgb_luminance`,D50)。
const LUMA: [f32; 3] = [0.222_488_4, 0.716_873, 0.060_638_6];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Space {
    Linear,
    Perceptual,
    Lab,
}

/// 要自己處理 alpha 的模式(舊版模式的合成是 clip-to-backdrop,也走這條路)。
pub(crate) fn changes_alpha(mode: M) -> bool {
    matches!(mode, M::Dissolve | M::ColorErase | M::Erase | M::Merge | M::Split) || is_legacy(mode)
}

pub(crate) fn is_legacy(mode: M) -> bool {
    M::LEGACY.iter().any(|m| m.0 == mode)
}

/// `gimp_rgb_to_hsv_legacy`。
fn hsv([r, g, b]: [f32; 3]) -> [f32; 3] {
    let (max, delta) = (r.max(g).max(b), r.max(g).max(b) - r.min(g).min(b));
    if delta <= 0.0001 {
        return [0.0, 0.0, max];
    }
    let h = if r == max { ((g - b) / delta).rem_euclid(6.0) } else if g == max { 2.0 + (b - r) / delta } else { 4.0 + (r - g) / delta };
    [h / 6.0, delta / max, max]
}

/// `gimp_hsv_to_rgb_legacy`。
fn from_hsv([h, s, v]: [f32; 3]) -> [f32; 3] {
    if s == 0.0 {
        return [v; 3];
    }
    let hue = if h == 1.0 { 0.0 } else { h * 6.0 };
    let f = hue - hue.floor();
    let (w, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match hue as i32 {
        0 => [v, t, w],
        1 => [q, v, w],
        2 => [w, v, t],
        3 => [w, q, v],
        4 => [t, w, v],
        _ => [v, w, q],
    }
}

/// `gimp_rgb_to_hsl_legacy`;灰色的色相沒有意義(飽和度 0)。
fn hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    if max == min {
        return [0.0, 0.0, l];
    }
    let delta = max - min;
    let s = if l <= 0.5 { delta / (max + min) } else { delta / (2.0 - max - min) };
    let h = if r == max { (g - b) / delta } else if g == max { 2.0 + (b - r) / delta } else { 4.0 + (r - g) / delta };
    [(h / 6.0).rem_euclid(1.0), s, l]
}

/// `gimp_hsl_to_rgb_legacy`。
fn from_hsl([h, s, l]: [f32; 3]) -> [f32; 3] {
    if s == 0.0 {
        return [l; 3];
    }
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let m1 = 2.0 * l - m2;
    let value = |hue: f32| {
        let hue = if hue > 6.0 { hue - 6.0 } else if hue < 0.0 { hue + 6.0 } else { hue };
        if hue < 1.0 {
            m1 + (m2 - m1) * hue
        } else if hue < 3.0 {
            m2
        } else if hue < 4.0 {
            m1 + (m2 - m1) * (4.0 - hue)
        } else {
            m1
        }
    };
    [value(h * 6.0 + 2.0), value(h * 6.0), value(h * 6.0 - 2.0)]
}

/// 舊版模式的混合值(`gimpoperation*legacy.c`),`b`、`l` 都是感知編碼值。
fn legacy(mode: M, b: [f32; 3], l: [f32; 3]) -> [f32; 3] {
    const HALF: f32 = 128.0 / 255.0;
    // `SAFE_CLAMP`:0 / 0(NaN)落到下限。
    let unit = |v: f32| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    let each = |f: &dyn Fn(f32, f32) -> f32| std::array::from_fn(|c| f(b[c], l[c]));
    match mode {
        M::LegacyMultiply => each(&|b, l| b * l),
        M::LegacyScreen => each(&|b, l| 1.0 - (1.0 - b) * (1.0 - l)),
        // Overlay (legacy) 在 GIMP 用的是 Soft light 的公式(bug #673501)。
        M::LegacyOverlay | M::LegacySoftLight => each(&|b, l| (1.0 - b) * (b * l) + b * (1.0 - (1.0 - b) * (1.0 - l))),
        M::LegacyDifference => each(&|b, l| (b - l).abs()),
        M::LegacyAddition => each(&|b, l| (b + l).clamp(0.0, 1.0)),
        M::LegacySubtract => each(&|b, l| (b - l).clamp(0.0, 1.0)),
        M::LegacyDarken => each(&|b, l| b.min(l)),
        M::LegacyLighten => each(&|b, l| b.max(l)),
        M::LegacyDivide => each(&|b, l| unit(b / l)),
        M::LegacyDodge => each(&|b, l| unit(b / (1.0 - l))),
        // Burn 用的是三元式,0 / 0 落到 1。背景經線性往返可能差一個浮點尾數,會讓 0 / 0 變成 -∞,所以先貼齊。
        M::LegacyBurn => each(&|b, l| {
            let rest = if (1.0 - b).abs() < 1e-5 { 0.0 } else { 1.0 - b };
            let v = 1.0 - rest / l;
            if v < 0.0 { 0.0 } else if v < 1.0 { v } else { 1.0 }
        }),
        M::LegacyHardLight => each(&|b, l| if l > HALF { (1.0 - (1.0 - b) * (1.0 - (l - HALF) * 2.0)).min(1.0) } else { (b * (l * 2.0)).min(1.0) }),
        M::LegacyGrainExtract => each(&|b, l| (b - l + HALF).clamp(0.0, 1.0)),
        M::LegacyGrainMerge => each(&|b, l| (b + l - HALF).clamp(0.0, 1.0)),
        M::LegacyHsvHue | M::LegacyHsvSaturation | M::LegacyHsvValue => {
            let (mut out, from) = (hsv(b), hsv(l));
            match mode {
                // 圖層沒有飽和度時不動色相(否則黑色會畫成紅色)。
                M::LegacyHsvHue if from[1] != 0.0 => out[0] = from[0],
                M::LegacyHsvSaturation => out[1] = from[1],
                M::LegacyHsvValue => out[2] = from[2],
                _ => {}
            }
            from_hsv(out)
        }
        M::LegacyHslColor => {
            let from = hsl(l);
            from_hsl([from[0], from[1], hsl(b)[2]])
        }
        _ => l,
    }
}

/// 舊版模式的合成:`comp_alpha = min(下方, 圖層) × 不透明度`,下方的 alpha 不變。`sa` 已乘上 `opacity`。
fn legacy_over(mode: M, b: [f32; 4], l: [f32; 3], sa: f32, opacity: f32, linear: bool) -> [f32; 4] {
    let da = b[3];
    let amount = (da * opacity).min(sa);
    let new = da + (1.0 - da) * amount;
    if amount <= 0.0 || new <= 0.0 {
        return b;
    }
    let ratio = amount / new;
    let (below, above) = ([b[0], b[1], b[2]], l);
    let (below, above) = if linear { (below.map(fcomp::encode), above.map(fcomp::encode)) } else { (below, above) };
    let comp = legacy(mode, below, above);
    let out: [f32; 3] = std::array::from_fn(|c| comp[c] * ratio + below[c] * (1.0 - ratio));
    let out = if linear { out.map(fcomp::decode) } else { out };
    [out[0], out[1], out[2], da]
}

/// Color erase:從 `b` 抽掉顏色 `l`,回傳剩下的顏色與不透明度(`gimp_operation_layer_mode_blend_color_erase`)。
fn color_erase(b: [f32; 3], l: [f32; 3]) -> [f32; 4] {
    let mut alpha = 0.0f32;
    for c in 0..3 {
        let (col, bg) = (b[c].clamp(0.0, 1.0), l[c].clamp(0.0, 1.0));
        if (col - bg).abs() > EPS {
            alpha = alpha.max(if col > bg { (col - bg) / (1.0 - bg) } else { (bg - col) / bg });
        }
    }
    let rgb: [f32; 3] = std::array::from_fn(|c| {
        let (col, bg) = (b[c].clamp(0.0, 1.0), l[c].clamp(0.0, 1.0));
        if alpha > EPS { (col - bg) / alpha + bg } else { 0.0 }
    });
    [rgb[0], rgb[1], rgb[2], alpha]
}

/// 會改變 alpha 的模式:`b` 是下方(非預乘),`l` 是圖層的顏色,`sa` 是圖層 alpha × 不透明度 × 覆蓋率。回傳非預乘結果。
/// `dice` 只有 Dissolve 用([`Dice::roll`])。`opacity` 與 `linear`(輸入是線性光)只有舊版模式用。
pub(crate) fn over_alpha(mode: M, b: [f32; 4], l: [f32; 3], sa: f32, dice: u32, opacity: f32, linear: bool) -> [f32; 4] {
    if is_legacy(mode) {
        return legacy_over(mode, b, l, sa, opacity, linear);
    }
    let da = b[3];
    let keep = |a: f32| [b[0], b[1], b[2], a];
    match mode {
        M::Dissolve => {
            if dice as f32 >= sa * 255.0 { b } else { [l[0], l[1], l[2], 1.0] }
        }
        M::Erase => keep(da * (1.0 - sa)),
        M::Split => keep((da - sa).max(0.0)),
        M::Merge => {
            let kept = da.min(1.0 - sa);
            let a = kept + sa;
            if a <= 0.0 {
                return keep(a);
            }
            let ratio = sa / a;
            let c = |i: usize| b[i] + (l[i] - b[i]) * ratio;
            [c(0), c(1), c(2), a]
        }
        M::ColorErase => {
            if sa <= 0.0 {
                return b;
            }
            let comp = if da > 0.0 { color_erase([b[0], b[1], b[2]], l) } else { [0.0; 4] };
            let comp_alpha = comp[3] * sa;
            let a = 1.0 - sa + comp_alpha;
            if da <= 0.0 || comp_alpha <= 0.0 {
                return keep(a * da);
            }
            let ratio = comp_alpha / a;
            let c = |i: usize| comp[i] * ratio + b[i] * (1.0 - ratio);
            [c(0), c(1), c(2), a * da]
        }
        _ => b,
    }
}

/// [`over_alpha`] 的預乘版,給合成累加器用。
pub(crate) fn over_alpha_premultiplied(mode: M, p: [f32; 4], l: [f32; 3], sa: f32, dice: u32, opacity: f32, linear: bool) -> [f32; 4] {
    let k = if p[3] > 0.0 { 1.0 / p[3] } else { 0.0 };
    let out = over_alpha(mode, [p[0] * k, p[1] * k, p[2] * k, p[3]], l, sa, dice, opacity, linear);
    let a = out[3];
    [out[0] * a, out[1] * a, out[2] * a, a]
}

/// `gimpoperationdissolve.c` 的亂數:每一列依列號取固定的種子,序列裡第 `x` 個值屬於第 `x` 欄。
#[derive(Default)]
pub(crate) struct Dice {
    row: Option<(i32, i32, GRand)>,
}

/// `g_rand_int_range (gr, 0, 255)`
fn below_255(rng: &mut GRand) -> u32 {
    // 2^31 mod 255 的兩倍超過 255,扣一次之後剩 1。
    loop {
        let v = rng.int();
        if v <= u32::MAX - 1 {
            return v % 255;
        }
    }
}

impl Dice {
    /// Dissolve 在 `(x, y)` 的值(0..255);其他模式回傳 0。同一列由左往右取最快。
    pub(crate) fn roll(&mut self, mode: M, x: i32, y: i32) -> u32 {
        if mode != M::Dissolve {
            return 0;
        }
        const ROWS: usize = 4096;
        static SEEDS: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
        let x = x.max(0);
        if !matches!(&self.row, Some((row, next, _)) if *row == y && *next <= x) {
            let seeds = SEEDS.get_or_init(|| {
                let mut rng = GRand::new_with_seed(314_159_265);
                (0..ROWS).map(|_| rng.int()).collect()
            });
            self.row = Some((y, 0, GRand::new_with_seed(seeds[y.rem_euclid(ROWS as i32) as usize])));
        }
        let (_, next, rng) = self.row.as_mut().expect("just set");
        while *next < x {
            rng.int();
            *next += 1;
        }
        *next += 1;
        below_255(rng)
    }
}

pub(crate) fn space(mode: M) -> Space {
    match mode {
        M::Multiply | M::Darken | M::Lighten | M::Addition | M::Subtract | M::Divide | M::LumaDarken | M::LumaLighten | M::Luminance => Space::Linear,
        M::LchHue | M::LchChroma | M::LchColor | M::LchLightness => Space::Lab,
        _ => Space::Perceptual,
    }
}

fn safe_div(a: f32, b: f32) -> f32 {
    if a.abs() > EPS { (a / b).clamp(-1.0 / EPS, 1.0 / EPS) } else { 0.0 }
}

fn min3(v: [f32; 3]) -> f32 {
    v[0].min(v[1]).min(v[2])
}

fn max3(v: [f32; 3]) -> f32 {
    v[0].max(v[1]).max(v[2])
}

/// 逐通道的模式:`b` 是下方、`l` 是圖層。
fn channel(mode: M, b: f32, l: f32) -> f32 {
    match mode {
        M::Multiply => b * l,
        M::Screen => 1.0 - (1.0 - b) * (1.0 - l),
        M::Darken => b.min(l),
        M::Lighten => b.max(l),
        M::Difference => (b - l).abs(),
        M::Overlay => {
            if b < 0.5 { 2.0 * b * l } else { 1.0 - 2.0 * (1.0 - l) * (1.0 - b) }
        }
        M::Addition => b + l,
        M::Subtract => b - l,
        M::Divide => safe_div(b, l),
        M::Dodge => safe_div(b, 1.0 - l),
        M::Burn => 1.0 - safe_div(1.0 - b, l),
        M::LinearBurn => b + l - 1.0,
        M::HardLight => {
            if l > 0.5 { (1.0 - (1.0 - b) * (1.0 - (l - 0.5) * 2.0)).min(1.0) } else { (b * (l * 2.0)).min(1.0) }
        }
        M::SoftLight => {
            let (multiply, screen) = (b * l, 1.0 - (1.0 - b) * (1.0 - l));
            (1.0 - b) * multiply + b * screen
        }
        M::GrainExtract => b - l + 0.5,
        M::GrainMerge => b + l - 0.5,
        M::VividLight => {
            if l <= 0.5 { (1.0 - safe_div(1.0 - b, 2.0 * l)).max(0.0) } else { safe_div(b, 2.0 * (1.0 - l)).min(1.0) }
        }
        M::PinLight => {
            if l > 0.5 { b.max(2.0 * (l - 0.5)) } else { b.min(2.0 * l) }
        }
        M::LinearLight => {
            if l <= 0.5 { b + 2.0 * l - 1.0 } else { b + 2.0 * (l - 0.5) }
        }
        M::HardMix => {
            if b + l < 1.0 { 0.0 } else { 1.0 }
        }
        M::Exclusion => 0.5 - 2.0 * (b - 0.5) * (l - 0.5),
        _ => l,
    }
}

/// 混合空間裡的結果;`b`、`l` 已經在 [`space`] 指定的空間(LAB 模式就是 L、a、b)。
pub(crate) fn rgb(mode: M, b: [f32; 3], l: [f32; 3]) -> [f32; 3] {
    let luma = |v: [f32; 3]| v[0] * LUMA[0] + v[1] * LUMA[1] + v[2] * LUMA[2];
    match mode {
        M::HsvHue => {
            let delta = max3(l) - min3(l);
            if delta <= EPS {
                return b;
            }
            let max = max3(b);
            let s = if max != 0.0 { (max - min3(b)) / max } else { 0.0 };
            let ratio = s * max / delta;
            l.map(|v| v * ratio + (max - max3(l) * ratio))
        }
        M::HsvSaturation => {
            let (max, delta) = (max3(b), max3(b) - min3(b));
            if delta <= EPS {
                return [max; 3];
            }
            let src = max3(l);
            let s = if src != 0.0 { (src - min3(l)) / src } else { 0.0 };
            let ratio = s * max / delta;
            b.map(|v| v * ratio + (1.0 - ratio) * max)
        }
        M::HsvValue => {
            let (dv, sv) = (max3(b), max3(l));
            if dv.abs() > EPS { b.map(|v| v * (sv / dv)) } else { [sv; 3] }
        }
        M::HslColor => {
            let (dl, sl) = ((min3(b) + max3(b)) / 2.0, (min3(l) + max3(l)) / 2.0);
            if sl.abs() <= EPS || (1.0 - sl).abs() <= EPS {
                return [dl; 3];
            }
            let (dest_high, src_high) = (dl > 0.5, sl > 0.5);
            let (dl, sl) = (dl.min(1.0 - dl), sl.min(1.0 - sl));
            let ratio = dl / sl;
            let mut offset = 0.0;
            if dest_high {
                offset += 1.0 - 2.0 * dl;
            }
            if src_high {
                offset += 2.0 * dl - ratio;
            }
            l.map(|v| v * ratio + offset)
        }
        M::LchHue => {
            let c2 = l[1].hypot(l[2]);
            if c2 <= EPS {
                return b;
            }
            let c1 = b[1].hypot(b[2]);
            [b[0], c1 * l[1] / c2, c1 * l[2] / c2]
        }
        M::LchChroma => {
            let c1 = b[1].hypot(b[2]);
            if c1 <= EPS {
                return b;
            }
            let c2 = l[1].hypot(l[2]);
            [b[0], c2 * b[1] / c1, c2 * b[2] / c1]
        }
        M::LchColor => [b[0], l[1], l[2]],
        M::LchLightness => [l[0], b[1], b[2]],
        M::LumaDarken => {
            if luma(b) <= luma(l) { b } else { l }
        }
        M::LumaLighten => {
            if luma(b) >= luma(l) { b } else { l }
        }
        M::Luminance => {
            let ratio = safe_div(luma(l), luma(b));
            b.map(|v| v * ratio)
        }
        _ => std::array::from_fn(|c| channel(mode, b[c], l[c])),
    }
}

/// 線性輸入、線性輸出;`enc` / `dec` 是線性 ↔ 感知(呼叫端可以給查表版本)。
pub(crate) fn linear_with(mode: M, b: [f32; 3], l: [f32; 3], enc: impl Fn(f32) -> f32, dec: impl Fn(f32) -> f32) -> [f32; 3] {
    match space(mode) {
        Space::Linear => rgb(mode, b, l),
        Space::Perceptual => rgb(mode, b.map(&enc), l.map(&enc)).map(dec),
        Space::Lab => lab_to_rgb(rgb(mode, rgb_to_lab(b), rgb_to_lab(l))),
    }
}

pub(crate) fn linear(mode: M, b: [f32; 3], l: [f32; 3]) -> [f32; 3] {
    linear_with(mode, b, l, fcomp::encode, fcomp::decode)
}

/// 圖層有自己的混合 / 合成空間時走的路徑(`gimpoperationlayermode.c`:輸入換到合成空間,混合函式再換到混合空間)。
/// 改 alpha 的模式不支援覆寫。
pub(crate) fn has_space_override(mode: M, flags: &gimp_engine::LayerFlags) -> bool {
    (flags.blend_space.is_some() || flags.composite_space.is_some() || (flags.union && !matches!(mode, M::Normal | M::PassThrough))) && !changes_alpha(mode)
}

/// `p`:文件合成空間的預乘背景;`s`:同一空間的非預乘來源;`linear`:文件在線性光合成。回傳同 `p` 的形式。
pub(crate) fn over_in_space(mode: M, flags: &gimp_engine::LayerFlags, linear_doc: bool, p: [f32; 4], s: [f32; 3], sa: f32) -> [f32; 4] {
    use gimp_engine::BlendSpace as B;
    let convert = |v: [f32; 3], from_linear: bool, to_linear: bool| match (from_linear, to_linear) {
        (true, false) => v.map(fcomp::encode),
        (false, true) => v.map(fcomp::decode),
        _ => v,
    };
    let comp = flags.composite_space.map_or(linear_doc, |c| c == B::Linear);
    let ab = p[3];
    let cb = convert(if ab > 0.0 { [p[0] / ab, p[1] / ab, p[2] / ab] } else { [0.0; 3] }, linear_doc, comp);
    let cs = convert(s, linear_doc, comp);
    let normal = matches!(mode, M::Normal | M::PassThrough);
    // 混合空間固定的模式(`GIMP_LAYER_MODE_FLAG_BLEND_SPACE_IMMUTABLE`)。
    let fixed = matches!(mode, M::Darken | M::Lighten | M::LchHue | M::LchChroma | M::LchColor | M::LchLightness | M::HsvHue | M::HsvSaturation | M::HslColor | M::HsvValue | M::Luminance);
    let blended = if normal {
        cs
    } else if space(mode) == Space::Lab {
        convert(linear(mode, convert(cb, comp, true), convert(cs, comp, true)), true, comp)
    } else {
        let space_linear = match flags.blend_space.filter(|_| !fixed) {
            Some(b) => b == B::Linear,
            None => linear_doc && space(mode) == Space::Linear,
        };
        convert(rgb(mode, convert(cb, comp, space_linear), convert(cs, comp, space_linear)), space_linear, comp)
    };
    let clip = flags.clip_to_backdrop || (!normal && !flags.union);
    let a = if clip { ab } else { sa + ab * (1.0 - sa) };
    let color: [f32; 3] = std::array::from_fn(|c| {
        if clip {
            sa * blended[c] + (1.0 - sa) * cb[c]
        } else if a > 0.0 {
            // union:圖層蓋到空白處的部分是自己的顏色(Normal 的 `blended` 就是 `cs`)。
            (sa * ((1.0 - ab) * cs[c] + ab * blended[c]) + (1.0 - sa) * ab * cb[c]) / a
        } else {
            0.0
        }
    });
    let color = convert(color, comp, linear_doc);
    [color[0] * a, color[1] * a, color[2] * a, a]
}

/// 感知混合的文件:輸入輸出都是編碼值,只有 LAB 模式要先解碼。
pub(crate) fn encoded(mode: M, b: [f32; 3], l: [f32; 3]) -> [f32; 3] {
    match space(mode) {
        Space::Lab => linear(mode, b.map(fcomp::decode), l.map(fcomp::decode)).map(fcomp::encode),
        _ => rgb(mode, b, l),
    }
}

/// 原本六個模式以外的(逐像素走 [`rgb`];六個舊的另有逐通道的快速核心)。
pub(crate) fn is_extended(mode: M) -> bool {
    !matches!(mode, M::Normal | M::Multiply | M::Screen | M::Overlay | M::Darken | M::Lighten | M::Difference | M::PassThrough)
}

/// 混合範圍(`LayerFlags::blend_if`)在一個像素上的權重。`src`、`dst` 是 sRGB 編碼 0..255 的直接(未預乘)RGB;
/// 下方透明的部分不受下方範圍限制。
pub(crate) fn blend_if_weight(ranges: &gimp_engine::BlendIf, src: [f32; 3], dst: [f32; 3], dst_alpha: f32) -> f32 {
    let ramp = |v: f32, r: &[u8]| {
        let [bl, bh, wl, wh] = [0, 1, 2, 3].map(|i| f32::from(r[i]));
        let low = if v >= bh { 1.0 } else if v < bl { 0.0 } else { (v - bl) / (bh - bl) };
        let high = if v <= wl { 1.0 } else if v > wh { 0.0 } else { (wh - v) / (wh - wl) };
        low * high
    };
    let values = |c: [f32; 3]| [0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2], c[0], c[1], c[2]].map(f32::round);
    let (s, d) = (values(src), values(dst));
    let (mut own, mut below) = (1.0, 1.0);
    for i in 0..4 {
        own *= ramp(s[i], &ranges[i][..4]);
        below *= ramp(d[i], &ranges[i][4..]);
    }
    own * (1.0 - dst_alpha + dst_alpha * below)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(mode: M, b: f32, l: f32) -> f32 {
        rgb(mode, [b; 3], [l; 3])[0]
    }

    #[test]
    fn formulas_match_gimp() {
        assert_eq!(gray(M::Addition, 0.75, 0.5), 1.25);
        assert_eq!(gray(M::Divide, 0.0, 0.0), 0.0, "safe_div: 0 / 0 = 0");
        assert_eq!(gray(M::Burn, 0.25, 0.5), -0.5);
        assert_eq!(gray(M::HardMix, 0.5, 0.5), 1.0);
        assert_eq!(gray(M::Exclusion, 1.0, 1.0), 0.0);
        assert_eq!(rgb(M::HsvValue, [0.5, 0.25, 0.0], [1.0, 0.0, 0.0]), [1.0, 0.5, 0.0]);
        assert_eq!(rgb(M::LumaDarken, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), [1.0, 0.0, 0.0]);
        // LCh color 保留下方的 L。
        let out = linear(M::LchColor, [0.5; 3], [0.8, 0.1, 0.1]);
        assert!((rgb_to_lab(out)[0] - rgb_to_lab([0.5; 3])[0]).abs() < 0.01);
    }

    #[test]
    fn modes_that_change_alpha_follow_gimp() {
        let b = [0.2, 0.4, 0.8, 0.8];
        let l = [0.6, 0.4, 0.2];
        let over = |m, sa| over_alpha(m, b, l, sa, 0, 1.0, false);
        let near = |got: [f32; 4], want: [f32; 4]| assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-5), "{got:?} {want:?}");
        near(over(M::Erase, 0.5), [0.2, 0.4, 0.8, 0.4]);
        near(over(M::Split, 0.5), [0.2, 0.4, 0.8, 0.3]);
        near(over(M::Split, 0.9), [0.2, 0.4, 0.8, 0.0]);
        // Merge:下方只保留 1 − 0.5 的 alpha。
        near(over(M::Merge, 0.5), [0.4, 0.4, 0.5, 1.0]);
        // 抽掉自己的顏色:完全透明。
        near(over_alpha(M::ColorErase, b, [0.2, 0.4, 0.8], 1.0, 0, 1.0, false), [0.2, 0.4, 0.8, 0.0]);
        near(over(M::Dissolve, 0.5), [0.6, 0.4, 0.2, 1.0]);
        near(over_alpha(M::Dissolve, b, l, 0.5, 128, 1.0, false), b);
    }

    #[test]
    fn dissolve_rolls_depend_only_on_the_position() {
        let mut dice = Dice::default();
        let row: Vec<u32> = (0..20).map(|x| dice.roll(M::Dissolve, x, 7)).collect();
        assert_eq!(Dice::default().roll(M::Dissolve, 13, 7), row[13]);
        assert_eq!(dice.roll(M::Dissolve, 2, 7), row[2]);
        assert!(row.iter().all(|&v| v < 255));
    }
}
