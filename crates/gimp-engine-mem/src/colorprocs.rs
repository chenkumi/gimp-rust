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
//! - Hue-Saturation 的六個色域各自的調整用 `hue-N` / `saturation-N` / `lightness-N`(N = 1–6,紅黃綠青藍洋紅);
//!   介面像 GIMP:先選色域(Master 或六色之一),滑桿改的就是那個色域。
//! - GEGL 的 `gegl:` 程序(Saturation、Sepia、Alien Map、Hue-Chroma、Stretch Contrast HSV、Color Enhance、Color Rotate、
//!   Color Exchange、Clip RGB、Reinhard 2005、Dither)依 `D:\GitHub\gegl\operations` 的公式,White Balance 依
//!   `gimp_levels_config_stretch`;Color to Grayscale 在 `c2g.rs`,亂數在 `gegl_random.rs`。Stress 在 `stress.rs`。Fattal 2002 在 `fattal02.rs`,Mantiuk 2006 在 `mantiuk06.rs`(共用流程在 `tonemap.rs`)。GIMP 3 的選單沒有 Normalize(它是 Stretch Contrast)。
//!   Curves 的控制點最多 16 個;前端有曲線編輯器(Colors > Curves…,`app_core::curve_editor`)。
//! - Levels 只開放主控通道(輸入上下限、Gamma、輸出上下限、兩個 Clamp);紅綠藍 Alpha 各自的通道與直方圖、自動色階沒有做。
//! - Colorize 保留 GIMP 的老行為:在線性值上算亮度,卻把非線性的 HSL 轉換結果直接當線性值寫回(原始碼註解自己承認)。
//! - 單位換算與取整:8 位元存回時四捨五入(GIMP 經 float 再轉 u8,同樣是最近值)。

use crate::args::number_arg as arg;
use std::sync::Arc;

use rayon::prelude::*;

use gimp_engine::extension::{Args, ParamSpec, ParamType, PixelBuffer, PixelTile, ProcedureContext, ProcedureVersion, ResourceLimits};
use gimp_engine::{EngineError, PixelFormat, Point, Procedure, ProcedureInfo, Result, TileCoord, TransferFunction, Value};

/// 運算工作的色彩空間;`Stored` = 不轉換(只動 alpha 或整個像素原樣搬動的運算)。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Space {
    Linear,
    NonLinear,
    Stored,
}

pub(crate) fn eotf(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

pub(crate) fn oetf(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// `from` 是儲存空間(Linear / NonLinear),`to` 是運算空間。
pub(crate) fn convert(rgb: [f32; 3], from: Space, to: Space) -> [f32; 3] {
    match (from, to) {
        (Space::Linear, Space::NonLinear) => rgb.map(oetf),
        (Space::NonLinear, Space::Linear) => rgb.map(eotf),
        _ => rgb,
    }
}

/// 逐像素訪問(運算空間的非預乘 RGBA,0..1)。
type Visit<'a> = &'a mut dyn FnMut([f32; 4]);
/// 掃描整層的所有像素;沒配置的分塊(全透明)以一個 `[0; 4]` 代表。要整層統計的運算(Stretch Contrast、Equalize)用。
type Scan<'a> = &'a mut dyn FnMut(Visit<'_>);
type PixelFn = Box<dyn Fn([f32; 4]) -> [f32; 4] + Sync>;

pub(crate) fn decode_tile(t: &PixelTile) -> Vec<[f32; 4]> {
    decode_bytes(t.format, &t.data)
}

pub(crate) fn decode_bytes(format: PixelFormat, data: &[u8]) -> Vec<[f32; 4]> {
    match format {
        PixelFormat::RGBA_F32 => data
            .chunks_exact(16)
            .map(|p| std::array::from_fn(|i| f32::from_le_bytes([p[i * 4], p[i * 4 + 1], p[i * 4 + 2], p[i * 4 + 3]])))
            .collect(),
        PixelFormat::RGBA16 => data.chunks_exact(8).map(|p| std::array::from_fn(|i| u16::from_le_bytes([p[i * 2], p[i * 2 + 1]]) as f32 / 65535.0)).collect(),
        _ => data.chunks_exact(4).map(|p| std::array::from_fn(|i| p[i] as f32 / 255.0)).collect(),
    }
}

pub(crate) fn encode_tile(format: PixelFormat, px: &[[f32; 4]]) -> Vec<u8> {
    match format {
        PixelFormat::RGBA_F32 => px.iter().flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes())).collect(),
        PixelFormat::RGBA16 => px.iter().flat_map(|p| p.iter().flat_map(|v| ((v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_le_bytes())).collect(),
        _ => px.iter().flat_map(|p| p.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)).collect(),
    }
}

/// 整層逐分塊套用 `build` 做出的像素函數。`build` 可先用 `Scan` 掃描整層做統計;第三個參數是直方圖的 bin 數
/// (`gimp_histogram_calculate_internal`:8 位元 256,其餘 1024)。
fn run_point(cx: &mut ProcedureContext<'_>, space: Space, by_selection: bool, build: &dyn Fn(Scan<'_>, usize) -> PixelFn) -> Result<()> {
    let layer = cx.layer.ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
    let stored = if cx.image.layer_color_space(layer)?.transfer == TransferFunction::Linear { Space::Linear } else { Space::NonLinear };
    let bounds = cx.image.layer_rect(layer)?;
    let tile = cx.image.tile_size();
    let (tiles_x, tiles_y) = (bounds.w.div_ceil(tile) as i32, bounds.h.div_ceil(tile) as i32);
    let total = (tiles_x * tiles_y).max(1) as f32;
    let bins = if cx.image.layer_format(layer)? == PixelFormat::RGBA8 { 256 } else { 1024 };
    let to_space = |px: [f32; 4]| {
        let rgb = convert([px[0], px[1], px[2]], stored, space);
        [rgb[0], rgb[1], rgb[2], px[3]]
    };
    let f = {
        let image = &*cx.image;
        let mut scan = |visit: Visit<'_>| {
            let mut missing = false;
            for ty in 0..tiles_y {
                for tx in 0..tiles_x {
                    // GIMP 的直方圖以選取遮罩加權(乘進 alpha)。
                    let mask = if by_selection { image.selection_tile(layer, TileCoord { tx, ty }).unwrap_or(None) } else { None };
                    match image.read_tile(layer, TileCoord { tx, ty }) {
                        // 分塊是滿格的:圖層以外的部分(透明黑)不能算進統計。
                        Ok(Some(t)) => decode_tile(&t)
                            .into_iter()
                            .enumerate()
                            .filter(|(i, _)| ((t.rect.x + (*i as u32 % tile) as i32) as i64) < bounds.w as i64 && ((t.rect.y + (*i as u32 / tile) as i32) as i64) < bounds.h as i64)
                            .for_each(|(i, p)| {
                                let mut p = to_space(p);
                                if let Some(m) = &mask {
                                    p[3] *= m[i] as f32 / 255.0;
                                }
                                visit(p)
                            }),
                        _ => missing = true,
                    }
                }
            }
            if missing {
                visit([0.0; 4]);
            }
        };
        build(&mut scan, bins)
    };
    // 讀寫經 `ImageAccess`(不必是 `Sync`)在本執行緒做,分塊的運算平行做;分批以限制暫存記憶體。
    let coords: Vec<TileCoord> = (0..tiles_y).flat_map(|ty| (0..tiles_x).map(move |tx| TileCoord { tx, ty })).collect();
    for (n, batch) in coords.chunks(64).enumerate() {
        if (cx.is_cancelled)() {
            return Err(EngineError::Cancelled);
        }
        (cx.progress)((n * 64) as f32 / total, "");
        // 稀疏:沒配置的分塊是全透明。這些運算大多不會讓透明像素變得可見(alpha 不變),所以不必配置。
        let mut tiles = Vec::with_capacity(batch.len());
        for &c in batch {
            if let Some(t) = cx.image.read_tile(layer, c)? {
                tiles.push(t);
            }
        }
        let done: Vec<PixelTile> = crate::composite::pool().install(|| {
            tiles
                .into_par_iter()
                .map(|t| {
                    let out: Vec<[f32; 4]> = decode_tile(&t)
                        .into_iter()
                        .map(|px| {
                            let o = f(to_space(px));
                            let back = convert([o[0], o[1], o[2]], space, stored);
                            [back[0], back[1], back[2], o[3]]
                        })
                        .collect();
                    let data = encode_tile(t.format, &out);
                    PixelTile { data: Arc::from(data), ..t }
                })
                .collect()
        });
        for t in &done {
            cx.image.write_tile(layer, t)?;
        }
    }
    Ok(())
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
    build: fn(&Args, Scan<'_>, usize) -> PixelFn,
}

impl Procedure for PointProc {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn pointwise(&self) -> bool {
        matches!(
            self.info.name.as_str(),
            "gimp:brightness-contrast" | "gimp:curves" | "gimp:levels" | "gimp:hue-saturation" | "gimp:color-balance" | "gimp:colorize" | "gimp:posterize" | "gimp:threshold" | "gimp:desaturate" | "gimp:psd-brightness-contrast" | "gimp:psd-exposure" | "gimp:psd-black-white" | "gimp:psd-color-lookup"
        )
    }

    fn draft_args(&self, args: &Args, _scale: f64) -> Option<Args> {
        (self.info.name == "gimp:brightness-contrast").then(|| args.clone())
    }

    fn needs_alpha(&self) -> bool {
        self.info.name == "gimp:color-to-alpha"
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        let by_selection = matches!(self.info.name.as_str(), "gimp:equalize" | "gimp:white-balance");
        run_point(cx, (self.space)(args), by_selection, &|scan, bins| (self.build)(args, scan, bins))?;
        Ok(vec![])
    }
}

/// 不需要整層統計的點運算:由名稱與參數得到(運算空間, 像素函數)。合成時直接套用的調整(穿透群組)用。
pub(crate) fn point_function(name: &str, args: &Args) -> Option<(Space, PixelFn)> {
    static POINTS: std::sync::OnceLock<Vec<PointProc>> = std::sync::OnceLock::new();
    // 這兩個程序不是 `PointProc`。
    match name {
        "gimp:invert" => return Some((Space::NonLinear, Box::new(|p| [1.0 - p[0], 1.0 - p[1], 1.0 - p[2], p[3]]))),
        "gimp:gradient-map" => return Some((Space::NonLinear, Box::new(crate::nbhd::gradient_map_pixel(args)))),
        _ => {}
    }
    let p = POINTS.get_or_init(points).iter().find(|p| p.info.name == name)?;
    Some(((p.space)(args), (p.build)(args, &mut |_| {}, 256)))
}

pub fn register(r: &mut gimp_engine::ProcedureRegistry) {
    for p in points() {
        r.register(Arc::new(p)).expect("unique");
    }
    r.register(Arc::new(Dither { info: dither_info() })).expect("unique");
    r.register(Arc::new(crate::c2g::color_to_gray())).expect("unique");
    r.register(Arc::new(crate::stress::stress())).expect("unique");
    r.register(Arc::new(crate::fattal02::fattal02())).expect("unique");
    r.register(Arc::new(crate::mantiuk06::mantiuk06())).expect("unique");
}

fn points() -> Vec<PointProc> {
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
            build: |a, _, _| threshold(a),
        },
        PointProc {
            info: info(
                "gimp:brightness-contrast",
                "Brightness-Contrast",
                vec![float_param("brightness", "Brightness", 0.0, (-127.0, 127.0)), float_param("contrast", "Contrast", 0.0, (-127.0, 127.0))],
            ),
            space: |_| Space::Linear,
            build: |a, _, _| brightness_contrast(a),
        },
        PointProc {
            info: info("gimp:posterize", "Posterize", vec![int_param("levels", "Posterize levels", 3, (2.0, 256.0))]),
            space: |_| Space::NonLinear,
            build: |a, _, _| posterize(a),
        },
        PointProc {
            info: info("gimp:desaturate", "Desaturate", vec![int_param("mode", "Mode", 3, (0.0, 4.0))]),
            space: |a| if arg(a, "mode", 3.0) as i64 == 3 { Space::Linear } else { Space::NonLinear },
            build: |a, _, _| desaturate(a),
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
            build: |a, _, _| hue_saturation(a),
        },
        PointProc {
            info: info("gimp:curves", "Curves", curve_params()),
            space: |_| Space::NonLinear,
            build: |a, _, _| curves(a),
        },
        PointProc {
            info: info("gegl:saturation", "Saturation", vec![float_param("scale", "Scale", 1.0, (0.0, 10.0)), int_param("colorspace", "Interpolation Color Space", 0, (0.0, 2.0))]),
            space: |_| Space::Linear,
            build: |a, _, _| saturation(a),
        },
        PointProc {
            info: info("gegl:red-eye-removal", "Red Eye Removal", vec![float_param("threshold", "Threshold", 0.4, (0.0, 0.8))]),
            space: |_| Space::NonLinear,
            build: |a, _, _| red_eye_removal(a),
        },
        PointProc {
            info: info("gegl:sepia", "Sepia", vec![float_param("scale", "Effect strength", 1.0, (0.0, 1.0)), bool_param("srgb", "sRGB", true)]),
            space: |a| if arg(a, "srgb", 1.0) != 0.0 { Space::NonLinear } else { Space::Linear },
            build: |a, _, _| sepia(a),
        },
        PointProc {
            info: info(
                "gegl:alien-map",
                "Alien Map",
                vec![
                    int_param("color-model", "Color model", 0, (0.0, 1.0)),
                    float_param("cpn-1-frequency", "Component 1 frequency", 1.0, (0.0, 20.0)),
                    float_param("cpn-2-frequency", "Component 2 frequency", 1.0, (0.0, 20.0)),
                    float_param("cpn-3-frequency", "Component 3 frequency", 1.0, (0.0, 20.0)),
                    float_param("cpn-1-phaseshift", "Component 1 phase shift", 0.0, (0.0, 360.0)),
                    float_param("cpn-2-phaseshift", "Component 2 phase shift", 0.0, (0.0, 360.0)),
                    float_param("cpn-3-phaseshift", "Component 3 phase shift", 0.0, (0.0, 360.0)),
                    bool_param("cpn-1-keep", "Keep component 1", false),
                    bool_param("cpn-2-keep", "Keep component 2", false),
                    bool_param("cpn-3-keep", "Keep component 3", false),
                ],
            ),
            space: |_| Space::NonLinear,
            build: |a, _, _| alien_map(a),
        },
        PointProc {
            info: info(
                "gegl:hue-chroma",
                "Hue-Chroma",
                vec![float_param("hue", "Hue", 0.0, (-180.0, 180.0)), float_param("chroma", "Chroma", 0.0, (-100.0, 100.0)), float_param("lightness", "Lightness", 0.0, (-100.0, 100.0))],
            ),
            space: |_| Space::Linear,
            build: |a, _, _| hue_chroma(a),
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
            build: |a, _, _| colorize(a),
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
            build: |a, _, _| levels(a),
        },
        PointProc {
            info: info(
                "gimp:color-temperature",
                "Color Temperature",
                vec![float_param("original-temperature", "Original temperature", 6500.0, (1000.0, 12000.0)), float_param("intended-temperature", "Intended temperature", 6500.0, (1000.0, 12000.0))],
            ),
            space: |_| Space::Linear,
            build: |a, _, _| color_temperature(a),
        },
        PointProc {
            info: info("gimp:exposure", "Exposure", vec![float_param("black-level", "Black level", 0.0, (-0.1, 0.1)), float_param("exposure", "Exposure", 0.0, (-10.0, 10.0))]),
            space: |_| Space::Linear,
            build: |a, _, _| exposure(a),
        },
        // Photoshop 的舊版亮度 / 對比與曝光:算法和 GIMP 的不同,在編碼值上算。
        PointProc {
            info: info("gimp:psd-brightness-contrast", "Brightness-Contrast (Photoshop)", vec![float_param("brightness", "Brightness", 0.0, (-150.0, 150.0)), float_param("contrast", "Contrast", 0.0, (-100.0, 100.0)), bool_param("legacy", "Use legacy", true)]),
            space: |_| Space::NonLinear,
            build: |a, _, _| psd_brightness_contrast(a),
        },
        // GIMP 沒有;預設值是 Photoshop 的。
        PointProc {
            info: info("gimp:psd-black-white", "Black and White (Photoshop)", vec![
                float_param("reds", "Reds", 40.0, (-200.0, 300.0)),
                float_param("yellows", "Yellows", 60.0, (-200.0, 300.0)),
                float_param("greens", "Greens", 40.0, (-200.0, 300.0)),
                float_param("cyans", "Cyans", 60.0, (-200.0, 300.0)),
                float_param("blues", "Blues", 20.0, (-200.0, 300.0)),
                float_param("magentas", "Magentas", 80.0, (-200.0, 300.0)),
                bool_param("tint", "Tint", false),
                float_param("tint-red", "Tint red", 225.0, (0.0, 255.0)),
                float_param("tint-green", "Tint green", 211.0, (0.0, 255.0)),
                float_param("tint-blue", "Tint blue", 179.0, (0.0, 255.0)),
            ]),
            space: |_| Space::NonLinear,
            build: |a, _, _| psd_black_white(a),
        },
        // 只由 PSD 匯入產生:`block` 是 `clrL` 區塊(見 `psd_lut.rs`)。
        PointProc {
            info: info("gimp:psd-color-lookup", "Color Lookup (Photoshop)", vec![ParamSpec { name: "block".into(), label: "Data".into(), ty: ParamType::String, default: Some(Value::String(String::new())), range: None }]),
            space: |_| Space::NonLinear,
            build: |a, _, _| psd_color_lookup(a),
        },
        PointProc {
            info: info("gimp:psd-exposure", "Exposure (Photoshop)", vec![
                float_param("exposure", "Exposure", 0.0, (-20.0, 20.0)),
                float_param("offset", "Offset", 0.0, (-0.5, 0.5)),
                float_param("gamma", "Gamma", 1.0, (0.01, 9.99)),
                float_param("color-gamma", "Color space gamma", 2.2, (1.0, 3.0)),
            ]),
            space: |_| Space::NonLinear,
            build: |a, _, _| psd_exposure(a),
        },
        PointProc {
            info: info(
                "gimp:color-balance",
                "Color Balance",
                [("shadows", "Shadows"), ("midtones", "Midtones"), ("highlights", "Highlights")]
                    .iter()
                    .flat_map(|(r, l)| {
                        [("cyan-red", "Cyan-Red"), ("magenta-green", "Magenta-Green"), ("yellow-blue", "Yellow-Blue")]
                            .map(|(c, cl)| float_param(&format!("{c}-{r}"), &format!("{l} {cl}"), 0.0, (-100.0, 100.0)))
                    })
                    .chain([bool_param("preserve-luminosity", "Preserve luminosity", true)])
                    .collect(),
            ),
            space: |_| Space::NonLinear,
            build: |a, _, _| color_balance(a),
        },
        PointProc {
            info: info("gimp:stretch-contrast", "Stretch Contrast", vec![bool_param("keep-colors", "Keep colors", true), bool_param("perceptual", "Non-linear components", false)]),
            space: |a| if arg(a, "perceptual", 0.0) != 0.0 { Space::NonLinear } else { Space::Linear },
            build: stretch_contrast,
        },
        PointProc { info: info("gimp:equalize", "Equalize", vec![]), space: |_| Space::NonLinear, build: equalize },
        PointProc {
            info: info(
                "gimp:channel-mixer",
                "Channel Mixer",
                [("r", "Red"), ("g", "Green"), ("b", "Blue")]
                    .iter()
                    .flat_map(|(o, ol)| {
                        [("r", "Red"), ("g", "Green"), ("b", "Blue")].map(|(i, il)| {
                            float_param(&format!("{o}{i}-gain"), &format!("{il} in {ol} channel"), if i == *o { 1.0 } else { 0.0 }, (-2.0, 2.0))
                        })
                    })
                    .chain([bool_param("preserve-luminosity", "Preserve luminosity", false)])
                    .collect(),
            ),
            space: |_| Space::Linear,
            build: |a, _, _| channel_mixer(a),
        },
        // PSD 的色版混合器:Photoshop 在編碼值上混合,另有常數項;GIMP 沒有對應的運算。
        PointProc {
            info: info("gimp:psd-channel-mixer", "Channel Mixer (PSD)", Vec::new()),
            space: |_| Space::NonLinear,
            build: |a, _, _| psd_channel_mixer(a),
        },
        PointProc {
            info: info(
                "gimp:mono-mixer",
                "Mono Mixer",
                vec![
                    float_param("red", "Red channel multiplier", 0.333, (-5.0, 5.0)),
                    float_param("green", "Green channel multiplier", 0.333, (-5.0, 5.0)),
                    float_param("blue", "Blue channel multiplier", 0.333, (-5.0, 5.0)),
                    bool_param("preserve-luminosity", "Preserve luminosity", false),
                ],
            ),
            space: |_| Space::Linear,
            build: |a, _, _| mono_mixer(a),
        },
        PointProc {
            info: info(
                "gimp:extract-component",
                "Extract Component",
                vec![int_param("component", "Component", 0, (0.0, 12.0)), bool_param("invert", "Invert component", false), bool_param("linear", "Linear output", false)],
            ),
            space: |_| Space::NonLinear,
            build: |a, _, _| extract_component(a),
        },
        PointProc { info: info("gimp:value-invert", "Value Invert", vec![]), space: |_| Space::NonLinear, build: |_, _, _| Box::new(value_invert) },
        PointProc {
            info: info("gimp:linear-invert", "Linear Invert", vec![]),
            space: |_| Space::Linear,
            build: |_, _, _| Box::new(|p| [1.0 - p[0], 1.0 - p[1], 1.0 - p[2], p[3]]),
        },
        PointProc {
            info: info(
                "gimp:color-to-alpha",
                "Color to Alpha",
                vec![
                    float_param("red", "Red", 255.0, (0.0, 255.0)),
                    float_param("green", "Green", 255.0, (0.0, 255.0)),
                    float_param("blue", "Blue", 255.0, (0.0, 255.0)),
                    float_param("transparency-threshold", "Transparency threshold", 0.0, (0.0, 1.0)),
                    float_param("opacity-threshold", "Opacity threshold", 1.0, (0.0, 1.0)),
                ],
            ),
            space: |_| Space::NonLinear,
            build: |a, _, _| color_to_alpha(a),
        },
        PointProc {
            info: info(
                "gegl:stretch-contrast-hsv",
                "Stretch Contrast HSV",
                vec![],
            ),
            space: |_| Space::NonLinear,
            build: stretch_contrast_hsv,
        },
        PointProc { info: info("gegl:color-enhance", "Color Enhance", vec![]), space: |_| Space::Linear, build: color_enhance },
        PointProc { info: info("gimp:white-balance", "White Balance", vec![]), space: |_| Space::Linear, build: white_balance },
        PointProc {
            info: info(
                "gegl:color-rotate",
                "Rotate Colors",
                vec![
                    bool_param("src-clockwise", "Source clockwise", false),
                    float_param("src-from", "Source from", 0.0, (0.0, 360.0)),
                    float_param("src-to", "Source to", 90.0, (0.0, 360.0)),
                    bool_param("dest-clockwise", "Destination clockwise", false),
                    float_param("dest-from", "Destination from", 0.0, (0.0, 360.0)),
                    float_param("dest-to", "Destination to", 90.0, (0.0, 360.0)),
                    float_param("threshold", "Gray threshold", 0.0, (0.0, 1.0)),
                    int_param("gray-mode", "Gray mode", 1, (0.0, 1.0)),
                    float_param("hue", "Hue", 0.0, (0.0, 360.0)),
                    float_param("saturation", "Saturation", 0.0, (0.0, 1.0)),
                ],
            ),
            space: |_| Space::NonLinear,
            build: |a, _, _| color_rotate(a),
        },
        PointProc {
            info: info(
                "gegl:color-exchange",
                "Color Exchange",
                vec![
                    float_param("from-red", "From red", 255.0, (0.0, 255.0)),
                    float_param("from-green", "From green", 255.0, (0.0, 255.0)),
                    float_param("from-blue", "From blue", 255.0, (0.0, 255.0)),
                    float_param("to-red", "To red", 0.0, (0.0, 255.0)),
                    float_param("to-green", "To green", 0.0, (0.0, 255.0)),
                    float_param("to-blue", "To blue", 0.0, (0.0, 255.0)),
                    float_param("red-threshold", "Red threshold", 0.0, (0.0, 1.0)),
                    float_param("green-threshold", "Green threshold", 0.0, (0.0, 1.0)),
                    float_param("blue-threshold", "Blue threshold", 0.0, (0.0, 1.0)),
                ],
            ),
            space: |_| Space::NonLinear,
            build: |a, _, _| color_exchange(a),
        },
        PointProc {
            info: info(
                "gegl:rgb-clip",
                "Clip RGB",
                vec![
                    bool_param("clip-low", "Clip low pixel values", true),
                    float_param("low-limit", "Low limit", 0.0, (-1.0, 1.0)),
                    bool_param("clip-high", "Clip high pixel values", true),
                    float_param("high-limit", "High limit", 1.0, (0.0, 2.0)),
                ],
            ),
            space: |_| Space::Stored,
            build: |a, _, _| rgb_clip(a),
        },
        PointProc {
            info: info(
                "gegl:reinhard05",
                "Reinhard 2005",
                vec![
                    float_param("brightness", "Brightness", 0.0, (-100.0, 100.0)),
                    float_param("chromatic", "Chromatic adaptation", 0.0, (0.0, 1.0)),
                    float_param("light", "Light adaptation", 1.0, (0.0, 1.0)),
                ],
            ),
            space: |_| Space::Linear,
            build: reinhard05,
        },
        PointProc {
            info: {
                let mut i = info("gimp:threshold-alpha", "Threshold Alpha", vec![float_param("value", "Value", 0.5, (0.0, 1.0))]);
                i.menu_path = vec!["Layer".into(), "Transparency".into(), "Threshold Alpha".into()];
                i
            },
            space: |_| Space::Stored,
            build: |a, _, _| threshold_alpha(a),
        },
    ];
    procs
}

