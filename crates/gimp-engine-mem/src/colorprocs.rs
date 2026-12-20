//! Colors 選單的點運算:Threshold、Brightness-Contrast、Posterize、Desaturate、Hue-Saturation、Colorize、Levels。
//!
//! 移植自 GIMP(GPL-3.0-or-later)`app/operations/`:`gimpoperationthreshold.c`、`gimpoperationbrightnesscontrast.c`、
//! `gimpoperationposterize.c`、`gimpoperationdesaturate.c`、`gimpoperationhuesaturation.c`、`gimpoperationcolorize.c`、
//! `gimpoperationlevels.c`(設定值與預設值見各自的 `*config.c`)。每個運算在 GIMP 裡指定了工作的色彩空間,這裡照做:
//! - Threshold、Hue-Saturation(HSL 取自 sRGB 非線性值)、Posterize、Desaturate(Luma 以外的模式)、Levels(工具預設是 perceptual)
//!   在**非線性**(R'G'B')值上算;
//! - Brightness-Contrast(點運算預設的 TRC 是線性)、Desaturate 的 Luminance、Colorize 在**線性**值上算。
//!
//! 圖層儲存的是 sRGB 編碼值(`ColorSpace::SRGB`)或線性值(`LINEAR_SRGB`);要的空間與儲存不同時先轉換、算完轉回。
//! 轉換用 sRGB 的傳遞函數;GIMP 的 R~G~B~(perceptual)與 R'G'B' 在 sRGB 影像上相同,所以不區分。
//!
//! 未對齊:
//! - 數值參數用對話框的單位(Threshold 0–255、Brightness/Contrast -127–127、Hue -180–180、Saturation/Lightness -100–100),
//!   GIMP 的運算內部是 0–1;換算寫在各程序裡。
//! - Hue-Saturation 只開放主控(Master)的色相、飽和度、明度與重疊;六個色域各自的調整還沒有介面
//!   (運算本身依 GIMP 完整移植,色域陣列在這裡固定為 0)。
//! - Levels 只開放主控通道(輸入上下限、Gamma、輸出上下限、兩個 Clamp);紅綠藍 Alpha 各自的通道與直方圖、自動色階沒有做。
//! - Colorize 保留 GIMP 的老行為:在線性值上算亮度,卻把非線性的 HSL 轉換結果直接當線性值寫回(原始碼註解自己承認)。
//! - 單位換算與取整:8 位元存回時四捨五入(GIMP 經 float 再轉 u8,同樣是最近值)。

use std::sync::Arc;

use gimp_engine::extension::{Args, ParamSpec, ParamType, PixelTile, ProcedureContext, ProcedureVersion, ResourceLimits};
use gimp_engine::{EngineError, PixelFormat, Procedure, ProcedureInfo, Result, TileCoord, TransferFunction, Value};

/// 運算工作的色彩空間。
#[derive(Clone, Copy, PartialEq)]
enum Space {
    Linear,
    NonLinear,
}

