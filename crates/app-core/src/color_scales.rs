//! Color 面板的 RGB / LCh / HSV / CMYK 滑桿換算(GIMP 的 FG/BG 編輯器 Scales 與 CMYK 選色器)。顏色是 sRGB 編碼的 0..1。
//! LCh 是 D50 的 CIE LCh(ab);超出 sRGB 色域的值截斷(GIMP 另外標示超出色域,這裡沒有)。
//! CMYK 是沒有描述檔時 babl 的簡式(線性光);不使用 CMYK 描述檔(與 GIMP 有設定描述檔時不同)。

/// 目前用哪一組滑桿。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scale {
    #[default]
    Rgb,
    Lch,
    Hsv,
    Cmyk,
}

impl Scale {
    /// 各滑桿的名稱與最大值(最小值都是 0)。
    pub fn channels(self) -> &'static [(&'static str, f64)] {
        match self {
            Scale::Rgb => &[("R", 255.0), ("G", 255.0), ("B", 255.0)],
            Scale::Lch => &[("L", 100.0), ("C", 200.0), ("h", 360.0)],
            Scale::Hsv => &[("H", 360.0), ("S", 100.0), ("V", 100.0)],
            Scale::Cmyk => &[("C", 100.0), ("M", 100.0), ("Y", 100.0), ("K", 100.0)],
        }
    }

    /// 顏色換成各滑桿的值(沒用到的位置是 0)。
    pub fn values(self, rgb: [f32; 3]) -> [f32; 4] {
        if self == Scale::Lch {
            let [l, a, b] = gimp_engine_mem::rgb_to_lab(rgb.map(linear));
            let c = a.hypot(b);
            // 灰色的色相沒有意義(數值雜訊)。
            let h = if c < 0.01 { 0.0 } else { b.atan2(a).to_degrees().rem_euclid(360.0) };
            return [l.clamp(0.0, 100.0), c.min(200.0), h, 0.0];
        }
        let [a, b, c, d] = match self {
            Scale::Rgb => [rgb[0], rgb[1], rgb[2], 0.0],
            Scale::Lch => unreachable!("handled above"),
            Scale::Hsv => {
                let [h, s, v] = gimp_engine_mem::rgb_to_hsv(rgb);
                [h, s, v, 0.0]
            }
            Scale::Cmyk => gimp_engine_mem::srgb_to_ink(rgb),
        };
        let max = |i: usize| self.channels().get(i).map_or(0.0, |c| c.1 as f32);
        [a * max(0), b * max(1), c * max(2), d * max(3)]
    }

    /// [`Self::values`] 的反向。
    pub fn rgb(self, values: [f32; 4]) -> [f32; 3] {
        let unit: [f32; 4] = std::array::from_fn(|i| self.channels().get(i).map_or(0.0, |c| (values[i] / c.1 as f32).clamp(0.0, 1.0)));
        match self {
            Scale::Rgb => [unit[0], unit[1], unit[2]],
            Scale::Lch => {
                let (l, c, h) = (values[0].clamp(0.0, 100.0), values[1].clamp(0.0, 200.0), values[2].to_radians());
                gimp_engine_mem::lab_to_rgb([l, c * h.cos(), c * h.sin()]).map(|v| encoded(v.clamp(0.0, 1.0)))
            }
            Scale::Hsv => gimp_engine_mem::hsv_to_rgb([unit[0], unit[1], unit[2]]),
            Scale::Cmyk => gimp_engine_mem::ink_to_srgb(unit),
        }
    }
}

fn linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn encoded(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_convert_both_ways() {
        let close = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.5);
        assert!(close(&Scale::Hsv.values([1.0, 0.5, 0.0]), &[30.0, 100.0, 100.0, 0.0]));
        assert!(close(&Scale::Cmyk.values([1.0, 0.0, 0.0]), &[0.0, 100.0, 100.0, 0.0]));
        // sRGB 紅在 D50 Lab 是 (54.29, 80.81, 69.89)。
        assert!(close(&Scale::Lch.values([1.0, 0.0, 0.0]), &[54.3, 106.8, 40.9, 0.0]), "{:?}", Scale::Lch.values([1.0, 0.0, 0.0]));
        for scale in [Scale::Rgb, Scale::Lch, Scale::Hsv, Scale::Cmyk] {
            for rgb in [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.2, 0.4, 0.8]] {
                let back = scale.rgb(scale.values(rgb));
                assert!(back.iter().zip(rgb).all(|(a, b)| (a - b).abs() < 1e-3), "{scale:?} {rgb:?} {back:?}");
            }
        }
    }
}
