//! 色彩描述檔的指派與轉換(`app/core/gimpimage-color-profile.c` 的 `gimp_image_assign_color_profile`、
//! `gimp_image_convert_color_profile`),轉換由 Little CMS(`lcms2`)執行。
//!
//! - **指派**只換文件的描述檔,像素不動;`None` = 內建 sRGB(GIMP 的「Discard color profile」)。
//! - **轉換**把每個圖層的像素從目前的描述檔轉到目標描述檔,文件改帶目標;`None` = 內建 sRGB。
//!   來源與目標相同(位元組相同)時什麼都不做(GIMP 回傳 TRUE 且不建立 undo 步驟)。
//!
//! 未對齊(第一段的範圍):
//! - 灰階文件只收灰階描述檔(`None` = 內建灰階:D65、sRGB 曲線),RGB 文件只收 RGB 描述檔(GIMP 的 `gimp_image_validate_color_profile`)。
//!   灰階轉換以 R 通道當灰階值(像素存成 R = G = B);線性文件的灰階描述檔之間只差曲線,線性亮度不變,所以只換描述檔。
//!   灰階文件的顯示:非線性文件經灰階描述檔轉成 RGB;線性文件的顯示分塊是 sRGB 編碼、與灰階描述檔的曲線對不上,當作內建灰階。
//! - RGB 文件:線性傳輸函數的文件(含 F16 / F32)像素是線性值,來源與目標都換成
//!   「原色相同、曲線為直線」的版本再轉;這只做得到矩陣 / 曲線型的 RGB 描述檔(從三個原色標籤取原色,白點取 D50),LUT 型的 RGB 描述檔回 `NotAllowed`(GIMP 的 `gimp_color_profile_new_linear_from_color_profile` 同樣只做得到矩陣型,回 NULL)。
//!   沒有描述檔的線性文件當作 sRGB 原色(不看 `ColorSpace.primaries`)。
//! - 不看選取(GIMP 也是整張圖),有浮動選取時要先錨定。
//! - 描述檔只驗證「是 RGB 的 ICC」;GIMP 另外檢查描述檔是否適合當作工作空間(`gimp_color_profile_is_rgb` 等),這裡未檢查。
//! - 顯示仍當作 sRGB(第二段才做顯示轉換):轉到非 sRGB 的描述檔後,畫面上的顏色會與實際不符。
//!
//! 執行緒:全域 context 的 `Transform` 不是 `Sync`,所以每次轉換建立一個 `ThreadContext`、用它建描述檔與 `NO_CACHE` 的轉換,
//! 讓分塊可以平行轉。轉換一律帶 `COPY_ALPHA`(預設會丟掉 alpha;像素是非預乘的,alpha 本來就不該動)。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use lcms2::{CIExyY, CIExyYTRIPLE, ColorSpaceSignature, Flags, Intent, PixelFormat, Profile, Tag, TagSignature, ThreadContext, ToneCurve, Transform};
use rayon::prelude::*;

use gimp_engine::command::DisplayColor;
use gimp_engine::{EngineError, Precision, Rect, RenderingIntent, Result, TransferFunction};

use crate::apply::{Env, Work};

fn bad(reason: impl Into<String>) -> EngineError {
    EngineError::InvalidArgument { name: "profile".into(), reason: reason.into() }
}

