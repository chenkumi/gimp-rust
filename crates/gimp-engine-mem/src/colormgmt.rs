//! 色彩描述檔的指派與轉換(`app/core/gimpimage-color-profile.c` 的 `gimp_image_assign_color_profile`、
//! `gimp_image_convert_color_profile`),轉換由 Little CMS(`lcms2`)執行。
//!
//! - **指派**只換文件的描述檔,像素不動;`None` = 內建 sRGB(GIMP 的「Discard color profile」)。
//! - **轉換**把每個圖層的像素從目前的描述檔轉到目標描述檔,文件改帶目標;`None` = 內建 sRGB。
//!   來源與目標相同(位元組相同)時什麼都不做(GIMP 回傳 TRUE 且不建立 undo 步驟)。
//!
//! 未對齊(第一段的範圍):
//! - 只支援 RGB 文件(灰階要用灰階描述檔,還沒做)與**非線性的** 8 / 16 位元整數文件。線性儲存與浮點文件的像素是線性值,
//!   要先把描述檔換成線性版本(原色相同、曲線換成直線)才能轉換,還沒做,回 `NotAllowed`。
//! - 不看選取(GIMP 也是整張圖),有浮動選取時要先錨定。
//! - 描述檔只驗證「是 RGB 的 ICC」;GIMP 另外檢查描述檔是否適合當作工作空間(`gimp_color_profile_is_rgb` 等),這裡未檢查。
//! - 顯示仍當作 sRGB(第二段才做顯示轉換):轉到非 sRGB 的描述檔後,畫面上的顏色會與實際不符。
//!
//! 執行緒:全域 context 的 `Transform` 不是 `Sync`,所以每次轉換建立一個 `ThreadContext`、用它建描述檔與 `NO_CACHE` 的轉換,
//! 讓分塊可以平行轉。轉換一律帶 `COPY_ALPHA`(預設會丟掉 alpha;像素是非預乘的,alpha 本來就不該動)。

use std::sync::Arc;

use lcms2::{ColorSpaceSignature, Flags, Intent, PixelFormat, Profile, ThreadContext, Transform};
use rayon::prelude::*;

use gimp_engine::{EngineError, Precision, Rect, RenderingIntent, Result, TransferFunction};

use crate::apply::Work;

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

pub(crate) fn convert(work: &mut Work, profile: Option<Vec<u8>>, intent: RenderingIntent, bpc: bool) -> Result<()> {
    require_rgb(work)?;
    let precision = work.state.format.precision;
    if work.state.color_space.transfer == TransferFunction::Linear || !matches!(precision, Precision::U8 | Precision::U16) {
        return Err(EngineError::NotAllowed("color profile conversion only supports non-linear 8-bit and 16-bit integer images".into()));
    }
    if let Some(p) = &profile {
        validate(p)?;
    }
    let dest = profile.map(Arc::new);
    if dest.as_deref() == work.state.icc_profile.as_deref() {
        return Ok(());
    }
    let ctx = ThreadContext::new();
    let open = |bytes: &Option<Arc<Vec<u8>>>| -> Result<Profile<ThreadContext>> {
        match bytes {
            Some(b) => Profile::new_icc_context(&ctx, b).map_err(|_| bad("the data is not a valid ICC profile")),
            None => Ok(Profile::new_srgb_context(&ctx)),
        }
    };
    let (src_p, dst_p) = (open(&work.state.icc_profile)?, open(&dest)?);
    let deep = precision == Precision::U16;
    // 16 位元不用 Little CMS 的最佳化(定點數矩陣):它對很寬的色域會差約 1%,抵消了 16 位元的意義;代價是較慢。
    let flags = Flags::COPY_ALPHA | Flags::NO_CACHE | if deep { Flags::NO_OPTIMIZE } else { Flags::default() } | if bpc { Flags::BLACKPOINT_COMPENSATION } else { Flags::default() };
    let format = if deep { PixelFormat::RGBA_16 } else { PixelFormat::RGBA_8 };
    let intent = lcms_intent(intent);
    let fail = |_| EngineError::NotAllowed("the profiles cannot be used for this conversion".into());
    // 兩種精度各一個轉換,建立一次、分塊共用(`NO_CACHE` 的轉換是 `Sync`)。
    let t8 = (!deep).then(|| Transform::<[u8; 4], [u8; 4], _, _>::new_flags_context(&ctx, &src_p, format, &dst_p, format, intent, flags)).transpose().map_err(fail)?;
    let t16 = deep.then(|| Transform::<[u16; 4], [u16; 4], _, _>::new_flags_context(&ctx, &src_p, format, &dst_p, format, intent, flags)).transpose().map_err(fail)?;

    let ids: Vec<_> = work.state.layers.iter().map(|l| l.id).collect();
    for id in ids {
        let layer = work.state.layer_mut(id).expect("listed");
        let converted: Vec<_> = layer
            .tiles
            .par_iter()
            .map(|(coord, tile)| {
                let data: Arc<[u8]> = if let Some(t) = &t8 {
                    let mut out = tile.to_vec();
                    let (px, _) = out.as_chunks_mut::<4>();
                    t.transform_in_place(px);
                    Arc::from(out)
                } else {
                    let t = t16.as_ref().expect("one of the two");
                    let mut px: Vec<[u16; 4]> = tile.chunks_exact(8).map(|p| std::array::from_fn(|c| u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]))).collect();
                    t.transform_in_place(&mut px);
                    Arc::from(px.iter().flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes())).collect::<Vec<u8>>())
                };
                (*coord, data)
            })
            .collect();
        layer.tiles.extend(converted);
    }
    work.state.icc_profile = dest;
    let size = work.state.size;
    work.mark_dirty(Rect::new(0, 0, size.w, size.h));
    work.structure_changed = true;
    Ok(())
}
