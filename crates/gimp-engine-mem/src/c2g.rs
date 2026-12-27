//! Colors > Desaturate > Color to Grayscale(`gegl:c2g`)。
//!
//! 移植自 GEGL(LGPL-3.0-or-later)`operations/common/c2g.c` 與 `envelopes.h`(STRESS 的包絡):每個像素在半徑內隨機取樣
//! (黃金角度 × 隨機半徑的查表),求出各通道的最小/最大「包絡」,輸出是像素在「最小包絡 → 最大包絡」這條向量上的相對位置;
//! `enhance-shadows` 時最小包絡取取樣得到的最小值,否則取黑色(原點)。在線性 RGB 上算;輸出是灰階加原 alpha。
//!
//! 未對齊:
//! - GEGL 的取樣序列是全域計數器與每次執行不同的 `g_rand_new()`(參考雜湊自己標明 unstable,多執行緒時還互相搶計數器),
//!   結果每次不同。這裡查表用固定種子的 `GRand`,計數器在每一列開頭依列號重設,所以結果可重現,也能平行運算;雜訊的統計性質相同。
//! - 取樣邊界是整個圖層(GEGL 是來源緩衝區);沒有 OpenCL 路徑;選取範圍外的像素也會被算(由引擎套選取)。

use rayon::prelude::*;

use gimp_engine::extension::{Args, ParamSpec, ParamType, PixelBuffer, ProcedureContext, ProcedureVersion, ResourceLimits};
use gimp_engine::{EngineError, Point, Procedure, ProcedureInfo, Result, TransferFunction, Value};

use crate::colorprocs::{convert, decode_bytes, encode_tile, Space};
use crate::gegl_random::GRand;

const ANGLE_PRIME: usize = 95273;
const RADIUS_PRIME: usize = 29537;
/// `RGAMMA`:半徑分佈的 gamma(GEGL 寫死 2.0,屬性被註解掉了)。
const RGAMMA: f64 = 2.0;
/// 查表用的固定種子(見檔頭的未對齊說明)。
const LUT_SEED: u32 = 42;

struct Luts {
    cos: Vec<f32>,
    sin: Vec<f32>,
    radii: Vec<f32>,
}

fn luts() -> &'static Luts {
    static LUTS: std::sync::OnceLock<Luts> = std::sync::OnceLock::new();
    LUTS.get_or_init(|| {
        let golden: f32 = (std::f64::consts::PI * (3.0 - 5.0f64.sqrt())) as f32;
        let mut angle = 0.0f32;
        let (mut cos, mut sin) = (Vec::with_capacity(ANGLE_PRIME), Vec::with_capacity(ANGLE_PRIME));
        for _ in 0..ANGLE_PRIME {
            cos.push((angle as f64).cos() as f32);
            sin.push((angle as f64).sin() as f32);
            angle += golden;
        }
        let mut rand = GRand::new_with_seed(LUT_SEED);
        let radii = (0..RADIUS_PRIME).map(|_| rand.double().powf(RGAMMA) as f32).collect();
        Luts { cos, sin, radii }
    })
}

/// 一列像素用的取樣計數器(GEGL 是全域的)。
pub(crate) struct Spray {
    pub(crate) angle_no: usize,
    pub(crate) radius_no: usize,
}

pub(crate) struct Image<'a> {
    pub(crate) w: i32,
    pub(crate) h: i32,
    pub(crate) px: &'a [[f32; 4]],
}

impl Image<'_> {
    /// 最近點取樣、超出邊界夾住(`GEGL_ABYSS_CLAMP`)。
    fn at(&self, x: i32, y: i32) -> [f32; 4] {
        self.px[(y.clamp(0, self.h - 1) * self.w + x.clamp(0, self.w - 1)) as usize]
    }
}