/// 讀 CMYK 檔案用(`psd_convert_cmyk_to_srgb`):墨量(0 = 沒有墨)轉 sRGB。內嵌的 CMYK 描述檔能用就用它
/// (相對色度 + 黑點補償,不補償時黑色停在深灰),否則照 babl 沒有描述檔的轉換:**線性光**的 R = (1-C)(1-K)(用 GIMP 3.2.8 讀檔比對過)。
pub(crate) fn cmyk_to_srgb(ink: &[[u16; 4]], icc: Option<&[u8]>) -> Vec<[u16; 3]> {
    let mut rgb = vec![[0u16; 3]; ink.len()];
    let transform = icc.and_then(|bytes| {
        let profile = Profile::new_icc(bytes).ok().filter(|p| p.color_space() == ColorSpaceSignature::CmykData)?;
        Transform::<[u16; 4], [u16; 3], _, _>::new_flags(&profile, PixelFormat::CMYK_16, &Profile::new_srgb(), PixelFormat::RGB_16, Intent::RelativeColorimetric, Flags::BLACKPOINT_COMPENSATION).ok()
    });
    match transform {
        Some(t) => t.transform_pixels(ink, &mut rgb),
        None => {
            for (out, p) in rgb.iter_mut().zip(ink) {
                *out = std::array::from_fn(|c| {
                    let linear = (65535 - p[c]) as f32 / 65535.0 * ((65535 - p[3]) as f32 / 65535.0);
                    (crate::colorprocs::oetf(linear) * 65535.0 + 0.5) as u16
                });
            }
        }
    }
    rgb
}

/// [`cmyk_to_srgb`] 沒有描述檔時的反向:sRGB 編碼的 RGB 轉成 `[C, M, Y, K]` 墨量(0 = 沒有墨),
/// 在線性光上 `K = 1 - max(R, G, B)`。
pub fn srgb_to_ink(rgb: [f32; 3]) -> [f32; 4] {
    let linear = rgb.map(crate::colorprocs::eotf);
    let max = linear[0].max(linear[1]).max(linear[2]);
    let ink = linear.map(|v| if max <= 0.0 { 0.0 } else { 1.0 - v / max });
    [ink[0], ink[1], ink[2], 1.0 - max]
}

/// [`srgb_to_ink`] 的反向(浮點版,Color 面板用)。
pub fn ink_to_srgb(ink: [f32; 4]) -> [f32; 3] {
    std::array::from_fn(|c| crate::colorprocs::oetf((1.0 - ink[c]) * (1.0 - ink[3])))
}

/// 傳輸曲線是直線的矩陣 / 灰階描述檔(`gimp_color_profile_is_linear`)。
pub(crate) fn is_linear_profile(bytes: &[u8]) -> bool {
    let Ok(p) = Profile::new_icc(bytes) else { return false };
    let straight = |sig| matches!(p.read_tag(sig), Tag::ToneCurve(c) if c.is_linear());
    match p.color_space() {
        ColorSpaceSignature::GrayData => straight(TagSignature::GrayTRCTag),
        _ => straight(TagSignature::RedTRCTag) && straight(TagSignature::GreenTRCTag) && straight(TagSignature::BlueTRCTag),
    }
}

/// RGB 描述檔是否就是 sRGB(開檔時不必詢問保留或轉換):取樣顏色轉到內建 sRGB 後差不超過 1。
pub fn is_srgb_profile(bytes: &[u8]) -> bool {
    let Ok(p) = lcms2::Profile::new_icc(bytes) else { return false };
    let to = lcms2::Profile::new_srgb();
    let format = lcms2::PixelFormat::RGB_8;
    let Ok(t) = lcms2::Transform::<[u8; 3], [u8; 3]>::new(&p, format, &to, format, lcms2::Intent::RelativeColorimetric) else { return false };
    let steps = [0u8, 32, 64, 128, 192, 255];
    let colors: Vec<[u8; 3]> = (0..216).map(|i| [steps[i / 36], steps[i / 6 % 6], steps[i % 6]]).collect();
    let mut out = vec![[0u8; 3]; colors.len()];
    t.transform_pixels(&colors, &mut out);
    colors.iter().zip(&out).all(|(a, b)| a.iter().zip(b).all(|(&x, &y)| x.abs_diff(y) <= 1))
}

/// 描述檔的名稱(`desc` 標籤);讀不出來時是 "(unnamed profile)"。
pub fn profile_name(bytes: &[u8]) -> String {
    lcms2::Profile::new_icc(bytes).ok().and_then(|p| p.info(lcms2::InfoType::Description, lcms2::Locale::none())).filter(|n| !n.is_empty()).unwrap_or_else(|| "(unnamed profile)".into())
}

