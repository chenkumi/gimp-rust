//! Filters 選單的鄰域運算:Gaussian Blur(`gaussian-blur.c`,X / Y 分開)、Pixelize、Median Blur、Linear Motion Blur、Unsharp Mask、Emboss、Edge、Sobel、Laplace、
//! Dilate / Erode、RGB Noise。第二批(其他 Noise、High Pass、Noise Reduction、放射模糊、Distorts、Light and Shadow)在子模組 `more.rs`。
//!
//! 移植自 GEGL(LGPL-3.0-or-later / GPL-3.0-or-later,依各檔授權)`operations/common/`、`common-gpl3+/`:
//! `pixelize.c`、`median-blur.c`、`motion-blur-linear.c`、`unsharp-mask.c`、`emboss.c`、`edge.c`、`edge-sobel.c`、
//! `edge-laplace.c`、`value-propagate.c`(Dilate / Erode 是 GIMP `filters-actions.c` 給 value-propagate 的預設值)、`noise-rgb.c`。
//! 每個運算的工作色彩空間照 GEGL 的 `prepare`(線性預乘 `RaGaBaA`、線性 `RGBA`、非線性 `R'G'B'A`、或不轉換的儲存值),
//! 邊界(abyss)照各自的設定;輸入的窗口 = 輸出分塊向外擴 `margin`,再裁到圖層範圍。
//!
//! 未對齊(寫在這裡,不默默簡化):
//! - Pixelize:沒有 Shape(norm)、Size ratio 與 Background color,等於 ratio 1(整個區塊填滿)。
//! - Median Blur:百分位數直接排序求精確值(GEGL 在 8 位元以外且沒開 high-precision 時會量化成直方圖),
//!   顏色通道以 alpha 加權、alpha 通道不加權,與 `histogram_modify_val` 相同,但權重用 alpha 本身而非量化後的整數。
//! - Unsharp Mask:沒有 Threshold(原圖的圖形是 threshold → 1 px 高斯 → 遮罩),模糊用精確的截斷高斯(GEGL 小半徑也是 FIR)。
//! - RGB Noise:GEGL 的 `gegl_random` 數列沒有移植(GIMP 預設種子是隨機的,所以沒有可重現的輸出可對照);
//!   分佈照 `noise_gauss`(比值均勻法)與 `noise_linear`。
//! - Dilate / Erode 只有 GIMP 用到的 white / black 兩種模式與其預設參數,沒有 value-propagate 的其他模式。

use crate::args::number_arg as arg;
use std::sync::Arc;

use rayon::prelude::*;

use gimp_engine::extension::{Args, ParamSpec, ParamType, PixelBuffer, ProcedureContext, ProcedureVersion, ResourceLimits, WHOLE_LAYER};
use gimp_engine::{EngineError, Point, Procedure, ProcedureInfo, Rect, Result, TileCoord, TransferFunction, Value};

use crate::colorprocs::{convert, decode_bytes, encode_tile, Space};

mod extra;
mod extra2;
mod extra3;
mod extra4;
mod extra5;
mod extra6;
mod artistic;
mod composer;
mod light;
mod mosaic;
mod noisegen;
mod optics;
mod gblur;
mod classic;
mod colorize;
mod jigsaw;
mod render2;
pub(crate) use render2::bend_extents;
mod lighting;
#[cfg(feature = "wasm")]
pub(crate) mod wasm;
mod plugins;
pub(crate) use plugins::gradient_map_pixel;

/// 灰階平面就地做高斯模糊(邊界夾住):PSD 遮罩的羽化。
pub(crate) fn blur_gray(data: &mut [u8], w: usize, h: usize, sigma: f32) {
    let mut plane: Vec<[f32; 4]> = data.iter().map(|&v| [v as f32 / 255.0; 4]).collect();
    gblur::blur(&mut plane, w, h, sigma, sigma);
    for (v, p) in data.iter_mut().zip(plane) {
        *v = (p[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    }
}
mod more;
pub(crate) mod styles;

/// 讀窗口以外(圖層以外)時怎麼取值,數值同 `GeglAbyssPolicy`(沒有 Loop)。
#[derive(Clone, Copy, PartialEq)]
enum Abyss {
    None,
    Clamp,
    Black,
    White,
    /// 迴繞(需要整層的窗口)。
    Loop,
}

impl Abyss {
    /// 含 `Loop` 的版本;呼叫端的 margin 要在 `Loop` 時取整層。
    fn from_arg_looping(v: f64) -> Self {
        if v as i64 == 2 { Abyss::Loop } else { Self::from_arg(v) }
    }

    fn from_arg(v: f64) -> Self {
        match v as i64 {
            0 => Abyss::None,
            3 => Abyss::Black,
            4 => Abyss::White,
            _ => Abyss::Clamp,
        }
    }
}

/// 一個分塊的輸入窗口:圖層座標,已轉到運算空間。
pub(crate) struct Win {
    layer: Rect,
    rect: Rect,
    px: Arc<Vec<[f32; 4]>>,
}

impl Win {
    /// 窗口內(必須在 `rect` 內)的像素。
    fn raw(&self, x: i32, y: i32) -> [f32; 4] {
        self.px[self.index(x, y)]
    }

    fn index(&self, x: i32, y: i32) -> usize {
        (y - self.rect.y) as usize * self.rect.w as usize + (x - self.rect.x) as usize
    }

    /// 任意座標;圖層以外依 `abyss`。圖層以內的座標必須落在窗口內(`margin` 要夠)。
    fn get(&self, x: i32, y: i32, abyss: Abyss) -> [f32; 4] {
        let l = self.layer;
        if x >= l.x && y >= l.y && x < l.x + l.w as i32 && y < l.y + l.h as i32 {
            return self.raw(x, y);
        }
        match abyss {
            Abyss::None => [0.0; 4],
            Abyss::Black => [0.0, 0.0, 0.0, 1.0],
            Abyss::White => [1.0; 4],
            Abyss::Loop => self.raw(l.x + x.saturating_sub(l.x).rem_euclid(l.w as i32), l.y + y.saturating_sub(l.y).rem_euclid(l.h as i32)),
            Abyss::Clamp => self.raw(x.clamp(l.x, l.x + l.w as i32 - 1), y.clamp(l.y, l.y + l.h as i32 - 1)),
        }
    }
}

/// 把窗口轉成預乘(GEGL 的 `RaGaBaA`)與還原。
fn premultiply(p: [f32; 4]) -> [f32; 4] {
    [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
}

fn unpremultiply(p: [f32; 4]) -> [f32; 4] {
    if p[3] <= 0.0 { [0.0, 0.0, 0.0, 0.0] } else { [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]] }
}

/// 整個窗口(margin = `WHOLE_LAYER` 時就是整層)預乘後做 `gegl:gaussian-blur`;結果仍是預乘的。
fn layer_blur(win: &Win, sigma: f32) -> Vec<[f32; 4]> {
    let mut plane: Vec<[f32; 4]> = win.px.iter().map(|&p| premultiply(p)).collect();
    gblur::blur(&mut plane, win.rect.w as usize, win.rect.h as usize, sigma, sigma);
    plane
}

/// 在編碼值上做的 [`layer_blur`],結果換回線性(同樣是預乘)。
fn encoded_blur(win: &Win, sigma: f32) -> Vec<[f32; 4]> {
    use crate::colorprocs::{eotf, oetf};
    let mut plane: Vec<[f32; 4]> = win.px.iter().map(|&p| premultiply([oetf(p[0]), oetf(p[1]), oetf(p[2]), p[3]])).collect();
    gblur::blur(&mut plane, win.rect.w as usize, win.rect.h as usize, sigma, sigma);
    plane.into_iter().map(unpremultiply).map(|p| premultiply([eotf(p[0]), eotf(p[1]), eotf(p[2]), p[3]])).collect()
}

/// 對輸出矩形(圖層座標)算出每個像素,列優先。
type TileFn = Box<dyn Fn(&Win, Rect) -> Vec<[f32; 4]> + Send + Sync>;

/// 逐像素的運算包成 `TileFn`。
fn pixelwise(f: impl Fn(&Win, i32, i32) -> [f32; 4] + Send + Sync + 'static) -> TileFn {
    Box::new(move |win, out| {
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                v.push(f(win, x, y));
            }
        }
        v
    })
}


/// 模糊類的運算空間。
fn blur_space(args: &Args) -> Space {
    if crate::args::perceptual(args) { Space::NonLinear } else { Space::Linear }
}

struct NbhdProc {
    info: ProcedureInfo,
    margin: fn(&Args) -> u32,
    space: fn(&Args) -> Space,
    build: fn(&Args) -> TileFn,
}