fn eotf(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn oetf(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn convert(rgb: [f32; 3], from: Space, to: Space) -> [f32; 3] {
    match (from, to) {
        (Space::Linear, Space::NonLinear) => rgb.map(oetf),
        (Space::NonLinear, Space::Linear) => rgb.map(eotf),
        _ => rgb,
    }
}

/// 逐像素套用 `f`(輸入輸出都是 `space` 裡的非預乘 RGBA,0..1),整層、逐分塊。
fn run_point(cx: &mut ProcedureContext<'_>, space: Space, f: &(dyn Fn([f32; 4]) -> [f32; 4] + Sync)) -> Result<()> {
    let layer = cx.layer.ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
    let stored = if cx.image.layer_color_space(layer)?.transfer == TransferFunction::Linear { Space::Linear } else { Space::NonLinear };
    let bounds = cx.image.layer_rect(layer)?;
    let tile = cx.image.tile_size();
    let (tiles_x, tiles_y) = (bounds.w.div_ceil(tile) as i32, bounds.h.div_ceil(tile) as i32);
    let total = (tiles_x * tiles_y).max(1) as f32;
    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            if (cx.is_cancelled)() {
                return Err(EngineError::Cancelled);
            }
            (cx.progress)((ty * tiles_x + tx) as f32 / total, "");
            // 稀疏:沒配置的分塊是全透明。這些運算不會讓透明像素變得可見(alpha 不變),所以不必配置。
            let Some(t) = cx.image.read_tile(layer, TileCoord { tx, ty })? else { continue };
            let mut data = t.data.to_vec();
            let apply = |px: [f32; 4]| -> [f32; 4] {
                let rgb = convert([px[0], px[1], px[2]], stored, space);
                let out = f([rgb[0], rgb[1], rgb[2], px[3]]);
                let back = convert([out[0], out[1], out[2]], space, stored);
                [back[0], back[1], back[2], out[3]]
            };
            match t.format {
                PixelFormat::RGBA_F32 => {
                    for p in data.chunks_exact_mut(16) {
                        let g = |i: usize| f32::from_le_bytes([p[i * 4], p[i * 4 + 1], p[i * 4 + 2], p[i * 4 + 3]]);
                        let out = apply([g(0), g(1), g(2), g(3)]);
                        for (i, v) in out.iter().enumerate() {
                            p[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
                        }
                    }
                }
                PixelFormat::RGBA16 => {
                    for p in data.chunks_exact_mut(8) {
                        let g = |i: usize| u16::from_le_bytes([p[i * 2], p[i * 2 + 1]]) as f32 / 65535.0;
                        let out = apply([g(0), g(1), g(2), g(3)]);
                        for (i, v) in out.iter().enumerate() {
                            p[i * 2..i * 2 + 2].copy_from_slice(&((v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_le_bytes());
                        }
                    }
                }
                _ => {
                    for p in data.chunks_exact_mut(4) {
                        let out = apply([p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, p[3] as f32 / 255.0]);
                        for (i, v) in out.iter().enumerate() {
                            p[i] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        }
                    }
                }
            }
            cx.image.write_tile(layer, &PixelTile { data: Arc::from(data), ..t })?;
        }
    }
    Ok(())
}

fn arg(args: &Args, name: &str, default: f64) -> f64 {
    match args.get(name) {
        Some(Value::Float(v)) => *v,
        Some(Value::Int(v)) => *v as f64,
        Some(Value::Bool(b)) => *b as i64 as f64,
        _ => default,
    }
}

fn float_param(name: &str, label: &str, default: f64, range: (f64, f64)) -> ParamSpec {
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Float, default: Some(Value::Float(default)), range: Some(range) }
}

fn int_param(name: &str, label: &str, default: i64, range: (f64, f64)) -> ParamSpec {
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Int, default: Some(Value::Int(default)), range: Some(range) }
}

fn bool_param(name: &str, label: &str, default: bool) -> ParamSpec {
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Bool, default: Some(Value::Bool(default)), range: None }
}

fn info(name: &str, label: &str, params: Vec<ParamSpec>) -> ProcedureInfo {
    ProcedureInfo {
        name: name.into(),
        version: ProcedureVersion { major: 1, minor: 0 },
        label: label.into(),
        menu_path: vec!["Colors".into(), label.into()],
        params,
        needs_layer: true,
        effect_capable: true,
        limits: ResourceLimits::default(),
    }
}

/// 一個點運算程序:名稱、參數與「由參數得到逐像素函數」的建構函式。
struct PointProc {
    info: ProcedureInfo,
    space: fn(&Args) -> Space,
    build: fn(&Args) -> Box<dyn Fn([f32; 4]) -> [f32; 4] + Sync>,
}

impl Procedure for PointProc {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        let f = (self.build)(args);
        run_point(cx, (self.space)(args), &*f)?;
        Ok(vec![])
    }
}

