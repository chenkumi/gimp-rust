//! 32 位元浮點文件的合成:累加器是**線性、預乘的 RGBA f32**(不截斷,可超過 1.0),所以沒有 16 位元累加器的量化誤差。
//!
//! 圖層的儲存是線性、非預乘的 RGBA f32(小端,16 位元組一個像素);浮點文件只配線性傳遞函數與線性光合成
//! (`NewDocument` 與 XCF 讀入保證)。模式的公式與 `linear::mode_row16` 相同:Multiply / Darken / Lighten 在線性光,
//! Screen / Difference / Overlay 在 sRGB 編碼空間(GIMP 的混合模式表),編碼對 0..1 之外的值**截斷到 0..1**
//! (未對齊:GIMP 的 babl 對 HDR 值不截斷)。

use gimp_engine::{BlendMode, Rect};

use crate::apply::intersect;
use crate::composite::{Composed, DISPLAY_TILE};
use crate::linear;
use crate::state::{Layer, State, STORE_TILE};

/// 累加器每像素的位元組數(4 個 f32)。
pub(crate) const BPP: usize = 16;

/// f32 → IEEE 754 半精度(四捨五入到最接近的偶數;超出範圍為無限大,NaN 保持 NaN)。
pub(crate) fn f32_to_half(v: f32) -> u16 {
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32;
    let man = b & 0x7f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if man != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 0x1f {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        // 非正規數:補上隱含的 1,右移到半精度的尾數位置後四捨五入。
        let m = man | 0x80_0000;
        let shift = (14 - e) as u32;
        let half = (m >> shift) as u16;
        let rem = m & ((1 << shift) - 1);
        let halfway = 1 << (shift - 1);
        let up = rem > halfway || (rem == halfway && half & 1 == 1);
        return sign | (half + up as u16);
    }
    let half = ((e as u32) << 10 | man >> 13) as u16;
    let rem = man & 0x1fff;
    let up = rem > 0x1000 || (rem == 0x1000 && half & 1 == 1);
    // 進位可能溢位到下一個指數(甚至到無限大),這是正確的結果。
    sign | (half + up as u16)
}

/// 半精度 → f32(精確)。
pub(crate) fn half_to_f32(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = ((h >> 10) & 0x1f) as u32;
    let man = (h & 0x3ff) as u32;
    let bits = match (exp, man) {
        (0, 0) => sign,
        (0, m) => {
            // 非正規數:正規化。
            let shift = m.leading_zeros() - 21;
            sign | ((127 - 15 + 1 - shift) << 23) | (((m << shift) & 0x3ff) << 13)
        }
        (0x1f, m) => sign | 0x7f80_0000 | (m << 13),
        (e, m) => sign | ((e + 127 - 15) << 23) | (m << 13),
    };
    f32::from_bits(bits)
}

/// 量化到半精度可表示的值。
pub(crate) fn quantize_half(v: f32) -> f32 {
    half_to_f32(f32_to_half(v))
}

fn rd(p: &[u8], c: usize) -> f32 {
    f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]])
}

/// 線性 0..1 → sRGB 編碼 0..1(超出範圍截斷)。
pub(crate) fn encode(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// sRGB 編碼 0..1 → 線性。
pub(crate) fn decode(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// 線性 → sRGB 編碼,**不截斷**:超出 0..1 的值以符號對稱的曲線延伸(負值取絕對值再還原正負號)。
/// 非線性浮點文件進出檔案與描述檔轉換時用(合成路徑用上面截斷的版本)。
pub(crate) fn encode_ext(v: f32) -> f32 {
    let a = v.abs();
    (if a <= 0.003_130_8 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 }).copysign(v)
}

/// `encode_ext` 的反函數。
pub(crate) fn decode_ext(v: f32) -> f32 {
    let a = v.abs();
    (if a <= 0.040_45 { a / 12.92 } else { ((a + 0.055) / 1.055).powf(2.4) }).copysign(v)
}

/// 一個 f32 RGBA 緩衝區(小端、非預乘)的色彩通道就地轉換,alpha 不動。
pub(crate) fn map_rgb_f32(data: &mut [u8], f: impl Fn(f32) -> f32) {
    for p in data.chunks_exact_mut(BPP) {
        for c in 0..3 {
            let v = f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]]);
            p[c * 4..c * 4 + 4].copy_from_slice(&f(v).to_le_bytes());
        }
    }
}