impl Procedure for NbhdProc {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn output_growth(&self, args: &Args) -> [u32; 4] {
        // 高斯核的半徑(`gauss_kernel`)。
        let reach = |sigma: f64| (sigma.max(0.0) * 4.0).ceil();
        let sides = |v: [f64; 4]| v.map(|v| v.max(0.0) as u32);
        match self.info.name.as_str() {
            // 陰影往位移方向長。
            "gimp:drop-shadow" => {
                let (x, y) = (arg(args, "x", 20.0).round(), arg(args, "y", 20.0).round());
                let r = reach(arg(args, "radius", 10.0)) + arg(args, "grow-radius", 0.0).trunc();
                sides([r - x, r - y, r + x, r + y])
            }
            // 邊緣延伸(`abyss-policy` 不是 none)時輸出範圍不變。
            "gimp:gaussian-blur-fir" if arg(args, "abyss-policy", 1.0) != 0.0 => [0; 4],
            "gimp:gaussian-blur-fir" => {
                let (x, y) = (reach(arg(args, "std-dev-x", 1.5)), reach(arg(args, "std-dev-y", 1.5)));
                sides([x, y, x, y])
            }
            _ => match (self.margin)(args) {
                m if m < WHOLE_LAYER => [m; 4],
                _ => [0; 4],
            },
        }
    }

    fn clips_by_default(&self) -> bool {
        // 樣式類本來就要畫到圖層外。
        !matches!(self.info.name.as_str(), "gimp:drop-shadow" | "gimp:bevel-emboss" | "gimp:satin" | "gimp:pattern-stroke") && (self.margin)(&Args::new()) > 0
    }

    fn draft_args(&self, args: &Args, scale: f64) -> Option<Args> {
        (self.info.name == "gimp:gaussian-blur-fir").then(|| crate::procs::scaled_args(args, scale)).flatten()
    }

    fn needs_alpha(&self) -> bool {
        self.info.name == "gimp:long-shadow"
    }

    fn required_input_region(&self, output: Rect, args: &Args) -> Rect {
        output.inflate((self.margin)(args))
    }

    fn tile_margin(&self, args: &Args) -> Option<u32> {
        Some((self.margin)(args))
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        let f = (self.build)(args);
        run_tiles(cx, &self.info, (self.space)(args), |out| self.required_input_region(out, args), f)
    }
}

/// 分塊讀入、平行運算、寫回。`region` 給出算某塊輸出需要的輸入範圍。
fn run_tiles(cx: &mut ProcedureContext<'_>, info: &ProcedureInfo, space: Space, region: impl Fn(Rect) -> Rect, f: TileFn) -> Result<Vec<Value>> {
    let layer = cx.layer.ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
    let stored = if cx.image.layer_color_space(layer)?.transfer == TransferFunction::Linear { Space::Linear } else { Space::NonLinear };
    let bounds = cx.image.layer_rect(layer)?;
    let target = cx.region.map_or(bounds, |r| r.intersect(bounds));
    let tile = cx.image.tile_size() as i32;

    let mut coords = Vec::new();
    if !target.is_empty() {
        let (x1, y1) = (target.x + target.w as i32, target.y + target.h as i32);
        for ty in target.y.div_euclid(tile)..=(y1 - 1).div_euclid(tile) {
            for tx in target.x.div_euclid(tile)..=(x1 - 1).div_euclid(tile) {
                coords.push(TileCoord { tx, ty });
            }
        }
    }
    // 先把每個分塊的輸入窗口讀好(讀到的永遠是原始像素),再平行運算,最後逐塊寫回。
    let mut jobs: Vec<(Rect, Win, gimp_engine::PixelFormat)> = Vec::with_capacity(coords.len());
    let mut whole: Option<(Rect, Arc<Vec<[f32; 4]>>, gimp_engine::PixelFormat)> = None;
    for c in &coords {
        if (cx.is_cancelled)() {
            return Err(EngineError::Cancelled);
        }
        let out = Rect::new(c.tx * tile, c.ty * tile, tile as u32, tile as u32).intersect(target);
        if out.is_empty() {
            continue;
        }
        let input_rect = region(out).intersect(bounds);
        // 窗口是整個圖層的運算(扭曲、放射模糊)讓所有分塊共用同一份,不然記憶體是 分塊數 × 圖層大小。
        let (px, format) = match &whole {
            Some((rect, px, format)) if input_rect == *rect => (px.clone(), *format),
            _ => {
                let buf = cx.image.read_region(layer, input_rect)?;
                let px: Arc<Vec<[f32; 4]>> = Arc::new(crate::composite::pool().install(|| {
                    buf.data
                        .par_chunks(match buf.format {
                            gimp_engine::PixelFormat::RGBA_F32 => 16 * 4096,
                            gimp_engine::PixelFormat::RGBA16 => 8 * 4096,
                            _ => 4 * 4096,
                        })
                        .flat_map_iter(|part| {
                            decode_bytes(buf.format, part).into_iter().map(|p| {
                                let rgb = convert([p[0], p[1], p[2]], stored, space);
                                [rgb[0], rgb[1], rgb[2], p[3]]
                            })
                        })
                        .collect()
                }));
                whole = Some((input_rect, px.clone(), buf.format));
                (px, buf.format)
            }
        };
        jobs.push((out, Win { layer: bounds, rect: input_rect, px }, format));
    }
    let total = jobs.len().max(1);
    let done = std::sync::atomic::AtomicUsize::new(0);
    let (cancelled, progress, label) = (cx.is_cancelled, cx.progress, info.label.clone());
    let f = &f;
    // 逐分塊動態分配:各分塊的成本差很多(扭曲、放射模糊),固定切段會讓先做完的執行緒閒著。
    let results: Vec<Option<(Rect, Vec<[f32; 4]>)>> = crate::composite::pool().install(|| {
        jobs.par_iter()
            .with_max_len(1)
            .map(|(out, win, _)| {
                if cancelled() {
                    return None;
                }
                let px = f(win, *out);
                let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                progress(n as f32 / total as f32, &label);
                Some((*out, px))
            })
            .collect()
    });
    if results.iter().any(Option::is_none) {
        return Err(EngineError::Cancelled);
    }
    let results: Vec<(Rect, Vec<[f32; 4]>)> = results.into_iter().flatten().collect();
    let formats: Vec<gimp_engine::PixelFormat> = jobs.iter().map(|j| j.2).collect();
    let done: Vec<(Rect, PixelBuffer)> = crate::composite::pool().install(|| {
        results
            .into_par_iter()
            .zip(formats.par_iter())
            .map(|((out, mut px), format)| {
                for p in &mut px {
                    let rgb = convert([p[0], p[1], p[2]], space, stored);
                    *p = [rgb[0], rgb[1], rgb[2], p[3]];
                }
                (out, PixelBuffer { size: gimp_engine::Size { w: out.w, h: out.h }, format: *format, data: encode_tile(*format, &px) })
            })
            .collect()
    });
    for (out, buf) in &done {
        cx.image.write_region(layer, Point { x: out.x, y: out.y }, buf)?;
    }
    Ok(vec![])
}

fn float_param(name: &str, label: &str, default: f64, range: (f64, f64)) -> ParamSpec {
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Float, default: Some(Value::Float(default)), range: Some(range) }
}

fn int_param(name: &str, label: &str, default: i64, range: (f64, f64)) -> ParamSpec {
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Int, default: Some(Value::Int(default)), range: Some(range) }
}

/// 預設透明的顏色參數。
fn clear_color_param(name: &str, label: &str) -> ParamSpec {
    let clear = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Color, default: Some(Value::Color(clear)), range: None }
}

/// 產生器的自訂寬高;0 = 圖層大小(GEGL 由呼叫端給 `width` / `height`)。
fn size_params() -> [ParamSpec; 2] {
    [int_param("width", "Width", 0, (0.0, 65535.0)), int_param("height", "Height", 0, (0.0, 65535.0))]
}

/// (寬, 高):參數大於 0 用參數,否則用 `layer`。
fn custom_size(args: &Args, layer: (u32, u32)) -> (u32, u32) {
    let pick = |name: &str, default: u32| match arg(args, name, 0.0) as u32 {
        0 => default,
        v => v,
    };
    (pick("width", layer.0), pick("height", layer.1))
}

/// 顏色參數轉線性(沒給 = 透明)。
fn linear_color(args: &Args, name: &str) -> [f32; 4] {
    match args.get(name) {
        Some(Value::Color(c)) => [crate::colorprocs::eotf(c.r), crate::colorprocs::eotf(c.g), crate::colorprocs::eotf(c.b), c.a],
        _ => [0.0; 4],
    }
}

fn bool_param(name: &str, label: &str, default: bool) -> ParamSpec {
    ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Bool, default: Some(Value::Bool(default)), range: None }
}

fn info(name: &str, menu: &[&str], params: Vec<ParamSpec>) -> ProcedureInfo {
    let mut path = vec!["Filters".to_string()];
    path.extend(menu.iter().map(|s| s.to_string()));
    ProcedureInfo {
        name: name.into(),
        version: ProcedureVersion { major: 1, minor: 0 },
        label: menu.last().copied().unwrap_or(name).into(),
        menu_path: path,
        params,
        needs_layer: true,
        effect_capable: true,
        limits: ResourceLimits::default(),
    }
}