/// 沒有嵌入描述檔時影像實際使用的內建描述檔(Save Color Profile to File)。
pub fn builtin_profile(gray: bool, linear: bool) -> Vec<u8> {
    let ctx = ThreadContext::new();
    let profile = match (gray, linear) {
        (false, false) => Ok(Profile::new_srgb_context(&ctx)),
        (false, true) => linear_variant(&ctx, None),
        (true, false) => builtin_or_icc_gray(&ctx, None),
        (true, true) => ToneCurve::new_parametric(1, &[1.0]).ok().and_then(|line| Profile::new_gray_context(&ctx, &CIExyY { x: 0.3127, y: 0.3290, Y: 1.0 }, &line).ok()).ok_or_else(|| bad("cannot build a gray profile")),
    };
    profile.ok().and_then(|p| p.icc().ok()).expect("the built-in profiles can be written")
}

/// 只檢查描述檔位元組能開啟(軟校樣的模擬描述檔:RGB、CMYK、灰階都可以)。
pub(crate) fn validate_any(bytes: &[u8]) -> Result<()> {
    Profile::new_icc(bytes).map(|_| ()).map_err(|_| bad("the data is not a valid ICC profile"))
}

/// 檢查描述檔位元組能開啟、而且是 RGB。
pub(crate) fn validate(bytes: &[u8], gray: bool) -> Result<()> {
    let p = Profile::new_icc(bytes).map_err(|_| bad("the data is not a valid ICC profile"))?;
    match (gray, p.color_space()) {
        (false, ColorSpaceSignature::RgbData) | (true, ColorSpaceSignature::GrayData) => Ok(()),
        (false, _) => Err(bad("an RGB image needs an RGB color profile")),
        (true, _) => Err(bad("a grayscale image needs a grayscale color profile")),
    }
}

fn require_settled(work: &Work) -> Result<()> {
    if work.state.layers.iter().any(|l| l.floating_of.is_some()) {
        return Err(EngineError::NotAllowed("anchor the floating selection first".into()));
    }
    Ok(())
}

pub(crate) fn assign(work: &mut Work, profile: Option<Vec<u8>>) -> Result<()> {
    require_settled(work)?;
    if let Some(p) = &profile {
        validate(p, work.state.format.is_gray())?;
    }
    let new = profile.map(Arc::new);
    if new.as_deref() != work.state.icc_profile.as_deref() {
        work.state.icc_profile = new;
        // 像素沒變,但顯示的轉換變了:整張圖的顯示分塊要重算。
        let size = work.state.size;
        work.mark_dirty(Rect::new(0, 0, size.w, size.h));
        work.structure_changed = true;
    }
    Ok(())
}

fn lcms_intent(i: RenderingIntent) -> Intent {
    match i {
        RenderingIntent::Perceptual => Intent::Perceptual,
        RenderingIntent::RelativeColorimetric => Intent::RelativeColorimetric,
        RenderingIntent::Saturation => Intent::Saturation,
        RenderingIntent::AbsoluteColorimetric => Intent::AbsoluteColorimetric,
    }
}