/// 一列圖層像素(非預乘 f32)疊到累加器(預乘 f32)。
#[allow(clippy::too_many_arguments)]
fn blend_row(acc: &mut [f32], src: &[u8], opacity: f32, mode: BlendMode, clip: bool, at: (i32, i32), dice: &mut crate::blend::Dice) {
    for (i, (d, s)) in acc.chunks_exact_mut(4).zip(src.chunks_exact(BPP)).enumerate() {
        let sa = rd(s, 3).clamp(0.0, 1.0) * opacity;
        let roll = dice.roll(mode, at.0 + i as i32, at.1);
        if sa <= 0.0 {
            continue;
        }
        let ab = d[3];
        match mode {
            BlendMode::Normal | BlendMode::PassThrough if clip => {
                for c in 0..3 {
                    d[c] = sa * ab * rd(s, c) + d[c] * (1.0 - sa);
                }
            }
            m if crate::blend::changes_alpha(m) => {
                let p = [d[0], d[1], d[2], d[3]];
                d.copy_from_slice(&crate::blend::over_alpha_premultiplied(m, p, std::array::from_fn(|c| rd(s, c)), sa, roll, opacity, true));
            }
            m if crate::blend::is_extended(m) => {
                let cb = std::array::from_fn(|c| if ab > 0.0 { d[c] / ab } else { 0.0 });
                let b = crate::blend::linear(m, cb, std::array::from_fn(|c| rd(s, c)));
                for c in 0..3 {
                    d[c] = sa * ab * b[c] + d[c] * (1.0 - sa);
                }
            }
            BlendMode::Multiply | BlendMode::Screen | BlendMode::Darken | BlendMode::Lighten | BlendMode::Difference | BlendMode::Overlay => {
                // 非 Normal 模式只作用在背景有 alpha 的地方,結果 alpha 不變。
                for c in 0..3 {
                    let cs = rd(s, c);
                    let cb = if ab > 0.0 { d[c] / ab } else { 0.0 };
                    let b = match mode {
                        BlendMode::Multiply => cb * cs,
                        BlendMode::Darken => cb.min(cs),
                        BlendMode::Lighten => cb.max(cs),
                        _ => {
                            let (eb, es) = (encode(cb), encode(cs));
                            decode(match mode {
                                BlendMode::Screen => eb + es - eb * es,
                                BlendMode::Difference => (eb - es).abs(),
                                _ => {
                                    if eb <= 0.5 { 2.0 * eb * es } else { 1.0 - 2.0 * (1.0 - eb) * (1.0 - es) }
                                }
                            })
                        }
                    };
                    d[c] = sa * ab * b + d[c] * (1.0 - sa);
                }
            }
            _ => {
                for c in 0..3 {
                    d[c] = rd(s, c) * sa + d[c] * (1.0 - sa);
                }
                d[3] = sa + ab * (1.0 - sa);
            }
        }
    }
}

fn to_f32(bytes: &[u8]) -> Vec<f32> {
    bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}

fn to_bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