pub fn register(r: &mut gimp_engine::ProcedureRegistry) {
    plugins::register(r);
    classic::register(r);
    colorize::register(r);
    jigsaw::register(r);
    render2::register(r);
    let abyss = || int_param("border-behavior", "Border behavior", 1, (0.0, 4.0));
    let procs: Vec<NbhdProc> = vec![
        NbhdProc {
            info: info(
                "gimp:pixelize",
                &["Blur", "Pixelize"],
                vec![
                    int_param("size-x", "Block width", 16, (1.0, 2048.0)),
                    int_param("size-y", "Block height", 16, (1.0, 2048.0)),
                    int_param("offset-x", "Offset X", 0, (-2048.0, 2048.0)),
                    int_param("offset-y", "Offset Y", 0, (-2048.0, 2048.0)),
                    int_param("norm", "Shape", 2, (0.0, 2.0)),
                    float_param("ratio-x", "Size ratio X", 1.0, (0.0, 1.0)),
                    float_param("ratio-y", "Size ratio Y", 1.0, (0.0, 1.0)),
                    ParamSpec { name: "bg-color".into(), label: "Background color".into(), ty: ParamType::Color, default: Some(Value::Color(gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 })), range: None },
                ],
            ),
            margin: |a| arg(a, "size-x", 16.0).max(arg(a, "size-y", 16.0)).max(1.0) as u32,
            space: |_| Space::Linear,
            build: pixelize,
        },
        NbhdProc {
            info: info(
                "gimp:median-blur",
                &["Blur", "Median Blur"],
                vec![
                    int_param("neighborhood", "Neighborhood", 1, (0.0, 2.0)),
                    int_param("radius", "Radius", 3, (-400.0, 400.0)),
                    float_param("percentile", "Percentile", 50.0, (0.0, 100.0)),
                    float_param("alpha-percentile", "Alpha percentile", 50.0, (0.0, 100.0)),
                    int_param("abyss-policy", "Abyss policy", 1, (0.0, 1.0)),
                    bool_param("high-precision", "High precision", false),
                ],
            ),
            margin: |a| arg(a, "radius", 3.0).abs() as u32,
            space: |_| Space::Stored,
            build: median_blur,
        },
        NbhdProc {
            info: info(
                "gimp:motion-blur-linear",
                &["Blur", "Linear Motion Blur"],
                vec![float_param("length", "Length", 10.0, (0.0, 1000.0)), float_param("angle", "Angle", 0.0, (-180.0, 180.0)), bool_param("perceptual", "Blur in perceptual space", false)],
            ),
            margin: |a| {
                let theta = arg(a, "angle", 0.0).to_radians();
                let length = arg(a, "length", 10.0);
                ((0.5 * (length * theta.cos()).abs()).ceil().max((0.5 * (length * theta.sin()).abs()).ceil())) as u32 + 1
            },
            space: blur_space,
            build: motion_blur_linear,
        },
        NbhdProc {
            info: info("gimp:gaussian-blur-fir", &["Blur", "Gaussian Blur"], vec![
                float_param("std-dev-x", "Size X", 1.5, (0.0, 200.0)),
                float_param("std-dev-y", "Size Y", 1.5, (0.0, 200.0)),
                int_param("filter", "Filter", 0, (0.0, 2.0)),
                int_param("abyss-policy", "Abyss policy", 1, (0.0, 3.0)),
                bool_param("perceptual", "Blur in perceptual space", false),
            ]),
            margin: |_| WHOLE_LAYER,
            space: blur_space,
            build: gaussian_blur,
        },
        NbhdProc {
            info: info("gimp:unsharp-mask", &["Enhance", "Unsharp Mask"], vec![float_param("std-dev", "Radius", 3.0, (0.0, 1500.0)), float_param("scale", "Amount", 0.5, (0.0, 300.0)), float_param("threshold", "Threshold", 0.0, (0.0, 1.0)), bool_param("perceptual", "Blur in perceptual space", false)]),
            margin: |_| WHOLE_LAYER,
            space: blur_space,
            build: unsharp_mask,
        },
        NbhdProc {
            info: info(
                "gimp:emboss",
                &["Distorts", "Emboss"],
                vec![
                    int_param("type", "Emboss type", 0, (0.0, 1.0)),
                    float_param("azimuth", "Azimuth", 30.0, (0.0, 360.0)),
                    float_param("elevation", "Elevation", 45.0, (0.0, 180.0)),
                    int_param("depth", "Depth", 20, (1.0, 100.0)),
                ],
            ),
            margin: |_| 1,
            space: |_| Space::Linear,
            build: emboss,
        },
        NbhdProc {
            info: info("gimp:edge", &["Edge-Detect", "Edge"], vec![int_param("algorithm", "Algorithm", 0, (0.0, 5.0)), float_param("amount", "Amount", 2.0, (1.0, 10.0)), abyss()]),
            margin: |a| if arg(a, "border-behavior", 1.0) as i64 == 2 { WHOLE_LAYER } else { 1 },
            space: |_| Space::NonLinear,
            build: edge,
        },
        NbhdProc {
            info: info(
                "gimp:edge-sobel",
                &["Edge-Detect", "Sobel"],
                vec![bool_param("horizontal", "Horizontal", true), bool_param("vertical", "Vertical", true), bool_param("keep-sign", "Keep sign", true)],
            ),
            margin: |_| 1,
            space: |_| Space::Linear,
            build: edge_sobel,
        },
        NbhdProc {
            info: info("gimp:edge-laplace", &["Edge-Detect", "Laplace"], vec![]),
            margin: |_| 2,
            space: |_| Space::NonLinear,
            build: |_| edge_laplace(),
        },
        NbhdProc {
            info: {
                let mut i = info(
                    "gimp:shadows-highlights",
                    &["Shadows-Highlights"],
                    vec![
                        float_param("shadows", "Shadows", 0.0, (-100.0, 100.0)),
                        float_param("highlights", "Highlights", 0.0, (-100.0, 100.0)),
                        float_param("whitepoint", "White point adjustment", 0.0, (-10.0, 10.0)),
                        float_param("radius", "Radius", 100.0, (0.1, 1500.0)),
                        float_param("compress", "Compress", 50.0, (0.0, 100.0)),
                        float_param("shadows-ccorrect", "Shadows color adjustment", 100.0, (0.0, 100.0)),
                        float_param("highlights-ccorrect", "Highlights color adjustment", 50.0, (0.0, 100.0)),
                    ],
                );
                i.menu_path = vec!["Colors".into(), "Shadows-Highlights".into()];
                i
            },
            margin: |_| WHOLE_LAYER,
            space: |_| Space::Linear,
            build: shadows_highlights,
        },
        NbhdProc { info: info("gimp:dilate", &["Generic", "Dilate"], vec![]), margin: |_| 1, space: |_| Space::NonLinear, build: |_| propagate(true) },
        NbhdProc { info: info("gimp:erode", &["Generic", "Erode"], vec![]), margin: |_| 1, space: |_| Space::NonLinear, build: |_| propagate(false) },
        NbhdProc {
            info: info(
                "gimp:noise-rgb",
                &["Noise", "RGB Noise"],
                vec![
                    bool_param("correlated", "Correlated noise", false),
                    bool_param("independent", "Independent RGB", true),
                    bool_param("linear", "Linear RGB", true),
                    bool_param("gaussian", "Gaussian distribution", true),
                    float_param("red", "Red", 0.2, (0.0, 1.0)),
                    float_param("green", "Green", 0.2, (0.0, 1.0)),
                    float_param("blue", "Blue", 0.2, (0.0, 1.0)),
                    float_param("alpha", "Alpha", 0.0, (0.0, 1.0)),
                    int_param("seed", "Random seed", 0, (0.0, 4_294_967_295.0)),
                ],
            ),
            margin: |_| 0,
            space: |a| if arg(a, "linear", 1.0) != 0.0 { Space::Linear } else { Space::NonLinear },
            build: noise_rgb,
        },
    ];
    for p in procs.into_iter().chain(more::procs()).chain(extra::procs()).chain(extra2::procs()).chain(extra3::procs()).chain(extra4::procs()).chain(extra5::procs()).chain(extra6::procs()).chain(light::procs()).chain(optics::procs()).chain(artistic::procs()).chain(noisegen::procs()).chain(mosaic::procs()).chain(styles::procedures()) {
        r.register(Arc::new(p)).expect("unique");
    }
    for p in composer::procs() {
        r.register(p).expect("unique");
    }
}