/// `sample_min_max`:`samples` 次取樣,回傳(最小, 最大)。落在圖層外的點重抽;完全透明的點最多重抽 `samples` 次。
fn sample_min_max(img: &Image<'_>, spray: &mut Spray, x: i32, y: i32, radius: i32, samples: i32, pixel: [f32; 4]) -> ([f32; 3], [f32; 3]) {
    let l = luts();
    let (mut lo, mut hi) = ([pixel[0], pixel[1], pixel[2]], [pixel[0], pixel[1], pixel[2]]);
    for _ in 0..samples {
        let mut retries = samples;
        loop {
            let (angle, rad_no) = (spray.angle_no, spray.radius_no);
            spray.angle_no = (spray.angle_no + 1) % ANGLE_PRIME;
            spray.radius_no = (spray.radius_no + 1) % RADIUS_PRIME;
            let rmag = l.radii[rad_no] * radius as f32;
            let u = (x as f32 + rmag * l.cos[angle]) as i32;
            let v = (y as f32 + rmag * l.sin[angle]) as i32;
            // 先判斷浮點數是否為負且被截斷成 0:C 的 `(gint)` 也是朝零截斷,與這裡相同。
            if u >= img.w || u < 0 || v >= img.h || v < 0 {
                continue;
            }
            let p = img.at(u, v);
            if p[3] > 0.0 {
                for c in 0..3 {
                    lo[c] = lo[c].min(p[c]);
                    hi[c] = hi[c].max(p[c]);
                }
            } else {
                retries -= 1;
                if retries > 0 {
                    continue;
                }
            }
            break;
        }
    }
    (lo, hi)
}

/// `compute_envelopes`:`iterations` 次取樣的平均,得到最小與最大包絡。
pub(crate) fn envelopes(img: &Image<'_>, spray: &mut Spray, x: i32, y: i32, radius: i32, samples: i32, iterations: i32) -> ([f32; 3], [f32; 3], [f32; 4]) {
    let pixel = img.at(x, y);
    let (mut range_sum, mut bright_sum) = ([0.0f32; 3], [0.0f32; 3]);
    for _ in 0..iterations {
        let (lo, hi) = sample_min_max(img, spray, x, y, radius, samples, pixel);
        for c in 0..3 {
            let range = hi[c] - lo[c];
            bright_sum[c] += if range > 0.0 { (pixel[c] - lo[c]) / range } else { 0.5 };
            range_sum[c] += range;
        }
    }
    let (mut min_env, mut max_env) = ([0.0; 3], [0.0; 3]);
    for c in 0..3 {
        let bright = bright_sum[c] / iterations as f32;
        let range = range_sum[c] / iterations as f32;
        max_env[c] = pixel[c] + (1.0 - bright) * range;
        min_env[c] = pixel[c] - bright * range;
    }
    (min_env, max_env, pixel)
}

/// 輸出的灰階值(0..1)。
fn gray_at(img: &Image<'_>, spray: &mut Spray, x: i32, y: i32, radius: i32, samples: i32, iterations: i32, enhance_shadows: bool) -> [f32; 2] {
    let (min_env, max_env, pixel) = envelopes(img, spray, x, y, radius, samples, iterations);
    let (mut nominator, mut denominator) = (0.0f32, 0.0f32);
    for c in 0..3 {
        let from_min = if enhance_shadows { pixel[c] - min_env[c] } else { pixel[c] };
        nominator += from_min * from_min;
        denominator += (pixel[c] - max_env[c]) * (pixel[c] - max_env[c]);
    }
    let (nominator, denominator) = (nominator.sqrt(), denominator.sqrt());
    let denominator = nominator + denominator;
    [if denominator > 0.0 { nominator / denominator } else { 0.5 }, pixel[3]]
}

pub(crate) struct ColorToGray {
    info: ProcedureInfo,
}

