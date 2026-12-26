//! Filters > Enhance > Wavelet Decompose(移植自 `plug-ins/common/wavelet-decompose.c` 與 GEGL
//! `operations/common/wavelet-blur-1d.c`,GPL-3.0-or-later)。
//!
//! 與原版的差異:只支援 8-bit;選取範圍不限制模糊。

/// `wav_get_mean_pixel_1D`:半徑 `r` 的帽形濾波(1/4、1/2、1/4),邊界夾住;先橫後直,最後量化成 8 位元。
/// 只處理顏色;輸出的 alpha 一律不透明(原版用 `R'G'B' float` 讀寫)。
pub(crate) fn blur(rgba: &[u8], w: usize, h: usize, r: usize) -> Vec<u8> {
    let at = |data: &[[f32; 3]], x: usize, y: usize| data[y * w + x];
    let mean = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| [0, 1, 2].map(|i| 0.25 * a[i] + 0.5 * b[i] + 0.25 * c[i]);
    let source: Vec<[f32; 3]> = rgba.chunks_exact(4).map(|p| [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])]).collect();
    let across: Vec<[f32; 3]> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            mean(at(&source, x.saturating_sub(r), y), at(&source, x, y), at(&source, (x + r).min(w - 1), y))
        })
        .collect();
    (0..w * h)
        .flat_map(|i| {
            let (x, y) = (i % w, i / w);
            let p = mean(at(&across, x, y.saturating_sub(r)), at(&across, x, y), at(&across, x, (y + r).min(h - 1)));
            [(p[0] + 0.5) as u8, (p[1] + 0.5) as u8, (p[2] + 0.5) as u8, 255]
        })
        .collect()
}

/// `grain-extract-legacy`:`in - layer + 128`,alpha 留底下圖層的。
pub(crate) fn extract(base: &[u8], layer: &[u8]) -> Vec<u8> {
    base.chunks_exact(4)
        .zip(layer.chunks_exact(4))
        .flat_map(|(a, b)| {
            let d = |i: usize| (i32::from(a[i]) - i32::from(b[i]) + 128).clamp(0, 255) as u8;
            [d(0), d(1), d(2), a[3]]
        })
        .collect()
}
