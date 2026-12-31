//! 變形結果的範圍(`GimpTransformResize`)。移植自 GIMP `app/core/gimp-transform-resize.c`
//! (`gimp_transform_resize_boundary`、`_adjust`、`_crop` 與各 `find_*_rectangle`;GPL-3.0-or-later)。

use gimp_engine::Rect;
use gimp_engine::command::TransformResize;

const EPSILON: f64 = 0.00000001;

type P = (f64, f64);

/// `source`:變形前的範圍(文件座標);`corners`:它的四角變形後的位置,依左上、右上、右下、左下。
pub(crate) fn boundary(source: Rect, corners: [P; 4], resize: TransformResize) -> Rect {
    let (x1, y1, x2, y2) = match resize {
        TransformResize::Clip => return source,
        TransformResize::Adjust => adjust(&corners),
        TransformResize::Crop => crop(corners, 0.0),
        TransformResize::CropWithAspect => crop(corners, source.w as f64 / source.h as f64),
    };
    Rect::new(x1, y1, (x2 - x1).max(1) as u32, (y2 - y1).max(1) as u32)
}

fn adjust(points: &[P; 4]) -> (i32, i32, i32, i32) {
    let (mut lo, mut hi) = (points[0], points[0]);
    for p in &points[1..] {
        lo = (lo.0.min(p.0), lo.1.min(p.1));
        hi = (hi.0.max(p.0), hi.1.max(p.1));
    }
    ((lo.0 + EPSILON).floor() as i32, (lo.1 + EPSILON).floor() as i32, (hi.0 - EPSILON).ceil() as i32, (hi.1 - EPSILON).ceil() as i32)
}

struct Best {
    /// (左上, 右下)。
    found: Option<(P, P)>,
    area: f64,
}

/// 面積最大的內接矩形(邊平行於座標軸);`aspect` 不是 0 時限定寬高比。
fn crop(original: [P; 4], aspect: f64) -> (i32, i32, i32, i32) {
    let a = original.iter().fold((0.0f64, 0.0f64), |a, p| (a.0.min(p.0), a.1.min(p.1)));
    let mut points = original.map(|p| (p.0 - a.0 * 2.0, p.1 - a.1 * 2.0));
    // Jarvis march:把四點排成凸包順序(之後反向)。
    let min = (0..4).fold(0, |m, i| if points[i].1 < points[m].1 { i } else { m });
    points.swap(0, min);
    for i in 1..3 {
        let (mut next, mut theta, mut magnitude) = (3, std::f64::consts::TAU, f64::MAX);
        for j in i..4 {
            let (sx, sy) = (points[j].0 - points[i - 1].0, points[j].1 - points[i - 1].1);
            if sx == 0.0 && sy == 0.0 {
                next = j;
                break;
            }
            let (t, m) = ((-sy).atan2(-sx), sx * sx + sy * sy);
            if t < theta || (t == theta && m < magnitude) {
                (next, theta, magnitude) = (j, t, m);
            }
        }
        points.swap(i, next);
    }
    points.reverse();

    let mut best = Best { found: None, area: 0.0 };
    for p in 0..4 {
        let [a, b, c, d] = std::array::from_fn(|i| points[(p + i) % 4]);
        if aspect != 0.0 {
            maximum_aspect(&mut best, &points, aspect, a, b, c, d);
        } else {
            three_point(&mut best, &points, a, b, c, d);
            three_point_corner(&mut best, &points, a, b, c, d);
            two_point(&mut best, &points, a, b, c, d);
            three_point_triangle(&mut best, &points, a, b, c, d);
        }
    }
    let Some((lo, hi)) = best.found.filter(|_| best.area != 0.0) else { return adjust(&original) };
    let back = |v: f64, shift: f64| (v + shift * 2.0) as i32;
    (back((lo.0 + 0.5).floor(), a.0), back((lo.1 + 0.5).floor(), a.1), back((hi.0 - 0.5).ceil(), a.0), back((hi.1 - 0.5).ceil(), a.1))
}