/// `pixelize.c`:每個區塊(格線落在 `offset` 的整數倍,圖層座標從圖層左上角算)取預乘平均;區塊在圖層邊緣被裁切。
fn pixelize(args: &Args) -> TileFn {
    let size = [arg(args, "size-x", 16.0).max(1.0) as i32, arg(args, "size-y", 16.0).max(1.0) as i32];
    let offset = [arg(args, "offset-x", 0.0) as i32, arg(args, "offset-y", 0.0) as i32];
    // `GeglPixelizeNorm`:0 菱形、1 圓、2 方形;方塊裡只有形狀內的像素塗平均色,其餘是背景色。
    let norm = arg(args, "norm", 2.0) as u32;
    let ratio = [arg(args, "ratio-x", 1.0) as f32, arg(args, "ratio-y", 1.0) as f32];
    let background = match args.get("bg-color") {
        Some(Value::Color(c)) => {
            let rgb = convert([c.r, c.g, c.b], Space::NonLinear, Space::Linear);
            [rgb[0], rgb[1], rgb[2], c.a]
        }
        _ => [1.0; 4],
    };
    let shape = [(size[0] as f32 * ratio[0]).ceil() as i32, (size[1] as f32 * ratio[1]).ceil() as i32];
    let shift = [((size[0] as f32 - ratio[0] * size[0] as f32) / 2.0).floor() as i32, ((size[1] as f32 - ratio[1] * size[1] as f32) / 2.0).floor() as i32];
    let inside = move |dx: i32, dy: i32| {
        let (cx, cy) = (shift[0] as f32 + shape[0] as f32 / 2.0, shift[1] as f32 + shape[1] as f32 / 2.0);
        match norm {
            0 => (cx - dx as f32).abs() * shape[1] as f32 + (cy - dy as f32).abs() * (shape[0] as f32) < (shape[0] * shape[1]) as f32,
            1 => ((dx as f32 - cx) / shape[0] as f32).powi(2) + ((dy as f32 - cy) / shape[1] as f32).powi(2) <= 1.0,
            _ => dx >= shift[0] && dy >= shift[1] && dx < shift[0] + shape[0] && dy < shift[1] + shape[1],
        }
    };
    Box::new(move |win, out| {
        let l = win.layer;
        // 區塊起點在圖層本地座標:k·size + offset(同 `block_index(pos) * size − align_offset`)。
        let cell = |v: i32, axis: usize| (v - offset[axis]).div_euclid(size[axis]);
        let (cx0, cx1) = (cell(out.x - l.x, 0), cell(out.x + out.w as i32 - 1 - l.x, 0));
        let (cy0, cy1) = (cell(out.y - l.y, 1), cell(out.y + out.h as i32 - 1 - l.y, 1));
        let mut means = std::collections::HashMap::new();
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                let x0 = (cx * size[0] + offset[0] + l.x).max(l.x);
                let y0 = (cy * size[1] + offset[1] + l.y).max(l.y);
                let x1 = ((cx + 1) * size[0] + offset[0] + l.x).min(l.x + l.w as i32);
                let y1 = ((cy + 1) * size[1] + offset[1] + l.y).min(l.y + l.h as i32);
                let mut sum = [0.0f64; 4];
                for y in y0..y1 {
                    for x in x0..x1 {
                        let p = premultiply(win.raw(x, y));
                        for c in 0..4 {
                            sum[c] += p[c] as f64;
                        }
                    }
                }
                let n = ((x1 - x0) * (y1 - y0)).max(1) as f64;
                means.insert((cx, cy), unpremultiply(sum.map(|v| (v / n) as f32)));
            }
        }
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                let (cx, cy) = (cell(x - l.x, 0), cell(y - l.y, 1));
                let at = (x - l.x - (cx * size[0] + offset[0]), y - l.y - (cy * size[1] + offset[1]));
                v.push(if inside(at.0, at.1) { means[&(cx, cy)] } else { background });
            }
        }
        v
    })
}

/// `median-blur.c`:鄰域形狀的輪廓同 `neighborhood_outline`(方 = r、圓 = ⌊√((r+½)² − i²)⌋、菱 = r − i);
/// 第 k 小的值,k = max(⌈權重和 · 百分位⌉, 1);負半徑 = 百分位取補數。
fn median_blur(args: &Args) -> TileFn {
    let radius = arg(args, "radius", 3.0) as i32;
    let (mut p, mut ap) = (arg(args, "percentile", 50.0) / 100.0, arg(args, "alpha-percentile", 50.0) / 100.0);
    if radius < 0 {
        p = 1.0 - p;
        ap = 1.0 - ap;
    }
    let r = radius.abs();
    let shape = arg(args, "neighborhood", 1.0) as i64;
    let abyss = if arg(args, "abyss-policy", 1.0) as i64 == 0 { Abyss::None } else { Abyss::Clamp };
    let precise = arg(args, "high-precision", 0.0) != 0.0;
    let outline: Vec<i32> = (0..=r)
        .map(|i| match shape {
            0 => r,
            2 => r - i,
            _ => (((r as f64 + 0.5) * (r as f64 + 0.5) - (i * i) as f64).sqrt()) as i32,
        })
        .collect();
    pixelwise(move |win, x, y| {
        if r == 0 {
            return win.get(x, y, abyss);
        }
        // 緩衝區每個執行緒重複使用:每像素配置記憶體比排序本身還貴。
        thread_local! {
            static SCRATCH: std::cell::RefCell<(Vec<[u32; 4]>, Vec<(u32, u32)>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
        }
        // `high-precision` 關閉(預設):每個分量量化成 1024 階,顏色以 alpha 的階數加權(`convert_values_to_bins`)。
        // `high-precision`:不量化,直接以浮點值的位元排序(值非負,位元大小順序與數值相同),alpha 權重用細階。
        const TOP: f32 = 1023.0;
        const FINE: f32 = 65535.0;
        let bin = |v: f32| if precise { v.max(0.0).to_bits() } else { (v.clamp(0.0, 1.0) * TOP + 0.5) as u32 };
        let weight = |a: u32| if precise { (f32::from_bits(a).min(1.0) * FINE + 0.5) as u32 } else { a };
        SCRATCH.with_borrow_mut(|(items, v)| {
        items.clear();
        for dy in -r..=r {
            let w = outline[dy.unsigned_abs() as usize];
            for dx in -w..=w {
                items.push(win.get(x + dx, y + dy, abyss).map(bin));
            }
        }
        let mut pick = |c: usize, weighted: bool| -> f32 {
            v.clear();
            v.extend(items.iter().map(|px| (px[c], if weighted { weight(px[3]) } else { 1 })));
            let total: u64 = v.iter().map(|e| e.1 as u64).sum();
            if total == 0 {
                return 0.0;
            }
            v.sort_unstable_by_key(|e| e.0);
            // `histogram_get_median`。
            let need = ((total as f64 * if weighted { p } else { ap }).ceil() as u64).max(1);
            let mut acc = 0;
            for &(value, w) in v.iter() {
                acc += w as u64;
                if acc >= need {
                    return if precise { f32::from_bits(value) } else { value as f32 / TOP };
                }
            }
            v.last().map_or(0.0, |e| e.0 as f32 / TOP)
        };
        [pick(0, true), pick(1, true), pick(2, true), pick(3, false)]
        })
    })
}

/// `motion-blur-linear.c`:沿線段取 ⌈length⌉+1 個雙線性取樣的平均,預乘線性值;圖層以外是透明(ABYSS_NONE)。
fn motion_blur_linear(args: &Args) -> TileFn {
    let length = arg(args, "length", 10.0);
    let mut theta = arg(args, "angle", 0.0).to_radians();
    while theta < 0.0 {
        theta += std::f64::consts::TAU;
    }
    let (ox, oy) = (length * theta.cos(), length * theta.sin());
    let steps = length.ceil() as i32 + 1;
    let inv = 1.0 / steps as f32;
    pixelwise(move |win, px, py| {
        let mut sum = [0.0f32; 4];
        for step in 0..steps {
            let t = if steps == 1 { 0.0 } else { step as f64 / (steps - 1) as f64 - 0.5 };
            let (xx, yy) = (px as f64 + t * ox, py as f64 + t * oy);
            let (ix, iy) = (xx.floor() as i32, yy.floor() as i32);
            let (dx, dy) = ((xx - xx.floor()) as f32, (yy - yy.floor()) as f32);
            let at = |x, y| premultiply(win.get(x, y, Abyss::None));
            let (p0, p1, p2, p3) = (at(ix, iy), at(ix + 1, iy), at(ix, iy + 1), at(ix + 1, iy + 1));
            for c in 0..4 {
                let m0 = dy * (p2[c] - p0[c]) + p0[c];
                let m1 = dy * (p3[c] - p1[c]) + p1[c];
                sum[c] += dx * (m1 - m0) + m0;
            }
        }
        unpremultiply(sum.map(|v| v * inv))
    })
}

/// `gaussian-blur.c`(`gegl:gaussian-blur`,filter = auto):見 `gblur.rs`。IIR 是整列遞迴,所以整層算一次、各分塊共用。
/// 未對齊:沒有 abyss-policy 與 filter 選項;標準差上限 200(GIMP 是 1500)。
fn gaussian_blur(args: &Args) -> TileFn {
    let (sx, sy) = (arg(args, "std-dev-x", 1.5).max(0.0) as f32, arg(args, "std-dev-y", 1.5).max(0.0) as f32);
    // GEGL 的 `clip-extent` 沒有做:結果一律裁在圖層範圍內(我們的濾鏡不改圖層大小)。
    // `GeglGaussianBlurFilter`(0 auto、1 FIR、2 IIR)與 `GeglGaussianBlurPolicy`(0 none、1 clamp、2 black、3 white)。
    let filter = arg(args, "filter", 0.0) as u32;
    let abyss = arg(args, "abyss-policy", 1.0) as u32;
    let whole = std::sync::OnceLock::new();
    Box::new(move |win, out| {
        let blurred: &Vec<[f32; 4]> = whole.get_or_init(|| {
            let (w, h) = (win.rect.w as usize, win.rect.h as usize);
            let plane: Vec<[f32; 4]> = win.px.iter().map(|&p| premultiply(p)).collect();
            // 黑 / 白邊界:四周墊上該顏色,模糊後裁回來(墊到超過核心的範圍)。
            let fill = match abyss { 2 => Some([0.0, 0.0, 0.0, 1.0]), 3 => Some([1.0; 4]), _ => None };
            let pad = if fill.is_some() { (4.0 * sx.max(sy)).ceil() as usize + 1 } else { 0 };
            let (pw, ph) = (w + 2 * pad, h + 2 * pad);
            let mut wide = vec![fill.unwrap_or_default(); pw * ph];
            for y in 0..h {
                wide[(y + pad) * pw + pad..][..w].copy_from_slice(&plane[y * w..][..w]);
            }
            gblur::blur_with(&mut wide, pw, ph, sx, sy, abyss == 0, filter);
            (0..h).flat_map(|y| wide[(y + pad) * pw + pad..][..w].to_vec()).collect()
        });
        let w = win.rect.w as usize;
        (out.y..out.y + out.h as i32)
            .flat_map(|y| {
                let start = (y - win.rect.y) as usize * w + (out.x - win.rect.x) as usize;
                blurred[start..start + out.w as usize].iter().map(|&p| unpremultiply(p))
            })
            .collect()
    })
}

/// `unsharp-mask.c`:`in + (in − blur) · scale`(線性 RGB,alpha 取原圖),blur 是預乘高斯(clamp 邊界)再還原。
fn unsharp_mask(args: &Args) -> TileFn {
    let encoded = crate::args::perceptual(args);
    let sigma = arg(args, "std-dev", 3.0).max(0.0) as f32;
    let scale = arg(args, "scale", 0.5) as f32;
    let threshold = arg(args, "threshold", 0.0) as f32;
    let whole = std::sync::OnceLock::new();
    let masked = std::sync::OnceLock::new();
    Box::new(move |win, out| {
        let blurred: &Vec<[f32; 4]> = whole.get_or_init(|| layer_blur(win, sigma));
        if threshold <= 0.0001 {
            return unsharp_combine(win, out, scale, |x, y| Some(unpremultiply(blurred[win.index(x, y)])));
        }
        // `unsharp-mask.c` 的 threshold 分支:差值的絕對值 × 2 過門檻(`gegl:threshold` 看的是 `Y'`:亮度經 sRGB 曲線編碼),再做 σ = 1 的模糊當遮罩。
        let mask: &Vec<[f32; 4]> = masked.get_or_init(|| {
            let mut plane: Vec<[f32; 4]> = win
                .px
                .iter()
                .zip(blurred)
                .map(|(&p, &b)| {
                    let b = unpremultiply(b);
                    let d: [f32; 3] = std::array::from_fn(|c| (p[c] - b[c]).abs() * 2.0);
                    let luma = 0.222_488_4 * d[0] + 0.716_903_7 * d[1] + 0.060_607_91 * d[2];
                    // 在編碼值上算時差值已經是編碼過的。
                    let luma = if encoded { luma } else { crate::fcomp::encode(luma) };
                    let v = if luma >= threshold { 1.0 } else { 0.0 };
                    [v, v, v, 1.0]
                })
                .collect();
            gblur::blur(&mut plane, win.rect.w as usize, win.rect.h as usize, 1.0, 1.0);
            plane
        });
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                let (p, i) = (win.raw(x, y), win.index(x, y));
                let b = unpremultiply(blurred[i]);
                let k = mask[i][0] * scale;
                v.push([p[0] + (p[0] - b[0]) * k, p[1] + (p[1] - b[1]) * k, p[2] + (p[2] - b[2]) * k, p[3]]);
            }
        }
        v
    })
}

