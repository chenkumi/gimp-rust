//! 多邊形選取的光柵化。
//!
//! 對應 GIMP 的 `gimp_channel_select_polygon`(`app/core/gimpchannel-select.c`):`gimp_scan_convert_add_polyline(closed = TRUE)`
//! 後交給 `gimp_scan_convert_render`(`app/core/gimpscanconvert.c`),後者用 cairo 以 **even-odd** 填滿規則畫成單通道遮罩,
//! 抗鋸齒為 `CAIRO_ANTIALIAS_GRAY`,關閉時為 `CAIRO_ANTIALIAS_NONE`。
//!
//! 對齊的部分:填滿規則(even-odd,自我相交處是洞)、起點與終點自動封閉、座標是文件座標(像素邊界,像素 `(x, y)` 佔
//! `[x, x+1) × [y, y+1)`)、不抗鋸齒時以像素中心判斷。
//!
//! **未對齊**:cairo 的灰階抗鋸齒是它自己的掃描轉換器(垂直 15 個子掃描線、水平 256 級的格點),這裡改成垂直 [`SUB_ROWS`]
//! 個子掃描線、水平精確覆蓋,所以邊緣像素的灰階值可能與 GIMP 差 1–2 級;完全在多邊形內或外的像素一致。

use crate::selection::Selection;
use gimp_engine::{Rect, Size};

/// 每個像素列的子掃描線數(同 cairo 的 `GRID_Y`)。
const SUB_ROWS: usize = 15;

/// `(x0, y0, x1, y1)`,保證 `y0 < y1`(水平邊不影響填滿,略過)。
type Edge = (f64, f64, f64, f64);

impl Selection {
    /// 以 even-odd 規則填滿 `points` 圍成的封閉多邊形。少於 3 個有效點、或結果為空時回傳 `None`。
    pub fn polygon(size: Size, points: &[(f32, f32)], antialias: bool) -> Option<Selection> {
        Self::polygons(size, &[points.to_vec()], antialias)
    }

    /// 同 [`polygon`](Self::polygon),但一次填多個封閉輪廓(同一個 even-odd 規則,輪廓可以互為洞;路徑的多個筆劃)。
    /// 少於 3 個有效點的輪廓略過。
    pub fn polygons(size: Size, polys: &[Vec<(f32, f32)>], antialias: bool) -> Option<Selection> {
        let polys: Vec<Vec<(f64, f64)>> = polys
            .iter()
            .map(|p| p.iter().filter(|p| p.0.is_finite() && p.1.is_finite()).map(|p| (p.0 as f64, p.1 as f64)).collect::<Vec<_>>())
            .filter(|p| p.len() >= 3)
            .collect();
        if polys.is_empty() {
            return None;
        }
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in polys.iter().flatten() {
            min_x = min_x.min(p.0);
            min_y = min_y.min(p.1);
            max_x = max_x.max(p.0);
            max_y = max_y.max(p.1);
        }
        // 先裁到畫布,避免座標極大時配置巨大的陣列。
        let clip = |v: f64, hi: u32| v.clamp(0.0, hi as f64);
        let x0 = clip(min_x.floor(), size.w) as i32;
        let y0 = clip(min_y.floor(), size.h) as i32;
        let x1 = clip(max_x.ceil(), size.w) as i32;
        let y1 = clip(max_y.ceil(), size.h) as i32;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let area = Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);

        let mut edges: Vec<Edge> = Vec::new();
        for pts in &polys {
            for i in 0..pts.len() {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                if a.1 == b.1 {
                    continue;
                }
                edges.push(if a.1 < b.1 { (a.0, a.1, b.0, b.1) } else { (b.0, b.1, a.0, a.1) });
            }
        }
        // 每個像素列碰到的邊。
        let mut rows: Vec<Vec<u32>> = vec![Vec::new(); area.h as usize];
        for (i, e) in edges.iter().enumerate() {
            let first = (e.1.floor().max(y0 as f64)) as i32;
            let last = ((e.3.ceil() as i64).min(y1 as i64) - 1) as i32;
            for y in first..=last {
                rows[(y - y0) as usize].push(i as u32);
            }
        }

        Self::from_rows(size, area, move |y, px0, out| {
            let list = &rows[(y - y0) as usize];
            out.fill(0);
            if list.is_empty() {
                return;
            }
            let n = out.len();
            let (left, right) = (px0 as f64, (px0 as usize + n) as f64);
            let subs = if antialias { SUB_ROWS } else { 1 };
            let mut acc = vec![0.0f32; n];
            let mut xs: Vec<f64> = Vec::new();
            for k in 0..subs {
                let ys = y as f64 + (k as f64 + 0.5) / subs as f64;
                xs.clear();
                for &i in list {
                    let e = edges[i as usize];
                    if e.1 <= ys && ys < e.3 {
                        xs.push(e.0 + (ys - e.1) * (e.2 - e.0) / (e.3 - e.1));
                    }
                }
                xs.sort_by(|a, b| a.total_cmp(b));
                for pair in xs.chunks_exact(2) {
                    let (a, b) = (pair[0].max(left), pair[1].min(right));
                    if b <= a {
                        continue;
                    }
                    if antialias {
                        let first = (a.floor() - left) as usize;
                        let last = (((b.ceil() - left) as usize).min(n)).max(first);
                        for i in first..last {
                            let (cell_a, cell_b) = (left + i as f64, left + i as f64 + 1.0);
                            acc[i] += (b.min(cell_b) - a.max(cell_a)).max(0.0) as f32;
                        }
                    } else {
                        // 像素中心 `i + 0.5` 落在 `[a, b)` 內。
                        let first = ((a - 0.5 - left).ceil().max(0.0)) as usize;
                        let last = (((b - 0.5 - left).ceil().max(0.0)) as usize).min(n);
                        for i in first..last {
                            acc[i] = 1.0;
                        }
                    }
                }
            }
            for (o, c) in out.iter_mut().zip(&acc) {
                *o = (c / subs as f32 * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        })
    }
}
