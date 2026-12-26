//! Image > Mode、Precision、Encoding 的轉換,以及「Use sRGB Profile」,行為依據 GIMP(GPL-3.0-or-later):
//! `app/core/gimpimage-convert-type.c`(`gimp_image_convert_type`)、`gimpimage-convert-precision.c`
//! (`gimp_image_convert_precision`)、`gimpimage-color-profile.c`(`gimp_image_set_use_srgb_profile`)。
//!
//! 與 GIMP 不同:
//! - 嵌入的描述檔轉換時只看它是不是線性;亮度與傳遞函數一律照 sRGB 算(GIMP 用描述檔本身的曲線與原色)。
//! - 感知(perceptual)與非線性(non-linear)在內建 sRGB 是同一條曲線,這裡只有線性與非線性兩種。
//! - 降低精度不做抖色(GIMP 的對話框可選,預設也是不抖色)。
//! - 通道與圖層遮罩一律是 8 位元,不跟著轉。
//! - 16 位元與浮點影像只支援線性光合成,感知合成的影像不能轉過去。

use std::sync::Arc;

use gimp_engine::{BlendSpace, ColorModel, EngineError, Precision, Rect, Result, TransferFunction};
use rayon::prelude::*;

use crate::apply::Work;
use crate::state::State;

fn refuse<T>(why: &str) -> Result<T> {
    Err(EngineError::NotAllowed(why.into()))
}

fn to_linear(v: f64) -> f64 {
    let a = v.abs();
    (if a <= 0.040_45 { a / 12.92 } else { ((a + 0.055) / 1.055).powf(2.4) }).copysign(v)
}

fn to_srgb(v: f64) -> f64 {
    let a = v.abs();
    (if a <= 0.003_130_8 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 }).copysign(v)
}

/// 一種儲存方式:精度,以及顏色通道在記憶體裡是不是 sRGB 編碼值(浮點一律存線性值)。
#[derive(Clone, Copy)]
struct Storage {
    precision: Precision,
    encoded: bool,
}

impl Storage {
    fn of(state: &State) -> Self {
        let float = state.format.is_float();
        Self { precision: state.format.precision, encoded: !float && state.color_space.transfer != TransferFunction::Linear }
    }

    fn bytes(self) -> usize {
        match self.precision {
            Precision::U8 => 4,
            Precision::U16 => 8,
            _ => 16,
        }
    }

    /// 一個像素 → 線性光的非預乘 RGBA。
    fn read(self, px: &[u8]) -> [f64; 4] {
        std::array::from_fn(|c| {
            let v = match self.precision {
                Precision::U8 => px[c] as f64 / 255.0,
                Precision::U16 => u16::from_le_bytes([px[c * 2], px[c * 2 + 1]]) as f64 / 65535.0,
                _ => f32::from_le_bytes([px[c * 4], px[c * 4 + 1], px[c * 4 + 2], px[c * 4 + 3]]) as f64,
            };
            if c < 3 && self.encoded { to_linear(v) } else { v }
        })
    }

    fn write(self, px: &mut [u8], v: [f64; 4]) {
        for c in 0..4 {
            let v = if c < 3 && self.encoded { to_srgb(v[c]) } else { v[c] };
            match self.precision {
                Precision::U8 => px[c] = (v.clamp(0.0, 1.0) * 255.0).round() as u8,
                Precision::U16 => px[c * 2..c * 2 + 2].copy_from_slice(&((v.clamp(0.0, 1.0) * 65535.0).round() as u16).to_le_bytes()),
                _ => {
                    let f = match self.precision {
                        Precision::F16 => crate::fcomp::quantize_half(v as f32),
                        Precision::U32 => (v as f32).clamp(0.0, 1.0),
                        _ => v as f32,
                    };
                    px[c * 4..c * 4 + 4].copy_from_slice(&f.to_le_bytes());
                }
            }
        }
    }
}

