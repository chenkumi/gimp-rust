//! 顏色面板的另外兩種選色器:色輪與水彩。
//!
//! 移植自 GIMP(GPL-3.0-or-later)`modules/gimpcolorwheel.c`(`compute_triangle`、`compute_sv`、`compute_v`)與
//! `modules/color-selector-water.c`(`calc`、`add_pigment`)。
//! 差異:色輪固定尺寸(呼叫端給邊長),環寬照 GIMP 的比例 10 / 100;水彩在 sRGB 值上運算(GIMP 同),不轉到影像色彩空間。

use std::f64::consts::{FRAC_PI_3, PI, TAU};

type P = (f64, f64);

/// 色輪中心、內外半徑。
fn radii(size: f64) -> (f64, f64, f64) {
    let outer = size / 2.0;
    (outer, outer - size * 0.1, outer)
}

/// 三角形的三個頂點:純色相、黑、白(螢幕座標,y 向下)。`hue` 是 0..1。
pub fn triangle(size: f64, hue: f64) -> [P; 3] {
    let (c, inner, _) = radii(size);
    let at = |angle: f64| (c + angle.cos() * inner, c - angle.sin() * inner);
    let a = hue * TAU;
    [at(a), at(a + 2.0 * FRAC_PI_3), at(a + 4.0 * FRAC_PI_3)]
}

pub fn in_ring(size: f64, x: f64, y: f64) -> bool {
    let (c, inner, outer) = radii(size);
    let d = (x - c).hypot(y - c);
    d >= inner && d <= outer
}

/// `compute_v`:點的角度就是色相(0..1)。
pub fn hue_at(size: f64, x: f64, y: f64) -> f64 {
    let (c, _, _) = radii(size);
    let angle = (c - y).atan2(x - c);
    (if angle < 0.0 { angle + 2.0 * PI } else { angle }) / TAU
}

/// `compute_sv`:點在三角形裡(或外面最近的合理處)的飽和度與明度。
pub fn sv_at(size: f64, hue: f64, x: f64, y: f64) -> (f64, f64) {
    let (c, _, _) = radii(size);
    let [h, s, v] = triangle(size, hue).map(|(px, py)| (px - c, c - py));
    let (x, y) = (x - c, c - y);
    let along = |a: P, b: P| (((x - a.0) * (b.0 - a.0) + (y - a.1) * (b.1 - a.1)) / ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2))).clamp(0.0, 1.0);
    if v.0 * (x - s.0) + v.1 * (y - s.1) < 0.0 {
        return (1.0, along(s, h));
    }
    if h.0 * (x - s.0) + h.1 * (y - s.1) < 0.0 {
        return (0.0, along(s, v));
    }
    let val = ((x - s.0) * (h.1 - v.1) - (y - s.1) * (h.0 - v.0)) / ((v.0 - s.0) * (h.1 - v.1) - (v.1 - s.1) * (h.0 - v.0));
    if val <= 0.0 {
        return (0.0, 0.0);
    }
    let val = val.min(1.0);
    let sat = if (h.1 - v.1).abs() < (h.0 - v.0).abs() { (x - s.0 - val * (v.0 - s.0)) / (val * (h.0 - v.0)) } else { (y - s.1 - val * (v.1 - s.1)) / (val * (h.1 - v.1)) };
    (sat.clamp(0.0, 1.0), val)
}

