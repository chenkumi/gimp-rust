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
//! 文字沿路徑(`app/path/gimppath-warp.c`,`warp_along`):x 當弧長、y 當法線方向的位移,法線取弧長 ±2 的兩點連線(`DX`),
//! 超過筆劃末端時沿末端切線延伸,多條筆劃依序接續(x 超過一條的長度就扣掉再往下一條)。
//!
//! **未對齊**:
//! - 文字沿路徑:弧長與取點是對攤平後的折線做的(GIMP 用 `gimp_stroke_get_point_at_dist` 以 0.2 的容差內插);
//!   起點之前(弧長 < `DX`)夾在起點而不是讓該點只留下位置。
//! - To Path:曲線擬合在 `trace.rs`(移植 `selection-to-path/fit.c` 的轉角偵測與平滑,擬合本身是自己的 Schneider 版本;
//!   差異寫在該檔頭)。
//! - Stroke Path:線型(端點、轉角、斜接上限、虛線,預設同 `GimpStrokeOptions`:對接端點、斜接轉角、上限 10、實線)取自
//!   `gimp_scan_convert_stroke` 與 cairo 的描線規則,但覆蓋是自己算的(每塊幾何取到邊界的距離,半像素過渡,重疊處取最大),
//!   與 cairo 的邊緣灰階可能差 1–2 級;一律抗鋸齒、像素長寬比固定 1,沒有「用繪圖工具描」。

use gimp_engine::{PathStroke, Rect, Size};

use crate::selection::Selection;

type P = (f32, f32);

/// 路徑圍成的區域(`gimp_channel_select_path`):even-odd、抗鋸齒。沒有筆劃或結果為空時 `None`。
pub fn to_selection(size: Size, strokes: &[PathStroke]) -> Option<Selection> {
    let polys: Vec<Vec<P>> = strokes.iter().map(PathStroke::flatten).collect();
    Selection::polygons(size, &polys, true)
}

/// 描線的一塊幾何:凸多邊形(線段、斜接/斜切的轉角、方形端點)或圓盤(圓形轉角與端點,半徑是半線寬)。
enum Prim {
    Poly(Vec<P>),
    Disc(P),
}

impl Prim {
    /// 外框 `(x0, y0, x1, y1)`。
    fn bounds(&self, hw: f32) -> (f32, f32, f32, f32) {
        match self {
            Prim::Disc(c) => (c.0 - hw, c.1 - hw, c.0 + hw, c.1 + hw),
            Prim::Poly(v) => v.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1))),
        }
    }

    /// 像素中心 `p` 的覆蓋(0–1):到邊界的帶號距離(內為負),半個像素的過渡。凸多邊形的距離取各邊所在直線距離的最大值
    /// (轉角外側比真正的歐氏距離小,所以尖角的抗鋸齒稍胖,不影響內部與直邊)。
    fn coverage(&self, p: P, hw: f32) -> f32 {
        let sd = match self {
            Prim::Disc(c) => ((p.0 - c.0).powi(2) + (p.1 - c.1).powi(2)).sqrt() - hw,
            Prim::Poly(v) => {
                let area: f32 = (0..v.len()).map(|i| v[i].0 * v[(i + 1) % v.len()].1 - v[(i + 1) % v.len()].0 * v[i].1).sum();
                let sign = if area >= 0.0 { 1.0 } else { -1.0 };
                (0..v.len())
                    .map(|i| {
                        let (a, b) = (v[i], v[(i + 1) % v.len()]);
                        let e = (b.0 - a.0, b.1 - a.1);
                        let len = (e.0 * e.0 + e.1 * e.1).sqrt().max(1e-9);
                        sign * (e.1 * (p.0 - a.0) - e.0 * (p.1 - a.1)) / len
                    })
                    .fold(f32::MIN, f32::max)
            }
        };
        (0.5 - sd).clamp(0.0, 1.0)
    }
}

fn unit(a: P, b: P) -> Option<P> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).sqrt();
    (len > 1e-6).then_some((dx / len, dy / len))
}

/// 一條線段:`a`、`b` 之間寬 `2 hw` 的長方形。
fn segment_prim(a: P, b: P, d: P, hw: f32) -> Prim {
    let n = (-d.1 * hw, d.0 * hw);
    Prim::Poly(vec![(a.0 + n.0, a.1 + n.1), (b.0 + n.0, b.1 + n.1), (b.0 - n.0, b.1 - n.1), (a.0 - n.0, a.1 - n.1)])
}