pub fn register(r: &mut gimp_engine::ProcedureRegistry) {
    let procs: Vec<PointProc> = vec![
        PointProc {
            info: info(
                "gimp:threshold",
                "Threshold",
                vec![
                    int_param("channel", "Channel", 0, (0.0, 6.0)),
                    float_param("low", "Low threshold", 127.0, (0.0, 255.0)),
                    float_param("high", "High threshold", 255.0, (0.0, 255.0)),
                ],
            ),
            space: |_| Space::NonLinear,
            build: threshold,
        },
        PointProc {
            info: info(
                "gimp:brightness-contrast",
                "Brightness-Contrast",
                vec![float_param("brightness", "Brightness", 0.0, (-127.0, 127.0)), float_param("contrast", "Contrast", 0.0, (-127.0, 127.0))],
            ),
            space: |_| Space::Linear,
            build: brightness_contrast,
        },
        PointProc {
            info: info("gimp:posterize", "Posterize", vec![int_param("levels", "Posterize levels", 3, (2.0, 256.0))]),
            space: |_| Space::NonLinear,
            build: posterize,
        },
        PointProc {
            info: info("gimp:desaturate", "Desaturate", vec![int_param("mode", "Mode", 3, (0.0, 4.0))]),
            space: |a| if arg(a, "mode", 3.0) as i64 == 3 { Space::Linear } else { Space::NonLinear },
            build: desaturate,
        },
        PointProc {
            info: info(
                "gimp:hue-saturation",
                "Hue-Saturation",
                vec![
                    float_param("hue", "Hue", 0.0, (-180.0, 180.0)),
                    float_param("saturation", "Saturation", 0.0, (-100.0, 100.0)),
                    float_param("lightness", "Lightness", 0.0, (-100.0, 100.0)),
                    float_param("overlap", "Overlap", 0.0, (0.0, 100.0)),
                ],
            ),
            space: |_| Space::NonLinear,
            build: hue_saturation,
        },
        PointProc {
            info: info(
                "gimp:colorize",
                "Colorize",
                vec![
                    float_param("hue", "Hue", 180.0, (0.0, 360.0)),
                    float_param("saturation", "Saturation", 50.0, (0.0, 100.0)),
                    float_param("lightness", "Lightness", 0.0, (-100.0, 100.0)),
                ],
            ),
            space: |_| Space::Linear,
            build: colorize,
        },
        PointProc {
            info: info(
                "gimp:levels",
                "Levels",
                vec![
                    float_param("low-input", "Low input", 0.0, (0.0, 255.0)),
                    float_param("high-input", "High input", 255.0, (0.0, 255.0)),
                    bool_param("clamp-input", "Clamp input", false),
                    float_param("gamma", "Gamma", 1.0, (0.1, 10.0)),
                    float_param("low-output", "Low output", 0.0, (0.0, 255.0)),
                    float_param("high-output", "High output", 255.0, (0.0, 255.0)),
                    bool_param("clamp-output", "Clamp output", false),
                ],
            ),
            space: |_| Space::NonLinear,
            build: levels,
        },
    ];
    for p in procs {
        r.register(Arc::new(p)).expect("unique");
    }
}

const LUMA_RED: f32 = 0.222_488_4;
const LUMA_GREEN: f32 = 0.716_903_7;
const LUMA_BLUE: f32 = 0.060_607_91;

/// `gimpoperationthreshold.c`:channel 依 `GimpHistogramChannel`(0 Value、1 R、2 G、3 B、4 Alpha、5 Luminance、6 RGB);
/// 值在 [low, high] 內(含)為白,否則黑;alpha 不變。
fn threshold(args: &Args) -> Box<dyn Fn([f32; 4]) -> [f32; 4] + Sync> {
    let channel = arg(args, "channel", 0.0) as i64;
    let (low, high) = ((arg(args, "low", 127.0) / 255.0) as f32, (arg(args, "high", 255.0) / 255.0) as f32);
    Box::new(move |p| {
        let value = match channel {
            1 => p[0],
            2 => p[1],
            3 => p[2],
            4 => p[3],
            5 => LUMA_RED * p[0] + LUMA_GREEN * p[1] + LUMA_BLUE * p[2],
            6 => p[0].min(p[1]).min(p[2]),
            _ => p[0].max(p[1]).max(p[2]),
        };
        let v = if value >= low && value <= high { 1.0 } else { 0.0 };
        [v, v, v, p[3]]
    })
}