/// HSV(babl 的 `HSVA`,色相 0–1):`gegl:color-rotate` 內的轉換,與 babl 相同。
pub fn rgb_to_hsv(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb;
    let v = r.max(g).max(b);
    let delta = v - r.min(g).min(b);
    if delta == 0.0 {
        return [0.0, 0.0, v];
    }
    let h = if r == v {
        let h = (g - b) / delta;
        if h < 0.0 { h + 6.0 } else { h }
    } else if g == v {
        2.0 + (b - r) / delta
    } else {
        4.0 + (r - g) / delta
    };
    [h / 6.0, delta / v, v]
}

pub fn hsv_to_rgb(hsv: [f32; 3]) -> [f32; 3] {
    let [h, s, v] = hsv;
    if s == 0.0 {
        return [v; 3];
    }
    let mut h = h * 6.0;
    if h >= 6.0 {
        h -= 6.0;
    }
    let hi = h as i32;
    let frac = h - hi as f32;
    let (w, q, t) = (v * (1.0 - s), v * (1.0 - s * frac), v * (1.0 - s * (1.0 - frac)));
    match hi {
        0 => [v, t, w],
        1 => [q, v, w],
        2 => [w, v, t],
        3 => [w, q, v],
        4 => [t, w, v],
        _ => [v, w, q],
    }
}

/// `gegl:stretch-contrast-hsv`:飽和度與明度(HSV 的 S、V,非線性值)各自拉到 0..1,色相與 alpha 不動;
/// 範圍小於 `GEGL_FLOAT_EPSILON`(1e-5)時該軸不動。統計涵蓋整層。
fn stretch_contrast_hsv(_args: &Args, scan: Scan<'_>, _bins: usize) -> PixelFn {
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    scan(&mut |p| {
        let hsv = rgb_to_hsv([p[0], p[1], p[2]]);
        for i in 0..2 {
            lo[i] = lo[i].min(hsv[i + 1]);
            hi[i] = hi[i].max(hsv[i + 1]);
        }
    });
    let mut diff = [hi[0] - lo[0], hi[1] - lo[1]];
    for i in 0..2 {
        if diff[i] < 1e-5 {
            diff[i] = 1.0;
            lo[i] = 0.0;
        }
    }
    Box::new(move |p| {
        let hsv = rgb_to_hsv([p[0], p[1], p[2]]);
        let rgb = hsv_to_rgb([hsv[0], (hsv[1] - lo[0]) / diff[0], (hsv[2] - lo[1]) / diff[1]]);
        [rgb[0], rgb[1], rgb[2], p[3]]
    })
}

/// `gimp_drawable_levels_stretch`(White Balance):線性值的 R、G、B 直方圖(以 alpha 加權),各通道把「累積比例最接近
/// 0.6%」的 bin 當輸入下限、從高端數來同樣的當輸入上限(`gimp_levels_config_stretch_channel`,bias 0.006),
/// 再套 Levels(Gamma 1、輸出 0..1、不夾住)。沒有像素時(總權重 0)不動。
fn white_balance(_args: &Args, scan: Scan<'_>, bins: usize) -> PixelFn {
    let mut hist = vec![[0.0f64; 3]; bins];
    scan(&mut |p| {
        for c in 0..3 {
            let bin = (p[c] * (bins - 1) as f32).clamp(0.0, (bins - 1) as f32).round() as usize;
            hist[bin][c] += p[3] as f64;
        }
    });
    const BIAS: f64 = 0.006;
    let mut range = [(0.0f64, 0.0f64); 3];
    for c in 0..3 {
        let count: f64 = hist.iter().map(|h| h[c]).sum();
        if count == 0.0 {
            continue;
        }
        let last = (bins - 1) as f64;
        let mut acc = 0.0;
        for i in 0..bins - 1 {
            acc += hist[i][c];
            let (pct, next) = (acc / count, (acc + hist[i + 1][c]) / count);
            if (pct - BIAS).abs() < (next - BIAS).abs() {
                range[c].0 = (i + 1) as f64 / last;
                break;
            }
        }
        acc = 0.0;
        for i in (1..bins).rev() {
            acc += hist[i][c];
            let (pct, next) = (acc / count, (acc + hist[i - 1][c]) / count);
            if (pct - BIAS).abs() < (next - BIAS).abs() {
                range[c].1 = (i - 1) as f64 / last;
                break;
            }
        }
    }
    Box::new(move |p| {
        let map = |c: usize| {
            let (lo, hi) = range[c];
            (if hi != lo { (p[c] as f64 - lo) / (hi - lo) } else { p[c] as f64 - lo }) as f32
        };
        [map(0), map(1), map(2), p[3]]
    })
}

