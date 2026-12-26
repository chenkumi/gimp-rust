//! Colors > Components 的 Decompose / Compose(移植自 `plug-ins/common/{decompose,compose}.c`,
//! GPL-3.0-or-later)。
//!
//! 每個分量把它的範圍線性對到 0–255 的灰階。與原版的差異:只處理 8-bit;Compose 的來源是目前影像的圖層
//! (由上到下依序是各分量),原版可挑任何影像;Registration color、Recompose 與「256」以外的取樣選項未做。

use crate::fcomp::{decode, encode};

/// 對話框的順序(`decompose-type` 的值)。
pub(crate) const KINDS: [(&str, &[&str]); 10] = [
    ("RGB", &["red", "green", "blue"]),
    ("RGBA", &["red", "green", "blue", "alpha"]),
    ("Alpha", &["alpha"]),
    ("HSV", &["hue", "saturation", "value"]),
    ("HSL", &["hue", "saturation", "lightness"]),
    ("CMYK", &["cyan", "magenta", "yellow", "black"]),
    ("LAB", &["L", "A", "B"]),
    ("LCH", &["L", "C", "H"]),
    ("YCbCr470", &["luma-y470", "blueness-cb470", "redness-cr470"]),
    ("YCbCr709", &["luma-y709", "blueness-cb709", "redness-cr709"]),
];

const D50: [f32; 3] = [0.964_22, 1.0, 0.825_21];

fn hue(r: f32, g: f32, b: f32, max: f32, d: f32) -> f32 {
    if d <= 0.0 {
        return 0.0;
    }
    let h = if max == r { (g - b) / d } else if max == g { 2.0 + (b - r) / d } else { 4.0 + (r - g) / d };
    (h / 6.0).rem_euclid(1.0)
}

fn lab_f(t: f32) -> f32 {
    if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 }
}

fn lab_f_inverse(f: f32) -> f32 {
    let t = f * f * f;
    if t > 216.0 / 24389.0 { t } else { (116.0 * f - 16.0) * 27.0 / 24389.0 }
}

fn to_lab(r: f32, g: f32, b: f32) -> [f32; 3] {
    let (r, g, b) = (decode(r), decode(g), decode(b));
    let x = 0.436_074_7 * r + 0.385_064_9 * g + 0.143_080_4 * b;
    let y = 0.222_504_5 * r + 0.716_878_6 * g + 0.060_616_9 * b;
    let z = 0.013_932_2 * r + 0.097_104_5 * g + 0.714_173_3 * b;
    let [fx, fy, fz] = [lab_f(x / D50[0]), lab_f(y / D50[1]), lab_f(z / D50[2])];
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn from_lab([l, a, b]: [f32; 3]) -> [f32; 3] {
    let fy = (l + 16.0) / 116.0;
    let [x, y, z] = [lab_f_inverse(fy + a / 500.0) * D50[0], lab_f_inverse(fy) * D50[1], lab_f_inverse(fy - b / 200.0) * D50[2]];
    [
        encode((3.133_856_1 * x - 1.616_866_7 * y - 0.490_614_6 * z).clamp(0.0, 1.0)),
        encode((-0.978_768_4 * x + 1.916_141_5 * y + 0.033_454 * z).clamp(0.0, 1.0)),
        encode((0.071_945_3 * x - 0.228_991_4 * y + 1.405_242_7 * z).clamp(0.0, 1.0)),
    ]
}

fn luma(kind: usize) -> (f32, f32) {
    if kind == 9 { (0.2126, 0.0722) } else { (0.299, 0.114) }
}

/// 一個像素的各分量,都對到 0..1。
fn split_pixel(kind: usize, [r, g, b, a]: [f32; 4]) -> [f32; 4] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    match kind {
        0 | 1 => [r, g, b, a],
        2 => [a, 0.0, 0.0, 0.0],
        3 => [hue(r, g, b, max, d), if max > 0.0 { d / max } else { 0.0 }, max, 0.0],
        4 => {
            let l = (max + min) / 2.0;
            let s = if d <= 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
            [hue(r, g, b, max, d), s, l, 0.0]
        }
        5 => {
            let k = 1.0 - max;
            let c = |v: f32| if k < 1.0 { (1.0 - v - k) / (1.0 - k) } else { 0.0 };
            [c(r), c(g), c(b), k]
        }
        6 => {
            let [l, x, y] = to_lab(r, g, b);
            [l / 100.0, (x + 127.5) / 255.0, (y + 127.5) / 255.0, 0.0]
        }
        7 => {
            let [l, x, y] = to_lab(r, g, b);
            [l / 100.0, x.hypot(y) / 200.0, y.atan2(x).to_degrees().rem_euclid(360.0) / 360.0, 0.0]
        }
        _ => {
            let (kr, kb) = luma(kind);
            let y = kr * r + (1.0 - kr - kb) * g + kb * b;
            [y, (b - y) / (2.0 * (1.0 - kb)) + 0.5, (r - y) / (2.0 * (1.0 - kr)) + 0.5, 0.0]
        }
    }
}