/// `gimpoperationbrightnesscontrast.c`:`brightness / 2` 與 `tan((contrast + 1) π/4)`;對話框的 -127..127 換成 -1..1。
fn brightness_contrast(args: &Args) -> Box<dyn Fn([f32; 4]) -> [f32; 4] + Sync> {
    let brightness = arg(args, "brightness", 0.0) / 127.0 / 2.0;
    let slant = ((arg(args, "contrast", 0.0) / 127.0 + 1.0) * std::f64::consts::FRAC_PI_4).tan();
    let map = move |v: f32| -> f32 {
        let v = v as f64;
        let v = if brightness < 0.0 { v * (1.0 + brightness) } else { v + (1.0 - v) * brightness };
        ((v - 0.5) * slant + 0.5) as f32
    };
    Box::new(move |p| [map(p[0]), map(p[1]), map(p[2]), p[3]])
}

/// `gimpoperationposterize.c`:`RINT(v · (levels − 1)) / (levels − 1)`,連 alpha 一起(RINT = 四捨六入五取偶)。
fn posterize(args: &Args) -> Box<dyn Fn([f32; 4]) -> [f32; 4] + Sync> {
    let levels = (arg(args, "levels", 3.0).clamp(2.0, 256.0) - 1.0) as f32;
    Box::new(move |p| p.map(|v| (v * levels).round_ties_even() / levels))
}

/// `gimpoperationdesaturate.c`:mode 0 Lightness、1 Luma、2 Average、3 Luminance、4 Value。
/// Luma 用 sRGB 的亮度係數(babl 取自色彩空間,sRGB 是 0.2126729 / 0.7151522 / 0.0721750)套在非線性值上;
/// Luminance 同係數套在線性值上(工作空間由 `space` 決定)。
fn desaturate(args: &Args) -> Box<dyn Fn([f32; 4]) -> [f32; 4] + Sync> {
    let mode = arg(args, "mode", 3.0) as i64;
    Box::new(move |p| {
        let v = match mode {
            0 => (p[0].max(p[1]).max(p[2]) + p[0].min(p[1]).min(p[2])) / 2.0,
            2 => (p[0] + p[1] + p[2]) / 3.0,
            4 => p[0].max(p[1]).max(p[2]),
            _ => 0.212_672_9 * p[0] + 0.715_152_2 * p[1] + 0.072_175 * p[2],
        };
        [v, v, v, p[3]]
    })
}

fn rgb_to_hsl(rgb: [f32; 3]) -> [f32; 3] {
    let (max, min) = (rgb[0].max(rgb[1]).max(rgb[2]), rgb[0].min(rgb[1]).min(rgb[2]));
    let l = (max + min) / 2.0;
    if max == min {
        return [0.0, 0.0, l];
    }
    let d = max - min;
    let s = if l <= 0.5 { d / (max + min) } else { d / (2.0 - max - min) };
    let h = if rgb[0] == max {
        (rgb[1] - rgb[2]) / d
    } else if rgb[1] == max {
        2.0 + (rgb[2] - rgb[0]) / d
    } else {
        4.0 + (rgb[0] - rgb[1]) / d
    };
    let h = h / 6.0;
    [if h < 0.0 { h + 1.0 } else { h }, s, l]
}

/// `gimp_hsl_value` / `gimp_hsl_to_rgb`(`gimpcolorspace.c`,Colorize 也有一份副本)。
fn hsl_value(n1: f64, n2: f64, mut hue: f64) -> f64 {
    if hue > 6.0 {
        hue -= 6.0;
    } else if hue < 0.0 {
        hue += 6.0;
    }
    if hue < 1.0 {
        n1 + (n2 - n1) * hue
    } else if hue < 3.0 {
        n2
    } else if hue < 4.0 {
        n1 + (n2 - n1) * (4.0 - hue)
    } else {
        n1
    }
}