/// 一個圖層疊到累加器上;回傳有沒有疊到東西。
fn blend_layer(acc: &mut [f32], region: Rect, layer: &Layer) -> u32 {
    if !layer.visible || layer.opacity <= 0.0 {
        return 0;
    }
    if let Some(ranges) = &layer.flags.blend_if {
        return blend_if(acc, region, layer, ranges);
    }
    let part = intersect(region, layer.doc_rect());
    if part.is_empty() {
        return 0;
    }
    if let Some(children) = &layer.pass {
        // 穿透群組:內容直接疊在背景上,再依群組的不透明度與遮罩和原本的背景內插(同 `composite::lerp_pass_through`)。
        let backdrop = acc.to_vec();
        let mut n = 1;
        for child in children.iter().rev() {
            n += draw(acc, Some(&backdrop), region, child);
        }
        lerp_pass_through(acc, &backdrop, region, part, layer);
        return n;
    }
    let local = Rect::new(part.x - layer.offset.x, part.y - layer.offset.y, part.w, part.h);
    for coord in Layer::coords_in(local) {
        let masked;
        let tile: &[u8] = match &layer.mask {
            Some(m) if m.show || m.apply => {
                let Some(t) = crate::layermask::composite_tile(layer, m, coord, layer.tiles.get(&coord).map(|t| &t[..])) else { continue };
                masked = t;
                &masked
            }
            _ => match layer.tiles.get(&coord) {
                Some(t) => t,
                None => continue,
            },
        };
        let tr = Layer::tile_rect(coord);
        let p = intersect(local, tr);
        let mut dice = crate::blend::Dice::default();
        for y in p.y..p.y + p.h as i32 {
            let ti = (((y - tr.y) * STORE_TILE as i32 + (p.x - tr.x)) as usize) * BPP;
            let (dx, dy) = (p.x + layer.offset.x - region.x, y + layer.offset.y - region.y);
            let pixel = (dy as u32 * region.w + dx as u32) as usize;
            if crate::blend::has_space_override(layer.blend, &layer.flags) {
                // 浮點文件一定是線性光合成;超出 [0, 1] 的值不截。
                for (d, s) in acc[pixel * 4..(pixel + p.w as usize) * 4].chunks_exact_mut(4).zip(tile[ti..ti + p.w as usize * BPP].chunks_exact(BPP)) {
                    let v = |c: usize| f32::from_le_bytes([s[c * 4], s[c * 4 + 1], s[c * 4 + 2], s[c * 4 + 3]]);
                    let sa = v(3) * layer.opacity.clamp(0.0, 1.0);
                    if sa > 0.0 {
                        let out = crate::blend::over_in_space(layer.blend, &layer.flags, true, [d[0], d[1], d[2], d[3]], [v(0), v(1), v(2)], sa);
                        d.copy_from_slice(&out);
                    }
                }
                continue;
            }
            blend_row(&mut acc[pixel * 4..(pixel + p.w as usize) * 4], &tile[ti..ti + p.w as usize * BPP], layer.opacity.clamp(0.0, 1.0), layer.blend, layer.flags.clip_to_backdrop, (p.x + layer.offset.x, y + layer.offset.y), &mut dice);
        }
    }
    1
}

/// 對應 `composite::fade_clip_base`。
fn fade_clip_base(acc: &mut [f32], region: Rect, base: &Layer, above: &[Layer], fill: u8) {
    let alone = |layer: &Layer| {
        let mut plain = layer.clone();
        (plain.blend, plain.flags.clip_to_backdrop, plain.flags.clip_to_layer) = (BlendMode::Normal, false, false);
        let mut out = vec![0f32; acc.len()];
        blend_layer(&mut out, region, &plain);
        out
    };
    let under = alone(base);
    let mut uncovered = vec![1.0f32; acc.len() / 4];
    for layer in above {
        let shown = alone(layer);
        for (k, p) in uncovered.iter_mut().zip(shown.chunks_exact(4)) {
            *k *= 1.0 - p[3];
        }
    }
    let lost = 1.0 - f32::from(fill) / 255.0;
    for (i, a) in acc.iter_mut().enumerate() {
        *a = (*a - lost * uncovered[i / 4] * under[i]).max(0.0);
    }
}

/// 對應 `composite::draw`。
fn draw(acc: &mut [f32], initial: Option<&[f32]>, region: Rect, layer: &Layer) -> u32 {
    let Some(fill) = layer.flags.knockout else { return blend_layer(acc, region, layer) };
    if !layer.visible {
        return 0;
    }
    let mut plain = layer.clone();
    plain.flags.knockout = None;
    let mut shape = plain.clone();
    (shape.blend, shape.opacity) = (BlendMode::Normal, 1.0);
    (shape.flags.clip_to_backdrop, shape.flags.clip_to_layer) = (false, false);
    let mut alone = vec![0f32; acc.len()];
    blend_layer(&mut alone, region, &shape);
    for (i, a) in acc.iter_mut().enumerate() {
        let k = alone[i | 3] * layer.opacity.clamp(0.0, 1.0);
        *a += (initial.map_or(0.0, |b| b[i]) - *a) * k;
    }
    plain.opacity *= f32::from(fill) / 255.0;
    blend_layer(acc, region, &plain)
}