pub(crate) fn convert(work: &mut Work, profile: Option<Vec<u8>>, intent: RenderingIntent, bpc: bool, env: &Env<'_>) -> Result<()> {
    require_settled(work)?;
    let gray = work.state.format.is_gray();
    if let Some(p) = &profile {
        validate(p, gray)?;
    }
    let dest = profile.map(Arc::new);
    if dest.as_deref() == work.state.icc_profile.as_deref() {
        return Ok(());
    }
    if gray {
        return convert_gray(work, dest, intent, bpc, env);
    }
    let precision = work.state.format.precision;
    // 線性傳輸函數的文件(含所有浮點文件)像素存的是線性值:來源與目標都換成「原色相同、曲線為直線」的版本。
    let linear = work.state.color_space.transfer == TransferFunction::Linear;
    let ctx = ThreadContext::new();
    let open = |bytes: &Option<Arc<Vec<u8>>>| -> Result<Profile<ThreadContext>> {
        match (bytes, linear) {
            (Some(b), false) => Profile::new_icc_context(&ctx, b).map_err(|_| bad("the data is not a valid ICC profile")),
            (None, false) => Ok(Profile::new_srgb_context(&ctx)),
            (b, true) => linear_variant(&ctx, b.as_deref().map(|v| v.as_slice())),
        }
    };
    let (src_p, dst_p) = (open(&work.state.icc_profile)?, open(&dest)?);
    let deep = precision == Precision::U16;
    let float = !matches!(precision, Precision::U8 | Precision::U16);
    // 16 位元不用 Little CMS 的最佳化(定點數矩陣):它對很寬的色域會差約 1%,抵消了 16 位元的意義;代價是較慢。
    let flags = Flags::COPY_ALPHA | Flags::NO_CACHE | if deep { Flags::NO_OPTIMIZE } else { Flags::default() } | if bpc { Flags::BLACKPOINT_COMPENSATION } else { Flags::default() };
    let intent = lcms_intent(intent);
    let fail = |_| EngineError::NotAllowed("the profiles cannot be used for this conversion".into());
    // 三種像素格式各一個轉換,建立一次、分塊共用(`NO_CACHE` 的轉換是 `Sync`)。
    let t8 = (!deep && !float).then(|| Transform::<[u8; 4], [u8; 4], _, _>::new_flags_context(&ctx, &src_p, PixelFormat::RGBA_8, &dst_p, PixelFormat::RGBA_8, intent, flags)).transpose().map_err(fail)?;
    let t16 = deep.then(|| Transform::<[u16; 4], [u16; 4], _, _>::new_flags_context(&ctx, &src_p, PixelFormat::RGBA_16, &dst_p, PixelFormat::RGBA_16, intent, flags)).transpose().map_err(fail)?;
    let tf = float.then(|| Transform::<[f32; 4], [f32; 4], _, _>::new_flags_context(&ctx, &src_p, PixelFormat::RGBA_FLT, &dst_p, PixelFormat::RGBA_FLT, intent, flags)).transpose().map_err(fail)?;
    let half = precision == Precision::F16;
    // 非線性浮點文件:記憶體裡是線性值,描述檔的轉換要在編碼值上做(同非線性整數文件),前後各轉一次。
    let encoded = work.state.float_storage_is_encoded();

    // 先全部轉完再寫回:取消時文件原封不動。進度以分塊數計,分塊平行轉、完成一塊記一塊。
    let total: usize = work.state.layers.iter().map(|l| l.tiles.len()).sum();
    let done = AtomicUsize::new(0);
    let mut all = Vec::new();
    for layer in &work.state.layers {
        let converted: Vec<_> = layer
            .tiles
            .par_iter()
            .map(|(coord, tile)| {
                if (env.is_cancelled)() {
                    return Err(EngineError::Cancelled);
                }
                let data: Arc<[u8]> = if let Some(t) = &t8 {
                    let mut out = tile.to_vec();
                    let (px, _) = out.as_chunks_mut::<4>();
                    t.transform_in_place(px);
                    Arc::from(out)
                } else if let Some(t) = &t16 {
                    let mut px: Vec<[u16; 4]> = tile.chunks_exact(8).map(|p| std::array::from_fn(|c| u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]))).collect();
                    t.transform_in_place(&mut px);
                    Arc::from(px.iter().flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes())).collect::<Vec<u8>>())
                } else {
                    let t = tf.as_ref().expect("one of the three");
                    let mut px: Vec<[f32; 4]> = tile.chunks_exact(16).map(|p| std::array::from_fn(|c| f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]]))).collect();
                    if encoded {
                        px.iter_mut().for_each(|p| (0..3).for_each(|c| p[c] = crate::fcomp::encode_ext(p[c])));
                    }
                    t.transform_in_place(&mut px);
                    if encoded {
                        px.iter_mut().for_each(|p| (0..3).for_each(|c| p[c] = crate::fcomp::decode_ext(p[c])));
                    }
                    // F16 文件以 f32 存放、值恆為半精度可表示:轉換後要量化回去。
                    let q = |v: f32| if half { crate::fcomp::quantize_half(v) } else { v };
                    Arc::from(px.iter().flat_map(|p| p.iter().flat_map(|&v| q(v).to_le_bytes())).collect::<Vec<u8>>())
                };
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                if n.is_multiple_of(16) || n == total {
                    (env.progress)(n as f32 / total as f32, "");
                }
                Ok((*coord, data))
            })
            .collect::<Result<Vec<_>>>()?;
        all.push((layer.id, converted));
    }
    for (id, converted) in all {
        work.state.layer_mut(id).expect("listed").tiles.extend(converted);
    }
    work.state.icc_profile = dest;
    let size = work.state.size;
    work.mark_dirty(Rect::new(0, 0, size.w, size.h));
    work.structure_changed = true;
    Ok(())
}