fn intersect(a: P, b: P, c: P, d: P) -> Option<P> {
    let (a1, b1) = (b.1 - a.1, a.0 - b.0);
    let c1 = a1 * a.0 + b1 * a.1;
    let (a2, b2) = (d.1 - c.1, c.0 - d.0);
    let c2 = a2 * c.0 + b2 * c.1;
    let det = a1 * b2 - a2 * b1;
    (det != 0.0).then_some(((b2 * c1 - b1 * c2) / det, (a1 * c2 - a2 * c1) / det))
}

/// 直線 a-b 與通過 c 的鉛直線 / 水平線的交點。
fn intersect_x(a: P, b: P, c: P) -> Option<P> {
    intersect(a, b, c, (c.0, c.1 + 1.0))
}

fn intersect_y(a: P, b: P, c: P) -> Option<P> {
    intersect(a, b, c, (c.0 + 1.0, c.1))
}

/// 點在多邊形內(邊上也算)。
fn inside(points: &[P; 4], p: P) -> bool {
    let mut odd = false;
    for i in 0..4 {
        let (a, b) = (points[i], points[(i + 1) % 4]);
        let (a1, b1) = (b.1 - a.1, a.0 - b.0);
        let on_line = (a1 * a.0 + b1 * a.1 - (a1 * p.0 + b1 * p.1)).abs() < EPSILON;
        if on_line && (a.0.min(b.0)..=a.0.max(b.0)).contains(&p.0) && (a.1.min(b.1)..=a.1.max(b.1)).contains(&p.1) {
            return true;
        }
        if p.1 > a.1.min(b.1) && p.1 <= a.1.max(b.1) && p.0 <= a.0.max(b.0) && a.1 != b.1 {
            let x = (p.1 - a.1) * (b.0 - a.0) / (b.1 - a.1) + a.0;
            if a.0 == b.0 || p.0 <= x {
                odd = !odd;
            }
        }
    }
    odd
}

/// 包住四個點的矩形若整個在多邊形內且面積不小於目前的,換成它。
fn add(best: &mut Best, points: &[P; 4], a: P, b: P, c: P, d: P) {
    let all = [a, b, c, d];
    let lo = all.iter().fold((f64::MAX, f64::MAX), |m, p| (m.0.min(p.0), m.1.min(p.1)));
    let hi = all.iter().fold((f64::MIN, f64::MIN), |m, p| (m.0.max(p.0), m.1.max(p.1)));
    if [lo, (hi.0, lo.1), hi, (lo.0, hi.1)].iter().all(|&p| inside(points, p)) {
        let area = (hi.0 - lo.0) * (hi.1 - lo.1);
        if best.area <= area {
            (best.found, best.area) = (Some((lo, hi)), area);
        }
    }
}

fn three_point(best: &mut Best, points: &[P; 4], a: P, b: P, c: P, d: P) {
    let mut chain = |first: Option<P>, second: fn(P, P, P) -> Option<P>, l2: (P, P), third: fn(P, P, P) -> Option<P>, l3: (P, P)| {
        if let Some(i1) = first
            && let Some(i2) = second(l2.0, l2.1, i1)
            && let Some(i3) = third(l3.0, l3.1, i2)
        {
            add(best, points, i3, i3, i1, i1);
        }
    };
    chain(intersect_x(b, c, a), intersect_y, (c, d), intersect_x, (d, a));
    chain(intersect_y(b, c, a), intersect_x, (c, d), intersect_y, (d, a));
    chain(intersect_x(d, c, a), intersect_y, (c, b), intersect_x, (b, a));
    chain(intersect_y(d, c, a), intersect_x, (c, b), intersect_y, (b, a));
}

fn three_point_corner(best: &mut Best, points: &[P; 4], a: P, b: P, c: P, d: P) {
    let mut chain = |first: Option<P>, second: fn(P, P, P) -> Option<P>, l2: (P, P)| {
        if let Some(i1) = first
            && let Some(i2) = second(l2.0, l2.1, i1)
        {
            add(best, points, a, a, i1, i2);
        }
    };
    chain(intersect_x(b, c, a), intersect_y, (c, d));
    chain(intersect_y(b, c, a), intersect_x, (c, d));
    chain(intersect_x(c, d, a), intersect_y, (b, c));
    chain(intersect_y(c, d, a), intersect_x, (b, c));
}