/// `gegl:color-enhance`:CIE LCH(ab) 的色度(C 即 Lab 的 a、b)與色相不動,把「色度」最小最大值拉到 0..100。
/// 注意:GEGL 的程式碼取的是 `buf[1]`(LCH 的 C),寫回的也是 `out[1]`,所以被拉伸的是 C,不是明度。
/// 範圍為零時整層不動。
fn color_enhance(_args: &Args, scan: Scan<'_>, _bins: usize) -> PixelFn {
    let chroma = |p: [f32; 4]| {
        let lab = crate::nbhd::rgb_to_lab([p[0], p[1], p[2]]);
        (lab[1] * lab[1] + lab[2] * lab[2]).sqrt()
    };
    let (mut min, mut max) = (f32::MAX, f32::MIN);
    scan(&mut |p| {
        let c = chroma(p);
        min = min.min(c);
        max = max.max(c);
    });
    let delta = max - min;
    if delta == 0.0 {
        return Box::new(|p| p);
    }
    Box::new(move |p| {
        let lab = crate::nbhd::rgb_to_lab([p[0], p[1], p[2]]);
        let c = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
        let c2 = (c - min) / delta * 100.0;
        let k = if c > 0.0 { c2 / c } else { 0.0 };
        let rgb = crate::nbhd::lab_to_rgb([lab[0], lab[1] * k, lab[2] * k]);
        [rgb[0], rgb[1], rgb[2], p[3]]
    })
}

const TWO_PI: f32 = 2.0 * std::f32::consts::PI;

fn angle_mod_2pi(a: f32) -> f32 {
    if a < 0.0 { a + TWO_PI } else if a > TWO_PI { a - TWO_PI } else { a }
}

/// `gegl:color-rotate`(`color-rotate.c`):在 HSV 色相環上把來源角度範圍線性對應到目標範圍;
/// 飽和度不大於門檻的像素視為灰:`gray-mode` 0 = 「當作」(落在來源範圍內才改成指定的色相與飽和度並照常旋轉),
/// 1 = 「改成」(直接改成指定的色相與飽和度,不再旋轉)。
fn color_rotate(args: &Args) -> PixelFn {
    let flag = |n: &str| arg(args, n, 0.0) != 0.0;
    let f = |n: &str, d: f64| arg(args, n, d) as f32;
    let (src_cw, dest_cw) = (flag("src-clockwise"), flag("dest-clockwise"));
    let (src_from, src_to, dest_from, dest_to) = (f("src-from", 0.0), f("src-to", 90.0), f("dest-from", 0.0), f("dest-to", 90.0));
    let (threshold, gray_mode, gray_hue, gray_sat) = (arg(args, "threshold", 0.0) as f32, arg(args, "gray-mode", 1.0) as i64, f("hue", 0.0), f("saturation", 0.0));
    let rad = |d: f32| d * std::f32::consts::PI / 180.0;
    let left = |from: f32, to: f32, cw: bool| if cw && rad(from) < rad(to) { rad(from) + TWO_PI } else { rad(from) };
    let right = |from: f32, to: f32, cw: bool| if !cw && rad(to) < rad(from) { rad(to) + TWO_PI } else { rad(to) };
    let (a, b, c, d) = (left(src_from, src_to, src_cw), right(src_from, src_to, src_cw), left(dest_from, dest_to, dest_cw), right(dest_from, dest_to, dest_cw));
    let linear = move |x: f32| {
        let k = (d - c) / (b - a);
        let (lo, hi) = if b > a { (a, b) } else { (b, a) };
        if lo <= x && x <= hi {
            c + k * (x - a)
        } else if lo <= x + TWO_PI && x + TWO_PI <= hi {
            c + k * (x + TWO_PI - a)
        } else {
            x
        }
    };
    let inside_slice = move |hue: f32| {
        let sign = if src_cw { -1.0 } else { 1.0 };
        angle_mod_2pi(sign * rad(src_to - hue)) / angle_mod_2pi(sign * rad(src_from - src_to))
    };
    Box::new(move |p| {
        let [mut h, mut s, v] = rgb_to_hsv([p[0], p[1], p[2]]);
        let mut skip = false;
        if s <= threshold {
            if gray_mode == 0 {
                if inside_slice(gray_hue) <= 1.0 {
                    h = rad(gray_hue) / TWO_PI;
                    s = gray_sat;
                } else {
                    skip = true;
                }
            } else {
                skip = true;
                h = rad(gray_hue) / TWO_PI;
                s = gray_sat;
            }
        }
        if !skip {
            h = angle_mod_2pi(linear(h * TWO_PI)) / TWO_PI;
        }
        let rgb = hsv_to_rgb([h, s, v]);
        [rgb[0], rgb[1], rgb[2], p[3]]
    })
}

/// `gegl:color-exchange`(`color-exchange.c`,非線性 R'G'B'):三個通道都落在「來源色 ± 門檻」(開區間,
/// 兩端各再放寬一個 `GEGL_FLOAT_EPSILON`)內的像素,加上(目標色 − 來源色)並夾在 0..1。
fn color_exchange(args: &Args) -> PixelFn {
    let eps = 1e-5f32;
    let from: [f32; 3] = std::array::from_fn(|i| (arg(args, ["from-red", "from-green", "from-blue"][i], 255.0) / 255.0) as f32);
    let to: [f32; 3] = std::array::from_fn(|i| (arg(args, ["to-red", "to-green", "to-blue"][i], 0.0) / 255.0) as f32);
    let th: [f32; 3] = std::array::from_fn(|i| arg(args, ["red-threshold", "green-threshold", "blue-threshold"][i], 0.0) as f32);
    let min: [f32; 3] = std::array::from_fn(|i| (from[i] - th[i]).clamp(0.0, 1.0) - eps);
    let max: [f32; 3] = std::array::from_fn(|i| (from[i] + th[i]).clamp(0.0, 1.0) + eps);
    Box::new(move |p| {
        if (0..3).all(|i| p[i] > min[i] && p[i] < max[i]) {
            [(p[0] + to[0] - from[0]).clamp(0.0, 1.0), (p[1] + to[1] - from[1]).clamp(0.0, 1.0), (p[2] + to[2] - from[2]).clamp(0.0, 1.0), p[3]]
        } else {
            p
        }
    })
}

/// `gegl:rgb-clip`:RGB 值夾進 [low, high](可只夾一邊);alpha 不動。
fn rgb_clip(args: &Args) -> PixelFn {
    let (clip_low, clip_high) = (arg(args, "clip-low", 1.0) != 0.0, arg(args, "clip-high", 1.0) != 0.0);
    let (low, high) = (arg(args, "low-limit", 0.0) as f32, arg(args, "high-limit", 1.0) as f32);
    Box::new(move |p| {
        let f = |v: f32| match (clip_low, clip_high) {
            (true, true) => v.clamp(low, high),
            (false, true) => if v > high { high } else { v },
            (true, false) => if v < low { low } else { v },
            _ => v,
        };
        [f(p[0]), f(p[1]), f(p[2]), p[3]]
    })
}

/// `gegl:reinhard05`(Reinhard 與 Devlin 2005):以整層的亮度(線性)統計算出 key 與對比,每個通道
/// `p / (p + (intensity · adapt)^contrast)`,最後整層重新正規化到 0..1。亮度為 0 的像素不經過算子(只參與正規化)。
/// 未對齊:GEGL 的最後一步連 alpha 也一併正規化(非預期行為),這裡保持 alpha 不動;沒配置的分塊只算一個像素。
fn reinhard05(args: &Args, scan: Scan<'_>, _bins: usize) -> PixelFn {
    let (brightness, chrom, light) = (arg(args, "brightness", 0.0) as f32, arg(args, "chromatic", 0.0) as f32, arg(args, "light", 1.0) as f32);
    let (chrom_comp, light_comp) = (1.0 - chrom, 1.0 - light);
    let lum = |p: [f32; 4]| LUMA_RED * p[0] + LUMA_GREEN * p[1] + LUMA_BLUE * p[2];
    let (mut lin_min, mut lin_max, mut lin_sum, mut log_sum, mut n) = (f32::MAX, f32::MIN_POSITIVE, 0.0f64, 0.0f64, 0usize);
    let (mut ch_sum, ) = ([0.0f64; 3],);
    scan(&mut |p| {
        let y = lum(p);
        lin_min = lin_min.min(y);
        lin_max = lin_max.max(y);
        lin_sum += y as f64;
        log_sum += (2.3e-5f32 + y).ln() as f64;
        for c in 0..3 {
            ch_sum[c] += p[c] as f64;
        }
        n += 1;
    });
    if n == 0 || lin_max <= lin_min {
        return Box::new(|p| p);
    }
    let (lin_avg, log_avg) = ((lin_sum / n as f64) as f32, (log_sum / n as f64) as f32);
    let ch_avg: [f32; 3] = std::array::from_fn(|c| (ch_sum[c] / n as f64) as f32);
    let key = (lin_max.ln() - log_avg) / (lin_max.ln() - (2.3e-5f32 + lin_min).ln());
    let contrast = 0.3 + 0.7 * key.powf(1.4);
    let intensity = (-brightness).exp();
    let operate = move |p: [f32; 4]| -> [f32; 4] {
        let y = lum(p);
        if y == 0.0 {
            return p;
        }
        let mut o = p;
        for c in 0..3 {
            let local = chrom * p[c] + chrom_comp * y;
            let global = chrom * ch_avg[c] + chrom_comp * lin_avg;
            let adapt = light * local + light_comp * global;
            o[c] = p[c] / (p[c] + (intensity * adapt).powf(contrast));
        }
        o
    };
    let (mut nmin, mut nmax) = (f32::MAX, f32::MIN);
    scan(&mut |p| {
        if lum(p) == 0.0 {
            return;
        }
        let o = operate(p);
        for c in 0..3 {
            nmin = nmin.min(o[c]);
            nmax = nmax.max(o[c]);
        }
    });
    let range = nmax - nmin;
    if !(range > 0.0) {
        return Box::new(operate);
    }
    Box::new(move |p| {
        let o = operate(p);
        [(o[0] - nmin) / range, (o[1] - nmin) / range, (o[2] - nmin) / range, p[3]]
    })
}

const BAYER_8X8: [f64; 64] = [
    1.0, 49.0, 13.0, 61.0, 4.0, 52.0, 16.0, 64.0, 33.0, 17.0, 45.0, 29.0, 36.0, 20.0, 48.0, 32.0, 9.0, 57.0, 5.0, 53.0, 12.0, 60.0, 8.0, 56.0, 41.0, 25.0, 37.0, 21.0, 44.0, 28.0, 40.0, 24.0,
    3.0, 51.0, 15.0, 63.0, 2.0, 50.0, 14.0, 62.0, 35.0, 19.0, 47.0, 31.0, 34.0, 18.0, 46.0, 30.0, 11.0, 59.0, 7.0, 55.0, 10.0, 58.0, 6.0, 54.0, 43.0, 27.0, 39.0, 23.0, 42.0, 26.0, 38.0, 22.0,
];

struct Dither {
    info: ProcedureInfo,
}

fn dither_info() -> ProcedureInfo {
    // method:0 None、1 Floyd-Steinberg、2 Bayer、3 Arithmetic Add、4 Arithmetic Add (covariant)、5 Arithmetic XOR、6 Arithmetic XOR (covariant)、7 Random、8 Random (covariant)、9 Blue Noise、10 Blue Noise (covariant)
    let mut i = info(
        "gegl:dither",
        "Dither",
        vec![
            int_param("red-levels", "Red levels", 6, (2.0, 65536.0)),
            int_param("green-levels", "Green levels", 6, (2.0, 65536.0)),
            int_param("blue-levels", "Blue levels", 6, (2.0, 65536.0)),
            int_param("alpha-levels", "Alpha levels", 256, (2.0, 65536.0)),
            int_param("method", "Dithering method", 1, (0.0, 10.0)),
            int_param("seed", "Random seed", 0, (0.0, 999_999.0)),
        ],
    );
    // 誤差擴散要依序走過整層,不能只算一個區域。
    i.effect_capable = false;
    i
}

/// `dither.c` 的 `quantize_value`:`(int)(value / recip) · recip`,`recip = 65535 / levels`(levels 已減 1)。
fn dither_quantize(value: u32, levels: u32) -> u32 {
    let recip = 65535.0f32 / levels as f32;
    ((value as f32 / recip) as i32 as f32 * recip) as u32
}

/// 一個通道加上抖動值後量化(`value_clamped + 65536 · 0.5 / levels` 再量化,與 GEGL 相同)。
fn dither_channel(value: f64, levels: u32) -> u16 {
    let clamped = value.clamp(0.0, 65535.0);
    dither_quantize((clamped + 0.5 * 65536.0 / levels as f64) as u32, levels) as u16
}

/// `blue-noise-data.inc`(GEGL,來源是 momentsingraphics.de 預先產生的 256_256/LDR_LL1_1-4.png,公有領域):4 張 256 × 256 的表,
/// 依序排成 4 × 65536 個位元組。
static BLUE_NOISE: &[u8; 4 * 65536] = include_bytes!("blue_noise.bin");

