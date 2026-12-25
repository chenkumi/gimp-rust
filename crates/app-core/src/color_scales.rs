//! Color 面板的 RGB / HSV / CMYK 滑桿換算(GIMP 的 FG/BG 編輯器 Scales 與 CMYK 選色器)。顏色是 sRGB 編碼的 0..1。
//! CMYK 是沒有描述檔時 babl 的簡式(線性光);不使用 CMYK 描述檔(與 GIMP 有設定描述檔時不同)。

/// 目前用哪一組滑桿。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scale {
    #[default]
    Rgb,
    Hsv,
    Cmyk,
}

impl Scale {
    /// 各滑桿的名稱與最大值(最小值都是 0)。
    pub fn channels(self) -> &'static [(&'static str, f64)] {
        match self {
            Scale::Rgb => &[("R", 255.0), ("G", 255.0), ("B", 255.0)],
            Scale::Hsv => &[("H", 360.0), ("S", 100.0), ("V", 100.0)],
            Scale::Cmyk => &[("C", 100.0), ("M", 100.0), ("Y", 100.0), ("K", 100.0)],
        }
    }

    /// 顏色換成各滑桿的值(沒用到的位置是 0)。
    pub fn values(self, rgb: [f32; 3]) -> [f32; 4] {
        let [a, b, c, d] = match self {
            Scale::Rgb => [rgb[0], rgb[1], rgb[2], 0.0],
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
            Scale::Hsv => gimp_engine_mem::hsv_to_rgb([unit[0], unit[1], unit[2]]),
            Scale::Cmyk => gimp_engine_mem::ink_to_srgb(unit),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_convert_both_ways() {
        let close = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.5);
        assert!(close(&Scale::Hsv.values([1.0, 0.5, 0.0]), &[30.0, 100.0, 100.0, 0.0]));
        assert!(close(&Scale::Cmyk.values([1.0, 0.0, 0.0]), &[0.0, 100.0, 100.0, 0.0]));
        for scale in [Scale::Rgb, Scale::Hsv, Scale::Cmyk] {
            for rgb in [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.2, 0.4, 0.8]] {
                let back = scale.rgb(scale.values(rgb));
                assert!(back.iter().zip(rgb).all(|(a, b)| (a - b).abs() < 1e-3), "{scale:?} {rgb:?} {back:?}");
            }
        }
    }
}
