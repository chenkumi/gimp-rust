//! 參考線的挑選與拖曳。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimpimage-pick-item.c` 的 `gimp_image_pick_guide_internal` /
//! `gimp_image_pick_guides`、`app/tools/gimpguidetool.c`(拖曳、放開時的新增 / 移動 / 移除與 Undo 群組)與
//! `app/tools/gimpmovetool.c` `gimp_move_tool_button_press`(移動工具在圖層模式下先挑參考線,距離 =
//! `snap-distance`,預設 8 螢幕像素)。
//!
//! 對齊的行為:拖曳中的位置是 `RINT(座標)`;游標落在影像範圍 `[0, 邊長]` 之外就是「移除」(放開時刪除;新參考線
//! 則不建立);一次可以抓住一條水平與一條垂直(游標靠近交叉處);放開時多條一起移動 / 移除成一個 Undo 步驟
//! 「Move Guides」/「Remove Guides」。
//! 吸附:`app/core/gimpimage-snap.c` 的 `gimp_image_snap_point` 與 `gimp_image_snap_distance`(參考線、格線、畫布
//! 邊緣、作用中路徑、圖層邊界)。`gimp_display_shell_snap_coords` 對每個事件的座標做吸附,但 `gimp_tool_control_set_snap_to(FALSE)` 的
//! 工具(移動、翻轉、顏色選擇、放大鏡、參考線工具)不吸附;預設距離 `snap-distance` = 8 螢幕像素,View > Snap to
//! Guides 預設開。
//! 未對齊:GIMP 在游標離開顯示視窗時也算移除(這裡只看影像範圍);沒有工具的吸附位移 / 矩形吸附(`gimp_image_snap_rectangle`,矩形選取的拖曳邊緣等),所以也沒有等距吸附
//! (GIMP 只在矩形吸附做);
//! 鏡射軸是自訂參考線,不吸附(`gimp_guide_is_custom`)。

use gimp_engine::{Command, DocId, Guide, GuideId, Orientation, Rect, Size};

/// `gimp_image_pick_guide_internal`:`orientation` 為 `None` 時兩種都考慮。GIMP 的清單是新的在前,同距離時先遇到的
/// 贏,所以這裡從最新的往回找。垂直線的距離換算成水平解析度(`epsilon_y / epsilon_x`),兩軸相同時等於原距離。
pub fn pick(guides: &[Guide], x: f64, y: f64, epsilon_x: f64, epsilon_y: f64, orientation: Option<Orientation>) -> Option<GuideId> {
    let mut best = None;
    let mut mindist = f64::MAX;
    for g in guides.iter().rev() {
        if orientation.is_some_and(|o| o != g.orientation) {
            continue;
        }
        match g.orientation {
            Orientation::Horizontal => {
                let dist = (g.position as f64 - y).abs();
                if dist < epsilon_y.min(mindist) {
                    mindist = dist;
                    best = Some(g.id);
                }
            }
            Orientation::Vertical => {
                let dist = (g.position as f64 - x).abs();
                if dist < epsilon_x.min(mindist / epsilon_y * epsilon_x) {
                    mindist = dist * epsilon_y / epsilon_x;
                    best = Some(g.id);
                }
            }
        }
    }
    best
}

/// `gimp_image_pick_guides`:最近的一條水平線與最近的一條垂直線(各自在距離內才算)。
pub fn pick_both(guides: &[Guide], x: f64, y: f64, epsilon: f64) -> Vec<GuideId> {
    [Orientation::Horizontal, Orientation::Vertical].into_iter().filter_map(|o| pick(guides, x, y, epsilon, epsilon, Some(o))).collect()
}

/// `gimp_image_snap_distance`:候選位置在距離內且比目前最近的還近(嚴格小於)才算。
fn snap_distance(unsnapped: f64, nearest: f64, epsilon: f64, mindist: &mut f64, target: &mut f64) -> bool {
    let dist = (nearest - unsnapped).abs();
    if dist < epsilon.min(*mindist) {
        *mindist = dist;
        *target = nearest;
        true
    } else {
        false
    }
}