pub(crate) fn color_to_gray() -> ColorToGray {
    let int = |name: &str, label: &str, default: i64, range: (f64, f64)| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Int, default: Some(Value::Int(default)), range: Some(range) };
    ColorToGray {
        info: ProcedureInfo {
            name: "gegl:c2g".into(),
            version: ProcedureVersion { major: 1, minor: 0 },
            label: "Color to Grayscale".into(),
            menu_path: vec!["Colors".into(), "Desaturate".into(), "Color to Grayscale".into()],
            params: vec![
                int("radius", "Radius", 300, (2.0, 6000.0)),
                int("samples", "Samples", 4, (1.0, 1000.0)),
                int("iterations", "Iterations", 10, (1.0, 1000.0)),
                // GEGL 公開但 `process` 忽略(固定用 2.0),GIMP 的對話框照樣顯示。
                ParamSpec { name: "rgamma".into(), label: "Radial gamma".into(), ty: ParamType::Float, default: Some(Value::Float(2.0)), range: Some((0.0, 8.0)) },
                ParamSpec { name: "enhance-shadows".into(), label: "Enhance Shadows".into(), ty: ParamType::Bool, default: Some(Value::Bool(false)), range: None },
            ],
            needs_layer: true,
            // 取樣範圍是整層。
            effect_capable: false,
            limits: ResourceLimits::default(),
        },
    }
}

pub(crate) fn int_arg(args: &Args, name: &str, default: i64) -> i64 {
    match args.get(name) {
        Some(Value::Int(v)) => *v,
        Some(Value::Float(v)) => *v as i64,
        _ => default,
    }
}

impl Procedure for ColorToGray {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        run_envelope(cx, args, "Color to Grayscale", (4, 10), |img, spray, x, y, o| {
            let [g, a] = gray_at(img, spray, x, y, o.radius, o.samples, o.iterations, o.enhance_shadows);
            [g, g, g, a]
        })
    }
}

/// 一個輸出像素用的參數。
pub(crate) struct EnvelopeArgs {
    pub radius: i32,
    pub samples: i32,
    pub iterations: i32,
    pub enhance_shadows: bool,
}