/// 對應 `composite::blend_if`。
fn blend_if(acc: &mut [f32], region: Rect, layer: &Layer, ranges: &gimp_engine::BlendIf) -> u32 {
    let mut plain = layer.clone();
    plain.flags.blend_if = None;
    let backdrop = acc.to_vec();
    let n = blend_layer(acc, region, &plain);
    if n == 0 {
        return 0;
    }
    let mut alone = vec![0f32; acc.len()];
    (plain.blend, plain.opacity) = (BlendMode::Normal, 1.0);
    (plain.flags.clip_to_backdrop, plain.flags.clip_to_layer) = (false, false);
    blend_layer(&mut alone, region, &plain);
    let straight = |p: &[f32]| [0, 1, 2].map(|c| if p[3] > 0.0 { encode((p[c] / p[3]).clamp(0.0, 1.0)) * 255.0 } else { 0.0 });
    for ((d, bk), own) in acc.chunks_exact_mut(4).zip(backdrop.chunks_exact(4)).zip(alone.chunks_exact(4)) {
        let w = crate::blend::blend_if_weight(ranges, straight(own), straight(bk), bk[3]);
        for (a, b) in d.iter_mut().zip(bk) {
            *a = b + (*a - b) * w;
        }
    }
    n
}

fn lerp_pass_through(acc: &mut [f32], backdrop: &[f32], region: Rect, part: Rect, group: &Layer) {
    let opacity = group.opacity.clamp(0.0, 1.0);
    let mask = group.mask.as_ref().filter(|m| m.apply);
    for y in part.y..part.y + part.h as i32 {
        for x in part.x..part.x + part.w as i32 {
            let w = mask.map_or(opacity, |m| {
                let (lx, ly) = (x - group.offset.x, y - group.offset.y);
                let t = STORE_TILE as i32;
                let tile = m.tiles.get(&gimp_engine::TileCoord { tx: lx.div_euclid(t), ty: ly.div_euclid(t) });
                opacity * tile.map_or(0.0, |v| crate::layermask::get(v, (ly.rem_euclid(t) * t + lx.rem_euclid(t)) as usize))
            });
            let at = ((y - region.y) as usize * region.w as usize + (x - region.x) as usize) * 4;
            for (a, b) in acc[at..at + 4].iter_mut().zip(&backdrop[at..at + 4]) {
                *a = b + (*a - b) * w;
            }
        }
    }
}

/// clip-to-layer 與 intersection:和整數路徑的 `composite::blend_clipped` 同一組算式。
fn blend_clipped(acc: &mut [f32], region: Rect, layer: &Layer) -> u32 {
    let mut union = layer.clone();
    union.flags.clip_to_layer = false;
    union.flags.clip_to_backdrop = false;
    let backdrop = acc.to_vec();
    let n = blend_layer(acc, region, &union);
    let mut alone = vec![0f32; acc.len()];
    union.blend = BlendMode::Normal;
    blend_layer(&mut alone, region, &union);
    let both = layer.flags.clip_to_backdrop;
    let is_union = matches!(layer.blend, BlendMode::Normal);
    for ((d, bk), own) in acc.chunks_exact_mut(4).zip(backdrop.chunks_exact(4)).zip(alone.chunks_exact(4)) {
        let (ab, a) = (bk[3], own[3]);
        for c in 0..3 {
            let mut v = d[c] - bk[c] * (1.0 - a);
            if is_union != !both {
                v += if is_union { -own[c] } else { own[c] } * (1.0 - ab);
            }
            d[c] = v.max(0.0);
        }
        d[3] = if both { a * ab } else { a };
    }
    n
}

