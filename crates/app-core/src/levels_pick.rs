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
}
