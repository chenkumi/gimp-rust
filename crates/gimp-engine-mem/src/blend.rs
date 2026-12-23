//! 圖層與繪圖模式的混合公式,移植自 GIMP(GPL-3.0-or-later):
//! `app/operations/layer-modes/gimpoperationlayermode-blend.c` 的各個 `gimp_operation_layer_mode_blend_*`,
//! 混合空間照 `gimp-layer-modes.c` 的模式表(線性、感知 / 非線性(這裡都是 sRGB 編碼)、CIE LAB)。
//!
//! 未對齊:8 / 16 位元整數圖層的混合結果先夾到 0..1 再依 alpha 混合(GIMP 在浮點裡混合後才夾);
//! Dissolve、Color erase、Erase、Merge、Split 會改變 alpha,沒有做。

use gimp_engine::BlendMode as M;

use crate::fcomp;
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
}
