//! 路徑(`GimpPath`):貝茲筆劃的幾何與它跟選取範圍、填色、描線之間的轉換。
//!
//! 來源(GPL-3.0-or-later):`app/path/gimpbezierstroke.c`(`gimp_bezier_stroke_make_bezier`:錨點三元組
//! handle / anchor / handle,第 i 段是三次貝茲 `a.pos, a.handle_out, b.handle_in, b.pos`,封閉時最後一個錨點接回第一個)、
//! `app/core/gimpchannel-select.c`(`gimp_channel_select_path`:整條路徑交給 `gimp_scan_convert_render` 以 even-odd 填,
//! 開放筆劃由 cairo 隱含封閉)、`app/core/gimpscanconvert.c`、`plug-ins/selection-to-path/`(Select > To Path)。
//!
//! 對齊的部分:錨點與控制柄的資料型態與 XCF 一一對應(見 `xcf.rs`);填色是 even-odd、抗鋸齒、開放筆劃視為封閉;
//! 曲線攤平的容差用 cairo 預設的 0.1 像素。
//!
//! **未對齊**:
//! - To Path:GIMP 的 `selection-to-path` 外掛把像素輪廓擬合成樣條曲線;這裡取 `Selection::outline` 的封閉迴圈,
//!   以 Douglas–Peucker(容差 [`TRACE_TOLERANCE`] 像素)簡化成直線段的錨點(沒有控制柄),所以弧形選取範圍會變成多邊形;
//!   矩形等直邊選取範圍的往返是精確的。
//! - Stroke Path:GIMP 的線型預設是對接端點、斜接轉角(`GimpStrokeOptions`),這裡用「到線段的距離」求覆蓋,端點與轉角都是圓的;
//!   沒有虛線、端點與轉角的選項,也沒有「用繪圖工具描」。

use gimp_engine::{PathNode, PathStroke, Rect, Size};

use crate::selection::Selection;

/// 選取範圍轉路徑時輪廓簡化的容差(像素)。
pub const TRACE_TOLERANCE: f32 = 1.0;

type P = (f32, f32);

/// 路徑圍成的區域(`gimp_channel_select_path`):even-odd、抗鋸齒。沒有筆劃或結果為空時 `None`。
pub fn to_selection(size: Size, strokes: &[PathStroke]) -> Option<Selection> {
    let polys: Vec<Vec<P>> = strokes.iter().map(PathStroke::flatten).collect();
    Selection::polygons(size, &polys, true)
}