/// 格線的自動細分(**GIMP 沒有**:`gimp_canvas_grid_draw` 在間距小於 2 螢幕像素時直接不畫):螢幕上的間距
/// `spacing * zoom` 不到 `min_px` 時,把間距乘上最小的整數倍,讓顯示出來的線至少隔 `min_px`。倍數是整數,所以顯示
/// 的線都落在原格線上。畫面與吸附用同一個倍數,看到的線就是會吸附的線。間距 0(沒有格線)回 1。
pub fn grid_multiplier(spacing: f64, zoom: f64, min_px: f64) -> u32 {
    let on_screen = spacing * zoom;
    if on_screen <= 0.0 || on_screen >= min_px {
        1
    } else {
        ((min_px / on_screen).ceil() as u32).max(1)
    }
}

/// 格線自動細分時,螢幕上至少要隔多少邏輯像素。
pub const GRID_MIN_PX: f64 = 8.0;

/// 吸附的開關(View > Snap to Guides / Grid / Canvas Edges / Active Path / Bounding Boxes)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapTo {
    pub guides: bool,
    pub grid: bool,
    pub canvas: bool,
    pub path: bool,
    pub bbox: bool,
}

impl Default for SnapTo {
    /// GIMP 的預設:只有參考線。
    fn default() -> Self {
        Self { guides: true, grid: false, canvas: false, path: false, bbox: false }
    }
}

/// `gimp_stroke_nearest_point_get`(精度 1 像素):攤平後的折線上離 `p` 最近的點。
fn nearest_on_polyline(points: &[(f32, f32)], closed: bool, p: (f64, f64)) -> Option<(f64, f64)> {
    let at = |i: usize| (points[i].0 as f64, points[i].1 as f64);
    let mut best = (points.len() == 1).then(|| at(0));
    let mut best_d = f64::MAX;
    for i in 0..points.len().saturating_sub(usize::from(!closed)) {
        let (a, b) = (at(i), at((i + 1) % points.len()));
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = dx * dx + dy * dy;
        let t = if len > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0.0, 1.0) } else { 0.0 };
        let q = (a.0 + dx * t, a.1 + dy * t);
        let d = (q.0 - p.0).powi(2) + (q.1 - p.1).powi(2);
        if d < best_d {
            (best, best_d) = (Some(q), d);
        }
    }
    best
}

/// `gimp_image_snap_point` 的候選。`path` 是作用中路徑的筆劃,`boxes` 是可見的頂層圖層外框。
pub struct SnapData<'a> {
    pub guides: &'a [Guide],
    pub grid: &'a gimp_engine::Grid,
    pub size: Size,
    pub path: &'a [gimp_engine::PathStroke],
    pub boxes: &'a [Rect],
}