fn unsharp_combine(win: &Win, out: Rect, scale: f32, blur: impl Fn(i32, i32) -> Option<[f32; 4]>) -> Vec<[f32; 4]> {
    let mut v = Vec::with_capacity((out.w * out.h) as usize);
    for y in out.y..out.y + out.h as i32 {
        for x in out.x..out.x + out.w as i32 {
            let p = win.raw(x, y);
            let b = blur(x, y).unwrap_or(p);
            v.push([p[0] + (p[0] - b[0]) * scale, p[1] + (p[1] - b[1]) * scale, p[2] + (p[2] - b[2]) * scale, p[3]]);
        }
    }
    v
}

/// `emboss.c`:3×3 以 alpha 加權的亮度(Emboss:Y;Bumpmap:RGB 三個通道加總)求法線,與光源方向做內積;
/// 圖層以外視為透明(權重 0)。Emboss 輸出灰階(線性),Bumpmap 把原色乘上陰影。
fn emboss(args: &Args) -> TileFn {
    let bump = arg(args, "type", 0.0) as i64 == 1;
    let (az, el) = (arg(args, "azimuth", 30.0).to_radians(), arg(args, "elevation", 45.0).to_radians());
    let depth = arg(args, "depth", 20.0).max(1.0);
    let (lx, ly, lz) = (az.cos() * el.cos(), az.sin() * el.cos(), el.sin());
    let nz = 1.0 / depth;
    let (nz2, nzlz) = (nz * nz, nz * lz);
    pixelwise(move |win, x, y| {
        let value = |p: [f32; 4]| -> f64 {
            let sum = if bump { p[0] + p[1] + p[2] } else { 0.222_488_4 * p[0] + 0.716_903_7 * p[1] + 0.060_607_91 * p[2] };
            (p[3] * sum) as f64
        };
        let mut m = [[0.0f64; 3]; 3];
        for (i, row) in m.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = value(win.get(x + j as i32 - 1, y + i as i32 - 1, Abyss::None));
            }
        }
        let nx = m[0][0] + m[1][0] + m[2][0] - m[0][2] - m[1][2] - m[2][2];
        let ny = m[2][0] + m[2][1] + m[2][2] - m[0][0] - m[0][1] - m[0][2];
        let ndotl = nx * lx + ny * ly + nzlz;
        let shade = if nx == 0.0 && ny == 0.0 {
            lz
        } else if ndotl < 0.0 {
            0.0
        } else {
            ndotl / (nx * nx + ny * ny + nz2).sqrt()
        } as f32;
        let p = win.raw(x, y);
        if bump {
            [p[0] * shade, p[1] * shade, p[2] * shade, p[3]]
        } else {
            [shade, shade, shade, p[3]]
        }
    })
}

/// `edge.c`:六種 3×3 算子(輸入 R'G'B'(A),逐通道),alpha 不動。
fn edge(args: &Args) -> TileFn {
    let algorithm = arg(args, "algorithm", 0.0) as i64;
    let amount = arg(args, "amount", 2.0);
    let abyss = Abyss::from_arg_looping(arg(args, "border-behavior", 1.0));
    let gradient = move |w: &[f32; 9], v: [i32; 9], h: [i32; 9]| -> f32 {
        let (mut vg, mut hg) = (0.0f32, 0.0f32);
        for i in 0..9 {
            vg += v[i] as f32 * w[i];
            hg += h[i] as f32 * w[i];
        }
        ((vg * vg) as f64 * amount + (hg * hg) as f64 * amount).sqrt() as f32
    };
    pixelwise(move |win, x, y| {
        let center = win.get(x, y, abyss);
        let mut out = center;
        for c in 0..3 {
            let mut w = [0.0f32; 9];
            for (k, v) in w.iter_mut().enumerate() {
                *v = win.get(x + (k % 3) as i32 - 1, y + (k / 3) as i32 - 1, abyss)[c];
            }
            out[c] = match algorithm {
                1 => {
                    let m = [
                        w[0] + w[1] + w[2] + w[3] - 2.0 * w[4] + w[5] - w[6] - w[7] - w[8],
                        w[0] + w[1] + w[2] + w[3] - 2.0 * w[4] - w[5] + w[6] - w[7] - w[8],
                        w[0] + w[1] - w[2] + w[3] - 2.0 * w[4] - w[5] + w[6] + w[7] - w[8],
                        w[0] - w[1] - w[2] + w[3] - 2.0 * w[4] - w[5] + w[6] + w[7] + w[8],
                        -w[0] - w[1] - w[2] + w[3] - 2.0 * w[4] + w[5] + w[6] + w[7] + w[8],
                        -w[0] - w[1] + w[2] - w[3] - 2.0 * w[4] + w[5] + w[6] + w[7] + w[8],
                        -w[0] + w[1] + w[2] - w[3] - 2.0 * w[4] + w[5] - w[6] + w[7] + w[8],
                        w[0] + w[1] + w[2] - w[3] - 2.0 * w[4] + w[5] - w[6] - w[7] + w[8],
                    ];
                    (amount as f32) * m.iter().cloned().fold(0.0f32, f32::max)
                }
                2 => gradient(&w, [0, 0, 0, 0, 4, -4, 0, 0, 0], [0, 0, 0, 0, -4, 0, 0, 4, 0]),
                3 => gradient(&w, [0, 0, 0, 0, 4, 0, 0, 0, -4], [0, 0, 0, 0, 0, 4, 0, -4, 0]),
                4 => gradient(&w, [0, 0, 0, 0, 2, -2, 0, 2, -2], [0, 0, 0, 0, -2, -2, 0, 2, 2]),
                5 => (w[0] + w[1] + w[2] + w[3] - 8.0 * w[4] + w[5] + w[6] + w[7] + w[8]) * amount as f32,
                _ => gradient(&w, [-1, 0, 1, -2, 0, 2, -1, 0, 1], [-1, -2, -1, 0, 0, 0, 1, 2, 1]),
            };
        }
        out
    })
}

