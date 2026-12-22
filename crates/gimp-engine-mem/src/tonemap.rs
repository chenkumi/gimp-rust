//! 色調映射濾鏡(Fattal 2002、Mantiuk 2006)共用的流程:整層讀成線性 RGBA、交給演算法、轉回圖層的編碼寫回。

use gimp_engine::extension::{PixelBuffer, ProcedureContext};
use gimp_engine::{EngineError, Point, Result, TransferFunction, Value};

use crate::colorprocs::{convert, decode_bytes, encode_tile, Space};

/// 線性 RGB 的亮度係數(`Y` = 色彩空間白點為 D65 時的第二列;各色域的 RGB → XYZ 矩陣)。ICC 描述檔的色域取不到
/// (程序看不到描述檔),照 sRGB 算。
pub(crate) fn luminance_weights(primaries: gimp_engine::Primaries) -> [f32; 3] {
    use gimp_engine::Primaries::*;
    match primaries {
        DisplayP3 => [0.22897, 0.69174, 0.07929],
        AdobeRgb => [0.29734, 0.62736, 0.07529],
        Rec2020 => [0.26270, 0.67800, 0.05930],
        _ => [0.2126, 0.7152, 0.0722],
    }
}

/// `algorithm(線性 RGBA 像素, (寬, 高), 亮度係數, 是否已取消)` 回傳同大小的線性 RGBA(取消時回傳 `None`)。
pub(crate) fn run_whole(
    cx: &mut ProcedureContext<'_>,
    label: &str,
    algorithm: impl FnOnce(&[[f32; 4]], (usize, usize), [f32; 3], &(dyn Fn() -> bool + Sync)) -> Option<Vec<[f32; 4]>>,
) -> Result<Vec<Value>> {
    let layer = cx.layer.ok_or_else(|| EngineError::NotAllowed("a layer is required".into()))?;
    let space = cx.image.layer_color_space(layer)?;
    let stored = if space.transfer == TransferFunction::Linear { Space::Linear } else { Space::NonLinear };
    let weights = luminance_weights(space.primaries);
    let bounds = cx.image.layer_rect(layer)?;
    if bounds.is_empty() {
        return Ok(vec![]);
    }
    (cx.progress)(0.0, label);
    let buf = cx.image.read_region(layer, bounds)?;
    let px: Vec<[f32; 4]> = decode_bytes(buf.format, &buf.data)
        .into_iter()
        .map(|p| {
            let rgb = convert([p[0], p[1], p[2]], stored, Space::Linear);
            [rgb[0], rgb[1], rgb[2], p[3]]
        })
        .collect();
    if (cx.is_cancelled)() {
        return Err(EngineError::Cancelled);
    }
    let out = algorithm(&px, (bounds.w as usize, bounds.h as usize), weights, cx.is_cancelled).ok_or(EngineError::Cancelled)?;
    if (cx.is_cancelled)() {
        return Err(EngineError::Cancelled);
    }
    let out: Vec<[f32; 4]> = out
        .into_iter()
        .map(|[r, g, b, a]| {
            let rgb = convert([r, g, b], Space::Linear, stored);
            [rgb[0], rgb[1], rgb[2], a]
        })
        .collect();
    let buf = PixelBuffer { size: gimp_engine::Size { w: bounds.w, h: bounds.h }, format: buf.format, data: encode_tile(buf.format, &out) };
    cx.image.write_region(layer, Point { x: bounds.x, y: bounds.y }, &buf)?;
    (cx.progress)(1.0, label);
    Ok(vec![])
}

#[cfg(test)]
mod tests {
    use gimp_engine::Primaries;

    #[test]
    fn each_gamut_has_weights_summing_to_one_and_srgb_is_rec709() {
        for p in [Primaries::Srgb, Primaries::DisplayP3, Primaries::AdobeRgb, Primaries::Rec2020] {
            let w = super::luminance_weights(p);
            assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-4, "{p:?} {w:?}");
        }
        assert_eq!(super::luminance_weights(Primaries::Srgb), [0.2126, 0.7152, 0.0722]);
    }
}