/// 頂點 `v` 的轉角(`d0` 進、`d1` 出):圓形 = 圓盤;斜接 = 外側的四邊形,超過斜接上限(斜接長 / 線寬
/// = 1 / sin(夾角 / 2))改成斜切(三角形)。幾乎同向的轉角不需要。
fn join_prim(v: P, d0: P, d1: P, hw: f32, style: &gimp_engine::StrokeStyle) -> Option<Prim> {
    use gimp_engine::StrokeJoin;
    let cross = d0.0 * d1.1 - d0.1 * d1.0;
    let dot = d0.0 * d1.0 + d0.1 * d1.1;
    if cross.abs() < 1e-6 && dot > 0.0 {
        return None;
    }
    if style.join == StrokeJoin::Round {
        return Some(Prim::Disc(v));
    }
    // 向左轉時外側在右邊(法向的反側)。
    let s = if cross > 0.0 { -hw } else { hw };
    let (n0, n1) = ((-d0.1, d0.0), (-d1.1, d1.0));
    let (o0, o1) = ((v.0 + n0.0 * s, v.1 + n0.1 * s), (v.0 + n1.0 * s, v.1 + n1.1 * s));
    let denom = 1.0 + dot;
    if style.join == StrokeJoin::Miter && denom > 1e-6 && 1.0 / ((denom / 2.0).sqrt()) <= style.miter_limit {
        let k = s / denom;
        return Some(Prim::Poly(vec![v, o0, (v.0 + (n0.0 + n1.0) * k, v.1 + (n0.1 + n1.1) * k), o1]));
    }
    Some(Prim::Poly(vec![v, o0, o1]))
}

/// 開放線段末端的端點;`d` 是指向線外的方向。
fn cap_prim(e: P, d: P, hw: f32, cap: gimp_engine::StrokeCap) -> Option<Prim> {
    use gimp_engine::StrokeCap;
    match cap {
        StrokeCap::Butt => None,
        StrokeCap::Round => Some(Prim::Disc(e)),
        StrokeCap::Square => {
            let n = (-d.1 * hw, d.0 * hw);
            let f = (e.0 + d.0 * hw, e.1 + d.1 * hw);
            Some(Prim::Poly(vec![(e.0 + n.0, e.1 + n.1), (f.0 + n.0, f.1 + n.1), (f.0 - n.0, f.1 - n.1), (e.0 - n.0, e.1 - n.1)]))
        }
    }
}

/// 一條折線的描線幾何;`closed` 時最後一點接回第一點(沒有端點,頭尾也有轉角)。
fn line_prims(pts: &[P], closed: bool, hw: f32, style: &gimp_engine::StrokeStyle, out: &mut Vec<Prim>) {
    let n = pts.len();
    let segs: Vec<(P, P, P)> = (0..if closed { n } else { n - 1 }).filter_map(|i| {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        unit(a, b).map(|d| (a, b, d))
    }).collect();
    let Some(first) = segs.first() else { return };
    for &(a, b, d) in &segs {
        out.push(segment_prim(a, b, d, hw));
    }
    for w in segs.windows(2) {
        out.extend(join_prim(w[0].1, w[0].2, w[1].2, hw, style));
    }
    let last = segs[segs.len() - 1];
    if closed {
        out.extend(join_prim(last.1, last.2, first.2, hw, style));
    } else {
        out.extend(cap_prim(first.0, (-first.2.0, -first.2.1), hw, style.cap));
        out.extend(cap_prim(last.1, last.2, hw, style.cap));
    }
}

/// 把折線依虛線樣式(實、虛交替的長度,像素)切成許多開放的小段;`closed` 時當作從第一點出發、回到第一點的線。
/// 樣式無效或會切出太多段時回傳 `None`(照實線畫)。
fn dash_pieces(pts: &[P], closed: bool, pattern: &[f32], offset: f32) -> Option<Vec<Vec<P>>> {
    let mut pat = pattern.to_vec();
    if pat.len() % 2 == 1 {
        pat.extend_from_slice(pattern); // cairo:長度是奇數的樣式重複一次
    }
    let total: f32 = pat.iter().sum();
    if pat.iter().any(|v| !v.is_finite() || *v < 0.0) || !(total > 0.0) {
        return None;
    }
    let mut line = pts.to_vec();
    if closed {
        line.push(pts[0]);
    }
    let length: f32 = line.windows(2).map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt()).sum();
    if length / total * pat.len() as f32 > 200_000.0 {
        return None;
    }
    // 位移:先跳進樣式裡。
    let mut idx = 0;
    let mut left = pat[0];
    let mut skip = offset.rem_euclid(total);
    while skip > 0.0 {
        if skip >= left {
            skip -= left;
            idx = (idx + 1) % pat.len();
            left = pat[idx];
        } else {
            left -= skip;
            skip = 0.0;
        }
    }
    let mut pieces: Vec<Vec<P>> = Vec::new();
    let mut cur: Vec<P> = Vec::new();
    for w in line.windows(2) {
        let (a, b) = (w[0], w[1]);
        let Some(d) = unit(a, b) else { continue };
        let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        let mut pos = 0.0;
        while pos < len {
            let step = left.min(len - pos);
            let on = idx % 2 == 0;
            if on && cur.is_empty() {
                cur.push((a.0 + d.0 * pos, a.1 + d.1 * pos));
            }
            pos += step;
            left -= step;
            if on {
                cur.push((a.0 + d.0 * pos, a.1 + d.1 * pos));
            }
            if left <= 0.0 {
                if on && !cur.is_empty() {
                    pieces.push(std::mem::take(&mut cur));
                }
                idx = (idx + 1) % pat.len();
                left = pat[idx];
            }
        }
    }
    if !cur.is_empty() {
        pieces.push(cur);
    }
    Some(pieces)
}