/// `edge-sobel.c`(線性 RGBA,圖層邊緣 clamp):水平 / 垂直 / 兩者的大小;`keep-sign` 在單向時 0.5 為零。
fn edge_sobel(args: &Args) -> TileFn {
    let (horizontal, vertical) = (arg(args, "horizontal", 1.0) != 0.0, arg(args, "vertical", 1.0) != 0.0);
    let keep_sign = arg(args, "keep-sign", 1.0) != 0.0;
    pixelwise(move |win, x, y| {
        let at = |dx: i32, dy: i32| win.get(x + dx, y + dy, Abyss::Clamp);
        let (tl, t, tr, l, r, bl, b, br) = (at(-1, -1), at(0, -1), at(1, -1), at(-1, 0), at(1, 0), at(-1, 1), at(0, 1), at(1, 1));
        let mut out = [0.0, 0.0, 0.0, win.raw(x, y)[3]];
        for c in 0..3 {
            let hg = if horizontal { -tl[c] + tr[c] - 2.0 * l[c] + 2.0 * r[c] - bl[c] + br[c] } else { 0.0 };
            let vg = if vertical { tl[c] + 2.0 * t[c] + tr[c] - bl[c] - 2.0 * b[c] - br[c] } else { 0.0 };
            out[c] = if horizontal && vertical {
                (hg * hg + vg * vg).sqrt() / 5.656_854
            } else if keep_sign {
                0.5 + (hg + vg) / 8.0
            } else {
                (hg + vg).abs() / 4.0
            };
        }
        out
    })
}

/// `edge-laplace.c`(R'G'B'A,clamp):先算每個像素的「梯度」(四鄰域的極差的一半,拉普拉斯為負時變號),
/// 再只保留為正且八鄰域中有負值的像素,形成一像素寬的邊。
fn edge_laplace() -> TileFn {
    const EPSILON: f32 = 1e-5;
    let gradient = |win: &Win, x: i32, y: i32| -> [f32; 3] {
        let at = |dx: i32, dy: i32| win.get(x + dx, y + dy, Abyss::Clamp);
        let s = at(0, 0);
        let (s1, s2, s3, s4) = (at(0, -1), at(0, 1), at(-1, 0), at(1, 0));
        let around = [at(-1, -1), s1, at(1, -1), s3, s4, at(-1, 1), s2, at(1, 1)];
        std::array::from_fn(|c| {
            let vals = [s1[c], s2[c], s3[c], s4[c], s[c]];
            let (min, max) = vals.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
            let g = 0.5 * (max - s[c]).max(s[c] - min);
            let sum: f32 = around.iter().map(|p| p[c]).sum::<f32>() - 8.0 * s[c];
            if sum < EPSILON { -g } else { g }
        })
    };
    pixelwise(move |win, x, y| {
        let center = gradient(win, x, y);
        let neighbors: Vec<[f32; 3]> = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy))).filter(|&d| d != (0, 0)).map(|(dx, dy)| gradient(win, x + dx, y + dy)).collect();
        let mut out = [0.0, 0.0, 0.0, win.raw(x, y)[3]];
        for c in 0..3 {
            out[c] = if center[c] > 0.0 && neighbors.iter().any(|n| n[c] < 0.0) { center[c] } else { 0.0 };
        }
        out
    })
}

/// `value-propagate.c`(R'G'B'A,clamp,八方向、只傳顏色、rate 1、門檻 0..1):
/// 每個像素換成八鄰域中 R²+G²+B² 嚴格較大(Dilate)/ 較小(Erode)者中最極端的顏色;alpha 不動。
fn propagate(white: bool) -> TileFn {
    pixelwise(move |win, x, y| {
        let p = win.raw(x, y);
        let sq = |q: [f32; 4]| q[0] * q[0] + q[1] * q[1] + q[2] * q[2];
        let (mut best, mut best_sq) = (p, sq(p));
        for dy in -1..=1 {
            for dx in -1..=1 {
                if (dx, dy) == (0, 0) {
                    continue;
                }
                let n = win.get(x + dx, y + dy, Abyss::Clamp);
                let s = sq(n);
                if (white && best_sq < s) || (!white && best_sq > s) {
                    best_sq = s;
                    best = [n[0], n[1], n[2], p[3]];
                }
            }
        }
        best
    })
}

/// `noise-rgb.c`:每個通道加 `amount · 隨機 · 0.5`(`correlated` 時乘上通道值),夾到 0..1。
/// `independent` 為 false 時 RGB 共用同一個雜訊(用 red 的量)。
fn noise_rgb(args: &Args) -> TileFn {
    let (correlated, independent, gaussian) = (arg(args, "correlated", 0.0) != 0.0, arg(args, "independent", 1.0) != 0.0, arg(args, "gaussian", 1.0) != 0.0);
    let amounts = [arg(args, "red", 0.2), arg(args, "green", 0.2), arg(args, "blue", 0.2), arg(args, "alpha", 0.0)];
    let seed = crate::gegl_random::GeglRandom::new(arg(args, "seed", 0.0) as u32);
    pixelwise(move |win, x, y| {
        let p = win.raw(x, y);
        let (x, y) = (x - win.layer.x, y - win.layer.y);
        let mut n = 0i32;
        let mut sample = || -> f32 {
            if gaussian {
                loop {
                    let v = seed.float(x, y, n);
                    n += 1;
                    let u = loop {
                        let u = seed.float(x, y, n);
                        n += 1;
                        if u != 0.0 {
                            break u;
                        }
                    };
                    let g = 1.715_527_8 * (v - 0.5) / u;
                    if g * g <= -4.0 * u.ln() {
                        break g;
                    }
                }
            } else {
                let r = seed.float(x, y, n) * 2.0 - 1.0;
                n += 1;
                r
            }
        };
        let mut out = p;
        let mut coeff = 0.0f64;
        for b in 0..4 {
            if b == 0 || independent || b == 3 {
                coeff = amounts[b] * sample() as f64 * 0.5;
            }
            if coeff != 0.0 {
                let v = if correlated { p[b] as f64 + p[b] as f64 * (coeff / 0.5) } else { p[b] as f64 + coeff };
                out[b] = v.clamp(0.0, 1.0) as f32;
            }
        }
        out
    })
}

pub use gimp_engine::color::{lab_to_rgb, rgb_to_lab};