/// 灰階文件的轉換。像素存成 R = G = B(見 `tests/gray.rs`),以其中一個通道當灰階值轉;`None` = 內建灰階
/// (D65、sRGB 曲線)。線性傳輸函數的文件(含浮點)存的是線性亮度,而灰階描述檔之間只差曲線(與白點,但亮度是相對的),
/// 所以線性值不變、只換描述檔。
fn convert_gray(work: &mut Work, dest: Option<Arc<Vec<u8>>>, intent: RenderingIntent, bpc: bool, env: &Env<'_>) -> Result<()> {
    let precision = work.state.format.precision;
    // 非線性浮點文件記憶體裡是線性值,轉換前後在邊界編碼 / 解碼。
    if work.state.color_space.transfer != TransferFunction::Linear {
        let ctx = ThreadContext::new();
        let open = |bytes: &Option<Arc<Vec<u8>>>| builtin_or_icc_gray(&ctx, bytes.as_deref().map(|v| v.as_slice()));
        let (src_p, dst_p) = (open(&work.state.icc_profile)?, open(&dest)?);
        let deep = precision == Precision::U16;
        let float = work.state.format.is_float();
        let half = precision == Precision::F16;
        let flags = Flags::NO_CACHE | if deep { Flags::NO_OPTIMIZE } else { Flags::default() } | if bpc { Flags::BLACKPOINT_COMPENSATION } else { Flags::default() };
        let intent = lcms_intent(intent);
        let fail = |_| EngineError::NotAllowed("the profiles cannot be used for this conversion".into());
        let t8 = (!deep && !float).then(|| Transform::<u8, u8, _, _>::new_flags_context(&ctx, &src_p, PixelFormat::GRAY_8, &dst_p, PixelFormat::GRAY_8, intent, flags)).transpose().map_err(fail)?;
        let t16 = deep.then(|| Transform::<u16, u16, _, _>::new_flags_context(&ctx, &src_p, PixelFormat::GRAY_16, &dst_p, PixelFormat::GRAY_16, intent, flags)).transpose().map_err(fail)?;
        let tf = float.then(|| Transform::<f32, f32, _, _>::new_flags_context(&ctx, &src_p, PixelFormat::GRAY_FLT, &dst_p, PixelFormat::GRAY_FLT, intent, flags)).transpose().map_err(fail)?;
        let total: usize = work.state.layers.iter().map(|l| l.tiles.len()).sum();
        let done = AtomicUsize::new(0);
        let mut all = Vec::new();
        for layer in &work.state.layers {
            let converted: Vec<_> = layer
                .tiles
                .par_iter()
                .map(|(coord, tile)| {
                    if (env.is_cancelled)() {
                        return Err(EngineError::Cancelled);
                    }
                    let data: Arc<[u8]> = if let Some(t) = &tf {
                        let read = |p: &[u8], c: usize| f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]]);
                        let mut v: Vec<f32> = tile.chunks_exact(16).map(|p| crate::fcomp::encode_ext(read(p, 0))).collect();
                        t.transform_in_place(&mut v);
                        tile.chunks_exact(16)
                            .zip(&v)
                            .flat_map(|(p, &g)| {
                                let g = crate::fcomp::decode_ext(g);
                                let g = if half { crate::fcomp::quantize_half(g) } else { g }.to_le_bytes();
                                let mut out = [0u8; 16];
                                (0..3).for_each(|c| out[c * 4..c * 4 + 4].copy_from_slice(&g));
                                out[12..].copy_from_slice(&p[12..16]);
                                out
                            })
                            .collect::<Vec<u8>>()
                            .into()
                    } else if let Some(t) = &t8 {
                        let mut v: Vec<u8> = tile.chunks_exact(4).map(|p| p[0]).collect();
                        t.transform_in_place(&mut v);
                        tile.chunks_exact(4).zip(&v).flat_map(|(p, &g)| [g, g, g, p[3]]).collect::<Vec<u8>>().into()
                    } else {
                        let t = t16.as_ref().expect("one of the two");
                        let mut v: Vec<u16> = tile.chunks_exact(8).map(|p| u16::from_le_bytes([p[0], p[1]])).collect();
                        t.transform_in_place(&mut v);
                        tile.chunks_exact(8).zip(&v).flat_map(|(p, &g)| { let g = g.to_le_bytes(); [g[0], g[1], g[0], g[1], g[0], g[1], p[6], p[7]] }).collect::<Vec<u8>>().into()
                    };
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if n.is_multiple_of(16) || n == total {
                        (env.progress)(n as f32 / total as f32, "");
                    }
                    Ok((*coord, data))
                })
                .collect::<Result<Vec<_>>>()?;
            all.push((layer.id, converted));
        }
        for (id, converted) in all {
            work.state.layer_mut(id).expect("listed").tiles.extend(converted);
        }
    }
    work.state.icc_profile = dest;
    let size = work.state.size;
    work.mark_dirty(Rect::new(0, 0, size.w, size.h));
    work.structure_changed = true;
    Ok(())
}

