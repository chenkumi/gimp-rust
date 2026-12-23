//! 繪圖模式(GIMP 的 `paint-mode`)的合成,移植自 GIMP(GPL-3.0-or-later):
//! `app/operations/layer-modes/gimp-layer-modes.c`(每個模式的 `paint_composite_mode` 都是 union、合成空間是線性 RGB、
//! 混合空間:Multiply / Darken / Lighten 線性,Screen / Overlay / Difference 感知)、
//! `gimpoperationlayermode-composite.c`(`composite_union`)、`gimpoperationbehind.c`。
//! `Normal` 走原本的整數路徑,不經這裡。感知混合的文件(`Light::Off`)整個在編碼值上算,與圖層合成一致。

use gimp_engine::command::PaintMode;

use crate::composite::blend_fn;
use crate::fcomp;
use crate::linear::{self, Light};

/// 儲存的像素位元組(RGBA8 / RGBA16 / RGBA f32,由長度決定)→ 合成空間的非預乘 RGBA。
pub(crate) fn read(light: Light, px: &[u8]) -> [f32; 4] {
    std::array::from_fn(|c| match px.len() {
        4 if c < 3 && light.on() => linear::decode(light, px[c]),
        4 => px[c] as f32 / 255.0,
        8 => {
            let v = u16::from_le_bytes([px[c * 2], px[c * 2 + 1]]);
            if c < 3 && light.on() { linear::decode16(light, v) } else { v as f32 / 65535.0 }
        }
        _ => f32::from_le_bytes([px[c * 4], px[c * 4 + 1], px[c * 4 + 2], px[c * 4 + 3]]),
    })
}

fn write(light: Light, px: &mut [u8], v: [f32; 4]) {
    for c in 0..4 {
        match px.len() {
            4 if c < 3 && light.on() => px[c] = linear::encode(light, v[c]),
            4 => px[c] = (v[c].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            8 => {
                let n = if c < 3 && light.on() { linear::encode16(light, v[c]) } else { (v[c].clamp(0.0, 1.0) * 65535.0 + 0.5) as u16 };
                px[c * 2..c * 2 + 2].copy_from_slice(&n.to_le_bytes());
            }
            _ => px[c * 4..c * 4 + 4].copy_from_slice(&v[c].to_le_bytes()),
        }
    }
}

/// `src`(合成空間,`a` = 已含覆蓋率與不透明度的 alpha)以 `mode` 畫到 `old` 上。
pub(crate) fn over(mode: PaintMode, light: Light, old: [f32; 4], src: [f32; 4], a: f32) -> [f32; 4] {
    let da = old[3];
    if a <= 0.0 {
        return old;
    }
    if mode == PaintMode::Behind {
        let oa = da + (1.0 - da) * a;
        let c = |i: usize| (old[i] * da + src[i] * a * (1.0 - da)) / oa.max(1e-6);
        return [c(0), c(1), c(2), oa];
    }
    let oa = a + (1.0 - a) * da;
    let ratio = a / oa.max(1e-6);
    let c = |i: usize| {
        let comp = match mode.blend() {
            Some((blend, true)) if light.on() => fcomp::decode(blend_fn(blend, fcomp::encode(old[i]), fcomp::encode(src[i]))),
            Some((blend, _)) => blend_fn(blend, old[i], src[i]),
            None => src[i],
        };
        ratio * (da * (comp - src[i]) + src[i] - old[i]) + old[i]
    };
    [c(0), c(1), c(2), oa]
}

/// 非 Normal 圖層疊到下方(`composite_mode` 是 clip-to-backdrop):只改顏色,alpha 不動;`a` 含覆蓋率與不透明度。
pub(crate) fn clipped(mode: PaintMode, light: Light, dst: &mut [u8], src: &[u8], opacity: f32) {
    let (old, src) = (read(light, dst), read(light, src));
    let a = src[3] * opacity;
    if a <= 0.0 || old[3] <= 0.0 {
        return;
    }
    let c = |i: usize| {
        let comp = match mode.blend() {
            Some((blend, true)) if light.on() => fcomp::decode(blend_fn(blend, fcomp::encode(old[i]), fcomp::encode(src[i]))),
            Some((blend, _)) => blend_fn(blend, old[i], src[i]),
            None => src[i],
        };
        old[i] + (comp - old[i]) * a
    };
    write(light, dst, [c(0), c(1), c(2), old[3]]);
}

/// `old` 畫上 `src` 後寫進 `dst`(三者同一種深度;`dst` 可以就是 `old` 的所在)。
pub(crate) fn paint(mode: PaintMode, light: Light, dst: &mut [u8], old: [f32; 4], src: [f32; 4], a: f32) {
    write(light, dst, over(mode, light, old, src, a));
}