/// 對應 `composite::compose_tile`:`start` 與 `snapshot_at` 的語意相同,快照是累加器的 f32 小端位元組。
pub(crate) fn compose_tile(st: &State, tx: u32, ty: u32, start: Option<(usize, &[u8])>, snapshot_at: Option<usize>) -> Composed {
    let (x0, y0) = ((tx * DISPLAY_TILE) as i32, (ty * DISPLAY_TILE) as i32);
    let (w, h) = (DISPLAY_TILE.min(st.size.w - x0 as u32), DISPLAY_TILE.min(st.size.h - y0 as u32));
    let region = Rect::new(x0, y0, w, h);
    let (mut acc, first) = match start {
        Some((p, data)) => (to_f32(data), p),
        None => (vec![0f32; (w * h) as usize * 4], 0),
    };
    let (mut snapshot, mut blends) = (None, 0);
    let mut knockout = crate::composite::Knockout::new(&st.layers);
    let first = if knockout.is_some() { acc.iter_mut().for_each(|v| *v = 0.0); 0 } else { first };
    for (i, layer) in st.layers.iter().rev().enumerate() {
        if i < first {
            continue;
        }
        if snapshot_at == Some(i) {
            snapshot = Some(to_bytes(&acc));
        }
        if !layer.visible {
            continue;
        }
        if layer.flags.clip_to_layer && layer.pass.is_none() {
            blends += blend_clipped(&mut acc, region, layer);
        } else {
            if let Some(k) = &mut knockout {
            k.enter(i, &acc);
        }
        let base = knockout.as_ref().and_then(|k| k.base(layer));
        blends += draw(&mut acc, base, region, layer);
        }
    }
    if snapshot_at == Some(st.layers.len()) {
        snapshot = Some(to_bytes(&acc));
    }
    if let Some((base, fill)) = st.layers.last().and_then(|b| Some((b, b.flags.clip_fill?))) {
        fade_clip_base(&mut acc, region, base, &st.layers[..st.layers.len() - 1], fill);
    }
    // 線性預乘 → sRGB 編碼的 BGRA8 預乘(顯示分塊)。
    let enc = linear::encode_table(linear::Light::Srgb);
    let mut bgra = vec![0u8; acc.len()];
    for (o, a) in bgra.chunks_exact_mut(4).zip(acc.chunks_exact(4)) {
        let alpha = a[3].clamp(0.0, 1.0);
        if alpha <= 0.0 {
            continue;
        }
        let c = |v: f32| (enc[linear::index((v / a[3]).clamp(0.0, 1.0))] as f32 * alpha + 0.5) as u8;
        o.copy_from_slice(&[c(a[2]), c(a[1]), c(a[0]), (alpha * 255.0 + 0.5) as u8]);
    }
    Composed { w, h, bgra: bgra.into(), snapshot, blends }
}

/// 累加器(預乘,線性)→ 非預乘線性 RGBA f32 位元組(`flatten` 的輸出)。
pub(crate) fn unpremultiply(acc: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(acc.len());
    for a in to_f32(acc).chunks_exact(4) {
        let (alpha, k) = (a[3], if a[3] > 0.0 { 1.0 / a[3] } else { 0.0 });
        for v in [a[0] * k, a[1] * k, a[2] * k, alpha] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extended_srgb_curve_is_symmetric_and_does_not_clip() {
        assert!((encode_ext(0.214_041_14) - 0.5).abs() < 1e-6);
        for v in [-2.0f32, -0.5, -0.001, 0.0, 0.002, 0.5, 1.0, 3.0] {
            assert_eq!(encode_ext(-v), -encode_ext(v), "{v}");
            assert!((decode_ext(encode_ext(v)) - v).abs() < 1e-5 * v.abs().max(1.0), "{v}");
        }
        assert!(encode_ext(3.0) > 1.0);
    }

    #[test]
    fn half_conversion_matches_known_ieee_patterns() {
        for (v, bits) in [(1.0f32, 0x3c00u16), (-2.0, 0xc000), (0.1, 0x2e66), (65504.0, 0x7bff), (2f32.powi(-24), 0x0001), (2f32.powi(-14), 0x0400), (70000.0, 0x7c00), (0.0, 0)] {
            assert_eq!(f32_to_half(v), bits, "{v}");
        }
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0x0001), 2f32.powi(-24));
        assert!(half_to_f32(0x7e00).is_nan());
    }

    #[test]
    fn every_finite_half_survives_a_round_trip() {
        for h in 0..=0xffffu16 {
            let f = half_to_f32(h);
            if !f.is_nan() {
                assert_eq!(f32_to_half(f), h, "{h:#06x}");
            }
        }
    }
}