/// 沿路徑畫線的覆蓋(寬 `width` 像素),0–255。沒有可畫的線段或結果為空時 `None`。
/// 線型見 [`gimp_engine::StrokeStyle`](端點、轉角、斜接上限、虛線);虛線長度以線寬為單位,且至少以 1 像素計(`gimp_scan_convert_stroke`)。
pub fn stroke_mask(size: Size, strokes: &[PathStroke], width: f32, style: &gimp_engine::StrokeStyle) -> Option<Selection> {
    use gimp_engine::StrokeCap;
    let hw = (width / 2.0).max(0.5);
    let unit_len = width.max(1.0);
    let pattern: Vec<f32> = style.dashes.iter().map(|d| d * unit_len).collect();
    let mut prims: Vec<Prim> = Vec::new();
    for s in strokes {
        let mut pts: Vec<P> = Vec::new();
        for p in s.flatten() {
            if pts.last().is_none_or(|l| (l.0 - p.0).abs() > 1e-4 || (l.1 - p.1).abs() > 1e-4) {
                pts.push(p);
            }
        }
        match pts.len() {
            0 => {}
            // 一個點:圓形端點畫圓點、方形畫方塊(cairo),對接端點什麼也不畫。
            1 => {
                let c = pts[0];
                match style.cap {
                    StrokeCap::Round => prims.push(Prim::Disc(c)),
                    StrokeCap::Square => prims.push(Prim::Poly(vec![(c.0 - hw, c.1 - hw), (c.0 + hw, c.1 - hw), (c.0 + hw, c.1 + hw), (c.0 - hw, c.1 + hw)])),
                    StrokeCap::Butt => {}
                }
            }
            n => {
                let closed = s.closed && n > 2;
                match dash_pieces(&pts, closed, &pattern, style.dash_offset * unit_len).filter(|_| !pattern.is_empty()) {
                    Some(pieces) => {
                        for piece in pieces.iter().filter(|p| p.len() > 1) {
                            line_prims(piece, false, hw, style, &mut prims);
                        }
                    }
                    None => line_prims(&pts, closed, hw, style, &mut prims),
                }
            }
        }
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in &prims {
        let b = p.bounds(hw);
        x0 = x0.min(b.0);
        y0 = y0.min(b.1);
        x1 = x1.max(b.2);
        y1 = y1.max(b.3);
    }
    if prims.is_empty() || ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
        return None;
    }
    let clip = |v: f32, hi: u32| v.clamp(0.0, hi as f32) as i32;
    let (ax0, ay0) = (clip((x0 - 1.0).floor(), size.w), clip((y0 - 1.0).floor(), size.h));
    let (ax1, ay1) = (clip((x1 + 1.0).ceil(), size.w), clip((y1 + 1.0).ceil(), size.h));
    if ax1 <= ax0 || ay1 <= ay0 {
        return None;
    }
    let area = Rect::new(ax0, ay0, (ax1 - ax0) as u32, (ay1 - ay0) as u32);
    let w = area.w as usize;
    let mut buf = vec![0u8; w * area.h as usize];
    for prim in &prims {
        let b = prim.bounds(hw);
        let (px0, px1) = (((b.0 - 1.0).floor() as i32).max(area.x), ((b.2 + 1.0).ceil() as i32).min(ax1));
        let (py0, py1) = (((b.1 - 1.0).floor() as i32).max(area.y), ((b.3 + 1.0).ceil() as i32).min(ay1));
        for y in py0..py1 {
            for x in px0..px1 {
                let cov = (prim.coverage((x as f32 + 0.5, y as f32 + 0.5), hw) * 255.0 + 0.5) as u8;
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

/// Select > To Path:選取範圍的輪廓擬合成封閉的貝茲筆劃(外圈與洞各一條),見 [`crate::trace`]。
pub fn from_selection(sel: &Selection, o: &gimp_engine::command::TraceOptions) -> Vec<PathStroke> {
    sel.outline().iter().filter_map(|l| crate::trace::trace_loop(l, o)).collect()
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


/// 沿路徑彎曲時取法線用的弧長間距(`gimppath-warp.c` 的 `DX`)。
const WARP_DX: f32 = 2.0;

/// 筆劃攤平成折線(封閉的接回起點),附累積弧長。
fn polyline(stroke: &PathStroke) -> (Vec<P>, Vec<f32>) {
    let n = stroke.nodes.len();
    let mut pts = Vec::new();
    if n > 0 {
        pts.push(stroke.nodes[0].pos);
    }
    let segs = if stroke.closed { n } else { n.saturating_sub(1) };
    for i in 0..segs {
        let (a, b) = (&stroke.nodes[i], &stroke.nodes[(i + 1) % n]);
        let (c0, c1) = (a.handle_out, b.handle_in);
        let d = |p: P, q: P| ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt();
        let steps = (((d(a.pos, c0) + d(c0, c1) + d(c1, b.pos)) / 2.0).ceil() as usize).clamp(1, 512);
        for k in 1..=steps {
            let t = k as f32 / steps as f32;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            pts.push((
                w[0] * a.pos.0 + w[1] * c0.0 + w[2] * c1.0 + w[3] * b.pos.0,
                w[0] * a.pos.1 + w[1] * c0.1 + w[2] * c1.1 + w[3] * b.pos.1,
            ));
        }
    }
    let mut acc = vec![0.0];
    for w in pts.windows(2) {
        acc.push(acc.last().unwrap() + ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt());
    }
    (pts, acc)
}

/// 弧長 `d`(夾在 0..總長)上的點。
fn point_at(line: &(Vec<P>, Vec<f32>), d: f32) -> P {
    let (pts, acc) = line;
    let d = d.clamp(0.0, *acc.last().unwrap_or(&0.0));
    let i = acc.partition_point(|&a| a < d).clamp(1, pts.len().saturating_sub(1).max(1));
    if pts.len() < 2 {
        return pts.first().copied().unwrap_or((0.0, 0.0));
    }
    let (l0, l1) = (acc[i - 1], acc[i]);
    let t = if l1 > l0 { (d - l0) / (l1 - l0) } else { 0.0 };
    (pts[i - 1].0 + (pts[i].0 - pts[i - 1].0) * t, pts[i - 1].1 + (pts[i].1 - pts[i - 1].1) * t)
}

/// `gimp_path_warp_point`:把 `(x, y)`(文字的座標)彎到目標路徑上。
fn warp_point(lines: &[(Vec<P>, Vec<f32>)], mut x: f32, y: f32, y_offset: f32) -> P {
    let mut line = None;
    for (i, l) in lines.iter().enumerate() {
        let len = *l.1.last().unwrap_or(&0.0);
        line = Some((l, len));
        if x < len || i + 1 == lines.len() {
            break;
        }
        x -= len;
    }
    let Some((l, len)) = line else { return (0.0, 0.0) };
    let zero = point_at(l, x.min(len));
    if x + WARP_DX >= len {
        // 超過末端:沿末端切線延伸。
        let end = point_at(l, len);
        let minus = point_at(l, len - WARP_DX);
        let (dx, dy) = (end.0 - minus.0, end.1 - minus.1);
        let n = dx.hypot(dy);
        if n < 0.01 {
            return end;
        }
        let (tx, ty, nx, ny) = (dx / n, dy / n, -dy / n, dx / n);
        return (end.0 + tx * (x - len) + nx * (y - y_offset), end.1 + ty * (x - len) + ny * (y - y_offset));
    }
    let (minus, plus) = (point_at(l, x - WARP_DX), point_at(l, x + WARP_DX));
    let (dx, dy) = (plus.0 - minus.0, plus.1 - minus.1);
    let n = dx.hypot(dy);
    if n < 0.01 {
        return zero;
    }
    (zero.0 - dy / n * (y - y_offset), zero.1 + dx / n * (y - y_offset))
}

/// 文字沿路徑(`gimp_path_warp_path`):`text` 的每個錨點與控制柄都彎到 `target` 上。`target` 沒有筆劃時失敗。
pub fn warp_along(target: &[PathStroke], text: &mut [PathStroke], y_offset: f32) -> gimp_engine::Result<()> {
    let lines: Vec<_> = target.iter().filter(|s| !s.nodes.is_empty()).map(polyline).collect();
    if lines.is_empty() {
        return Err(gimp_engine::EngineError::NotAllowed("the path has no strokes".into()));
    }
    for s in text {
        for n in &mut s.nodes {
            for p in [&mut n.pos, &mut n.handle_in, &mut n.handle_out] {
                *p = warp_point(&lines, p.0, p.1, y_offset);
            }
        }
    }
    Ok(())
}