/// 灰階描述檔:位元組開啟,`None` = 內建灰階(D65 白點、sRGB 曲線)。
fn builtin_or_icc_gray(ctx: &ThreadContext, bytes: Option<&[u8]>) -> Result<Profile<ThreadContext>> {
    match bytes {
        Some(b) => Profile::new_icc_context(ctx, b).map_err(|_| bad("the data is not a valid ICC profile")),
        None => {
            let srgb = ToneCurve::new_parametric(4, &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045]).map_err(|_| bad("cannot build a gray curve"))?;
            Profile::new_gray_context(ctx, &CIExyY { x: 0.3127, y: 0.3290, Y: 1.0 }, &srgb).map_err(|_| bad("cannot build a gray profile"))
        }
    }
}

/// 線性版本的描述檔:原色與白點照舊、傳輸曲線換成直線。`None` = 內建 sRGB 原色。
/// 只做得到「矩陣 / 曲線型」的 RGB 描述檔(有三個原色標籤);LUT 型的 RGB 描述檔沒有原色可取,回錯誤。
fn linear_variant(ctx: &ThreadContext, bytes: Option<&[u8]>) -> Result<Profile<ThreadContext>> {
    let xy = |x: f64, y: f64| CIExyY { x, y, Y: 1.0 };
    let (white, primaries) = match bytes {
        None => (
            xy(0.3127, 0.3290),
            CIExyYTRIPLE { Red: xy(0.64, 0.33), Green: xy(0.30, 0.60), Blue: xy(0.15, 0.06) },
        ),
        Some(b) => {
            let p = Profile::new_icc_context(ctx, b).map_err(|_| bad("the data is not a valid ICC profile"))?;
            let colorant = |sig| match p.read_tag(sig) {
                Tag::CIEXYZ(v) => {
                    let sum = v.X + v.Y + v.Z;
                    (sum > 0.0).then(|| xy(v.X / sum, v.Y / sum))
                }
                _ => None,
            };
            let (Some(r), Some(g), Some(b)) = (colorant(TagSignature::RedColorantTag), colorant(TagSignature::GreenColorantTag), colorant(TagSignature::BlueColorantTag)) else {
                return Err(EngineError::NotAllowed("this color profile has no primaries (it is LUT based), so linear and floating-point images cannot be converted with it".into()));
            };
            // ICC 的原色標籤已適應到 PCS 的 D50,所以白點取 D50。
            (xy(0.3457, 0.3585), CIExyYTRIPLE { Red: r, Green: g, Blue: b })
        }
    };
    let line = ToneCurve::new_parametric(1, &[1.0]).map_err(|_| bad("cannot build a linear curve"))?;
    Profile::new_rgb_context(ctx, &white, &primaries, &[&line, &line, &line]).map_err(|_| bad("cannot build a linear profile"))
}