/// 把所有圖層的像素從目前的儲存方式改成 `to`,顏色先經 `map`(線性光)。
fn rewrite(work: &mut Work, to: Storage, map: impl Fn([f64; 4]) -> [f64; 4] + Sync) {
    let from = Storage::of(&work.state);
    let ids: Vec<_> = work.state.layers.iter().map(|l| l.id).collect();
    for id in ids {
        let layer = work.state.layer_mut(id).expect("listed");
        let tiles: Vec<_> = layer
            .tiles
            .par_iter()
            .map(|(coord, tile)| {
                let mut out = vec![0u8; tile.len() / from.bytes() * to.bytes()];
                for (src, dst) in tile.chunks_exact(from.bytes()).zip(out.chunks_exact_mut(to.bytes())) {
                    to.write(dst, map(from.read(src)));
                }
                (*coord, Arc::from(out))
            })
            .collect();
        layer.tiles = tiles.into_iter().collect();
        layer.bpp = to.bytes();
    }
    let size = work.state.size;
    work.mark_dirty(Rect::new(0, 0, size.w, size.h));
    work.mark_structure();
    // 顯示快取的像素格式可能變了。
    work.resized = true;
}

fn settled(work: &Work) -> Result<()> {
    if work.state.layers.iter().any(|l| l.floating_of.is_some()) {
        return refuse("anchor the floating selection first");
    }
    Ok(())
}

/// Image > Mode > Grayscale:亮度在線性光下算(`GIMP_RGB_LUMINANCE_*`),再照原本的編碼存回。
pub(crate) fn to_grayscale(work: &mut Work) -> Result<()> {
    settled(work)?;
    if work.state.format.is_gray() {
        return refuse("the image is already grayscale");
    }
    let to = Storage::of(&work.state);
    rewrite(work, to, |[r, g, b, a]| {
        let y = 0.222_504_5 * r + 0.716_878_6 * g + 0.060_616_9 * b;
        [y, y, y, a]
    });
    work.state.colormap = None;
    // RGB 的描述檔對灰階影像無效;改用內建灰階。
    work.state.icc_profile = None;
    work.state.hidden_profile = None;
    work.state.format.model = ColorModel::Gray;
    Ok(())
}

/// Image > Mode > RGB(灰階):像素本來就是 R = G = B。
pub(crate) fn gray_to_rgb(work: &mut Work) -> Result<()> {
    settled(work)?;
    work.state.format.model = ColorModel::Rgb;
    work.state.icc_profile = None;
    work.state.hidden_profile = None;
    work.mark_structure();
    Ok(())
}

/// Image > Precision 與 Encoding:精度與線性 / 非線性。
pub(crate) fn convert_precision(work: &mut Work, precision: Precision, linear: bool) -> Result<()> {
    settled(work)?;
    if work.state.colormap.is_some() {
        return refuse("indexed images are always 8-bit non-linear");
    }
    let mut format = work.state.format;
    format.precision = precision;
    let transfer = if linear { TransferFunction::Linear } else { TransferFunction::Srgb };
    if format == work.state.format && transfer == work.state.color_space.transfer {
        return Ok(());
    }
    if work.state.blend_space != BlendSpace::Linear && (precision != Precision::U8 || linear) {
        return refuse("this precision needs linear-light blending");
    }
    let to = Storage { precision, encoded: !format.is_float() && !linear };
    rewrite(work, to, |v| v);
    work.state.format = format;
    work.state.color_space.transfer = transfer;
    Ok(())
}

/// Image > Color Management > Use sRGB Profile:暫時丟掉描述檔,之後可以還原。
pub(crate) fn use_srgb_profile(work: &mut Work, on: bool) -> Result<()> {
    settled(work)?;
    if on {
        let Some(profile) = work.state.icc_profile.take() else { return Ok(()) };
        work.state.hidden_profile = Some(profile);
    } else {
        let Some(profile) = work.state.hidden_profile.take() else { return Ok(()) };
        work.state.icc_profile = Some(profile);
    }
    work.mark_structure();
    Ok(())
}