/// `split_pixel` 的反向。
fn join_pixel(kind: usize, v: [f32; 4]) -> [f32; 4] {
    let from_hue = |h: f32, c: f32, m: f32| {
        let channel = |n: f32| {
            let k = (n + h * 6.0).rem_euclid(6.0);
            m + c * (1.0 - (k.min(4.0 - k).clamp(0.0, 1.0)))
        };
        [channel(5.0), channel(3.0), channel(1.0), 1.0]
    };
    match kind {
        0 => [v[0], v[1], v[2], 1.0],
        1 => v,
        2 => [0.0, 0.0, 0.0, v[0]],
        3 => {
            let c = v[2] * v[1];
            from_hue(v[0], c, v[2] - c)
        }
        4 => {
            let c = (1.0 - (2.0 * v[2] - 1.0).abs()) * v[1];
            from_hue(v[0], c, v[2] - c / 2.0)
        }
        5 => [(1.0 - v[0]) * (1.0 - v[3]), (1.0 - v[1]) * (1.0 - v[3]), (1.0 - v[2]) * (1.0 - v[3]), 1.0],
        6 | 7 => {
            let (a, b) = if kind == 6 {
                (v[1] * 255.0 - 127.5, v[2] * 255.0 - 127.5)
            } else {
                let (s, c) = (v[2] * 360.0).to_radians().sin_cos();
                (v[1] * 200.0 * c, v[1] * 200.0 * s)
            };
            let [r, g, b] = from_lab([v[0] * 100.0, a, b]);
            [r, g, b, 1.0]
        }
        _ => {
            let (kr, kb) = luma(kind);
            let (y, cb, cr) = (v[0], v[1] - 0.5, v[2] - 0.5);
            let r = y + 2.0 * (1.0 - kr) * cr;
            let b = y + 2.0 * (1.0 - kb) * cb;
            [r, (y - kr * r - kb * b) / (1.0 - kr - kb), b, 1.0]
        }
    }
}

fn to8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// 每個分量一張灰階(RGBA8,不透明)。
pub(crate) fn split(rgba: &[u8], kind: usize) -> Vec<Vec<u8>> {
    let count = KINDS[kind].1.len();
    let mut planes = vec![Vec::with_capacity(rgba.len()); count];
    for p in rgba.chunks_exact(4) {
        let v = split_pixel(kind, [p[0], p[1], p[2], p[3]].map(|c| f32::from(c) / 255.0));
        for (plane, value) in planes.iter_mut().zip(v) {
            let g = to8(value);
            plane.extend([g, g, g, 255]);
        }
    }
    planes
}

/// `planes` 依 `KINDS[kind]` 的順序,取紅色版當灰階值。
pub(crate) fn join(planes: &[Vec<u8>], kind: usize) -> Vec<u8> {
    let pixels = planes.first().map_or(0, |p| p.len() / 4);
    (0..pixels)
        .flat_map(|i| {
            let v = std::array::from_fn(|c| planes.get(c).map_or(0.0, |p| f32::from(p[i * 4]) / 255.0));
            join_pixel(kind, v).map(to8)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_model_round_trips() {
        let source = [200u8, 30, 90, 255, 0, 0, 0, 255, 255, 255, 255, 255, 12, 250, 130, 255];
        for kind in [0, 1, 3, 4, 5, 6, 7, 8, 9] {
            let back = join(&split(&source, kind), kind);
            // Lab / LCh 的分量只有 8 位元,接近 0 的色版(sRGB 曲線最陡處)誤差較大。
            let limit = if kind == 6 || kind == 7 { 16 } else { 3 };
            assert!(source.iter().zip(&back).all(|(a, b)| a.abs_diff(*b) <= limit), "{}: {back:?}", KINDS[kind].0);
        }
        // YCbCr 的灰色:色度是中間值。
        assert_eq!(split(&[100, 100, 100, 255], 8)[1][0], 128);
    }
}
