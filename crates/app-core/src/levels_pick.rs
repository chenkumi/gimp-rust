//! Levels 的吸管(黑點、灰點、白點):從取到的顏色算出輸入下限、輸入上限與 Gamma。
//!
//! 來源(GPL-3.0-or-later):`app/operations/gimplevelsconfig.c` 的 `gimp_levels_config_input_from_color` 與
//! `gimp_levels_config_adjust_by_colors`,`app/tools/gimplevelstool.c` 的 `gimp_levels_tool_color_picked`。
//! 通道編號同引擎的 Levels 參數:0 Value、1 紅、2 綠、3 藍、4 Alpha。顏色是非線性的 R'G'B'(0..1),也就是 GIMP 預設的
//! 感知 TRC;線性 TRC 沒有。

/// 吸管的三種用途。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Black,
    Gray,
    White,
}

/// `gimp_levels_config_input_from_color`:顏色在該通道上的輸入值。Value 取三色最大、Alpha 取 alpha。
pub fn input_from_color(channel: usize, c: [f64; 4]) -> f64 {
    match channel {
        0 => c[0].max(c[1]).max(c[2]),
        1 => c[0],
        2 => c[1],
        3 => c[2],
        _ => c[3],
    }
}

/// 一個通道的輸入設定(0..1)與 Gamma。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Input {
    pub low: f64,
    pub high: f64,
    pub gamma: f64,
}

/// `gimp_levels_config_adjust_by_colors`(單一顏色):黑點設輸入下限,白點設輸入上限;灰點在範圍為正、顏色不低於下限、
/// 且(以範圍正規化的)亮度不是純黑或純白時,把 Gamma 設成 `log(輸入) / log(亮度)`(夾在 0.1..10)。
pub fn adjust(mut input: Input, pick: Pick, channel: usize, c: [f64; 4]) -> Input {
    let v = input_from_color(channel, c);
    match pick {
        Pick::Black => input.low = v,
        Pick::White => input.high = v,
        Pick::Gray => {
            let lightness = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let range = input.high - input.low;
            let rel = v - input.low;
            if range > 0.0 && rel >= 0.0 {
                let (inten, out_light) = (rel / range, lightness / range);
                if out_light > 0.0001 && out_light < 0.9999 {
                    input.gamma = (inten.ln() / out_light.ln()).clamp(0.1, 10.0);
                }
            }
        }
    }
    input
}

/// 直方圖下 Gamma 把手的位置(0–255,`gimplevelstool.c`):低、高中點往外 `log10(1/gamma)` 個半寬。
pub fn gamma_position(low: f64, high: f64, gamma: f64) -> f64 {
    let delta = (high - low) / 2.0;
    low + delta + delta * (1.0 / gamma).log10()
}

/// `levels_linear_gamma_changed`:把手拖到 `x` 時的 Gamma(0.1–10,同 GIMP 的範圍);低高幾乎重合時不改。
pub fn gamma_at(low: f64, high: f64, x: f64) -> Option<f64> {
    let delta = (high - low) / 2.0;
    (delta >= 0.5).then(|| (1.0 / 10f64.powf((x - low - delta) / delta)).clamp(0.1, 10.0))
}

/// `gimp_brightness_contrast_config_to_levels_config`(`gimpbrightnesscontrastconfig.c`):亮度、對比(−1..1)換成
/// 色階的 `[low in, high in, low out, high out]`(0..1)。
pub fn from_brightness_contrast(brightness: f64, contrast: f64) -> [f64; 4] {
    let brightness = brightness / 2.0;
    let slant = ((contrast + 1.0) * std::f64::consts::FRAC_PI_4).tan();
    let [mut low_in, mut high_in] = [0.0, 1.0];
    let (mut low_out, mut high_out);
    if brightness >= 0.0 {
        low_out = -0.5 * slant + brightness * slant + 0.5;
        if low_out < 0.0 {
            low_out = 0.0;
            low_in = (-brightness * slant + 0.5 * slant - 0.5) / (slant - brightness * slant);
        }
        high_out = 0.5 * slant + 0.5;
        if high_out > 1.0 {
            high_out = 1.0;
            high_in = (-brightness * slant + 0.5 * slant + 0.5) / (slant - brightness * slant);
        }
    } else {
        low_out = 0.5 - 0.5 * slant;
        if low_out < 0.0 {
            low_out = 0.0;
            low_in = (0.5 * slant - 0.5) / (slant + brightness * slant);
        }
        high_out = slant * brightness + slant * 0.5 + 0.5;
        if high_out > 1.0 {
            high_out = 1.0;
            high_in = (0.5 * slant + 0.5) / (slant + brightness * slant);
        }
    }
    [low_in, high_in, low_out, high_out].map(|v: f64| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLAT: Input = Input { low: 0.0, high: 1.0, gamma: 1.0 };

    #[test]
    fn black_and_white_points_set_the_input_range_by_channel() {
        let c = [0.2, 0.4, 0.6, 1.0];
        assert_eq!(adjust(FLAT, Pick::Black, 0, c).low, 0.6, "Value takes the largest component");
        assert_eq!(adjust(FLAT, Pick::Black, 1, c).low, 0.2);
        assert_eq!(adjust(FLAT, Pick::White, 3, c).high, 0.6);
        assert_eq!(adjust(FLAT, Pick::White, 4, [0.0, 0.0, 0.0, 0.5]).high, 0.5);
    }

    #[test]
    fn the_gray_point_sets_gamma_so_that_the_picked_input_maps_to_its_lightness() {
        // Pure grey 0.5 on the whole range: input 0.5, lightness 0.5 → gamma = ln .5 / ln .5 = 1.
        assert!((adjust(FLAT, Pick::Gray, 0, [0.5, 0.5, 0.5, 1.0]).gamma - 1.0).abs() < 1e-9);
        // Red 0.25 picked on the red channel: gamma = ln(input) / ln(luminance of the colour).
        let lightness: f64 = 0.2126 * 0.25 + 0.7152 * 0.5 + 0.0722 * 0.5;
        assert!((adjust(FLAT, Pick::Gray, 1, [0.25, 0.5, 0.5, 1.0]).gamma - 0.25f64.ln() / lightness.ln()).abs() < 1e-9);
        // Pure black or white (and a colour below the black point) leaves gamma alone.
        assert_eq!(adjust(FLAT, Pick::Gray, 0, [0.0; 4]).gamma, 1.0);
        assert_eq!(adjust(FLAT, Pick::Gray, 0, [1.0; 4]).gamma, 1.0);
        let raised = Input { low: 0.5, ..FLAT };
        assert_eq!(adjust(raised, Pick::Gray, 0, [0.4, 0.4, 0.4, 1.0]).gamma, 1.0);
    }

    #[test]
    fn the_gamma_handle_sits_between_the_inputs() {
        assert_eq!(gamma_position(0.0, 255.0, 1.0), 127.5);
        assert!((gamma_at(0.0, 255.0, 0.0).unwrap() - 10.0).abs() < 1e-9);
        let x = gamma_position(20.0, 200.0, 2.0);
        assert!(x < 110.0 && (gamma_at(20.0, 200.0, x).unwrap() - 2.0).abs() < 1e-9);
        assert_eq!(gamma_at(100.0, 100.0, 50.0), None);
    }
}