/// 顯示用的轉換:文件描述檔 →(可選的軟校樣)→ 螢幕描述檔,作用在 BGRA8 預乘的顯示分塊上。
///
/// 對應 GIMP 的 `GimpColorDisplayShell` 色彩管理(`gimp_color_transform_new` / `gimp_color_transform_new_proofing`):
/// 顯示轉換用 `display-rendering-intent`、軟校樣用 `simulation-rendering-intent`;軟校樣加 `SOFT_PROOFING`,
/// 色域警告加 `GAMUT_CHECK`(警告色 `SoftProof::alarm`,預設洋紅,同 GIMP 的 `out-of-gamut-color`)。
/// 未對齊:GIMP 的 `display-profile-from-gdk`(向作業系統要螢幕描述檔)沒做,螢幕描述檔由呼叫端指定;
/// 灰階文件經灰階描述檔轉成 RGB(`Kind::Gray`);顯示轉換以 8 位元進行,F16/F32 文件的 16 位元以上資訊在轉換前已量化成 8 位元。
pub(crate) struct DisplayXform {
    // 欄位順序即釋放順序:轉換先於 context。
    t: Kind,
    _ctx: ThreadContext,
}

enum Kind {
    Rgb(Transform<[u8; 4], [u8; 4], ThreadContext, lcms2::DisallowCache>),
    /// 灰階文件:以 R 通道當灰階值轉成 RGB。
    Gray(Transform<u8, [u8; 3], ThreadContext, lcms2::DisallowCache>),
}

// 轉換是 `NO_CACHE`(可跨執行緒用);`ThreadContext` 只是為了讓它活著,轉換建好後不再被使用,而且只在最後一個 `Arc` 釋放時才釋放。
unsafe impl Sync for DisplayXform {}
unsafe impl Send for DisplayXform {}