/// 沿路徑畫線的覆蓋(寬 `width` 像素),0–255。沒有可畫的線段或結果為空時 `None`。
pub fn stroke_mask(size: Size, strokes: &[PathStroke], width: f32) -> Option<Selection> {
    let hw = (width / 2.0).max(0.5);
    let mut segs: Vec<(P, P)> = Vec::new();
    for s in strokes {
        let pts = s.flatten();
        for w in pts.windows(2) {
            segs.push((w[0], w[1]));
        }
        if s.closed && pts.len() > 1 {
            segs.push((pts[pts.len() - 1], pts[0]));
        } else if pts.len() == 1 {
            segs.push((pts[0], pts[0]));
        }
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (a, b) in &segs {
        for p in [a, b] {
            x0 = x0.min(p.0);
            y0 = y0.min(p.1);
            x1 = x1.max(p.0);
            y1 = y1.max(p.1);
        }
    }
    if segs.is_empty() || ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
        return None;
    }
    let reach = hw + 1.0;
    let clip = |v: f32, hi: u32| v.clamp(0.0, hi as f32) as i32;
    let area = Rect::new(clip((x0 - reach).floor(), size.w), clip((y0 - reach).floor(), size.h), 0, 0);
    let (ax1, ay1) = (clip((x1 + reach).ceil(), size.w), clip((y1 + reach).ceil(), size.h));
    if ax1 <= area.x || ay1 <= area.y {
        return None;
    }
    let area = Rect::new(area.x, area.y, (ax1 - area.x) as u32, (ay1 - area.y) as u32);
    let w = area.w as usize;
    let mut buf = vec![0u8; w * area.h as usize];
    for &(a, b) in &segs {
        let (sx0, sy0) = (a.0.min(b.0) - reach, a.1.min(b.1) - reach);
        let (sx1, sy1) = (a.0.max(b.0) + reach, a.1.max(b.1) + reach);
        let (px0, px1) = ((sx0.floor() as i32).max(area.x), (sx1.ceil() as i32).min(ax1));
        let (py0, py1) = ((sy0.floor() as i32).max(area.y), (sy1.ceil() as i32).min(ay1));
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = dx * dx + dy * dy;
        for y in py0..py1 {
            for x in px0..px1 {
                let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                let t = if len2 < 1e-12 { 0.0 } else { (((cx - a.0) * dx + (cy - a.1) * dy) / len2).clamp(0.0, 1.0) };
                let d = ((cx - (a.0 + t * dx)).powi(2) + (cy - (a.1 + t * dy)).powi(2)).sqrt();
                let cov = ((hw + 0.5 - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                let at = (y - area.y) as usize * w + (x - area.x) as usize;
                buf[at] = buf[at].max(cov);
            }
        }
    }
    Selection::from_rows(size, area, |y, x0, row| {
        let at = (y - area.y) as usize * w + (x0 - area.x) as usize;
        row.copy_from_slice(&buf[at..at + row.len()]);
    })
}

/// Douglas–Peucker(開放折線,保留首尾)。
fn simplify(pts: &[P], tol: f32) -> Vec<P> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let (a, b) = (pts[0], pts[pts.len() - 1]);
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).sqrt();
    let dist = |p: P| {
        if len < 1e-6 {
            ((p.0 - a.0).powi(2) + (p.1 - a.1).powi(2)).sqrt()
        } else {
            ((p.0 - a.0) * dy - (p.1 - a.1) * dx).abs() / len
        }
    };
    let (at, far) = pts[1..pts.len() - 1].iter().enumerate().map(|(i, &p)| (i + 1, dist(p))).fold((0, 0.0), |m, c| if c.1 > m.1 { c } else { m });
    if far <= tol {
        return vec![a, b];
    }
    let mut left = simplify(&pts[..=at], tol);
    left.pop();
    left.extend(simplify(&pts[at..], tol));
    left
}

/// 封閉迴圈的簡化:從離第一點最遠的點切成兩條鏈各自簡化。
fn simplify_loop(pts: &[P], tol: f32) -> Vec<P> {
    if pts.len() <= 4 {
        return pts.to_vec();
    }
    let far = (1..pts.len()).max_by(|&i, &j| {
        let d = |k: usize| (pts[k].0 - pts[0].0).powi(2) + (pts[k].1 - pts[0].1).powi(2);
        d(i).total_cmp(&d(j))
    });
    let far = far.expect("more than one point");
    let mut first = simplify(&pts[..=far], tol);
    first.pop();
    let mut second: Vec<P> = pts[far..].to_vec();
    second.push(pts[0]);
    let mut second = simplify(&second, tol);
    second.pop();
    first.extend(second);
    first
}

/// Select > To Path:選取範圍的輪廓變成封閉的直線筆劃(外圈與洞各一條)。
pub fn from_selection(sel: &Selection) -> Vec<PathStroke> {
    sel.outline()
        .iter()
        .filter_map(|l| {
            let pts: Vec<P> = l.iter().map(|p| (p.x as f32, p.y as f32)).collect();
            let pts = simplify_loop(&pts, TRACE_TOLERANCE);
            (pts.len() >= 3).then(|| PathStroke { nodes: pts.into_iter().map(PathNode::corner).collect(), closed: true })
        })
        .collect()
}

pub fn next_id(paths: &[gimp_engine::PathInfo]) -> gimp_engine::PathId {
    gimp_engine::PathId(paths.iter().map(|p| p.id.0).max().map_or(1, |m| m + 1))
}

/// 影像裁切、翻轉、旋轉時,所有路徑的點(錨點與控制柄)跟著 `f` 移動。
pub fn map_all(paths: &mut [gimp_engine::PathInfo], f: impl Fn(P) -> P) {
    for s in paths.iter_mut().flat_map(|p| p.strokes.iter_mut()) {
        for n in &mut s.nodes {
            n.pos = f(n.pos);
            n.handle_in = f(n.handle_in);
            n.handle_out = f(n.handle_out);
        }
    }
}
