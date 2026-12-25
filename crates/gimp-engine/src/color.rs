//! 像素格式與色彩空間。
//!
//! 刻意拆成互相獨立的概念(模型 / 精度 / Alpha / 原色 / 傳遞函數 / 混合空間),
//! 因為它們各自獨立變化:同一個 `RGBA F32` 可以是線性 sRGB,也可以是 Display P3 的 PQ 編碼。
//! `PixelFormat` 與 `ColorSpace` 的**形狀**屬於公開 API,現在就要定;
//! 能支援哪些組合是實作問題,可以逐步擴充(兩個 enum 都是 `non_exhaustive`)。

use crate::ids::ProfileId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ColorModel {
    Gray,
    Rgb,
    Cmyk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Precision {
    U8,
    U16,
    F16,
    F32,
    /// 32 位元整數。
    U32,
    /// 64 位元浮點。
    F64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlphaMode {
    /// 沒有 alpha 通道。
    None,
    Straight,
    Premultiplied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PixelFormat {
    pub model: ColorModel,
    pub precision: Precision,
    pub alpha: AlphaMode,
}

impl PixelFormat {
    pub const GRAY8: Self = Self::new(ColorModel::Gray, Precision::U8, AlphaMode::None);
    pub const RGBA8: Self = Self::new(ColorModel::Rgb, Precision::U8, AlphaMode::Straight);
    pub const RGBA16: Self = Self::new(ColorModel::Rgb, Precision::U16, AlphaMode::Straight);
    pub const RGBA_F32: Self = Self::new(ColorModel::Rgb, Precision::F32, AlphaMode::Straight);
    /// 灰階加 alpha:文件的圖層都有 alpha,所以灰階文件是這個(`GRAY8` 沒有 alpha)。
    pub const GRAY_A8: Self = Self::new(ColorModel::Gray, Precision::U8, AlphaMode::Straight);

    /// `GRAY_A8` 的 16 位元版。
    pub const GRAY_A16: Self = Self::new(ColorModel::Gray, Precision::U16, AlphaMode::Straight);

    pub const fn is_gray(&self) -> bool {
        matches!(self.model, ColorModel::Gray)
    }

    /// 記憶體裡以 f32 儲存的精度:半精度、單精度與 64 位元浮點,以及 32 位元整數。
    /// 後兩者超過 f32 的有效位數(24 位元)的部分不保留。
    pub const fn is_float(&self) -> bool {
        matches!(self.precision, Precision::F16 | Precision::F32 | Precision::F64 | Precision::U32)
    }

    pub const fn new(model: ColorModel, precision: Precision, alpha: AlphaMode) -> Self {
        Self { model, precision, alpha }
    }

    pub const fn channels(&self) -> usize {
        let color = match self.model {
            ColorModel::Gray => 1,
            ColorModel::Rgb => 3,
            ColorModel::Cmyk => 4,
        };
        color + if matches!(self.alpha, AlphaMode::None) { 0 } else { 1 }
    }

    pub const fn bytes_per_pixel(&self) -> usize {
        let per_channel = match self.precision {
            Precision::U8 => 1,
            Precision::U16 | Precision::F16 => 2,
            Precision::F32 | Precision::U32 => 4,
            Precision::F64 => 8,
        };
        self.channels() * per_channel
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Primaries {
    Srgb,
    DisplayP3,
    AdobeRgb,
    Rec2020,
    /// 由 `Engine::register_icc_profile` 註冊的描述檔。
    Icc(ProfileId),
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum TransferFunction {
    Linear,
    Srgb,
    Gamma(f32),
    Pq,
    Hlg,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorSpace {
    pub primaries: Primaries,
    pub transfer: TransferFunction,
}

impl ColorSpace {
    pub const SRGB: Self = Self { primaries: Primaries::Srgb, transfer: TransferFunction::Srgb };
    pub const LINEAR_SRGB: Self = Self { primaries: Primaries::Srgb, transfer: TransferFunction::Linear };
}

/// 圖層混合在哪個空間進行。**直接決定與 GIMP 輸出是否一致**:
/// 同樣的 Multiply,在線性光與感知(gamma 編碼)空間算出來的結果不同。
/// 屬於文件的屬性(GIMP 2.10+ 也是),所以 XCF 往返時必須保留。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BlendSpace {
    /// 直接在 sRGB 編碼值上混合與合成。
    Perceptual,
    /// GIMP 3 的預設:在線性光下合成,各圖層模式的混合函式空間依 GIMP 的模式表。
    #[default]
    Linear,
}

/// D50 適應的 sRGB 線性 → XYZ 矩陣(babl 的 sRGB 色彩空間用的就是這組,列和 `GIMP_RGB_LUMINANCE_*` 一致)。
const RGB_TO_XYZ: [[f64; 3]; 3] = [[0.436_074_7, 0.385_064_9, 0.143_080_4], [0.222_504_5, 0.716_878_6, 0.060_616_9], [0.013_932_2, 0.097_104_5, 0.714_173_3]];
const D50: [f64; 3] = [0.964_22, 1.0, 0.825_21];

fn mat_inverse(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let c = |a: usize, b: usize, c: usize, d: usize| m[a][b] * m[c][d] - m[a][d] * m[c][b];
    [
        [c(1, 1, 2, 2) / det, -c(0, 1, 2, 2) / det, c(0, 1, 1, 2) / det],
        [-c(1, 0, 2, 2) / det, c(0, 0, 2, 2) / det, -c(0, 0, 1, 2) / det],
        [c(1, 0, 2, 1) / det, -c(0, 0, 2, 1) / det, c(0, 0, 1, 1) / det],
    ]
}

fn lab_f(t: f64) -> f64 {
    if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 }
}

fn lab_f_inv(f: f64) -> f64 {
    if f * f * f > 216.0 / 24389.0 { f * f * f } else { (116.0 * f - 16.0) * 27.0 / 24389.0 }
}

pub fn rgb_to_lab(rgb: [f32; 3]) -> [f32; 3] {
    let xyz: [f64; 3] = std::array::from_fn(|i| (0..3).map(|j| RGB_TO_XYZ[i][j] * rgb[j] as f64).sum());
    let f: [f64; 3] = std::array::from_fn(|i| lab_f(xyz[i] / D50[i]));
    [(116.0 * f[1] - 16.0) as f32, (500.0 * (f[0] - f[1])) as f32, (200.0 * (f[1] - f[2])) as f32]
}

pub fn lab_to_rgb(lab: [f32; 3]) -> [f32; 3] {
    let fy = (lab[0] as f64 + 16.0) / 116.0;
    let (fx, fz) = (fy + lab[1] as f64 / 500.0, fy - lab[2] as f64 / 200.0);
    let xyz = [lab_f_inv(fx) * D50[0], lab_f_inv(fy) * D50[1], lab_f_inv(fz) * D50[2]];
    let inv = mat_inverse(RGB_TO_XYZ);
    std::array::from_fn(|i| (0..3).map(|j| inv[i][j] * xyz[j]).sum::<f64>() as f32)
}