impl DisplayXform {
    /// 不需要轉換(沒有螢幕描述檔、沒有軟校樣、文件也沒有描述檔)時回 `Ok(None)`。
    pub(crate) fn new(doc_profile: Option<&[u8]>, gray: bool, d: &DisplayColor, sim: &gimp_engine::Simulation) -> Result<Option<Self>> {
        // 沒有模擬描述檔就沒有東西可校樣。
        let proof = d.soft_proof.zip(sim.profile.as_deref());
        if d.unmanaged || (doc_profile.is_none() && d.monitor_profile.is_none() && proof.is_none()) {
            return Ok(None);
        }
        let mut ctx = ThreadContext::new();
        if let Some((sp, _)) = proof.filter(|(sp, _)| sp.gamut_check) {
            // 警告碼是輸出(螢幕)通道的 16 位元值,其餘通道補 0(`cmsSetAlarmCodes` 要 16 個)。
            let mut codes = [0u16; 16];
            for (c, v) in codes.iter_mut().zip(sp.alarm) {
                *c = v as u16 * 257;
            }
            ctx.set_alarm_codes(codes);
        }
        let open = |b: Option<&[u8]>| -> Result<Profile<ThreadContext>> {
            match b {
                Some(b) => Profile::new_icc_context(&ctx, b).map_err(|_| bad("the data is not a valid ICC profile")),
                None => Ok(Profile::new_srgb_context(&ctx)),
            }
        };
        let src = if gray { builtin_or_icc_gray(&ctx, doc_profile)? } else { open(doc_profile)? };
        let mon = open(d.monitor_profile.as_deref())?;
        // 黑點補償:有軟校樣時看影像的模擬設定,否則看顯示設定(`gimp_widget_get_color_transform`)。
        let mut flags = Flags::COPY_ALPHA | Flags::NO_CACHE;
        if (proof.is_some() && sim.black_point_compensation) || (proof.is_none() && d.black_point_compensation) {
            flags = flags | Flags::BLACKPOINT_COMPENSATION;
        }
        let (fmt, out_fmt) = if gray { (PixelFormat::GRAY_8, PixelFormat::RGB_8) } else { (PixelFormat::RGBA_8, PixelFormat::RGBA_8) };
        let fail = |_| EngineError::NotAllowed("the profiles cannot be used for display".into());
        let t = match proof {
            Some((sp, proof_bytes)) => {
                let proof = Profile::new_icc_context(&ctx, proof_bytes).map_err(|_| bad("the data is not a valid ICC profile"))?;
                flags = flags | Flags::SOFT_PROOFING;
                if sp.gamut_check {
                    flags = flags | Flags::GAMUT_CHECK;
                }
                if gray {
                    Transform::<u8, [u8; 3], _, _>::new_proofing_context(&ctx, &src, fmt, &mon, out_fmt, &proof, lcms_intent(sim.intent), lcms_intent(d.intent), flags).map(Kind::Gray)
                } else {
                    Transform::<[u8; 4], [u8; 4], _, _>::new_proofing_context(&ctx, &src, fmt, &mon, out_fmt, &proof, lcms_intent(sim.intent), lcms_intent(d.intent), flags).map(Kind::Rgb)
                }
            }
            None if gray => Transform::<u8, [u8; 3], _, _>::new_flags_context(&ctx, &src, fmt, &mon, out_fmt, lcms_intent(d.intent), flags).map(Kind::Gray),
            None => Transform::<[u8; 4], [u8; 4], _, _>::new_flags_context(&ctx, &src, fmt, &mon, out_fmt, lcms_intent(d.intent), flags).map(Kind::Rgb),
        }
        .map_err(fail)?;
        Ok(Some(Self { t, _ctx: ctx }))
    }

    /// BGRA8 預乘 → 轉換後的 BGRA8 預乘(alpha 不變)。
    pub(crate) fn apply(&self, bgra: &[u8]) -> Arc<[u8]> {
        let un = |c: u8, a: u8| if a == 0 || a == 255 { c } else { ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
        let px: Vec<[u8; 4]> = match &self.t {
            Kind::Rgb(t) => {
                let mut px: Vec<[u8; 4]> = bgra.chunks_exact(4).map(|p| [un(p[2], p[3]), un(p[1], p[3]), un(p[0], p[3]), p[3]]).collect();
                t.transform_in_place(&mut px);
                px
            }
            Kind::Gray(t) => {
                let src: Vec<u8> = bgra.chunks_exact(4).map(|p| un(p[2], p[3])).collect();
                let mut out = vec![[0u8; 3]; src.len()];
                t.transform_pixels(&src, &mut out);
                bgra.chunks_exact(4).zip(&out).map(|(p, o)| [o[0], o[1], o[2], p[3]]).collect()
            }
        };
        let pre = |c: u8, a: u8| if a == 255 { c } else { ((c as u32 * a as u32 + 127) / 255) as u8 };
        px.iter().flat_map(|p| [pre(p[2], p[3]), pre(p[1], p[3]), pre(p[0], p[3]), p[3]]).collect::<Vec<u8>>().into()
    }
}