/// 對 u16 的 RGBA(長度 w·h·4)就地抖動。座標用圖層內座標(GEGL 用緩衝區座標,圖層偏移在這裡不影響圖樣的相位,
/// 與 GIMP 的差別只在圖層原點不是 8 的倍數時)。
pub(crate) fn dither_pixels(px: &mut [u16], w: usize, h: usize, levels: [u32; 4], method: i64, seed: u32) {
    let rand = crate::gegl_random::GeglRandom::new(seed);
    match method {
        1 => {
            let mut err = [vec![0.0f64; w * 4], vec![0.0f64; w * 4]];
            for y in 0..h {
                let (start, step): (i64, i64) = if y & 1 == 1 { (w as i64 - 1, -1) } else { (0, 1) };
                let mut x = start;
                while x >= 0 && x < w as i64 {
                    let xu = x as usize;
                    for ch in 0..4 {
                        let i = (y * w + xu) * 4 + ch;
                        let value = px[i] as f64 + err[0][xu * 4 + ch];
                        let clamped = value.clamp(0.0, 65535.0);
                        let quantized = dither_quantize((clamped + 0.5 * 65536.0 / levels[ch] as f64) as u32, levels[ch]) as f64;
                        let qerror = value - quantized;
                        px[i] = quantized as u16;
                        err[1][xu * 4 + ch] += qerror * 5.0 / 16.0;
                        let ahead = x + step;
                        if ahead >= 0 && ahead < w as i64 {
                            err[0][ahead as usize * 4 + ch] += qerror * 6.0 / 16.0;
                            err[1][ahead as usize * 4 + ch] += qerror / 16.0;
                        }
                        let behind = x - step;
                        if behind >= 0 && behind < w as i64 {
                            err[1][behind as usize * 4 + ch] += qerror * 3.0 / 16.0;
                        }
                    }
                    x += step;
                }
                err.swap(0, 1);
                err[1].iter_mut().for_each(|e| *e = 0.0);
            }
        }
        0 => {
            for (i, v) in px.iter_mut().enumerate() {
                let l = levels[i % 4];
                *v = dither_quantize((*v as f64 + 65536.0 * 0.5 / l as f64) as u32, l) as u16;
            }
        }
        _ => {
            for y in 0..h {
                for x in 0..w {
                    for ch in 0..4 {
                        let i = (y * w + x) * 4 + ch;
                        let (u, v) = (x as i64, y as i64);
                        // GEGL 的 `covariant = covariant ? 0 : 1`:非 covariant 的方法才每個通道各偏移一個量,covariant 的四個通道用同一個值。
                        let per_channel = !matches!(method, 4 | 6 | 8 | 10) as i64;
                        let offset = match method {
                            2 => (BAYER_8X8[(y & 7) * 8 + (x & 7)] - 32.0) * 65536.0 / 65.0 / levels[ch] as f64,
                            3 | 4 => {
                                let mask = (((u + ch as i64 * per_channel * 67) + v * 236) * 119) & 255;
                                (mask as f64 - 128.0) * 65536.0 / 256.0 / levels[ch] as f64
                            }
                            9 | 10 => {
                                // `process_row_blue_noise`:256 × 256 的表,每個通道一張(covariant 時四個通道都用第 0 張)。
                                let n = BLUE_NOISE[ch * per_channel as usize * 65536 + (y & 255) * 256 + (x & 255)] as f64;
                                (n - 128.0) * 65536.0 / 257.0 / levels[ch] as f64
                            }
                            7 | 8 => {
                                // `REDUCE_16B (random) − (1 << 15)`:無號運算,結果落在 [−98304, 32767](GEGL 的不對稱,照搬)。
                                let r = ((rand.int(x as i32, y as i32, ch as i32 * per_channel as i32) & 0x1ffff) as i32 - 65536 - 32768) as f64;
                                r / levels[ch] as f64
                            }
                            _ => {
                                let mask = (((u + ch as i64 * per_channel * 17) ^ (v * 149)) * 1234) & 511;
                                (mask as f64 - 257.0) * 65536.0 / 512.0 / levels[ch] as f64
                            }
                        };
                        px[i] = dither_channel(px[i] as f64 + offset, levels[ch]);
                    }
                }
            }
        }
    }
}

/// `gegl:dither`:把每個通道量化成指定的階數。紅綠藍都是 2 階且有抖動時,GEGL 在線性值上量化,其餘在非線性值上。
impl Procedure for Dither {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        let layer = cx.layer.ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
        let stored = if cx.image.layer_color_space(layer)?.transfer == TransferFunction::Linear { Space::Linear } else { Space::NonLinear };
        let levels: [u32; 4] = std::array::from_fn(|i| (arg(args, ["red-levels", "green-levels", "blue-levels", "alpha-levels"][i], if i == 3 { 256.0 } else { 6.0 }) as i64).clamp(2, 65536) as u32 - 1);
        let method = arg(args, "method", 1.0) as i64;
        let seed = arg(args, "seed", 0.0) as u32;
        let space = if levels[..3].iter().all(|&l| l == 1) && method != 0 { Space::Linear } else { Space::NonLinear };
        let bounds = cx.image.layer_rect(layer)?;
        let buf = cx.image.read_region(layer, bounds)?;
        let mut px: Vec<u16> = decode_bytes(buf.format, &buf.data)
            .into_iter()
            .flat_map(|p| {
                let rgb = convert([p[0], p[1], p[2]], stored, space);
                [rgb[0], rgb[1], rgb[2], p[3]].map(|v| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16)
            })
            .collect();
        dither_pixels(&mut px, bounds.w as usize, bounds.h as usize, levels, method, seed);
        let back: Vec<[f32; 4]> = px
            .chunks_exact(4)
            .map(|p| {
                let rgb = convert([p[0] as f32 / 65535.0, p[1] as f32 / 65535.0, p[2] as f32 / 65535.0], space, stored);
                [rgb[0], rgb[1], rgb[2], p[3] as f32 / 65535.0]
            })
            .collect();
        let out = PixelBuffer { size: gimp_engine::Size { w: bounds.w, h: bounds.h }, format: buf.format, data: encode_tile(buf.format, &back) };
        cx.image.write_region(layer, Point { x: bounds.x, y: bounds.y }, &out)?;
        Ok(vec![])
    }
}

const LUMA_RED: f32 = 0.222_488_4;
const LUMA_GREEN: f32 = 0.716_903_7;
const LUMA_BLUE: f32 = 0.060_607_91;

