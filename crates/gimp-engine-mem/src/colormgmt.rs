//! 色彩描述檔的指派與轉換(`app/core/gimpimage-color-profile.c` 的 `gimp_image_assign_color_profile`、
//! `gimp_image_convert_color_profile`),轉換由 Little CMS(`lcms2`)執行。
//!
//! - **指派**只換文件的描述檔,像素不動;`None` = 內建 sRGB(GIMP 的「Discard color profile」)。
//! - **轉換**把每個圖層的像素從目前的描述檔轉到目標描述檔,文件改帶目標;`None` = 內建 sRGB。
//!   來源與目標相同(位元組相同)時什麼都不做(GIMP 回傳 TRUE 且不建立 undo 步驟)。
//!
//! 未對齊(第一段的範圍):
//! - 只支援 RGB 文件(灰階要用灰階描述檔,還沒做)。線性傳輸函數的文件(含 F16 / F32)像素是線性值,來源與目標都換成
//!   「原色相同、曲線為直線」的版本再轉;這只做得到矩陣 / 曲線型的 RGB 描述檔(從三個原色標籤取原色,白點取 D50),LUT 型的 RGB 描述檔回 `NotAllowed`。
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

/// 檢查描述檔位元組能開啟、而且是 RGB。
pub(crate) fn validate(bytes: &[u8]) -> Result<()> {
    let p = Profile::new_icc(bytes).map_err(|_| bad("the data is not a valid ICC profile"))?;
    if p.color_space() != ColorSpaceSignature::RgbData {
        return Err(bad("an RGB image needs an RGB color profile"));
    }
    Ok(())
}

fn require_rgb(work: &Work) -> Result<()> {
    if work.state.format.is_gray() {
        return Err(EngineError::NotAllowed("color profiles are only supported for RGB images".into()));
    }
    if work.state.layers.iter().any(|l| l.floating_of.is_some()) {
        return Err(EngineError::NotAllowed("anchor the floating selection first".into()));
    }
    Ok(())
}