/// `gimp_image_snap_point`:x、y 各自吸附到最近的候選,依序是一般參考線、格線、畫布邊緣、路徑、圖層邊界,
/// 距離相同時先遇到的贏。回傳 `(x, y, 是否吸附)`。游標在影像外超過一個吸附距離時,格線與畫布邊緣不吸附
/// (GIMP:畫布外的格線看不見;`show_all` 關閉時)。
pub fn snap_point(data: &SnapData, on: SnapTo, x: f64, y: f64, epsilon_x: f64, epsilon_y: f64) -> (f64, f64, bool) {
    let &SnapData { guides, grid, size, path, boxes } = data;
    let (mut mx, mut my) = (f64::MAX, f64::MAX);
    let (mut tx, mut ty) = (x, y);
    let mut snapped = false;
    let (w, h) = (size.w as f64, size.h as f64);
    let off_canvas = x < -epsilon_x || x >= w + epsilon_x || y < -epsilon_y || y >= h + epsilon_y;
    if on.guides {
        for g in guides.iter().filter(|g| g.style != gimp_engine::GuideStyle::Mirror) {
            snapped |= match g.orientation {
                Orientation::Horizontal => snap_distance(y, g.position as f64, epsilon_y, &mut my, &mut ty),
                Orientation::Vertical => snap_distance(x, g.position as f64, epsilon_x, &mut mx, &mut tx),
            };
        }
    }
    if on.grid && !off_canvas {
        if grid.xspacing > 0.0 {
            let nearest = grid.xoffset + ((x - grid.xoffset) / grid.xspacing).round_ties_even() * grid.xspacing;
            snapped |= snap_distance(x, nearest, epsilon_x, &mut mx, &mut tx);
        }
        if grid.yspacing > 0.0 {
            let nearest = grid.yoffset + ((y - grid.yoffset) / grid.yspacing).round_ties_even() * grid.yspacing;
            snapped |= snap_distance(y, nearest, epsilon_y, &mut my, &mut ty);
        }
    }
    if on.canvas && !off_canvas {
        for edge in [0.0, w] {
            snapped |= snap_distance(x, edge, epsilon_x, &mut mx, &mut tx);
        }
        for edge in [0.0, h] {
            snapped |= snap_distance(y, edge, epsilon_y, &mut my, &mut ty);
        }
    }
    if on.path {
        for stroke in path {
            if let Some((nx, ny)) = nearest_on_polyline(&stroke.flatten(), stroke.closed, (x, y)) {
                snapped |= snap_distance(x, nx, epsilon_x, &mut mx, &mut tx);
                snapped |= snap_distance(y, ny, epsilon_y, &mut my, &mut ty);
            }
        }
    }
    if on.bbox {
        for r in boxes {
            let (left, top) = (r.x as f64, r.y as f64);
            let (right, bottom) = (left + r.w as f64, top + r.h as f64);
            // GIMP 以 `(gint)` 截斷後的座標判斷游標是否在這個圖層的範圍內。
            if x.trunc() >= left && x.trunc() <= right {
                for edge in [left, right, (left + right) / 2.0] {
                    snapped |= snap_distance(x, edge, epsilon_x, &mut mx, &mut tx);
                }
            }
            if y.trunc() >= top && y.trunc() <= bottom {
                for edge in [top, bottom, (top + bottom) / 2.0] {
                    snapped |= snap_distance(y, edge, epsilon_y, &mut my, &mut ty);
                }
            }
        }
    }
    (tx, ty, snapped)
}

/// 拖曳中的一條參考線。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DragItem {
    /// `None` = 新參考線(從尺標拖出來)。
    pub id: Option<GuideId>,
    pub orientation: Orientation,
    /// 目前位置;`None` = 在影像範圍外(放開就是移除)。
    pub position: Option<i32>,
    /// 開始時的位置(新參考線沒有)。
    pub old: Option<i32>,
    /// 鏡射軸:拖曳中即時移動(`gimp_guide_set_position` 立即通知對稱),不等放開。
    pub mirror: bool,
}

#[derive(Clone, Debug, Default)]
pub struct GuideDrag {
    pub items: Vec<DragItem>,
}

impl GuideDrag {
    /// `gimp_guide_tool_motion`:位置 = `RINT(座標)`,超出 `[0, 邊長]` = 移除。
    pub fn update(&mut self, pos: (f32, f32), size: Size) {
        for it in &mut self.items {
            let (v, max) = match it.orientation {
                Orientation::Horizontal => (pos.1, size.h as i32),
                Orientation::Vertical => (pos.0, size.w as i32),
            };
            let p = (v as f64).round_ties_even() as i32;
            it.position = (0..=max).contains(&p).then_some(p);
        }
    }