pub fn hsv_to_rgb(h: f64, s: f64, v: f64) -> [f64; 3] {
    let h = (h.fract() + 1.0).fract() * 6.0;
    let f = |n: f64| {
        let k = (n + h) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

/// 色相、飽和度、明度(各 0..1);灰色的色相是 0。
pub fn rgb_to_hsv([r, g, b]: [f64; 3]) -> [f64; 3] {
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    if d <= 0.0 {
        return [0.0, 0.0, max];
    }
    let h = if max == r { (g - b) / d } else if max == g { 2.0 + (b - r) / d } else { 4.0 + (r - g) / d };
    [(h / 6.0 + 1.0).fract(), d / max, max]
}

/// 色輪的圖(RGBA,邊長 `size`):色相環,裡面是目前色相的 S/V 三角形(RGB 在三個頂點之間線性內插),
/// 並在兩個標記處畫小圈。
pub fn wheel_image(size: u32, [hue, sat, val]: [f64; 3]) -> Vec<u8> {
    let n = f64::from(size);
    let (c, inner, outer) = radii(n);
    let [h, s, v] = triangle(n, hue);
    let det = (s.1 - v.1) * (h.0 - v.0) + (v.0 - s.0) * (h.1 - v.1);
    let pure = hsv_to_rgb(hue, 1.0, 1.0);
    let byte = |x: f64| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    let ring_mark = {
        let (a, r) = (hue * TAU, (inner + outer) / 2.0);
        (c + a.cos() * r, c - a.sin() * r)
    };
    let sv_mark = (s.0 + (v.0 - s.0) * val + (h.0 - v.0) * val * sat, s.1 + (v.1 - s.1) * val + (h.1 - v.1) * val * sat);
    let mut out = vec![0u8; (size * size * 4) as usize];
    for (i, px) in out.chunks_exact_mut(4).enumerate() {
        let (x, y) = ((i as u32 % size) as f64 + 0.5, (i as u32 / size) as f64 + 0.5);
        let mark = [ring_mark, sv_mark].iter().any(|m| ((x - m.0).hypot(y - m.1) - 4.0).abs() < 0.8);
        let rgb = if mark {
            Some(if val > 0.5 && !in_ring(n, x, y) { [0.0; 3] } else { [1.0; 3] })
        } else if in_ring(n, x, y) {
            Some(hsv_to_rgb(hue_at(n, x, y), 1.0, 1.0))
        } else {
            // 重心座標:純色、黑、白。
            let a = ((s.1 - v.1) * (x - v.0) + (v.0 - s.0) * (y - v.1)) / det;
            let b = ((v.1 - h.1) * (x - v.0) + (h.0 - v.0) * (y - v.1)) / det;
            let w = 1.0 - a - b;
            (a >= 0.0 && b >= 0.0 && w >= 0.0).then(|| pure.map(|p| p * a + w))
        };
        if let Some(rgb) = rgb {
            px.copy_from_slice(&[byte(rgb[0]), byte(rgb[1]), byte(rgb[2]), 255]);
        }
    }
    out
}

/// `calc`:水彩盤在 `(x, y)`(各 0..1)的一個通道,`angle` 是 0 / 120 / 240(紅 / 綠 / 藍)。值域約 0..256。
fn calc(x: f64, y: f64, angle: f64) -> f64 {
    let (s, c) = (2.0 * angle.to_radians().sin() * 256.0, 2.0 * angle.to_radians().cos() * 256.0);
    128.0 + (x - 0.5) * c - (y - 0.5) * s
}

pub fn water_image(w: u32, h: u32) -> Vec<u8> {
    (0..w * h)
        .flat_map(|i| {
            let (x, y) = (f64::from(i % w) / f64::from(w), f64::from(i / w) / f64::from(h));
            let c = |angle| calc(x, y, angle).clamp(0.0, 255.0) as u8;
            [c(0.0), c(120.0), c(240.0), 255]
        })
        .collect()
}

/// `add_pigment`:把 `(x, y)` 的顏料以分量 `much` 混進 `rgb`(相乘);`erase` 時朝白色退。
pub fn add_pigment(rgb: [f64; 3], erase: bool, x: f64, y: f64, much: f64) -> [f64; 3] {
    let mut out = rgb;
    for (value, angle) in out.iter_mut().zip([0.0, 120.0, 240.0]) {
        *value = if erase { 1.0 - (1.0 - *value) * (1.0 - much) } else { *value * (1.0 - (1.0 - calc(x, y, angle) / 256.0) * much) }.clamp(0.0, 1.0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_triangle_corners_are_the_pure_hue_black_and_white() {
        let [h, s, v] = triangle(200.0, 0.0);
        for (p, want) in [(h, (1.0, 1.0)), (s, (0.0, 0.0)), (v, (0.0, 1.0))] {
            let (sat, val) = sv_at(200.0, 0.0, p.0, p.1);
            assert!((val - want.1).abs() < 1e-6 && (val == 0.0 || (sat - want.0).abs() < 1e-6), "{p:?}: {sat} {val}");
        }
        assert!((hue_at(200.0, 100.0, 5.0) - 0.25).abs() < 1e-9, "straight up is a quarter turn");
        assert_eq!(rgb_to_hsv(hsv_to_rgb(0.6, 0.5, 0.8)).map(|x| (x * 1000.0).round()), [600.0, 500.0, 800.0]);
    }

    #[test]
    fn pigment_darkens_and_erasing_goes_to_white() {
        let red_side = add_pigment([1.0, 1.0, 1.0], false, 1.0, 0.5, 1.0);
        assert!(red_side[0] == 1.0 && red_side[1] < 0.1, "{red_side:?}");
        assert_eq!(add_pigment([0.2, 0.4, 0.6], true, 0.0, 0.0, 1.0), [1.0; 3]);
    }
}