pub(crate) fn assign(work: &mut Work, profile: Option<Vec<u8>>) -> Result<()> {
    require_rgb(work)?;
    if let Some(p) = &profile {
        validate(p)?;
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
    require_rgb(work)?;
    if let Some(p) = &profile {
        validate(p)?;
    }
    let dest = profile.map(Arc::new);
    if dest.as_deref() == work.state.icc_profile.as_deref() {
        return Ok(());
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
    let float = matches!(precision, Precision::F16 | Precision::F32);
    // 16 位元不用 Little CMS 的最佳化(定點數矩陣):它對很寬的色域會差約 1%,抵消了 16 位元的意義;代價是較慢。
    let flags = Flags::COPY_ALPHA | Flags::NO_CACHE | if deep { Flags::NO_OPTIMIZE } else { Flags::default() } | if bpc { Flags::BLACKPOINT_COMPENSATION } else { Flags::default() };
    let intent = lcms_intent(intent);
    let fail = |_| EngineError::NotAllowed("the profiles cannot be used for this conversion".into());
    // 三種像素格式各一個轉換,建立一次、分塊共用(`NO_CACHE` 的轉換是 `Sync`)。
    let t8 = (!deep && !float).then(|| Transform::<[u8; 4], [u8; 4], _, _>::new_flags_context(&ctx, &src_p, PixelFormat::RGBA_8, &dst_p, PixelFormat::RGBA_8, intent, flags)).transpose().map_err(fail)?;
    let t16 = deep.then(|| Transform::<[u16; 4], [u16; 4], _, _>::new_flags_context(&ctx, &src_p, PixelFormat::RGBA_16, &dst_p, PixelFormat::RGBA_16, intent, flags)).transpose().map_err(fail)?;
    let tf = float.then(|| Transform::<[f32; 4], [f32; 4], _, _>::new_flags_context(&ctx, &src_p, PixelFormat::RGBA_FLT, &dst_p, PixelFormat::RGBA_FLT, intent, flags)).transpose().map_err(fail)?;
    let half = precision == Precision::F16;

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
                    t.transform_in_place(&mut px);
                    // F16 文件以 f32 存放、值恆為半精度可表示:轉換後要量化回去。
                    let q = |v: f32| if half { crate::fcomp::quantize_half(v) } else { v };
                    Arc::from(px.iter().flat_map(|p| p.iter().flat_map(|&v| q(v).to_le_bytes())).collect::<Vec<u8>>())
                };
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                if n % 16 == 0 || n == total {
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
/// 色域警告加 `GAMUT_CHECK`(警告色用 Little CMS 預設的灰,GIMP 預設也是灰;自訂警告色未做)。
/// 未對齊:GIMP 的 `display-profile-from-gdk`(向作業系統要螢幕描述檔)沒做,螢幕描述檔由呼叫端指定;
/// 灰階文件目前不經轉換(沒有灰階描述檔支援);顯示轉換以 8 位元進行,F16/F32 文件的 16 位元以上資訊在轉換前已量化成 8 位元。
pub(crate) struct DisplayXform {
    // 欄位順序即釋放順序:轉換先於 context。
    t: Transform<[u8; 4], [u8; 4], ThreadContext, lcms2::DisallowCache>,
    _ctx: ThreadContext,
}

// 轉換是 `NO_CACHE`(可跨執行緒用);`ThreadContext` 只是為了讓它活著,轉換建好後不再被使用,而且只在最後一個 `Arc` 釋放時才釋放。
unsafe impl Sync for DisplayXform {}
unsafe impl Send for DisplayXform {}

impl DisplayXform {
    /// 不需要轉換(沒有螢幕描述檔、沒有軟校樣、文件也沒有描述檔)時回 `Ok(None)`。
    pub(crate) fn new(doc_profile: Option<&[u8]>, d: &DisplayColor) -> Result<Option<Self>> {
        if doc_profile.is_none() && d.monitor_profile.is_none() && d.soft_proof.is_none() {
            return Ok(None);
        }
        let ctx = ThreadContext::new();
        let open = |b: Option<&[u8]>| -> Result<Profile<ThreadContext>> {
            match b {
                Some(b) => Profile::new_icc_context(&ctx, b).map_err(|_| bad("the data is not a valid ICC profile")),
                None => Ok(Profile::new_srgb_context(&ctx)),
            }
        };
        let (src, mon) = (open(doc_profile)?, open(d.monitor_profile.as_deref())?);
        let mut flags = Flags::COPY_ALPHA | Flags::NO_CACHE;
        if d.black_point_compensation {
            flags = flags | Flags::BLACKPOINT_COMPENSATION;
        }
        let fmt = PixelFormat::RGBA_8;
        let fail = |_| EngineError::NotAllowed("the profiles cannot be used for display".into());
        let t = match &d.soft_proof {
            Some(sp) => {
                let proof = Profile::new_icc_context(&ctx, &sp.profile).map_err(|_| bad("the data is not a valid ICC profile"))?;
                flags = flags | Flags::SOFT_PROOFING;
                if sp.gamut_check {
                    flags = flags | Flags::GAMUT_CHECK;
                }
                Transform::new_proofing_context(&ctx, &src, fmt, &mon, fmt, &proof, lcms_intent(d.intent), lcms_intent(sp.intent), flags)
            }
            None => Transform::new_flags_context(&ctx, &src, fmt, &mon, fmt, lcms_intent(d.intent), flags),
        }
        .map_err(fail)?;
        Ok(Some(Self { t, _ctx: ctx }))
    }

    /// BGRA8 預乘 → 轉換後的 BGRA8 預乘(alpha 不變)。
    pub(crate) fn apply(&self, bgra: &[u8]) -> Arc<[u8]> {
        let mut px: Vec<[u8; 4]> = bgra
            .chunks_exact(4)
            .map(|p| {
                let a = p[3] as u32;
                let un = |c: u8| if a == 0 || a == 255 { c } else { ((c as u32 * 255 + a / 2) / a).min(255) as u8 };
                [un(p[2]), un(p[1]), un(p[0]), p[3]]
            })
            .collect();
        self.t.transform_in_place(&mut px);
        let pre = |c: u8, a: u8| if a == 255 { c } else { ((c as u32 * a as u32 + 127) / 255) as u8 };
        px.iter().flat_map(|p| [pre(p[2], p[3]), pre(p[1], p[3]), pre(p[0], p[3]), p[3]]).collect::<Vec<u8>>().into()
    }
}