fn two_point(best: &mut Best, points: &[P; 4], a: P, b: P, c: P, d: P) {
    add(best, points, a, a, c, c);
    add(best, points, b, b, d, d);
    if let (Some(i1), Some(i2)) = (intersect_x(c, b, a), intersect_y(c, b, a)) {
        let mid = ((i1.0 + i2.0) / 2.0, (i1.1 + i2.1) / 2.0);
        add(best, points, a, a, mid, mid);
    }
}

fn three_point_triangle(best: &mut Best, points: &[P; 4], a: P, b: P, c: P, d: P) {
    let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    for (i1, i2) in [
        (intersect_x(b, c, mid), intersect_y(a, d, mid)),
        (intersect_y(b, c, mid), intersect_x(a, d, mid)),
        (intersect_x(a, d, mid), intersect_y(b, c, mid)),
        (intersect_y(a, d, mid), intersect_x(b, c, mid)),
    ] {
        if let (Some(i1), Some(i2)) = (i1, i2) {
            add(best, points, mid, mid, i1, i2);
        }
    }
}

fn maximum_aspect(best: &mut Best, points: &[P; 4], aspect: f64, a: P, b: P, c: P, d: P) {
    for (i1, edges) in [
        (intersect_x(b, c, a), [(d, a), (a, b), (c, d)]),
        (intersect_y(b, c, a), [(d, a), (a, b), (c, d)]),
        (intersect_x(c, d, a), [(d, a), (a, b), (b, c)]),
        (intersect_y(c, d, a), [(d, a), (a, b), (b, c)]),
    ] {
        let Some(i1) = i1 else { continue };
        for sign in [1.0, -1.0] {
            let i2 = (i1.0 + sign * aspect, i1.1 + 1.0);
            for (from, to) in edges {
                if let Some(i3) = intersect(from, to, i1, i2) {
                    add(best, points, i1, i3, i1, i3);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 期望值是把 GIMP 的 `gimp_transform_resize_crop` 原始 C 編譯後的輸出:120×60 的長方形繞 (50, 50) 旋轉,
    /// (角度, 寬高比 0 = 不限, x, y, 寬, 高)。這個演算法找到的不一定是面積最大的矩形;照樣移植。
    #[test]
    fn crop_rectangles_match_gimp() {
        let reference = [
            (10.0, 0.0, -7, 29, 110, 41),
            (10.0, 2.0, 13, 29, 90, 45),
            (30.0, 0.0, 42, 45, 60, 35),
            (30.0, 2.0, 23, 37, 64, 32),
            (45.0, 0.0, 7, 7, 42, 42),
            (45.0, 2.0, 28, 42, 57, 28),
            (60.0, 0.0, 45, 42, 35, 60),
            (60.0, 2.0, 10, 13, 53, 27),
            (80.0, 0.0, 30, -3, 41, 110),
            (80.0, 2.0, 15, -3, 56, 27),
        ];
        for (degrees, aspect, x, y, w, h) in reference {
            let (sin, cos) = (degrees * std::f64::consts::PI / 180.0f64).sin_cos();
            let corners = [(-60.0, -30.0), (60.0, -30.0), (60.0, 30.0), (-60.0, 30.0)].map(|(x, y): (f64, f64)| (50.0 + x * cos - y * sin, 50.0 + x * sin + y * cos));
            let (x1, y1, x2, y2) = crop(corners, aspect);
            assert_eq!((x1, y1, x2 - x1, y2 - y1), (x, y, w, h), "{degrees} degrees, aspect {aspect}");
        }
    }

    #[test]
    fn clip_keeps_the_source_and_adjust_holds_everything() {
        let source = Rect::new(0, 0, 100, 100);
        let r = 50.0 * std::f64::consts::SQRT_2;
        let diamond = [(50.0, 50.0 - r), (50.0 + r, 50.0), (50.0, 50.0 + r), (50.0 - r, 50.0)];
        assert_eq!(boundary(source, diamond, TransformResize::Clip), source);
        assert_eq!(boundary(source, diamond, TransformResize::Adjust), Rect::new(-21, -21, 142, 142));
    }
}