fn hsl_to_rgb(hsl: [f32; 3]) -> [f32; 3] {
    if hsl[1] == 0.0 {
        return [hsl[2]; 3];
    }
    let (h, s, l) = (hsl[0] as f64, hsl[1] as f64, hsl[2] as f64);
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let m1 = 2.0 * l - m2;
    [hsl_value(m1, m2, h * 6.0 + 2.0) as f32, hsl_value(m1, m2, h * 6.0) as f32, hsl_value(m1, m2, h * 6.0 - 2.0) as f32]
}

/// `gimpoperationhuesaturation.c`。色域陣列(0 = 全部,1–6 = 紅黃綠青藍洋紅)在這裡只有主控有值。
fn hue_saturation(args: &Args) -> Box<dyn Fn([f32; 4]) -> [f32; 4] + Sync> {
    let master = (
        (arg(args, "hue", 0.0) / 180.0) as f32,
        (arg(args, "saturation", 0.0) / 100.0) as f32,
        (arg(args, "lightness", 0.0) / 100.0) as f32,
    );
    let overlap = (arg(args, "overlap", 0.0) / 100.0) as f32 / 2.0;
    // 各色域的調整(索引 1–6);主控在 `master`。
    let (hue, sat, light) = ([0.0f32; 7], [0.0f32; 7], [0.0f32; 7]);
    let map_hue = move |range: usize, v: f32| {
        let v = v + (master.0 + hue[range]) / 2.0;
        if v < 0.0 { v + 1.0 } else if v > 1.0 { v - 1.0 } else { v }
    };
    let map_sat = move |range: usize, v: f32| (v * (master.1 + sat[range] + 1.0)).clamp(0.0, 1.0);
    let map_light = move |range: usize, v: f32| {
        let t = master.2 + light[range];
        if t < 0.0 { v * (t + 1.0) } else { v + t * (1.0 - v) }
    };
    Box::new(move |p| {
        let mut hsl = rgb_to_hsl([p[0], p[1], p[2]]);
        let h = hsl[0] * 6.0;
        let (mut hue_i, mut secondary, mut use_secondary, mut primary_i, mut secondary_i) = (0usize, 0usize, false, 0.0f32, 0.0f32);
        for counter in 0..7 {
            let threshold = counter as f32 + 0.5;
            if h < threshold + overlap {
                hue_i = counter;
                if overlap > 0.0 && h > threshold - overlap {
                    use_secondary = true;
                    secondary = counter + 1;
                    secondary_i = (h - threshold + overlap) / (2.0 * overlap);
                    primary_i = 1.0 - secondary_i;
                } else {
                    use_secondary = false;
                }
                break;
            }
        }
        if hue_i >= 6 {
            hue_i = 0;
            use_secondary = false;
        }
        if secondary >= 6 {
            secondary = 0;
        }
        // 換成 GimpHueRange 的值(1–6)。
        hue_i += 1;
        secondary += 1;
        if use_secondary {
            let v = hue[hue_i] * primary_i + hue[secondary] * secondary_i;
            let mut nh = hsl[0] + (master.0 + v) / 2.0;
            nh = if nh < 0.0 { nh + 1.0 } else if nh > 1.0 { nh - 1.0 } else { nh };
            hsl[0] = nh;
            hsl[1] = map_sat(hue_i, hsl[1]) * primary_i + map_sat(secondary, hsl[1]) * secondary_i;
            hsl[2] = map_light(hue_i, hsl[2]) * primary_i + map_light(secondary, hsl[2]) * secondary_i;
        } else if hsl[1] <= 0.0 {
            // 無彩色只調明度(只用主控)。
            hsl[2] = map_light(0, hsl[2]);
        } else {
            hsl[0] = map_hue(hue_i, hsl[0]);
            hsl[2] = map_light(hue_i, hsl[2]);
            hsl[1] = map_sat(hue_i, hsl[1]);
        }
        let rgb = hsl_to_rgb(hsl);
        [rgb[0], rgb[1], rgb[2], p[3]]
    })
}