/// `shadows-highlights.c` + `shadows-highlights-correction.c`(GEGL,GPL-3.0-or-later):
/// 線性亮度 Y(以 alpha 預乘)模糊後轉成 CIE L 當遮罩,再在 CIE Lab 裡分別提亮陰影與壓暗高光。
/// 模糊是 `gegl:gaussian-blur`(標準差 = radius,見 `gblur.rs`)。未對齊:Lab 用 D50 的標準公式。
fn shadows_highlights(args: &Args) -> TileFn {
    let (shadows_100, highlights_100) = ((arg(args, "shadows", 0.0) / 100.0) as f32, (arg(args, "highlights", 0.0) / 100.0) as f32);
    let whitepoint = 1.0 - (arg(args, "whitepoint", 0.0) / 100.0) as f32;
    let compress = ((arg(args, "compress", 50.0) / 100.0) as f32).min(0.99);
    let (shadows_cc_100, highlights_cc_100) = ((arg(args, "shadows-ccorrect", 100.0) / 100.0) as f32, (arg(args, "highlights-ccorrect", 50.0) / 100.0) as f32);
    let sigma = arg(args, "radius", 100.0).max(0.1) as f32;
    let nop = shadows_100.abs() < 1e-6 && highlights_100.abs() < 1e-6 && (whitepoint - 1.0).abs() < 1e-4;
    let sign = |x: f32| if x < 0.0 { -1.0f32 } else { 1.0 };
    let highlights = 2.0 * highlights_100;
    let highlights_sign_negated = sign(-highlights);
    let highlights_ccorrect = (highlights_cc_100 - 0.5) * highlights_sign_negated + 0.5;
    let shadows = 2.0 * shadows_100;
    let shadows_sign = sign(shadows);
    let shadows_ccorrect = (shadows_cc_100 - 0.5) * shadows_sign + 0.5;
    let whitepoint = whitepoint.max(0.01);
    let low = 0.01f32;
    let whole = std::sync::OnceLock::new();
    Box::new(move |win, out| {
        let read = |x: i32, y: i32| win.raw(x, y);
        if nop {
            return (out.y..out.y + out.h as i32).flat_map(|y| (out.x..out.x + out.w as i32).map(move |x| (x, y))).map(|(x, y)| read(x, y)).collect();
        }
        // 模糊的是 [Y·a, a](預乘亮度與 alpha),整層算一次。
        let w = win.rect.w as usize;
        let plane: &Vec<[f32; 4]> = whole.get_or_init(|| {
            let mut plane: Vec<[f32; 4]> = win.px.iter().map(|p| {
                let y = 0.222_488_4 * p[0] + 0.716_903_7 * p[1] + 0.060_607_91 * p[2];
                [y * p[3], p[3], 0.0, 0.0]
            }).collect();
            gblur::blur(&mut plane, w, win.rect.h as usize, sigma, sigma);
            plane
        });
        let mut v = Vec::with_capacity((out.w * out.h) as usize);
        for y in out.y..out.y + out.h as i32 {
            for x in out.x..out.x + out.w as i32 {
                let p = read(x, y);
                let blurred = plane[(y - win.rect.y) as usize * w + (x - win.rect.x) as usize];
                let luminance = if blurred[1] > 0.0 { blurred[0] / blurred[1] } else { 0.0 };
                let aux_l = rgb_to_lab([luminance; 3])[0];
                let lab = rgb_to_lab([p[0], p[1], p[2]]);
                let mut ta = [lab[0] / 100.0, lab[1] / 128.0, lab[2] / 128.0];
                let mut tb0 = (100.0 - aux_l) / 100.0;
                if ta[0] > 0.0 {
                    ta[0] /= whitepoint;
                }
                if tb0 > 0.0 {
                    tb0 /= whitepoint;
                }
                let step = |ta: &mut [f32; 3], tb0: f32, amount2: &mut f32, xform: f32, lb_sign: f32, cc_l: f32, cc_h: f32| {
                    let la = ta[0];
                    let la_inverted = 1.0 - la;
                    let lb = (tb0 - 0.5) * lb_sign * sign(la_inverted) + 0.5;
                    let lref = if la.abs() > low { 1.0 / la.abs() } else { 1.0 / low } * sign(la);
                    let href = if la_inverted.abs() > low { 1.0 / la_inverted.abs() } else { 1.0 / low } * sign(la_inverted);
                    let chunk = amount2.min(1.0);
                    let optrans = chunk * xform;
                    *amount2 -= 1.0;
                    ta[0] = la * (1.0 - optrans) + (if la > 0.5 { 1.0 - (1.0 - 2.0 * (la - 0.5)) * (1.0 - lb) } else { 2.0 * la * lb }) * optrans;
                    let k = ta[0] * lref * cc_l + (1.0 - ta[0]) * href * cc_h;
                    ta[1] = ta[1] * (1.0 - optrans) + ta[1] * k * optrans;
                    ta[2] = ta[2] * (1.0 - optrans) + ta[2] * k * optrans;
                };
                if tb0 < 1.0 - compress {
                    let mut amount2 = highlights * highlights;
                    let xform = (1.0 - tb0 / (1.0 - compress)).min(1.0);
                    while amount2 > 0.0 {
                        step(&mut ta, tb0, &mut amount2, xform, highlights_sign_negated, 1.0 - highlights_ccorrect, highlights_ccorrect);
                    }
                }
                if tb0 > compress {
                    let mut amount2 = shadows * shadows;
                    let xform = (tb0 / (1.0 - compress) - compress / (1.0 - compress)).min(1.0);
                    while amount2 > 0.0 {
                        step(&mut ta, tb0, &mut amount2, xform, shadows_sign, shadows_ccorrect, 1.0 - shadows_ccorrect);
                    }
                }
                let rgb = lab_to_rgb([ta[0] * 100.0, ta[1] * 128.0, ta[2] * 128.0]);
                v.push([rgb[0], rgb[1], rgb[2], p[3]]);
            }
        }
        v
    })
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

    /// `engrave_row` 的 `inten` 是整數;`Loop` 邊界取另一側的像素。
    #[test]
    fn engrave_truncates_the_column_total_and_edge_can_wrap() {
        let engraved = |v: f32| {
            let f = extra5::engrave(&args(&[("row-height", 4.0)]));
            run(&f, 1, 4, |_, _| [v, v, v, 1.0]).iter().filter(|p| p[0] == 1.0).count()
        };
        assert_eq!((engraved(0.2), engraved(0.6)), (0, 2), "totals 0.8 and 2.4");

        let wrapped = |border: f64| {
            let f = edge(&args(&[("algorithm", 0.0), ("border-behavior", border)]));
            at(&run(&f, 5, 1, |x, _| if x == 4 { [1.0; 4] } else { [0.0, 0.0, 0.0, 1.0] }), 5, 0, 0)[0]
        };
        assert!(wrapped(2.0) > 0.0 && wrapped(1.0) == 0.0, "Loop sees the far side");
    }

    #[test]
    fn pixelize_averages_each_block_and_crops_at_the_edge() {
        let f = pixelize(&args(&[("size-x", 2.0), ("size-y", 2.0)]));
        let out = run(&f, 3, 2, |x, _| [x as f32, 0.0, 0.0, 1.0]);
        assert_eq!(at(&out, 3, 0, 0)[0], 0.5);
        assert_eq!(at(&out, 3, 1, 1)[0], 0.5);
        assert_eq!(at(&out, 3, 2, 0)[0], 2.0, "the last column is a block of its own");
        // 偏移 1:格線落在 x = 1, 3, …,第 0 欄單獨成一塊。
        let g = pixelize(&args(&[("size-x", 2.0), ("size-y", 2.0), ("offset-x", 1.0)]));
        let shifted = run(&g, 3, 2, |x, _| [x as f32, 0.0, 0.0, 1.0]);
        assert_eq!(at(&shifted, 3, 0, 0)[0], 0.0);
        assert_eq!(at(&shifted, 3, 1, 0)[0], 1.5);
    }

    #[test]
    fn median_blur_removes_a_single_outlier_and_honors_the_shape() {
        let spike = |x: i32, y: i32| if (x, y) == (2, 2) { [1.0, 1.0, 1.0, 1.0] } else { [0.2, 0.2, 0.2, 1.0] };
        let f = median_blur(&args(&[("radius", 1.0), ("neighborhood", 0.0)]));
        let out = run(&f, 5, 5, spike);
        // 值量化成 1024 階(GEGL 的 `high-precision` 關閉)。
        let low = 205.0 / 1023.0;
        assert_eq!(at(&out, 5, 2, 2)[0], low);
        // 負半徑 = 百分位取補數:50% 不變;百分位 0 → 補成 100(最大值)。
        let inv = median_blur(&args(&[("radius", -1.0), ("neighborhood", 0.0), ("percentile", 0.0)]));
        assert_eq!(at(&run(&inv, 5, 5, spike), 5, 1, 1)[0], 1.0);
        // 菱形半徑 1 不含對角:(1,1) 的鄰域看不到 (2,2) 的尖點。
        let diamond = median_blur(&args(&[("radius", 1.0), ("neighborhood", 2.0), ("percentile", 100.0)]));
        assert_eq!(at(&run(&diamond, 5, 5, spike), 5, 1, 1)[0], low);
        let square = median_blur(&args(&[("radius", 1.0), ("neighborhood", 0.0), ("percentile", 100.0)]));
        assert_eq!(at(&run(&square, 5, 5, spike), 5, 1, 1)[0], 1.0);
    }

    #[test]
    fn motion_blur_averages_along_the_line() {
        let f = motion_blur_linear(&args(&[("length", 2.0), ("angle", 0.0)])); // 3 個取樣 x−1, x, x+1
        let out = run(&f, 5, 1, |x, _| [x as f32 * 0.1, 0.0, 0.0, 1.0]);
        assert!((at(&out, 5, 2, 0)[0] - 0.2).abs() < 1e-6);
        let none = motion_blur_linear(&args(&[("length", 0.0)]));
        assert_eq!(at(&run(&none, 3, 1, |x, _| [x as f32, 0.0, 0.0, 1.0]), 3, 1, 0)[0], 1.0);
    }

    #[test]
    fn gaussian_blur_spreads_an_impulse_per_axis_and_keeps_the_total() {
        // 只在 X 方向模糊:衝擊只沿列擴散,總和不變,左右對稱。
        let f = gaussian_blur(&args(&[("std-dev-x", 0.9), ("std-dev-y", 0.0)]));
        let out = run(&f, 15, 5, |x, y| if (x, y) == (7, 2) { [1.0, 1.0, 1.0, 1.0] } else { [0.0, 0.0, 0.0, 1.0] });
        assert_eq!(at(&out, 15, 7, 1)[0], 0.0, "no blur along Y");
        assert!(at(&out, 15, 6, 2)[0] > 0.0 && at(&out, 15, 6, 2)[0] == at(&out, 15, 8, 2)[0]);
        let total: f32 = (0..15).map(|x| at(&out, 15, x, 2)[0]).sum();
        assert!((total - 1.0).abs() < 1e-4, "{total}");
        // 標準差 0 = 原樣。
        let none = gaussian_blur(&args(&[("std-dev-x", 0.0), ("std-dev-y", 0.0)]));
        assert_eq!(at(&run(&none, 3, 1, |x, _| [x as f32, 0.0, 0.0, 1.0]), 3, 1, 0)[0], 1.0);
    }

    #[test]
    fn unsharp_mask_leaves_flat_areas_and_boosts_edges() {
        let f = || unsharp_mask(&args(&[("std-dev", 1.0), ("scale", 1.0)]));
        let flat = run(&f(), 7, 7, |_, _| [0.4, 0.4, 0.4, 1.0]);
        assert!(flat.iter().all(|p| (p[0] - 0.4).abs() < 1e-5));
        let edge = run(&f(), 9, 3, |x, _| if x < 4 { [0.2, 0.2, 0.2, 1.0] } else { [0.8, 0.8, 0.8, 1.0] });
        assert!(at(&edge, 9, 3, 1)[0] < 0.2 && at(&edge, 9, 4, 1)[0] > 0.8, "overshoot on both sides of the edge");
        assert_eq!(at(&edge, 9, 4, 1)[3], 1.0);
    }

    #[test]
    fn emboss_of_a_flat_area_is_the_light_elevation() {
        let f = emboss(&args(&[]));
        let out = run(&f, 5, 5, |_, _| [0.5, 0.5, 0.5, 1.0]);
        let lz = (45.0f32).to_radians().sin();
        assert!((at(&out, 5, 2, 2)[0] - lz).abs() < 1e-5, "Nx = Ny = 0 → shade = Lz");
        // 左暗右亮的斜坡:光從 30°(偏右)來,朝光的面比較亮。
        let ramp = run(&f, 5, 5, |x, _| [0.1 * x as f32; 3].into_iter().chain([1.0]).collect::<Vec<_>>().try_into().unwrap());
        assert!(at(&ramp, 5, 2, 2)[0] != lz);
        // Bumpmap 保留原色:平坦區 = 原色 · Lz。
        let bump = emboss(&args(&[("type", 1.0)]));
        assert!((at(&run(&bump, 5, 5, |_, _| [0.5, 0.25, 0.1, 0.8]), 5, 2, 2)[0] - 0.5 * lz).abs() < 1e-5);
    }

    #[test]
    fn edge_operators_respond_to_a_step_and_not_to_flat_areas() {
        let step = |x: i32, _y: i32| if x < 2 { [0.0, 0.0, 0.0, 1.0] } else { [1.0, 1.0, 1.0, 1.0] };
        for algorithm in 0..6 {
            let f = edge(&args(&[("algorithm", algorithm as f64)]));
            let out = run(&f, 4, 4, step);
            assert_eq!(at(&out, 4, 0, 1)[0], 0.0, "flat black stays 0 (algorithm {algorithm})");
            assert!(at(&out, 4, 1, 1)[0].abs() > 0.1 || at(&out, 4, 2, 1)[0].abs() > 0.1, "step is detected (algorithm {algorithm})");
        }
        // Sobel:((−1·0·… )) 水平核在階梯上 = 4;sqrt(4²·amount) = 4·√2 (amount 2)。
        let sobel = run(&edge(&args(&[])), 4, 4, step);
        assert!((at(&sobel, 4, 1, 1)[0] - 4.0 * 2.0f32.sqrt()).abs() < 1e-5);
    }

    #[test]
    fn edge_sobel_scales_and_keeps_the_sign() {
        let step = |x: i32, _y: i32| if x < 2 { [0.0, 0.0, 0.0, 0.5] } else { [1.0, 1.0, 1.0, 0.5] };
        let both = run(&edge_sobel(&args(&[])), 4, 4, step);
        assert!((at(&both, 4, 1, 1)[0] - 4.0 / 5.656_854).abs() < 1e-5 && at(&both, 4, 1, 1)[3] == 0.5);
        let horizontal = run(&edge_sobel(&args(&[("vertical", 0.0)])), 4, 4, step);
        assert!((at(&horizontal, 4, 1, 1)[0] - 1.0).abs() < 1e-6, "0.5 + 4/8");
        assert!((at(&horizontal, 4, 0, 1)[0] - 0.5).abs() < 1e-6, "no gradient → 0.5");
        let reverse = run(&edge_sobel(&args(&[("vertical", 0.0)])), 4, 4, |x, y| step(3 - x, y));
        assert!((at(&reverse, 4, 1, 1)[0] - 0.0).abs() < 1e-6, "negative gradient keeps its sign");
        let abs = run(&edge_sobel(&args(&[("vertical", 0.0), ("keep-sign", 0.0)])), 4, 4, |x, y| step(3 - x, y));
        assert!((at(&abs, 4, 1, 1)[0] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn laplace_keeps_a_one_pixel_edge_on_the_positive_laplacian_side() {
        let step = |x: i32, _y: i32| if x < 3 { [0.0, 0.0, 0.0, 1.0] } else { [1.0, 1.0, 1.0, 1.0] };
        let out = run(&edge_laplace(), 6, 5, step);
        let row: Vec<f32> = (0..6).map(|x| at(&out, 6, x, 2)[0]).collect();
        // 暗側的像素(x = 2)拉普拉斯為正且鄰居(x = 3)為負 → 保留 0.5·(1 − 0);亮側(負)與其餘都是 0。
        assert_eq!(row, [0.0, 0.0, 0.5, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn dilate_grows_light_areas_and_erode_dark_ones() {
        let dot = |x: i32, y: i32| if (x, y) == (2, 2) { [1.0, 1.0, 1.0, 0.7] } else { [0.0, 0.0, 0.0, 1.0] };
        let d = run(&propagate(true), 5, 5, dot);
        assert_eq!(at(&d, 5, 1, 1)[..3], [1.0, 1.0, 1.0]);
        assert_eq!(at(&d, 5, 1, 1)[3], 1.0, "alpha is not propagated");
        assert_eq!(at(&d, 5, 0, 0)[0], 0.0);
        let e = run(&propagate(false), 5, 5, dot);
        assert_eq!(at(&e, 5, 2, 2)[0], 0.0, "the bright dot is eroded");
    }

    #[test]
    fn rgb_noise_is_reproducible_bounded_and_respects_the_amount() {
        let f = noise_rgb(&args(&[("seed", 7.0)]));
        let a = run(&f, 8, 8, |_, _| [0.5, 0.5, 0.5, 1.0]);
        let b = run(&noise_rgb(&args(&[("seed", 7.0)])), 8, 8, |_, _| [0.5, 0.5, 0.5, 1.0]);
        assert_eq!(a, b);
        assert!(a.iter().any(|p| p[0] != 0.5) && a.iter().all(|p| p[3] == 1.0 && p[0] >= 0.0 && p[0] <= 1.0));
        assert!(a.iter().any(|p| p[0] != p[1]), "independent channels");
        let none = noise_rgb(&args(&[("red", 0.0), ("green", 0.0), ("blue", 0.0)]));
        assert!(run(&none, 4, 4, |_, _| [0.3, 0.3, 0.3, 1.0]).iter().all(|p| p[..3] == [0.3, 0.3, 0.3]));
        let shared = noise_rgb(&args(&[("independent", 0.0), ("seed", 3.0)]));
        assert!(run(&shared, 4, 4, |_, _| [0.5, 0.5, 0.5, 1.0]).iter().all(|p| p[0] == p[1] && p[1] == p[2]));
    }

    #[test]
    fn lab_round_trips_and_shadows_highlights_acts_on_the_right_tones() {
        for rgb in [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.2, 0.5, 0.9], [0.8, 0.1, 0.3]] {
            let back = lab_to_rgb(rgb_to_lab(rgb));
            assert!(back.iter().zip(rgb).all(|(a, b)| (a - b).abs() < 1e-4), "{rgb:?} → {back:?}");
        }
        assert!((rgb_to_lab([1.0; 3])[0] - 100.0).abs() < 0.01, "white is L = 100");
        // 沒有調整 = 原樣;提亮陰影讓暗的平坦區變亮、亮的平坦區不動。
        let id = run(&shadows_highlights(&args(&[])), 4, 4, |_, _| [0.3, 0.3, 0.3, 1.0]);
        assert!(id.iter().all(|p| p[0] == 0.3));
        let lift = shadows_highlights(&args(&[("shadows", 100.0), ("radius", 1.0)]));
        let dark = at(&run(&lift, 6, 6, |_, _| [0.02, 0.02, 0.02, 1.0]), 6, 3, 3);
        assert!(dark[0] > 0.02, "shadows lifted: {dark:?}");
        let lift = shadows_highlights(&args(&[("shadows", 100.0), ("radius", 1.0)]));
        let bright = at(&run(&lift, 6, 6, |_, _| [0.9, 0.9, 0.9, 1.0]), 6, 3, 3);
        assert!((bright[0] - 0.9).abs() < 1e-3, "highlights untouched: {bright:?}");
        let cut = shadows_highlights(&args(&[("highlights", -100.0), ("radius", 1.0)]));
        assert!(at(&run(&cut, 6, 6, |_, _| [0.9, 0.9, 0.9, 1.0]), 6, 3, 3)[0] < 0.9);
    }
}