/// `gimpoperationthreshold.c`:channel 依 `GimpHistogramChannel`(0 Value、1 R、2 G、3 B、4 Alpha、5 Luminance、6 RGB);
/// 值在 [low, high] 內(含)為白,否則黑;alpha 不變。
fn threshold(args: &Args) -> PixelFn {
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
fn brightness_contrast(args: &Args) -> PixelFn {
    let brightness = arg(args, "brightness", 0.0) / 127.0 / 2.0;
    let slant = ((arg(args, "contrast", 0.0) / 127.0 + 1.0) * std::f64::consts::FRAC_PI_4).tan();
    let map = move |v: f32| -> f32 {
        let v = v as f64;
        let v = if brightness < 0.0 { v * (1.0 + brightness) } else { v + (1.0 - v) * brightness };
        ((v - 0.5) * slant + 0.5) as f32
    };
    Box::new(move |p| [map(p[0]), map(p[1]), map(p[2]), p[3]])
}

/// `gegl:saturation`(`operations/common/saturation.c`):colorspace 0 = Native(線性 RGB:`亮度 · (1 − scale) + 像素 · scale`,
/// 亮度係數同 Desaturate 的 Luminance)、1 = CIE Lab(a、b 乘 scale)、2 = CIE LCH(ab)(C 乘 scale,與 Lab 的結果相同)。
/// 未對齊:沒有 CIE Yuv 與 CMYK 的路徑;Lab 的轉換用 `nbhd.rs` 的矩陣(D50,babl 的 sRGB 色域適應)。
fn saturation(args: &Args) -> PixelFn {
    let scale = arg(args, "scale", 1.0) as f32;
    let space = arg(args, "colorspace", 0.0) as i64;
    Box::new(move |p| {
        if space == 0 {
            let y = (LUMA_RED * p[0] + LUMA_GREEN * p[1] + LUMA_BLUE * p[2]) * (1.0 - scale);
            [y + p[0] * scale, y + p[1] * scale, y + p[2] * scale, p[3]]
        } else {
            let lab = crate::nbhd::rgb_to_lab([p[0], p[1], p[2]]);
            let rgb = crate::nbhd::lab_to_rgb([lab[0], lab[1] * scale, lab[2] * scale]);
            [rgb[0], rgb[1], rgb[2], p[3]]
        }
    })
}

/// `gegl:red-eye-removal`(`operations/common-gpl3+/red-eye-removal.c`):紅色占優勢的像素,紅換成綠藍的平均(依係數)。
fn red_eye_removal(args: &Args) -> PixelFn {
    let adjust = ((arg(args, "threshold", 0.4) - 0.4) * 2.0) as f32;
    Box::new(move |[r, g, b, a]| {
        // GEGL 的係數是 double:乘積與商用 double 算完才截成 float,剛好在邊界的像素結果不同。
        const RED: f64 = 0.5133333;
        let (red, green, blue) = ((f64::from(r) * RED) as f32, g, (f64::from(b) * 0.1933333) as f32);
        let r = if red >= green - adjust && red >= blue - adjust { ((f64::from(green + blue) / (2.0 * RED)) as f32).clamp(0.0, 1.0) } else { r };
        [r, g, b, a]
    })
}

/// `gegl:sepia`(`operations/common/sepia.c`):3×3 矩陣依 `scale` 在單位矩陣與棕褐矩陣之間;`srgb` 為真時在非線性值上算。
fn sepia(args: &Args) -> PixelFn {
    let r = 1.0 - arg(args, "scale", 1.0);
    let m = [
        [0.393 + 0.607 * r, 0.769 - 0.769 * r, 0.189 - 0.189 * r],
        [0.349 - 0.349 * r, 0.686 + 0.314 * r, 0.168 - 0.168 * r],
        [0.272 - 0.272 * r, 0.534 - 0.534 * r, 0.131 + 0.869 * r],
    ]
    .map(|row| row.map(|v| v as f32));
    Box::new(move |p| {
        let o = |i: usize| m[i][0] * p[0] + m[i][1] * p[1] + m[i][2] * p[2];
        [o(0), o(1), o(2), p[3]]
    })
}

/// `gegl:alien-map`(`operations/common/alien-map.c`):每個分量 `0.5 · (1 + sin((2v − 1) · 頻率 · π + 相位))`;
/// color-model 0 = RGB(R'G'B')、1 = HSL(HSLA,色相 0–1)。`keep` 的分量不動。
fn alien_map(args: &Args) -> PixelFn {
    let hsl = arg(args, "color-model", 0.0) as i64 == 1;
    let pi = std::f32::consts::PI;
    let freq: [f32; 3] = std::array::from_fn(|i| arg(args, &format!("cpn-{}-frequency", i + 1), 1.0) as f32 * pi);
    let phase: [f32; 3] = std::array::from_fn(|i| pi * arg(args, &format!("cpn-{}-phaseshift", i + 1), 0.0) as f32 / 180.0);
    let keep: [bool; 3] = std::array::from_fn(|i| arg(args, &format!("cpn-{}-keep", i + 1), 0.0) != 0.0);
    Box::new(move |p| {
        let v = if hsl { rgb_to_hsl([p[0], p[1], p[2]]) } else { [p[0], p[1], p[2]] };
        let o: [f32; 3] = std::array::from_fn(|i| if keep[i] { v[i] } else { 0.5 * (1.0 + ((2.0 * v[i] - 1.0) * freq[i] + phase[i]).sin()) });
        let rgb = if hsl { hsl_to_rgb(o) } else { o };
        [rgb[0], rgb[1], rgb[2], p[3]]
    })
}

/// `gegl:hue-chroma`(`operations/common/hue-chroma.c`):在 CIE LCH(ab) 上加 L、C(0–300 夾住)、H(度);
/// 色度小於 1e-4 的像素(灰)只動明度。
fn hue_chroma(args: &Args) -> PixelFn {
    let (hue, chroma, lightness) = (arg(args, "hue", 0.0) as f32, arg(args, "chroma", 0.0) as f32, arg(args, "lightness", 0.0) as f32);
    Box::new(move |p| {
        let lab = crate::nbhd::rgb_to_lab([p[0], p[1], p[2]]);
        let c = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
        let h = lab[2].atan2(lab[1]).to_degrees();
        let (c, h) = if c.abs() > 1e-4 { (c + chroma, h + hue) } else { (c, h) };
        let c = c.clamp(0.0, 300.0);
        let (sin, cos) = h.to_radians().sin_cos();
        let rgb = crate::nbhd::lab_to_rgb([lab[0] + lightness, c * cos, c * sin]);
        [rgb[0], rgb[1], rgb[2], p[3]]
    })
}

/// 曲線的預設控制點 x(0、¼、½、¾、1)。每條曲線最多 `CURVE_MAX_POINTS` 個點:`{key}-n` 是點數,`{key}-x{i}` / `{key}-y{i}` 是第 i 點
/// (x 不必排序,算之前會依 x 排序)。預設五個點在對角線上;點數不是 5 時要自己給 x。
const CURVE_X: [f64; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
const CURVE_MAX_POINTS: usize = 256;
pub(crate) const CURVE_CHANNELS: [(&str, &str); 5] = [("value", "Value"), ("red", "Red"), ("green", "Green"), ("blue", "Blue"), ("alpha", "Alpha")];

fn curve_params() -> Vec<ParamSpec> {
    let default = |i: usize| CURVE_X.get(i).copied().unwrap_or(1.0);
    CURVE_CHANNELS
        .iter()
        .flat_map(|(key, label)| {
            let n = int_param(&format!("{key}-n"), &format!("{label} curve points"), 5, (2.0, CURVE_MAX_POINTS as f64));
            let xy = (0..CURVE_MAX_POINTS).flat_map(move |i| {
                [
                    float_param(&format!("{key}-x{i}"), &format!("{label} point {i} x"), default(i), (0.0, 1.0)),
                    float_param(&format!("{key}-y{i}"), &format!("{label} point {i} y"), default(i), (0.0, 1.0)),
                    bool_param(&format!("{key}-c{i}"), &format!("{label} point {i} corner"), false),
                ]
            });
            std::iter::once(n).chain(xy)
        })
        .collect()
}

/// 一條曲線的控制點:依 x 排序、x 相同的留後面那個(GIMP 的曲線不允許同一個 x 兩點)。
pub(crate) fn curve_points(args: &Args, key: &str) -> Vec<(f64, f64, bool)> {
    let n = (arg(args, &format!("{key}-n"), 5.0).round() as usize).clamp(2, CURVE_MAX_POINTS);
    let mut pts: Vec<(f64, f64, bool)> = (0..n)
        .map(|i| {
            let d = CURVE_X.get(i).copied().unwrap_or(1.0);
            (arg(args, &format!("{key}-x{i}"), d).clamp(0.0, 1.0), arg(args, &format!("{key}-y{i}"), d).clamp(0.0, 1.0), arg(args, &format!("{key}-c{i}"), 0.0) != 0.0)
        })
        .collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts.dedup_by(|later, earlier| {
        let same = later.0 == earlier.0;
        if same {
            *earlier = *later;
        }
        same
    });
    pts
}

/// `gimp_curve_calculate`(`app/core/gimpcurve.c`,平滑曲線):每兩個控制點之間一段三次貝茲,內側控制點的 x 固定在三分點,
/// y 由相鄰點的斜率決定;256 個取樣,控制點處的取樣值就是控制點本身。`points` 的 x 遞增。
pub fn curve_samples(points: &[(f64, f64)]) -> Vec<f64> {
    let typed: Vec<(f64, f64, bool)> = points.iter().map(|&(x, y)| (x, y, false)).collect();
    curve_samples_typed(&typed)
}

/// `curve_samples`,每點多一個「角點」旗標:角點的一側不看鄰點的斜率(`gimp_curve_calculate` 的 `GIMP_CURVE_POINT_CORNER`:
/// `p2` 是角點時 `p1 = p2`,`p3` 是角點時 `p4 = p3`),曲線在那裡可以有折角。
pub fn curve_samples_typed(typed: &[(f64, f64, bool)]) -> Vec<f64> {
    const N: usize = 256;
    let points: Vec<(f64, f64)> = typed.iter().map(|p| (p.0, p.1)).collect();
    let mut samples: Vec<f64> = (0..N).map(|i| i as f64 / (N - 1) as f64).collect();
    let round = |x: f64| (x * (N - 1) as f64).round() as usize;
    let n = points.len();
    if n == 0 {
        return samples;
    }
    for s in samples.iter_mut().take(round(points[0].0)) {
        *s = points[0].1;
    }
    for s in samples.iter_mut().skip(round(points[n - 1].0)) {
        *s = points[n - 1].1;
    }
    for i in 0..n.saturating_sub(1) {
        let (mut p1, p2, p3, mut p4) = (i.saturating_sub(1), i, i + 1, (i + 2).min(n - 1));
        if typed[p2].2 {
            p1 = p2;
        }
        if typed[p3].2 {
            p4 = p3;
        }
        let ((x0, y0), (x3, y3)) = (points[p2], points[p3]);
        let (dx, dy) = (x3 - x0, y3 - y0);
        if dx <= 1e-6 {
            samples[round(x0)] = y3;
            continue;
        }
        let (y1, y2) = match (p1 == p2, p3 == p4) {
            (true, true) => (y0 + dy / 3.0, y0 + dy * 2.0 / 3.0),
            (true, false) => {
                let slope = (points[p4].1 - y0) / (points[p4].0 - x0);
                let y2 = y3 - slope * dx / 3.0;
                (y0 + (y2 - y0) / 2.0, y2)
            }
            (false, true) => {
                let slope = (y3 - points[p1].1) / (x3 - points[p1].0);
                let y1 = y0 + slope * dx / 3.0;
                (y1, y3 + (y1 - y3) / 2.0)
            }
            (false, false) => (y0 + (y3 - points[p1].1) / (x3 - points[p1].0) * dx / 3.0, y3 - (points[p4].1 - y0) / (points[p4].0 - x0) * dx / 3.0),
        };
        for k in 0..=round(dx) {
            let t = k as f64 / dx / (N - 1) as f64;
            let u = 1.0 - t;
            let y = y0 * u * u * u + 3.0 * y1 * u * u * t + 3.0 * y2 * u * t * t + y3 * t * t * t;
            let index = k + round(x0);
            if index < N {
                samples[index] = y.clamp(0.0, 1.0);
            }
        }
    }
    for &(x, y) in &points {
        samples[round(x)] = y;
    }
    samples
}

/// `gimp_curve_map_value_inline`:取樣表上的線性內插;≤ 0 取第一個取樣、≥ 1 取最後一個。
fn curve_map(samples: &[f64], v: f32) -> f32 {
    let v = v as f64;
    if v > 0.0 && v < 1.0 {
        let x = v * (samples.len() - 1) as f64;
        let (i, f) = (x as usize, x - x.floor());
        ((1.0 - f) * samples[i] + f * samples[i + 1]) as f32
    } else if v >= 1.0 {
        samples[samples.len() - 1] as f32
    } else {
        samples[0] as f32
    }
}

/// `gimp:curves`(`gimpoperationcurves.c`、`gimpcurve-map.c`):五條曲線(Value、Red、Green、Blue、Alpha),
/// 非線性值上算。全不是恆等曲線時 `dest = value(red(v))`、Alpha 走自己的曲線;只動 Value 時 Alpha 不變(同 `CURVE_COLORS`)。
/// 控制點可有 2–64 個(`curve_points`),每點可標角點(`{key}-c{i}`)。未對齊:沒有自由繪製曲線;GIMP 的 `GimpCurve` 沒有點數上限,這裡是 64。
fn curves(args: &Args) -> PixelFn {
    let table: Vec<Vec<f64>> = CURVE_CHANNELS
        .iter()
        .map(|(key, _)| curve_samples_typed(&curve_points(args, key)))
        .collect();
    // `curve->identity`:控制點都在對角線、且兩端是 0 與 1 的曲線不動值,只夾到 0..1;
    // 端點縮進去的曲線在範圍外是平的,要照取樣表走。
    let identity: Vec<bool> = CURVE_CHANNELS
        .iter()
        .map(|(key, _)| {
            let points = curve_points(args, key);
            points.iter().all(|&(x, y, _)| x == y) && points.first().is_some_and(|p| p.0 == 0.0) && points.last().is_some_and(|p| p.0 == 1.0)
        })
        .collect();
    Box::new(move |p| {
        let m = |c: usize, v: f32| if identity[c] { v.clamp(0.0, 1.0) } else { curve_map(&table[c], v) };
        [m(0, m(1, p[0])), m(0, m(2, p[1])), m(0, m(3, p[2])), if identity[4] { p[3] } else { curve_map(&table[4], p[3]) }]
    })
}

/// `gimpoperationposterize.c`:`RINT(v · (levels − 1)) / (levels − 1)`,連 alpha 一起(RINT = 四捨六入五取偶)。
fn posterize(args: &Args) -> PixelFn {
    let levels = (arg(args, "levels", 3.0).clamp(2.0, 256.0) - 1.0) as f32;
    Box::new(move |p| p.map(|v| (v * levels).round_ties_even() / levels))
}

/// `gimpoperationdesaturate.c`:mode 0 Lightness、1 Luma、2 Average、3 Luminance、4 Value。
/// Luma 用 sRGB 色彩空間的亮度係數(`babl_space_get_rgb_luminance`;babl 的矩陣已適應到 D50,
/// 數值就是 `GIMP_RGB_LUMINANCE_*` 的 0.2224884 / 0.7169037 / 0.0606079)套在非線性值上;
/// Luminance 同係數套在線性值上(工作空間由 `space` 決定)。
fn desaturate(args: &Args) -> PixelFn {
    let mode = arg(args, "mode", 3.0) as i64;
    Box::new(move |p| {
        let v = match mode {
            0 => (p[0].max(p[1]).max(p[2]) + p[0].min(p[1]).min(p[2])) / 2.0,
            2 => (p[0] + p[1] + p[2]) / 3.0,
            4 => p[0].max(p[1]).max(p[2]),
            _ => LUMA_RED * p[0] + LUMA_GREEN * p[1] + LUMA_BLUE * p[2],
        };
        [v, v, v, p[3]]
    })
}

pub(crate) fn rgb_to_hsl(rgb: [f32; 3]) -> [f32; 3] {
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
fn hue_saturation(args: &Args) -> PixelFn {
    let master = (
        (arg(args, "hue", 0.0) / 180.0) as f32,
        (arg(args, "saturation", 0.0) / 100.0) as f32,
        (arg(args, "lightness", 0.0) / 100.0) as f32,
    );
    let overlap = (arg(args, "overlap", 0.0) / 100.0) as f32 / 2.0;
    // 各色域的調整(索引 1–6);主控在 `master`。
    let range_arg = |name: &str, div: f64| -> [f32; 7] { std::array::from_fn(|i| if i == 0 { 0.0 } else { (arg(args, &format!("{name}-{i}"), 0.0) / div) as f32 }) };
    let (hue, sat, light) = (range_arg("hue", 180.0), range_arg("saturation", 100.0), range_arg("lightness", 100.0));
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
fn colorize(args: &Args) -> PixelFn {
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
fn levels(args: &Args) -> PixelFn {
    /// 一個通道的設定(`GimpLevelsConfig` 的 `low_input[c]` 等);`suffix` 空字串是 Value,`-1`..`-4` 是紅、綠、藍、Alpha。
    #[derive(Clone, Copy)]
    struct Channel {
        low_in: f64,
        high_in: f64,
        inv_gamma: f64,
        low_out: f64,
        high_out: f64,
    }
    let channel = |suffix: &str| {
        let get = |name: &str, d: f64| arg(args, &format!("{name}{suffix}"), d);
        Channel {
            low_in: get("low-input", 0.0) / 255.0,
            high_in: get("high-input", 255.0) / 255.0,
            inv_gamma: 1.0 / get("gamma", 1.0).clamp(0.1, 10.0),
            low_out: get("low-output", 0.0) / 255.0,
            high_out: get("high-output", 255.0) / 255.0,
        }
    };
    let (clamp_in, clamp_out) = (arg(args, "clamp-input", 0.0) != 0.0, arg(args, "clamp-output", 0.0) != 0.0);
    // `gimp_operation_levels_map`。
    let map = move |c: Channel, v: f64| -> f64 {
        let mut v = if c.high_in != c.low_in { (v - c.low_in) / (c.high_in - c.low_in) } else { v - c.low_in };
        if clamp_in {
            v = v.clamp(0.0, 1.0);
        }
        if c.inv_gamma != 1.0 && v > 0.0 {
            v = v.powf(c.inv_gamma);
        }
        v = if c.high_out >= c.low_out { v * (c.high_out - c.low_out) + c.low_out } else { c.low_out - v * (c.low_out - c.high_out) };
        if clamp_out {
            v = v.clamp(0.0, 1.0);
        }
        v
    };
    // `gimp_operation_levels_process`:每個通道先過自己的設定,再(Alpha 除外)過 Value 的設定。
    let (value, per) = (channel(""), [channel("-1"), channel("-2"), channel("-3"), channel("-4")]);
    Box::new(move |p| {
        let mut out = [0.0f32; 4];
        for c in 0..4 {
            let v = map(per[c], p[c] as f64);
            out[c] = (if c == 3 { v } else { map(value, v) }) as f32;
        }
        out
    })
}

/// `color-temperature.c`(GEGL):普朗克軌跡的有理函數近似(線性 RGB),係數 = 原色溫的 RGB / 目標色溫的 RGB。
fn color_temperature(args: &Args) -> PixelFn {
    const R55: [[f64; 12]; 3] = [
        [
            6.938_992_356_355_217e-1, 2.771_938_810_097_467e3, 2.099_931_676_110_428_9e7, -4.888_943_416_220_841_4e9, -1.189_978_550_679_678_3e7, -4.741_842_768_609_92e4,
            1.0, 3.543_439_433_854_625_8e3, -5.615_935_337_912_779e5, 2.736_946_713_787_054_4e8, 1.629_581_491_294_091_3e8, 4.397_507_242_242_184_6e5,
        ],
        [
            9.541_742_614_121_093e-1, 2.204_104_328_709_886e3, -3.014_233_267_363_428_6e6, -3.511_198_636_768_112e3, -5.703_096_952_535_426, 6.181_092_690_996_201_6e-1,
            1.0, 1.372_860_997_364_4e3, 1.309_918_498_757_615_9e6, -2.175_740_445_881_631e3, -2.389_245_629_251_031, 8.107_901_240_129_325e-1,
        ],
        [
            -7.115_162_254_085_62e10, 3.372_818_580_233_976_4e16, -7.939_618_733_886_854e19, 2.969_911_513_533_012_3e22, -9.752_039_922_173_423e22, -2.925_010_773_201_410_6e20,
            1.0, 1.388_866_648_216_740_8e16, 2.389_976_514_091_455e19, 1.458_360_631_238_360_6e23, 1.976_601_832_450_221e22, 2.939_506_847_801_6e18,
        ],
    ];
    let to_rgb = |kelvin: f64| -> [f64; 3] {
        let t = kelvin.clamp(1000.0, 12000.0);
        std::array::from_fn(|c| {
            let k = &R55[c];
            let nomin = (1..6).fold(k[0], |n, d| n * t + k[d]);
            let denom = (1..6).fold(k[6], |n, d| n * t + k[6 + d]);
            nomin / denom
        })
    };
    let (from, to) = (to_rgb(arg(args, "original-temperature", 6500.0)), to_rgb(arg(args, "intended-temperature", 6500.0)));
    let coeffs: [f32; 3] = std::array::from_fn(|c| (from[c] / to[c]) as f32);
    Box::new(move |p| [p[0] * coeffs[0], p[1] * coeffs[1], p[2] * coeffs[2], p[3]])
}

/// `exposure.c`(GEGL):`(v − black) / max(2^−exposure − black, 1e−6)`。
fn exposure(args: &Args) -> PixelFn {
    let black = arg(args, "black-level", 0.0) as f32;
    let white = (-(arg(args, "exposure", 0.0) as f32)).exp2();
    let gain = 1.0 / (white - black).max(0.000_001);
    Box::new(move |p| [(p[0] - black) * gain, (p[1] - black) * gain, (p[2] - black) * gain, p[3]])
}

/// `gimpoperationcolorbalance.c`:陰影、中間調、高光各一組青-紅、洋紅-綠、黃-藍(±100 換成 ±1),
/// 依明度(HSL 的 L)加權;`preserve-luminosity` 時把結果的 L 換回原本的。
fn color_balance(args: &Args) -> PixelFn {
    // [範圍][通道],範圍 0 陰影、1 中間調、2 高光。
    let cfg: [[f32; 3]; 3] = std::array::from_fn(|r| {
        let range = ["shadows", "midtones", "highlights"][r];
        std::array::from_fn(|c| (arg(args, &format!("{}-{range}", ["cyan-red", "magenta-green", "yellow-blue"][c]), 0.0) / 100.0) as f32)
    });
    let preserve = arg(args, "preserve-luminosity", 1.0) != 0.0;
    let map = move |value: f32, lightness: f32, c: usize| -> f32 {
        const A: f32 = 0.25;
        const B: f32 = 0.333;
        const SCALE: f32 = 0.7;
        let shadows = cfg[0][c] * ((lightness - B) / -A + 0.5).clamp(0.0, 1.0) * SCALE;
        let midtones = cfg[1][c] * ((lightness - B) / A + 0.5).clamp(0.0, 1.0) * ((lightness + B - 1.0) / -A + 0.5).clamp(0.0, 1.0) * SCALE;
        let highlights = cfg[2][c] * ((lightness + B - 1.0) / A + 0.5).clamp(0.0, 1.0) * SCALE;
        (value + shadows + midtones + highlights).clamp(0.0, 1.0)
    };
    Box::new(move |p| {
        let l = rgb_to_hsl([p[0], p[1], p[2]])[2];
        let mut out = [map(p[0], l, 0), map(p[1], l, 1), map(p[2], l, 2)];
        if preserve {
            let mut hsl = rgb_to_hsl(out);
            hsl[2] = l;
            out = hsl_to_rgb(hsl);
        }
        [out[0], out[1], out[2], p[3]]
    })
}

/// `stretch-contrast.c`(GEGL):各通道(`keep-colors` 時三通道共用)的最小最大值拉到 0..1,
/// 範圍小於 1e-3(單色)時不動。統計涵蓋整層(包括選取之外與沒配置的全透明分塊,GEGL 是整個緩衝區)。
fn stretch_contrast(args: &Args, scan: Scan<'_>, _bins: usize) -> PixelFn {
    let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
    scan(&mut |p| {
        for c in 0..3 {
            min[c] = min[c].min(p[c]);
            max[c] = max[c].max(p[c]);
        }
    });
    if arg(args, "keep-colors", 1.0) != 0.0 {
        let (lo, hi) = (min.iter().cloned().fold(f32::MAX, f32::min), max.iter().cloned().fold(f32::MIN, f32::max));
        min = [lo; 3];
        max = [hi; 3];
    }
    let mut diff = [1.0f32; 3];
    for c in 0..3 {
        diff[c] = max[c] - min[c];
        if !(diff[c] >= 1e-3) {
            min[c] = 0.0;
            diff[c] = 1.0;
        }
    }
    Box::new(move |p| [(p[0] - min[0]) / diff[0], (p[1] - min[1]) / diff[1], (p[2] - min[2]) / diff[2], p[3]])
}

/// `gimpoperationequalize.c` + `gimphistogram.c`:非線性值的 R、G、B 各一張直方圖(以 alpha 加權),
/// 累積分佈除以總權重就是對照表。未對齊:GIMP 用選取範圍(含羽化遮罩的權重)統計,這裡統計整層。
fn equalize(_args: &Args, scan: Scan<'_>, bins: usize) -> PixelFn {
    let mut hist = vec![[0.0f64; 3]; bins];
    let mut pixels = 0.0f64;
    scan(&mut |p| {
        let w = p[3] as f64;
        for c in 0..3 {
            let bin = (p[c] * (bins - 1) as f32).clamp(0.0, (bins - 1) as f32).round() as usize;
            hist[bin][c] += w;
        }
        pixels += w;
    });
    if pixels <= 0.0 {
        return Box::new(|p| p);
    }
    let mut table = vec![[0.0f32; 3]; bins];
    let mut sum = [0.0f64; 3];
    for (i, h) in hist.iter().enumerate() {
        for c in 0..3 {
            sum[c] += h[c];
            table[i][c] = (sum[c] / pixels) as f32;
        }
    }
    Box::new(move |p| {
        let m = |c: usize| {
            let v = if p[c].is_nan() { 0.0 } else { p[c] };
            table[(v * (bins - 1) as f32).clamp(0.0, (bins - 1) as f32) as usize][c]
        };
        [m(0), m(1), m(2), p[3]]
    })
}

/// `channel-mixer.c`(GEGL):輸出每個通道是三個輸入通道的加權和;`preserve-luminosity` 時各輸出通道除以 |增益總和|。
fn channel_mixer(args: &Args) -> PixelFn {
    let preserve = arg(args, "preserve-luminosity", 0.0) != 0.0;
    let gains: [[f64; 3]; 3] = std::array::from_fn(|o| {
        std::array::from_fn(|i| {
            let (on, inn) = (["r", "g", "b"][o], ["r", "g", "b"][i]);
            arg(args, &format!("{on}{inn}-gain"), if o == i { 1.0 } else { 0.0 })
        })
    });
    let norm: [f64; 3] = std::array::from_fn(|o| {
        let sum: f64 = gains[o].iter().sum();
        if sum == 0.0 || !preserve { 1.0 } else { (1.0 / sum).abs() }
    });
    Box::new(move |p| {
        let mix = |o: usize| ((gains[o][0] * p[0] as f64 + gains[o][1] * p[1] as f64 + gains[o][2] * p[2] as f64) * norm[o]) as f32;
        [mix(0), mix(1), mix(2), p[3]]
    })
}

fn psd_channel_mixer(args: &Args) -> PixelFn {
    let mix = channel_mixer(args);
    let offset: [f32; 3] = ["r", "g", "b"].map(|c| arg(args, &format!("{c}-offset"), 0.0) as f32);
    Box::new(move |p| {
        let v = mix(p);
        [(v[0] + offset[0]).clamp(0.0, 1.0), (v[1] + offset[1]).clamp(0.0, 1.0), (v[2] + offset[2]).clamp(0.0, 1.0), v[3]]
    })
}

// 以下三個公式依 psd-tools(MIT)`composite/adjustments.py`,是第三方從 Photoshop 反推的結果。

/// `_legacy_brightnesscontrast_lut`:亮度是位移(255 分之幾);對比以 127/255 為中心調斜率,正值 `100 / (100 - c)`、
/// 位移加在調斜率之前,負值 `(100 + c) / 100`、位移加在之後。
fn psd_brightness_contrast(args: &Args) -> PixelFn {
    if arg(args, "legacy", 1.0) == 0.0 {
        return psd_brightness_contrast_curve(args);
    }
    let shift = arg(args, "brightness", 0.0) as f32 / 255.0;
    let contrast = (arg(args, "contrast", 0.0) as f32).clamp(-100.0, 100.0);
    let (slope, before, after) = if contrast > 0.0 { (100.0 / (100.0 - contrast).max(f32::EPSILON), shift, 0.0) } else { ((100.0 + contrast) / 100.0, 0.0, shift) };
    let map = move |v: f32| ((v + before - 127.0 / 255.0) * slope + 127.0 / 255.0 + after).clamp(0.0, 1.0);
    Box::new(move |p| [map(p[0]), map(p[1]), map(p[2]), p[3]])
}

/// `apply_brightnesscontrast` 的新版:對比是通過 0、63、191、255 的自然三次樣條(中間兩點各移 25 階 × 對比),亮度是
/// 一組次方的曲線;兩者轉 45 度合成一張對照表。psd-tools 註明亮度部分是近似。
fn psd_brightness_contrast_curve(args: &Args) -> PixelFn {
    const N: usize = 1024;
    let b = (arg(args, "brightness", 0.0) as f32).clamp(-150.0, 150.0) / 150.0;
    let c = (arg(args, "contrast", 0.0) as f32).clamp(-100.0, 100.0) / 100.0;
    let x = [0.0, 63.0 / 255.0, 191.0 / 255.0, 1.0];
    let y = [0.0, x[1] - c * 25.0 / 255.0, x[2] + c * 25.0 / 255.0, 1.0];
    // 自然樣條:兩端二階導數為 0,中間兩個解 2×2 方程。
    let h: [f32; 3] = std::array::from_fn(|i| x[i + 1] - x[i]);
    let slope: [f32; 3] = std::array::from_fn(|i| (y[i + 1] - y[i]) / h[i]);
    let (d1, d2) = (2.0 * (h[0] + h[1]), 2.0 * (h[1] + h[2]));
    let (r1, r2) = (6.0 * (slope[1] - slope[0]), 6.0 * (slope[2] - slope[1]));
    let det = d1 * d2 - h[1] * h[1];
    let m = [0.0, (r1 * d2 - h[1] * r2) / det, (d1 * r2 - h[1] * r1) / det, 0.0];
    let spline = move |t: f32| {
        let i = if t < x[1] { 0 } else if t < x[2] { 1 } else { 2 };
        let (a, z) = ((x[i + 1] - t) / h[i], (t - x[i]) / h[i]);
        a * y[i] + z * y[i + 1] + ((a * a * a - a) * m[i] + (z * z * z - z) * m[i + 1]) * h[i] * h[i] / 6.0
    };
    let pol = |a: f32, t: f32, r: f32| a * t.powf(r);
    let lift = move |t: f32| {
        let k = b.abs();
        let sum = k * (pol(1.65, t, 0.35) + pol(-1.0, t, 10.0)) + (1.0 - k) * (pol(1.96, t, 0.4) + pol(1.0, t, 4.0)) + pol(1.0, t, 1.25);
        b * t * (1.0 - t) * 0.5 * sum
    };
    let points: Vec<(f32, f32)> = (0..N).map(|i| i as f32 / (N - 1) as f32).map(|t| (t - lift(t), spline(t) + lift(t))).collect();
    let map = move |v: f32| {
        let at = points.partition_point(|p| p.0 < v).clamp(1, N - 1);
        let ((x0, y0), (x1, y1)) = (points[at - 1], points[at]);
        let f = if x1 > x0 { ((v - x0) / (x1 - x0)).clamp(0.0, 1.0) } else { 0.0 };
        (y0 + (y1 - y0) * f).clamp(0.0, 1.0)
    };
    Box::new(move |p| [map(p[0]), map(p[1]), map(p[2]), p[3]])
}

/// `apply_blackandwhite`:灰階 = 最小值 + (最大 - 最小)× 依色相在相鄰兩個滑桿間內插的權重;上色時換成指定顏色、亮度不變
/// (權重 0.3 / 0.59 / 0.11,超出範圍往亮度收)。
fn psd_black_white(args: &Args) -> PixelFn {
    let sliders: [f32; 6] = [("reds", 40.0), ("yellows", 60.0), ("greens", 40.0), ("cyans", 60.0), ("blues", 20.0), ("magentas", 80.0)].map(|(n, d)| arg(args, n, d) as f32 / 100.0);
    let tint = (arg(args, "tint", 0.0) != 0.0).then(|| [("tint-red", 225.0), ("tint-green", 211.0), ("tint-blue", 179.0)].map(|(n, d)| arg(args, n, d) as f32 / 255.0));
    let lum = |c: [f32; 3]| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    Box::new(move |p| {
        let [r, g, b] = [p[0], p[1], p[2]];
        let (top, bottom) = (r.max(g).max(b), r.min(g).min(b));
        let span = top - bottom;
        let safe = if span > 0.0 { span } else { 1.0 };
        let hue = if top == r { ((g - b) / safe).rem_euclid(6.0) } else if top == g { (b - r) / safe + 2.0 } else { (r - g) / safe + 4.0 };
        let (i, f) = (hue.floor() as usize % 6, hue - hue.floor());
        let grey = (bottom + span * (sliders[i] * (1.0 - f) + sliders[(i + 1) % 6] * f)).clamp(0.0, 1.0);
        let Some(tint) = tint else { return [grey, grey, grey, p[3]] };
        let shift = grey - lum(tint);
        let mut c = tint.map(|v| v + shift);
        let l = lum(c);
        let (low, high) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        if low < 0.0 {
            c = c.map(|v| l + (v - l) * l / (l - low + f32::EPSILON));
        }
        if high > 1.0 {
            c = c.map(|v| l + (v - l) * (1.0 - l) / (high - l + f32::EPSILON));
        }
        [c[0], c[1], c[2], p[3]]
    })
}

/// 讀不出描述檔時不改變顏色。
fn psd_color_lookup(args: &Args) -> PixelFn {
    let link = match args.get("block") {
        Some(Value::String(hex)) => crate::psd_lut::from_hex(hex).and_then(|block| crate::psd_lut::DeviceLink::from_block(&block)),
        _ => None,
    };
    Box::new(move |p| match &link {
        Some(link) => {
            let c = link.apply([p[0], p[1], p[2]]);
            [c[0], c[1], c[2], p[3]]
        }
        None => p,
    })
}

/// `apply_exposure`:以純冪次換到線性光(sRGB 用 2.2,灰階文件 1.75),乘 2^曝光、加位移並限制在 0..1,套 gamma 再換回。
fn psd_exposure(args: &Args) -> PixelFn {
    let gain = (arg(args, "exposure", 0.0) as f32).exp2();
    let offset = arg(args, "offset", 0.0) as f32;
    let gamma = (arg(args, "gamma", 1.0) as f32).clamp(0.01, 9.99);
    let trc = arg(args, "color-gamma", 2.2) as f32;
    let map = move |v: f32| (v.clamp(0.0, 1.0).powf(trc) * gain + offset).clamp(0.0, 1.0).powf(1.0 / gamma).powf(1.0 / trc);
    Box::new(move |p| [map(p[0]), map(p[1]), map(p[2]), p[3]])
}

/// `mono-mixer.c`(GEGL):輸出 `YA`(灰階),每個通道的乘數在線性值上相加;`preserve-luminosity` 時除以 |總和|。
fn mono_mixer(args: &Args) -> PixelFn {
    let (r, g, b) = (arg(args, "red", 0.333) as f32, arg(args, "green", 0.333) as f32, arg(args, "blue", 0.333) as f32);
    let norm = if arg(args, "preserve-luminosity", 0.0) != 0.0 {
        let sum = (r + g + b) as f64;
        if sum == 0.0 { 1.0 } else { (1.0 / sum).abs() as f32 }
    } else {
        1.0
    };
    Box::new(move |p| {
        let v = (p[0] * r + p[1] * g + p[2] * b) * norm;
        [v, v, v, p[3]]
    })
}

/// `component-extract.c`(GEGL),只有不需要色彩管理轉換的元件:0–2 R'G'B'、3 Alpha、4–6 HSV 的 H/S/V、
/// 7–9 HSL 的 H/S/L、10–12 Y'CbCr(Rec.709)的 Y'/Cb/Cr。CMYK、Lab、LCH 沒有移植(要 ICC 轉換)。
/// 輸出是灰階且不透明(GEGL 的輸出格式沒有 alpha)。
fn extract_component(args: &Args) -> PixelFn {
    let component = arg(args, "component", 0.0) as i64;
    let invert = arg(args, "invert", 0.0) != 0.0;
    let linear = arg(args, "linear", 0.0) != 0.0;
    Box::new(move |p| {
        let rgb = [p[0], p[1], p[2]];
        let hsl = rgb_to_hsl(rgb);
        let (max, min) = (rgb[0].max(rgb[1]).max(rgb[2]), rgb[0].min(rgb[1]).min(rgb[2]));
        let y = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
        let value = match component {
            0 => p[0],
            1 => p[1],
            2 => p[2],
            3 => p[3],
            4 => hsl[0],
            5 => if max == 0.0 { 0.0 } else { (max - min) / max },
            6 => max,
            7 => hsl[0],
            8 => hsl[1],
            9 => hsl[2],
            10 => y,
            11 => ((p[2] - y) / 1.8556 + 0.5).clamp(0.0, 1.0),
            _ => ((p[0] - y) / 1.5748 + 0.5).clamp(0.0, 1.0),
        };
        let v = if invert { 1.0 - value } else { value };
        // 運算在非線性空間;線性輸出要先編碼,轉回儲存時才會得到原本的線性值。
        let v = if linear { oetf(v) } else { v };
        [v, v, v, 1.0]
    })
}

/// `value-invert.c`(GEGL):HSV 的 V 反相,色相與飽和度保持(R'G'B')。
fn value_invert(p: [f32; 4]) -> [f32; 4] {
    let (r, g, b) = (p[0], p[1], p[2]);
    let (value, min) = if r > g { (r.max(b), g.min(b)) } else { (g.max(b), r.min(b)) };
    let delta = value - min;
    let (r, g, b) = if value == 0.0 || delta == 0.0 {
        (1.0 - value, 1.0 - value, 1.0 - value)
    } else if r == value {
        let r = 1.0 - r;
        (r, r * g / value, r * b / value)
    } else if g == value {
        let g = 1.0 - g;
        (g * r / value, g, g * b / value)
    } else {
        let b = 1.0 - b;
        (b * r / value, b * g / value, b)
    };
    [r, g, b, p[3]]
}

/// `color-to-alpha.c`(GEGL),R'G'B':顏色換成 0..255 的三個數(預設白)。
fn color_to_alpha(args: &Args) -> PixelFn {
    const EPSILON: f32 = 0.00001;
    let color: [f32; 3] = [arg(args, "red", 255.0), arg(args, "green", 255.0), arg(args, "blue", 255.0)].map(|v| (v / 255.0) as f32);
    let tt = arg(args, "transparency-threshold", 0.0) as f32;
    let ot = arg(args, "opacity-threshold", 1.0) as f32;
    Box::new(move |src| {
        let mut dst = src;
        let (mut dist, mut alpha) = (0.0f32, 0.0f32);
        for i in 0..3 {
            let d = (dst[i] - color[i]).abs();
            let a = if d < tt + EPSILON {
                0.0
            } else if d > ot - EPSILON {
                1.0
            } else if dst[i] < color[i] {
                (d - tt) / (ot.min(color[i]) - tt)
            } else {
                (d - tt) / (ot.min(1.0 - color[i]) - tt)
            };
            if a > alpha {
                alpha = a;
                dist = d;
            }
        }
        if alpha > EPSILON {
            let ratio = tt / dist;
            let alpha_inv = 1.0 / alpha;
            for i in 0..3 {
                let c = color[i] + (dst[i] - color[i]) * ratio;
                dst[i] = c + (dst[i] - c) * alpha_inv;
            }
        }
        dst[3] *= alpha;
        dst
    })
}

/// `gimpoperationthresholdalpha.c`:alpha 大於 value 為 1,否則 0;RGB 不動。
fn threshold_alpha(args: &Args) -> PixelFn {
    let value = arg(args, "value", 0.5) as f32;
    Box::new(move |p| [p[0], p[1], p[2], if p[3] > value { 1.0 } else { 0.0 }])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[(&str, f64)]) -> Args {
        list.iter().map(|(k, v)| (k.to_string(), Value::Float(*v))).collect()
    }

    /// 對角線上但端點不在 0 / 1 的曲線不是 identity:範圍外是平的。
    #[test]
    fn curves_with_pulled_in_endpoints_flatten_outside_them() {
        let f = curves(&args(&[("value-n", 2.0), ("value-x0", 0.2), ("value-y0", 0.2), ("value-x1", 1.0), ("value-y1", 1.0)]));
        assert!((f([0.05, 0.5, 0.9, 1.0])[0] - 0.2).abs() < 1e-3);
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
    fn saturation_sepia_alien_map_and_hue_chroma_follow_the_gegl_formulas() {
        let p = [0.8, 0.2, 0.4, 0.5];
        // Native: scale 0 = the luminance, scale 1 = unchanged; alpha stays.
        let y = LUMA_RED * 0.8 + LUMA_GREEN * 0.2 + LUMA_BLUE * 0.4;
        let g = saturation(&args(&[("scale", 0.0)]))(p);
        assert!(g[..3].iter().all(|v| (v - y).abs() < 1e-6) && g[3] == 0.5);
        assert_eq!(saturation(&args(&[("scale", 1.0)]))(p), p);
        // Lab: scale 0 leaves a grey of the same lightness (equal channels).
        let l = saturation(&args(&[("scale", 0.0), ("colorspace", 1.0)]))(p);
        assert!((l[0] - l[1]).abs() < 1e-4 && (l[1] - l[2]).abs() < 1e-4);
        // Sepia strength 1 is the fixed matrix; strength 0 is the identity.
        let s = sepia(&args(&[("scale", 1.0)]))([1.0, 0.0, 0.0, 1.0]);
        assert!((s[0] - 0.393).abs() < 1e-6 && (s[1] - 0.349).abs() < 1e-6 && (s[2] - 0.272).abs() < 1e-6);
        assert_eq!(sepia(&args(&[("scale", 0.0)]))(p), p);
        // Alien Map with frequency 1, no phase: v = 0.5 maps to 0.5, v = 0 / 1 to 0.5 · (1 − sin(π)) ... = 0.5 · (1 + sin(∓π)) = 0.5.
        let a = alien_map(&args(&[]))([0.5, 0.25, 1.0, 1.0]);
        assert!((a[0] - 0.5).abs() < 1e-6 && (a[1] - 0.5 * (1.0 + (-0.5f32 * std::f32::consts::PI).sin())).abs() < 1e-6);
        let kept = alien_map(&args(&[("cpn-1-keep", 1.0)]))([0.9, 0.25, 1.0, 1.0]);
        assert_eq!(kept[0], 0.9);
        // Hue-Chroma: a grey only changes in lightness; zero adjustments are the identity (up to the Lab round trip).
        let grey = hue_chroma(&args(&[("hue", 90.0), ("chroma", 50.0)]))([0.5, 0.5, 0.5, 1.0]);
        assert!(grey[..3].iter().all(|v| (v - 0.5).abs() < 1e-3), "{grey:?}");
        let same = hue_chroma(&args(&[]))(p);
        assert!(same.iter().zip(p).all(|(a, b)| (a - b).abs() < 1e-3), "{same:?}");
    }

    #[test]
    fn curves_pass_through_their_control_points_and_identity_is_a_no_op() {
        let id = curves(&args(&[]));
        assert_eq!(id([0.3, 0.6, 0.9, 0.5]), [0.3, 0.6, 0.9, 0.5]);
        // Raise the middle point: the control point is hit exactly (sample 128 is 0.5 · 255 rounded), the ends stay.
        let f = curves(&args(&[("value-y2", 0.75)]));
        let at = |v: f32| f([v, v, v, 1.0])[0];
        assert_eq!(at(0.0), 0.0);
        assert_eq!(at(1.0), 1.0);
        assert!((at(128.0 / 255.0) - 0.75).abs() < 1e-6);
        assert!(at(0.4) > 0.4 && at(0.6) > 0.6, "the curve bulges up around the middle");
        // A red-only curve leaves green and blue alone; alpha is untouched without an alpha curve.
        let r = curves(&args(&[("red-y1", 0.5), ("red-y2", 0.75)]))([0.5, 0.5, 0.5, 0.3]);
        assert!(r[0] > 0.5 && r[1] == 0.5 && r[2] == 0.5 && r[3] == 0.3);
    }

    #[test]
    fn curves_take_any_number_of_points_in_any_order() {
        // Three points (the third given first): (0,0), (0.2, 0.6), (1,1). The sample at 0.2 hits the point.
        let f = curves(&args(&[("value-n", 3.0), ("value-x0", 1.0), ("value-y0", 1.0), ("value-x1", 0.0), ("value-y1", 0.0), ("value-x2", 0.2), ("value-y2", 0.6)]));
        assert!((f([0.2, 0.2, 0.2, 1.0])[0] - 0.6).abs() < 0.005, "{}", f([0.2, 0.2, 0.2, 1.0])[0]);
        assert_eq!(f([0.0, 0.0, 0.0, 1.0])[0], 0.0);
        assert_eq!(f([1.0, 1.0, 1.0, 1.0])[0], 1.0);
        // Two points on the diagonal are the identity (a clamp only); a second point at the same x replaces the first.
        let id = curves(&args(&[("value-n", 2.0), ("value-x0", 0.0), ("value-y0", 0.0), ("value-x1", 1.0), ("value-y1", 1.0)]));
        assert_eq!(id([0.37, 0.5, 0.9, 0.2]), [0.37, 0.5, 0.9, 0.2]);
        let pts = curve_points(&args(&[("value-n", 3.0), ("value-x0", 0.5), ("value-y0", 0.1), ("value-x1", 0.5), ("value-y1", 0.9), ("value-x2", 0.0), ("value-y2", 0.0)]), "value");
        assert_eq!(pts, vec![(0.0, 0.0, false), (0.5, 0.9, false)]);
        // 64 points at most (the unset ones sit at x = 1 and collapse into one).
        let many: Vec<(&str, f64)> = (0..64).flat_map(|i| [(Box::leak(format!("value-x{i}").into_boxed_str()) as &str, i as f64 / 63.0), (Box::leak(format!("value-y{i}").into_boxed_str()) as &str, i as f64 / 63.0)]).chain([("value-n", 99.0)]).collect();
        assert_eq!(curve_points(&args(&many), "value").len(), 64);
    }

    #[test]
    fn a_corner_point_ignores_the_slope_on_its_side() {
        // (0,0) (0.5,0.8) (1,0): the smooth middle point peaks flat; as a corner each side runs straight to it.
        let smooth = curve_samples_typed(&[(0.0, 0.0, false), (0.5, 0.8, false), (1.0, 0.0, false)]);
        let corner = curve_samples_typed(&[(0.0, 0.0, false), (0.5, 0.8, true), (1.0, 0.0, false)]);
        assert_eq!((smooth[127], corner[127]), (smooth[127], corner[127]));
        // Straight segments: a quarter of the way is a quarter of the height (rounding of the sample index aside).
        assert!((corner[64] - 0.4).abs() < 0.01, "{}", corner[64]);
        assert!((smooth[64] - 0.4).abs() > 0.03, "{}", smooth[64]);
        assert_eq!(corner[128], 0.8);
    }

    #[test]
    fn desaturate_modes() {
        let p = [0.8, 0.2, 0.4, 1.0];
        assert_eq!(desaturate(&args(&[("mode", 0.0)]))(p)[0], 0.5);
        assert!((desaturate(&args(&[("mode", 2.0)]))(p)[1] - 1.4 / 3.0).abs() < 1e-6);
        assert_eq!(desaturate(&args(&[("mode", 4.0)]))(p)[2], 0.8);
        let lum = desaturate(&args(&[("mode", 3.0)]))(p);
        assert!((lum[0] - (LUMA_RED * 0.8 + LUMA_GREEN * 0.2 + LUMA_BLUE * 0.4)).abs() < 1e-6 && lum[0] == lum[2]);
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
    fn hue_saturation_range_controls_only_touch_their_own_hues() {
        // 紅色域飽和度 -100:純紅變灰,純綠不動。
        let f = hue_saturation(&args(&[("saturation-1", -100.0)]));
        let red = f([1.0, 0.0, 0.0, 1.0]);
        assert!(red[..3].iter().all(|v| (v - 0.5).abs() < 1e-5), "{red:?}");
        let green = f([0.0, 1.0, 0.0, 1.0]);
        assert!(green.iter().zip([0.0, 1.0, 0.0, 1.0]).all(|(a, b)| (a - b).abs() < 1e-6), "{green:?}");
    }

    #[test]
    fn stretch_contrast_hsv_stretches_saturation_and_value_and_keeps_hue() {
        let px = vec![[0.2, 0.2, 0.2, 1.0], [0.8, 0.4, 0.4, 1.0]]; // S 0..0.5,V 0.2..0.8
        let f = stretch_contrast_hsv(&args(&[]), &mut scan_of(px), 256);
        let o = f([0.8, 0.4, 0.4, 1.0]);
        assert!((o[0] - 1.0).abs() < 1e-5 && o[1].abs() < 1e-5 && o[2].abs() < 1e-5, "{o:?}");
        let flat = stretch_contrast_hsv(&args(&[]), &mut scan_of(vec![[0.5, 0.25, 0.25, 1.0]; 3]), 256);
        assert_eq!(flat([0.5, 0.25, 0.25, 1.0]), [0.5, 0.25, 0.25, 1.0], "a flat axis is left alone");
    }

    #[test]
    fn color_enhance_stretches_the_chroma_range_to_0_100_and_keeps_grey() {
        let colour = [0.8, 0.3, 0.2, 1.0];
        let f = color_enhance(&args(&[]), &mut scan_of(vec![[0.5, 0.5, 0.5, 1.0], colour]), 256);
        let lab = crate::nbhd::rgb_to_lab(f(colour)[..3].try_into().unwrap());
        assert!(((lab[1] * lab[1] + lab[2] * lab[2]).sqrt() - 100.0).abs() < 0.05, "{lab:?}");
        let grey = f([0.5, 0.5, 0.5, 1.0]);
        assert!(grey[..3].iter().all(|v| (v - 0.5).abs() < 1e-3));
        let same = color_enhance(&args(&[]), &mut scan_of(vec![colour; 2]), 256);
        assert_eq!(same(colour), colour, "no chroma range, no change");
    }

    #[test]
    fn color_rotate_maps_the_source_hue_range_to_the_destination_and_handles_gray() {
        // 來源 0–90°、目標 90–180°:紅(0°)→ 90°。
        let f = color_rotate(&args(&[("src-from", 0.0), ("src-to", 90.0), ("dest-from", 90.0), ("dest-to", 180.0)]));
        let o = f([1.0, 0.0, 0.0, 1.0]);
        assert!((o[0] - 0.5).abs() < 1e-4 && (o[1] - 1.0).abs() < 1e-4 && o[2].abs() < 1e-4, "{o:?}");
        // 範圍外(藍 240°)不動。
        assert_eq!(f([0.0, 0.0, 1.0, 1.0]), [0.0, 0.0, 1.0, 1.0]);
        // 灰色「改成」指定的色相與飽和度(預設色相 0、飽和度 0 還是灰);threshold 0.1、飽和度 1 → 暗紅。
        let g = color_rotate(&args(&[("threshold", 0.1), ("saturation", 1.0)]))([0.5, 0.5, 0.5, 1.0]);
        assert!((g[0] - 0.5).abs() < 1e-5 && g[1].abs() < 1e-5 && g[2].abs() < 1e-5, "{g:?}");
    }

    /// (150, 77, ·):紅色分量乘上 GEGL 的 double 係數後略小於綠色,不算紅眼;用 f32 算會判成相等。
    #[test]
    fn red_eye_boundary_is_evaluated_in_double_precision() {
        let p = [150.0 / 255.0, 77.0 / 255.0, 215.0 / 255.0, 1.0];
        assert_eq!(red_eye_removal(&args(&[]))(p), p);
    }

    #[test]
    fn color_exchange_swaps_only_colors_inside_the_threshold_box() {
        let f = color_exchange(&args(&[("from-red", 255.0), ("from-green", 255.0), ("from-blue", 255.0), ("to-red", 0.0), ("to-green", 0.0), ("to-blue", 255.0)]));
        assert_eq!(f([1.0, 1.0, 1.0, 0.5]), [0.0, 0.0, 1.0, 0.5]);
        assert_eq!(f([0.9, 1.0, 1.0, 1.0]), [0.9, 1.0, 1.0, 1.0], "outside the box with threshold 0");
        let wide = color_exchange(&args(&[("red-threshold", 0.2), ("green-threshold", 0.2), ("blue-threshold", 0.2)]));
        assert_eq!(wide([0.9, 0.9, 0.9, 1.0]), [0.0, 0.0, 0.0, 1.0], "0.9 + (0 − 1) clamps to 0");
        assert_eq!(wide([0.7, 0.9, 0.9, 1.0]), [0.7, 0.9, 0.9, 1.0]);
    }

    #[test]
    fn rgb_clip_clamps_either_side_and_keeps_alpha() {
        let p = [1.5, -0.5, 0.5, 0.25];
        assert_eq!(rgb_clip(&args(&[]))(p), [1.0, 0.0, 0.5, 0.25]);
        assert_eq!(rgb_clip(&args(&[("clip-low", 0.0)]))(p), [1.0, -0.5, 0.5, 0.25]);
        assert_eq!(rgb_clip(&args(&[("clip-high", 0.0), ("low-limit", 0.25)]))(p), [1.5, 0.25, 0.5, 0.25]);
    }

    #[test]
    fn reinhard05_normalises_the_result_to_the_full_range() {
        let px = vec![[0.05, 0.05, 0.05, 1.0], [0.3, 0.2, 0.1, 1.0], [0.9, 0.8, 0.7, 1.0]];
        let f = reinhard05(&args(&[]), &mut scan_of(px.clone()), 256);
        let out: Vec<_> = px.iter().map(|&p| f(p)).collect();
        let all: Vec<f32> = out.iter().flat_map(|p| p[..3].iter().copied()).collect();
        assert!(all.iter().cloned().fold(f32::MAX, f32::min).abs() < 1e-6 && (all.iter().cloned().fold(f32::MIN, f32::max) - 1.0).abs() < 1e-6);
        assert!(out.iter().all(|p| p[3] == 1.0));
    }

    #[test]
    fn white_balance_stretches_each_channel_between_the_0_6_percent_points() {
        // 256 個灰階各一個像素(線性值 i/255)的 R 通道,G、B 固定在 0.5:R 的 0.6% 點約在 bin 2 與 253。
        let px: Vec<[f32; 4]> = (0..256).map(|i| [i as f32 / 255.0, 0.5, 0.5, 1.0]).collect();
        let f = white_balance(&args(&[]), &mut scan_of(px), 256);
        let (lo, hi) = (f([2.0 / 255.0, 0.5, 0.5, 1.0])[0], f([253.0 / 255.0, 0.5, 0.5, 1.0])[0]);
        assert!(lo.abs() < 0.02 && (hi - 1.0).abs() < 0.02, "{lo} {hi}");
        // 單一值的通道(範圍 0)只被平移到 0。
        assert_eq!(f([0.1, 0.5, 0.5, 0.25])[3], 0.25, "alpha is kept");
        let empty = white_balance(&args(&[]), &mut scan_of(vec![[0.2, 0.3, 0.4, 0.0]; 3]), 256);
        assert_eq!(empty([0.2, 0.3, 0.4, 1.0]), [0.2, 0.3, 0.4, 1.0], "no weight: identity");
    }

    #[test]
    fn dither_quantises_to_the_requested_levels() {
        let mid = vec![32768u16; 8 * 8 * 4];
        // 無抖動:6 階(levels = 5),0.5 → (int)(39321 / 13107) · 13107 = 39321(捨去在四捨五入之後)。
        let mut none = mid.clone();
        dither_pixels(&mut none, 8, 8, [5, 5, 5, 255], 0, 0);
        assert!(none.chunks(4).all(|p| p[0] == 39321));
        // 2 階:Floyd-Steinberg 與 Bayer 的結果只有 0 / 65535,平均亮度接近一半。
        for method in [1, 2, 3, 5, 7] {
            let mut px = mid.clone();
            dither_pixels(&mut px, 8, 8, [1, 1, 1, 255], method, 3);
            let on = px.chunks(4).filter(|p| p[0] == 65535).count();
            assert!(px.chunks(4).all(|p| p[0] == 0 || p[0] == 65535), "method {method}");
            // Random 的雜訊落在 [−98304, 32767](GEGL 的不對稱),只有約四分之一超過門檻;其餘方法約一半。
            assert!(if method == 7 { (4..=30).contains(&on) } else { (20..=44).contains(&on) }, "method {method}: {on} of 64");
        }
    }

    #[test]
    fn blue_noise_dither_uses_the_tables_and_covariant_shares_one() {
        // 表的第一個位元組(GEGL 的 `blue_noise_data_u8[0][0]`)是 32;最後一張表也在。
        assert_eq!((BLUE_NOISE[0], BLUE_NOISE.len()), (32, 4 * 65536));
        let mid = vec![32768u16; 16 * 16 * 4];
        let (mut plain, mut cov) = (mid.clone(), mid.clone());
        dither_pixels(&mut plain, 16, 16, [1, 1, 1, 255], 9, 0);
        dither_pixels(&mut cov, 16, 16, [1, 1, 1, 255], 10, 0);
        for px in [&plain, &cov] {
            let on = px.chunks(4).filter(|p| p[0] == 65535).count();
            assert!(px.chunks(4).all(|p| p[..3].iter().all(|&v| v == 0 || v == 65535)) && (80..=176).contains(&on), "{on} of 256");
        }
        // Covariant:紅綠藍用同一個雜訊,灰色仍是灰色;一般的每個通道各用一張表,會分開。
        assert!(cov.chunks(4).all(|p| p[0] == p[1] && p[1] == p[2]));
        assert!(plain.chunks(4).any(|p| p[0] != p[1] || p[1] != p[2]));
        // 值是 (表值 − 128) · 65536 / 257 / 階數 加上去:位置 (0,0) 的紅色表值 32 → −24480(2 階時除以 1)。
        let mut one = vec![40000u16, 40000, 40000, 65535];
        dither_pixels(&mut one, 1, 1, [1, 1, 1, 1], 9, 0);
        let noise = (BLUE_NOISE[0] as f64 - 128.0) * 65536.0 / 257.0;
        assert_eq!(one[0], dither_channel(40000.0 + noise, 1));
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

    /// `gimp_operation_levels_process`:每個通道先過自己的設定(`-1` 紅、`-2` 綠、`-3` 藍、`-4` Alpha)再過 Value 的;Alpha 不過 Value。
    #[test]
    fn levels_per_channel_then_value_and_alpha_skips_value() {
        let red = levels(&args(&[("gamma-1", 2.0)]));
        let out = red([0.25, 0.25, 0.25, 1.0]);
        assert!((out[0] - 0.5).abs() < 1e-6 && out[1] == 0.25 && out[2] == 0.25, "only red changes: {out:?}");
        let both = levels(&args(&[("gamma-1", 2.0), ("low-output", 255.0), ("high-output", 0.0)]));
        let out = both([0.25, 0.25, 0.25, 0.25]);
        assert!((out[0] - 0.5).abs() < 1e-6 && (out[1] - 0.75).abs() < 1e-6, "red's gamma first, then Value's inversion: {out:?}");
        assert_eq!(out[3], 0.25, "alpha does not go through the Value settings");
        let alpha = levels(&args(&[("low-output-4", 255.0), ("high-output-4", 0.0)]));
        assert!((alpha([0.5, 0.5, 0.5, 0.25])[3] - 0.75).abs() < 1e-6);
    }

    /// 把整層像素當掃描來源,測需要統計的運算。
    fn scan_of(pixels: Vec<[f32; 4]>) -> impl FnMut(Visit<'_>) {
        move |visit: Visit<'_>| pixels.iter().for_each(|p| visit(*p))
    }

    #[test]
    fn color_temperature_is_identity_for_equal_temperatures_and_warms_otherwise() {
        let same = color_temperature(&args(&[]))([0.2, 0.5, 0.9, 0.7]);
        assert!(same[..3].iter().zip([0.2, 0.5, 0.9]).all(|(a, b)| (a - b).abs() < 1e-5) && same[3] == 0.7);
        // 係數 = 原色溫的 RGB / 目標色溫的 RGB:目標 3000 K(光源偏紅)→ 紅色係數 < 1、藍色 > 1(把偏紅的光修回中性)。
        let warm = color_temperature(&args(&[("intended-temperature", 3000.0)]))([0.5, 0.5, 0.5, 1.0]);
        assert!(warm[0] < 0.5 && warm[2] > 0.5, "{warm:?}");
        // 超出範圍會被夾到 1000..12000。
        let clamped = color_temperature(&args(&[("original-temperature", 100.0)]))([0.5; 4]);
        let at_1000 = color_temperature(&args(&[("original-temperature", 1000.0)]))([0.5; 4]);
        assert_eq!(clamped, at_1000);
    }

    #[test]
    fn exposure_scales_by_stops_after_the_black_level() {
        let up = exposure(&args(&[("exposure", 1.0)]))([0.25, 0.5, 0.0, 0.4]); // gain = 1 / 2^-1 = 2
        assert_eq!(up, [0.5, 1.0, 0.0, 0.4]);
        let black = exposure(&args(&[("black-level", 0.1)]))([0.1, 0.55, 1.0, 1.0]); // gain = 1 / 0.9 ... white = 1
        assert!(black[0].abs() < 1e-6 && (black[1] - 0.5).abs() < 1e-6 && (black[2] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn color_balance_moves_only_the_selected_tonal_range() {
        let shadows_red = color_balance(&args(&[("cyan-red-shadows", 100.0), ("preserve-luminosity", 0.0)]));
        let dark = shadows_red([0.1, 0.1, 0.1, 1.0]); // L = 0.1:陰影遮罩 1 → +0.7
        assert!((dark[0] - 0.8).abs() < 1e-5 && dark[1] == 0.1 && dark[2] == 0.1, "{dark:?}");
        let bright = shadows_red([0.9, 0.9, 0.9, 1.0]); // 陰影遮罩 0
        assert_eq!(bright[..3], [0.9, 0.9, 0.9]);
        let clamped = color_balance(&args(&[("cyan-red-shadows", 100.0), ("preserve-luminosity", 0.0)]))([0.5, 0.5, 0.5, 1.0]);
        assert!(clamped[0] <= 1.0);
        // 保留明度:結果的 HSL L 回到原本的 0.1。
        let kept = color_balance(&args(&[("cyan-red-shadows", 100.0)]))([0.1, 0.1, 0.1, 1.0]);
        assert!((rgb_to_hsl([kept[0], kept[1], kept[2]])[2] - 0.1).abs() < 1e-4, "{kept:?}");
    }

    #[test]
    fn stretch_contrast_keeps_colors_by_default_and_skips_flat_images() {
        let px = vec![[0.2, 0.4, 0.6, 1.0], [0.4, 0.5, 0.8, 1.0]];
        let f = stretch_contrast(&args(&[]), &mut scan_of(px.clone()), 256); // 全域 0.2..0.8
        assert!((f([0.2, 0.4, 0.8, 1.0])[0]).abs() < 1e-6 && (f([0.2, 0.4, 0.8, 1.0])[2] - 1.0).abs() < 1e-6 && (f([0.2, 0.5, 0.8, 1.0])[1] - 0.5).abs() < 1e-6);
        let per = stretch_contrast(&args(&[("keep-colors", 0.0)]), &mut scan_of(px), 256); // 紅 0.2..0.4
        assert!((per([0.4, 0.0, 0.0, 1.0])[0] - 1.0).abs() < 1e-6);
        let flat = stretch_contrast(&args(&[]), &mut scan_of(vec![[0.5, 0.5, 0.5, 1.0]; 4]), 256);
        assert_eq!(flat([0.5, 0.5, 0.5, 1.0])[..3], [0.5, 0.5, 0.5], "range < 1e-3 leaves the image alone");
    }

    #[test]
    fn equalize_maps_through_the_cumulative_histogram_weighted_by_alpha() {
        // 四個像素:灰 0、1/3、2/3、1,各 25%;累積 = 0.25, 0.5, 0.75, 1.0。
        let px: Vec<[f32; 4]> = [0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0].iter().map(|v| [*v, *v, *v, 1.0]).collect();
        let f = equalize(&args(&[]), &mut scan_of(px), 256);
        assert_eq!(f([0.0, 1.0 / 3.0, 1.0, 0.5]), [0.25, 0.5, 1.0, 0.5]);
        // 透明像素(alpha 0)沒有權重。
        let g = equalize(&args(&[]), &mut scan_of(vec![[0.0, 0.0, 0.0, 0.0], [1.0, 1.0, 1.0, 1.0]]), 256);
        assert_eq!(g([1.0, 1.0, 1.0, 1.0])[0], 1.0);
        assert_eq!(g([0.0, 0.0, 0.0, 1.0])[0], 0.0);
    }

    #[test]
    fn channel_and_mono_mixer_weight_the_inputs() {
        let swap = channel_mixer(&args(&[("rr-gain", 0.0), ("rb-gain", 1.0), ("bb-gain", 0.0), ("br-gain", 1.0)]));
        assert_eq!(swap([0.1, 0.2, 0.3, 0.5]), [0.3, 0.2, 0.1, 0.5]);
        let norm = channel_mixer(&args(&[("rr-gain", 2.0), ("preserve-luminosity", 1.0)])); // 紅通道 2·r / 2
        assert!((norm([0.25, 0.0, 0.0, 1.0])[0] - 0.25).abs() < 1e-6);
        let mono = mono_mixer(&args(&[("red", 1.0), ("green", 0.0), ("blue", 0.0)]));
        assert_eq!(mono([0.6, 0.1, 0.9, 0.3]), [0.6, 0.6, 0.6, 0.3]);
        let n = mono_mixer(&args(&[("red", 2.0), ("green", 2.0), ("blue", 0.0), ("preserve-luminosity", 1.0)]));
        assert!((n([1.0, 0.0, 0.0, 1.0])[0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn extract_component_scales_inverts_and_drops_alpha() {
        let green = extract_component(&args(&[("component", 1.0)]))([0.1, 0.7, 0.2, 0.3]);
        assert_eq!(green, [0.7, 0.7, 0.7, 1.0]);
        let v_inv = extract_component(&args(&[("component", 6.0), ("invert", 1.0)]))([0.1, 0.7, 0.2, 1.0]);
        assert!((v_inv[0] - 0.3).abs() < 1e-6);
        let cb = extract_component(&args(&[("component", 11.0)]))([0.0, 0.0, 1.0, 1.0]); // Cb 最大 = 0.5 → 1.0
        assert!((cb[0] - 1.0).abs() < 1e-3, "{cb:?}");
        let alpha = extract_component(&args(&[("component", 3.0)]))([0.0, 0.0, 0.0, 0.25]);
        assert_eq!(alpha[0], 0.25);
    }

    #[test]
    fn value_invert_keeps_hue_and_saturation_ratio() {
        assert_eq!(value_invert([0.5, 0.5, 0.5, 1.0]), [0.5, 0.5, 0.5, 1.0]);
        let v = value_invert([0.8, 0.4, 0.2, 0.6]); // V 0.8 → 0.2,其他通道依比例
        assert!((v[0] - 0.2).abs() < 1e-6 && (v[1] - 0.1).abs() < 1e-6 && (v[2] - 0.05).abs() < 1e-6 && v[3] == 0.6);
        assert_eq!(value_invert([0.0, 0.0, 0.0, 1.0])[..3], [1.0, 1.0, 1.0]);
    }

    #[test]
    fn color_to_alpha_turns_the_chosen_color_transparent() {
        let f = color_to_alpha(&args(&[]));
        assert_eq!(f([1.0, 1.0, 1.0, 1.0])[3], 0.0, "white becomes transparent");
        let black = f([0.0, 0.0, 0.0, 1.0]);
        assert_eq!(black[3], 1.0, "black stays opaque");
        let grey = f([0.5, 0.5, 0.5, 1.0]); // alpha = 0.5,顏色還原成 0
        assert!((grey[3] - 0.5).abs() < 1e-5 && grey[0].abs() < 1e-5, "{grey:?}");
        let half = f([1.0, 1.0, 1.0, 0.5]);
        assert_eq!(half[3], 0.0);
    }

    #[test]
    fn threshold_alpha_is_strictly_greater() {
        let f = threshold_alpha(&args(&[]));
        assert_eq!(f([0.1, 0.2, 0.3, 0.5])[3], 0.0);
        assert_eq!(f([0.1, 0.2, 0.3, 0.51]), [0.1, 0.2, 0.3, 1.0]);
    }
}