    /// `gimp_guide_tool_halt` 放開的部分:要送給引擎的命令與 Undo 標籤(`None` = 什麼都不用做)。
    /// 只要有一條在範圍外,整組都是移除(GIMP:`remove_guides`);新參考線在範圍外就不建立。
    pub fn finish(&self, doc: DocId) -> Option<(String, Vec<Command>)> {
        let remove = self.items.iter().any(|i| i.position.is_none());
        let mut cmds = Vec::new();
        for it in &self.items {
            match (remove, it.id, it.position) {
                (true, Some(guide), _) => cmds.push(Command::RemoveGuide { doc, guide }),
                (true, None, _) => {}
                (false, Some(guide), Some(position)) => {
                    if it.old != Some(position) {
                        cmds.push(Command::MoveGuide { doc, guide, position });
                    }
                }
                (false, None, Some(position)) => cmds.push(Command::AddGuide { doc, orientation: it.orientation, position }),
                (false, _, None) => {}
            }
        }
        let label = match (cmds.len(), remove) {
            (0, _) => return None,
            (1, _) => String::new(),
            (_, true) => "Remove Guides".into(),
            (_, false) => "Move Guides".into(),
        };
        Some((label, cmds))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(id: u64, orientation: Orientation, position: i32) -> Guide {
        Guide { id: GuideId(id), orientation, position, style: gimp_engine::GuideStyle::Normal }
    }

    #[test]
    fn the_nearest_guide_within_the_distance_is_picked() {
        let guides = [g(1, Orientation::Horizontal, 100), g(2, Orientation::Horizontal, 104), g(3, Orientation::Vertical, 50)];
        // Between the two horizontal guides: 102 is 2 from the first and 2 from the second; the newer one wins a tie.
        assert_eq!(pick(&guides, 0.0, 102.0, 8.0, 8.0, Some(Orientation::Horizontal)), Some(GuideId(2)));
        assert_eq!(pick(&guides, 0.0, 101.0, 8.0, 8.0, Some(Orientation::Horizontal)), Some(GuideId(1)));
        // The distance has to be below the epsilon (strictly).
        assert_eq!(pick(&guides, 0.0, 92.0, 8.0, 8.0, Some(Orientation::Horizontal)), None);
        assert_eq!(pick(&guides, 0.0, 93.0, 8.0, 8.0, Some(Orientation::Horizontal)), Some(GuideId(1)));
        // Both orientations: the closest of either kind.
        assert_eq!(pick(&guides, 49.0, 100.5, 8.0, 8.0, None), Some(GuideId(1)));
        assert_eq!(pick_both(&guides, 49.0, 101.0, 8.0), vec![GuideId(1), GuideId(3)]);
        assert!(pick_both(&guides, 0.0, 0.0, 8.0).is_empty());
    }

    #[test]
    fn a_drag_rounds_and_leaving_the_image_removes() {
        let size = Size { w: 100, h: 50 };
        let item = |id, o, old| DragItem { id, orientation: o, position: old, old, mirror: false };
        let mut d = GuideDrag { items: vec![item(Some(GuideId(1)), Orientation::Horizontal, Some(10))] };
        d.update((5.0, 20.5), size);
        assert_eq!(d.items[0].position, Some(20), "RINT rounds half to even");
        d.update((5.0, 21.5), size);
        assert_eq!(d.items[0].position, Some(22));
        let (label, cmds) = d.finish(DocId(1)).unwrap();
        assert_eq!((label.as_str(), cmds.len()), ("", 1));
        // Back to where it started: nothing to do.
        d.update((5.0, 10.2), size);
        assert!(d.finish(DocId(1)).is_none());
        // Outside the image (even by one pixel) removes it; the edge itself is inside.
        d.update((5.0, 50.0), size);
        assert_eq!(d.items[0].position, Some(50));
        d.update((5.0, 51.0), size);
        assert!(matches!(d.finish(DocId(1)).unwrap().1[..], [Command::RemoveGuide { .. }]));
    }

    #[test]
    fn two_guides_move_or_go_away_together() {
        let size = Size { w: 100, h: 50 };
        let mut d = GuideDrag {
            items: vec![
                DragItem { id: Some(GuideId(1)), orientation: Orientation::Horizontal, position: Some(10), old: Some(10), mirror: false },
                DragItem { id: Some(GuideId(2)), orientation: Orientation::Vertical, position: Some(20), old: Some(20), mirror: false },
            ],
        };
        d.update((30.0, 15.0), size);
        let (label, cmds) = d.finish(DocId(1)).unwrap();
        assert_eq!((label.as_str(), cmds.len()), ("Move Guides", 2));
        // The vertical one leaves the image: both are removed.
        d.update((130.0, 15.0), size);
        let (label, cmds) = d.finish(DocId(1)).unwrap();
        assert_eq!(label, "Remove Guides");
        assert!(cmds.iter().all(|c| matches!(c, Command::RemoveGuide { .. })) && cmds.len() == 2);
        // A new guide that ends outside is simply not created.
        let mut n = GuideDrag { items: vec![DragItem { id: None, orientation: Orientation::Vertical, position: None, old: None, mirror: false }] };
        n.update((-5.0, 0.0), size);
        assert!(n.finish(DocId(1)).is_none());
        n.update((7.0, 0.0), size);
        assert!(matches!(n.finish(DocId(1)).unwrap().1[..], [Command::AddGuide { position: 7, .. }]));
    }
}