/// 以包絡取樣為基礎的濾鏡(c2g、stress)共用的流程:讀整層、轉成線性 RGBA、逐列(各自重設取樣計數器)平行算
/// 每個像素的線性 RGBA(`pixel` 回傳)、轉回圖層的編碼寫回。`defaults` 是 (samples, iterations)。
pub(crate) fn run_envelope(
    cx: &mut ProcedureContext<'_>,
    args: &Args,
    label: &str,
    defaults: (i64, i64),
    pixel: impl Fn(&Image<'_>, &mut Spray, i32, i32, &EnvelopeArgs) -> [f32; 4] + Sync,
) -> Result<Vec<Value>> {
    {
        let layer = cx.layer.ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
        let stored = if cx.image.layer_color_space(layer)?.transfer == TransferFunction::Linear { Space::Linear } else { Space::NonLinear };
        let (radius, samples, iterations) = (int_arg(args, "radius", 300).clamp(2, 6000) as i32, int_arg(args, "samples", defaults.0).clamp(1, 1000) as i32, int_arg(args, "iterations", defaults.1).clamp(1, 1000) as i32);
        let options = EnvelopeArgs { radius, samples, iterations, enhance_shadows: false };
        let enhance = matches!(args.get("enhance-shadows"), Some(Value::Bool(true))) || matches!(args.get("enhance-shadows"), Some(Value::Float(v)) if *v != 0.0);
        let bounds = cx.image.layer_rect(layer)?;
        if bounds.is_empty() {
            return Ok(vec![]);
        }
        let buf = cx.image.read_region(layer, bounds)?;
        let px: Vec<[f32; 4]> = decode_bytes(buf.format, &buf.data)
            .into_iter()
            .map(|p| {
                let rgb = convert([p[0], p[1], p[2]], stored, Space::Linear);
                [rgb[0], rgb[1], rgb[2], p[3]]
            })
            .collect();
        let (w, h) = (bounds.w as i32, bounds.h as i32);
        let img = Image { w, h, px: &px };
        let done = std::sync::atomic::AtomicUsize::new(0);
        let (cancelled, progress) = (cx.is_cancelled, cx.progress);
        let options = EnvelopeArgs { enhance_shadows: enhance, ..options };
        let rows: Vec<Option<Vec<[f32; 4]>>> = crate::composite::pool().install(|| {
            (0..h)
                .into_par_iter()
                .map(|y| {
                    if cancelled() {
                        return None;
                    }
                    // 每一列從依列號決定的位置開始取樣(見檔頭的未對齊說明)。
                    let mut spray = Spray { angle_no: (y as usize * 7919) % ANGLE_PRIME, radius_no: (y as usize * 6007) % RADIUS_PRIME };
                    let row = (0..w).map(|x| pixel(&img, &mut spray, x, y, &options)).collect();
                    let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                    progress(n as f32 / h as f32, label);
                    Some(row)
                })
                .collect()
        });
        if rows.iter().any(Option::is_none) {
            return Err(EngineError::Cancelled);
        }
        let out: Vec<[f32; 4]> = rows
            .into_iter()
            .flatten()
            .flatten()
            .map(|[r, g, b, a]| {
                let rgb = convert([r, g, b], Space::Linear, stored);
                [rgb[0], rgb[1], rgb[2], a]
            })
            .collect();
        let buf = PixelBuffer { size: gimp_engine::Size { w: bounds.w, h: bounds.h }, format: buf.format, data: encode_tile(buf.format, &out) };
        cx.image.write_region(layer, Point { x: bounds.x, y: bounds.y }, &buf)?;
        Ok(vec![])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(px: &[[f32; 4]], w: i32, h: i32, x: i32, y: i32, enhance: bool) -> [f32; 2] {
        let img = Image { w, h, px };
        let mut spray = Spray { angle_no: 0, radius_no: 0 };
        gray_at(&img, &mut spray, x, y, 5, 8, 20, enhance)
    }

    #[test]
    fn the_luts_are_the_golden_angle_walk_and_a_squared_uniform() {
        let l = luts();
        assert_eq!((l.cos[0], l.sin[0]), (1.0, 0.0));
        let golden = std::f64::consts::PI * (3.0 - 5.0f64.sqrt());
        assert!((l.cos[1] as f64 - golden.cos()).abs() < 1e-6 && (l.sin[1] as f64 - golden.sin()).abs() < 1e-6);
        assert!(l.radii.iter().all(|r| (0.0..1.0).contains(r)));
        // 平方後平均 1/3(均勻分佈的二次矩)。
        let mean = l.radii.iter().sum::<f32>() / l.radii.len() as f32;
        assert!((mean - 1.0 / 3.0).abs() < 0.01, "{mean}");
    }

    #[test]
    fn a_flat_color_has_no_range_and_maps_to_the_middle_or_by_its_distance_from_black() {
        let px = vec![[0.5, 0.5, 0.5, 1.0]; 16 * 16];
        // 沒有包絡範圍:max 包絡 = 像素,分母 = 像素長度,結果 = 1(像素離原點的距離 / 一樣的距離)。
        let [y, a] = gray(&px, 16, 16, 8, 8, false);
        assert!((y - 1.0).abs() < 1e-5 && a == 1.0, "{y}");
        // 黑色像素:分子 0、分母 0 → 0.5。
        let black = vec![[0.0, 0.0, 0.0, 1.0]; 16 * 16];
        assert_eq!(gray(&black, 16, 16, 8, 8, false)[0], 0.5);
    }

    #[test]
    fn a_dark_and_a_bright_region_give_a_darker_and_brighter_gray_with_alpha_kept() {
        // 左半邊暗紅、右半邊亮綠:亮綠的灰階比暗紅的高。
        let mut px = vec![[0.0; 4]; 32 * 8];
        for y in 0..8 {
            for x in 0..32 {
                px[y * 32 + x] = if x < 16 { [0.3, 0.0, 0.0, 0.5] } else { [0.0, 0.9, 0.0, 1.0] };
            }
        }
        let img = Image { w: 32, h: 8, px: &px };
        let mut spray = Spray { angle_no: 0, radius_no: 0 };
        let dark = gray_at(&img, &mut spray, 4, 4, 40, 8, 20, true);
        let bright = gray_at(&img, &mut spray, 28, 4, 40, 8, 20, true);
        assert!(dark[0] < bright[0], "{dark:?} {bright:?}");
        assert_eq!((dark[1], bright[1]), (0.5, 1.0));
    }
}