/// `gimpoperationcolorize.c`(色相 0–360 換成 0–1;飽和度、明度 ±100 換成 ±1)。亮度用 `GIMP_RGB_LUMINANCE`(線性值),
/// 結果是非線性的 HSL 轉換直接寫回(見檔頭的未對齊說明)。
fn colorize(args: &Args) -> Box<dyn Fn([f32; 4]) -> [f32; 4] + Sync> {
    let hue = (arg(args, "hue", 180.0) / 360.0) as f32;
    let saturation = (arg(args, "saturation", 50.0) / 100.0) as f32;
    let lightness = (arg(args, "lightness", 0.0) / 100.0) as f32;
    Box::new(move |p| {
        let mut lum = LUMA_RED * p[0] + LUMA_GREEN * p[1] + LUMA_BLUE * p[2];
        if lightness > 0.0 {
            lum = lum * (1.0 - lightness) + (1.0 - (1.0 - lightness));
        } else if lightness < 0.0 {
            lum *= lightness + 1.0;
        }
        let rgb = hsl_to_rgb([hue, saturation, lum]);
        [rgb[0], rgb[1], rgb[2], p[3]]
    })
}

/// `gimpoperationlevels.c` 的 `gimp_operation_levels_map`,只有主控通道(套在 RGB,不動 alpha)。輸入輸出以 0–255 為單位。
fn levels(args: &Args) -> Box<dyn Fn([f32; 4]) -> [f32; 4] + Sync> {
    let (low_in, high_in) = (arg(args, "low-input", 0.0) / 255.0, arg(args, "high-input", 255.0) / 255.0);
    let (low_out, high_out) = (arg(args, "low-output", 0.0) / 255.0, arg(args, "high-output", 255.0) / 255.0);
    let (clamp_in, clamp_out) = (arg(args, "clamp-input", 0.0) != 0.0, arg(args, "clamp-output", 0.0) != 0.0);
    let inv_gamma = 1.0 / arg(args, "gamma", 1.0).clamp(0.1, 10.0);
    let map = move |v: f32| -> f32 {
        let mut v = v as f64;
        v = if high_in != low_in { (v - low_in) / (high_in - low_in) } else { v - low_in };
        if clamp_in {
            v = v.clamp(0.0, 1.0);
        }
        if inv_gamma != 1.0 && v > 0.0 {
            v = v.powf(inv_gamma);
        }
        v = if high_out >= low_out { v * (high_out - low_out) + low_out } else { low_out - v * (low_out - high_out) };
        if clamp_out {
            v = v.clamp(0.0, 1.0);
        }
        v as f32
    };
    Box::new(move |p| [map(p[0]), map(p[1]), map(p[2]), p[3]])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[(&str, f64)]) -> Args {
        list.iter().map(|(k, v)| (k.to_string(), Value::Float(*v))).collect()
    }

    #[test]
    fn threshold_includes_both_ends_and_keeps_alpha() {
        let f = threshold(&args(&[("low", 51.0), ("high", 153.0)]));
        assert_eq!(f([0.2, 0.2, 0.2, 0.5]), [1.0, 1.0, 1.0, 0.5], "low end is inside (51/255 = 0.2)");
        assert_eq!(f([0.6, 0.6, 0.6, 1.0])[0], 1.0, "high end is inside (153/255 = 0.6)");
        assert_eq!(f([0.61, 0.0, 0.0, 1.0])[0], 0.0, "Value channel takes the maximum of R, G, B");
        let lum = threshold(&args(&[("channel", 5.0), ("low", 128.0)]));
        assert_eq!(lum([1.0, 0.0, 0.0, 1.0])[0], 0.0, "red alone has luminance 0.22");
    }

    #[test]
    fn brightness_contrast_follows_gimps_curve() {
        let id = brightness_contrast(&args(&[]));
        assert!((id([0.3, 0.5, 0.9, 1.0])[2] - 0.9).abs() < 1e-6, "zero is the identity");
        let b = brightness_contrast(&args(&[("brightness", 127.0)])); // brightness/2 = 0.5
        assert!((b([0.5, 0.0, 1.0, 1.0])[0] - 0.75).abs() < 1e-6 && (b([0.5, 0.0, 1.0, 1.0])[1] - 0.5).abs() < 1e-6);
        let c = brightness_contrast(&args(&[("contrast", 127.0)])); // slant = tan(π/2·…) huge → hard threshold around 0.5
        assert!(c([0.51, 0.49, 0.5, 1.0])[0] > 1.0 && c([0.51, 0.49, 0.5, 1.0])[1] < 0.0);
        assert!((c([0.5, 0.5, 0.5, 1.0])[0] - 0.5).abs() < 1e-6, "0.5 is the pivot");
    }

    #[test]
    fn posterize_rounds_to_the_nearest_level_even_on_ties() {
        let f = posterize(&args(&[("levels", 3.0)]));
        assert_eq!(f([0.24, 0.26, 0.75, 1.0]), [0.0, 0.5, 1.0, 1.0]);
        assert_eq!(f([0.25, 0.75, 0.5, 0.0])[..2], [0.0, 1.0], "ties go to even: 0.5 → 0, 1.5 → 2");
    }

    #[test]
    fn desaturate_modes() {
        let p = [0.8, 0.2, 0.4, 1.0];
        assert_eq!(desaturate(&args(&[("mode", 0.0)]))(p)[0], 0.5);
        assert!((desaturate(&args(&[("mode", 2.0)]))(p)[1] - 1.4 / 3.0).abs() < 1e-6);
        assert_eq!(desaturate(&args(&[("mode", 4.0)]))(p)[2], 0.8);
        let lum = desaturate(&args(&[("mode", 3.0)]))(p);
        assert!((lum[0] - (0.2126729 * 0.8 + 0.7151522 * 0.2 + 0.072175 * 0.4)).abs() < 1e-6 && lum[0] == lum[2]);
    }

    #[test]
    fn hue_saturation_master_rotates_scales_and_lightens() {
        // 純紅,色相 +60° = +1/6 圈 → 黃。
        let h = hue_saturation(&args(&[("hue", 60.0)]))([1.0, 0.0, 0.0, 1.0]);
        assert!((h[0] - 1.0).abs() < 1e-5 && (h[1] - 1.0).abs() < 1e-5 && h[2].abs() < 1e-5);
        // 飽和度 -100:變成灰(L = 0.5)。
        let g = hue_saturation(&args(&[("saturation", -100.0)]))([1.0, 0.0, 0.0, 1.0]);
        assert!(g.iter().take(3).all(|v| (v - 0.5).abs() < 1e-5));
        // 無彩色只受明度影響。
        let l = hue_saturation(&args(&[("lightness", 50.0), ("hue", 90.0)]))([0.4, 0.4, 0.4, 1.0]);
        assert!(l.iter().take(3).all(|v| (v - 0.7).abs() < 1e-5));
    }

    #[test]
    fn colorize_uses_the_source_luminance() {
        let f = colorize(&args(&[("hue", 0.0), ("saturation", 100.0)]));
        let dark = f([0.0, 0.0, 0.0, 1.0]);
        let mid = f([0.5, 0.5, 0.5, 0.25]);
        assert_eq!(dark[..3], [0.0, 0.0, 0.0]);
        assert_eq!(mid[3], 0.25);
        assert!(mid[0] > mid[1] && (mid[1] - mid[2]).abs() < 1e-6, "hue 0 is red");
    }

    #[test]
    fn levels_map_input_gamma_and_output() {
        let f = levels(&args(&[("low-input", 51.0), ("high-input", 204.0), ("clamp-input", 1.0)]));
        let out = f([0.1, 0.2, 0.8, 0.5]);
        assert!(out[0] == 0.0 && out[1].abs() < 1e-6 && out[2] == 1.0, "{out:?}");
        assert_eq!(out[3], 0.5, "alpha is untouched");
        let g = levels(&args(&[("gamma", 2.0)]));
        assert!((g([0.25, 0.25, 0.25, 1.0])[0] - 0.5).abs() < 1e-6, "gamma 2 maps 0.25 to 0.5 (v^(1/2))");
        let inverted = levels(&args(&[("low-output", 255.0), ("high-output", 0.0)]));
        assert!((inverted([0.25, 0.0, 1.0, 1.0])[0] - 0.75).abs() < 1e-6);
    }
}
