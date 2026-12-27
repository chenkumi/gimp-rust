//! Image > Guides through `Session`: menu commands, the Move tool grabbing guides, guides dragged out of a ruler.

use app_core::tool::{Button, RawPointer, ToolId};
use app_core::{Intent, Session};
use gimp_engine::command::SelectionOp;
use gimp_engine::{Command, Engine, Orientation, Rect};

const H: Orientation = Orientation::Horizontal;
const V: Orientation = Orientation::Vertical;

fn settle(s: &Session) {
    s.host().executor().flush();
    for _ in 0..50 {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn guides(s: &Session) -> Vec<(Orientation, i32)> {
    s.model().guides.iter().map(|g| (g.orientation, g.position)).collect()
}

fn labels(s: &Session) -> Vec<String> {
    let doc = s.engine().documents()[0];
    s.engine().undo_state(doc).unwrap().steps.iter().map(|x| x.label.clone()).collect()
}

fn drag(s: &Session, from: (f32, f32), to: (f32, f32)) {
    let at = |p: (f32, f32), t| RawPointer::mouse(p.0, p.1, t);
    s.pointer_down(&at(from, 0), Button::Primary);
    s.pointer_moved(&at(((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0), 20_000));
    s.pointer_moved(&at(to, 40_000));
    s.pointer_up(&at(to, 60_000), Button::Primary);
    settle(s);
}

#[test]
fn menu_commands_add_guides_inside_the_image_only() {
    let s = Session::new(200, 100);
    s.dispatch(Intent::AddGuide { orientation: V, position: 50 });
    s.dispatch(Intent::AddGuidePercent { orientation: H, percent: 25.0 });
    settle(&s);
    assert_eq!(guides(&s), vec![(V, 50), (H, 25)]);
    // The PDB range is 0..=size; the edge is allowed, one past it is not.
    s.dispatch(Intent::AddGuide { orientation: V, position: 200 });
    settle(&s);
    assert_eq!(guides(&s).len(), 3);
    s.dispatch(Intent::AddGuide { orientation: V, position: 201 });
    s.dispatch(Intent::AddGuide { orientation: H, position: -1 });
    settle(&s);
    assert_eq!(guides(&s).len(), 3);
    assert!(s.model().message.is_some());
    // Percent is truncated to a pixel.
    s.dispatch(Intent::AddGuidePercent { orientation: V, percent: 33.33 });
    settle(&s);
    assert_eq!(guides(&s).last(), Some(&(V, 66)));
}

#[test]
fn guides_from_the_selection_and_remove_all_are_one_undo_step_each() {
    let s = Session::new(200, 100);
    s.dispatch(Intent::GuidesFromSelection);
    settle(&s);
    assert!(guides(&s).is_empty() && s.model().message.is_some(), "no selection, no guides");
    let doc = s.engine().documents()[0];
    s.engine().execute(Command::Select { doc, op: SelectionOp::Replace, shape: gimp_engine::command::SelectionShape::Rect(Rect::new(10, 20, 30, 40)) }).unwrap();
    settle(&s);
    let before = labels(&s).len();
    s.dispatch(Intent::GuidesFromSelection);
    settle(&s);
    // vertical x1, horizontal y1, vertical x2, horizontal y2; the far edges are exclusive bounds.
    assert_eq!(guides(&s), vec![(V, 10), (H, 20), (V, 40), (H, 60)]);
    assert_eq!(labels(&s).len(), before + 1);
    s.dispatch(Intent::RemoveAllGuides);
    settle(&s);
    assert!(guides(&s).is_empty());
    assert_eq!(labels(&s).len(), before + 2);
    s.dispatch(Intent::Undo);
    settle(&s);
    assert_eq!(guides(&s).len(), 4);
}

#[test]
fn the_move_tool_grabs_a_guide_and_dragging_it_out_removes_it() {
    let s = Session::new(200, 100);
    s.dispatch(Intent::AddGuide { orientation: V, position: 50 });
    settle(&s);
    s.set_tool(&ToolId::new("gimp:move"));
    // Within the 8 px snap distance: the guide moves, no layer does.
    let layer_before = s.model().layers.iter().map(|l| l.offset).collect::<Vec<_>>();
    drag(&s, (54.0, 30.0), (80.4, 30.0));
    assert_eq!(guides(&s), vec![(V, 80)]);
    assert_eq!(s.model().layers.iter().map(|l| l.offset).collect::<Vec<_>>(), layer_before);
    assert_eq!(labels(&s).last().map(String::as_str), Some("Move Guide"));
    // Out of reach (9 px): the press goes to the layer instead.
    drag(&s, (90.0, 30.0), (95.0, 30.0));
    assert_eq!(guides(&s), vec![(V, 80)]);
    // Dragged past the image edge: removed.
    drag(&s, (80.0, 30.0), (230.0, 30.0));
    assert!(guides(&s).is_empty());
    assert_eq!(labels(&s).last().map(String::as_str), Some("Remove Guide"));
    // Hidden guides cannot be grabbed.
    s.dispatch(Intent::AddGuide { orientation: V, position: 50 });
    s.dispatch(Intent::ShowGuides(false));
    settle(&s);
    drag(&s, (50.0, 30.0), (70.0, 30.0));
    assert_eq!(guides(&s), vec![(V, 50)]);
}

#[test]
fn the_cursor_near_a_crossing_grabs_both_guides() {
    let s = Session::new(200, 100);
    s.dispatch(Intent::AddGuide { orientation: V, position: 50 });
    s.dispatch(Intent::AddGuide { orientation: H, position: 40 });
    settle(&s);
    s.set_tool(&ToolId::new("gimp:move"));
    drag(&s, (51.0, 41.0), (61.0, 71.0));
    // A guide goes to the pointer position itself (RINT), not by the distance moved.
    assert_eq!(guides(&s), vec![(V, 61), (H, 71)]);
    assert_eq!(labels(&s).last().map(String::as_str), Some("Move Guides"));
}

#[test]
fn a_guide_dragged_out_of_a_ruler_is_created_where_it_lands() {
    let s = Session::new(200, 100);
    s.guide_new_begin(H);
    s.guide_drag_to((10.0, 30.2));
    s.guide_drag_end((10.0, 33.6));
    settle(&s);
    assert_eq!(guides(&s), vec![(H, 34)]);
    assert_eq!(labels(&s).last().map(String::as_str), Some("Add Horizontal Guide"));
    // Released outside the image: nothing is created. Cancelled: nothing either.
    s.guide_new_begin(V);
    s.guide_drag_end((-4.0, 10.0));
    s.guide_new_begin(V);
    s.guide_drag_to((20.0, 10.0));
    s.guide_drag_cancel();
    settle(&s);
    assert_eq!(guides(&s).len(), 1);
}

fn mirror_axes(s: &Session) -> Vec<(Orientation, i32)> {
    s.model().guides.iter().filter(|g| g.style == gimp_engine::GuideStyle::Mirror).map(|g| (g.orientation, g.position)).collect()
}

#[test]
fn mirror_axes_are_guides_the_move_tool_can_drag() {
    use gimp_engine::command::Mirror;
    let s = Session::new(200, 100);
    s.dispatch(Intent::SetMirror(Mirror { vertical: true, ..Default::default() }));
    settle(&s);
    // `gimp_mirror_add_guide`: the middle of the canvas, as an integer position.
    assert_eq!(mirror_axes(&s), vec![(V, 100)]);
    assert_eq!(s.model().mirror.x, 100.0);
    // The point symmetry needs both axes.
    s.dispatch(Intent::SetMirror(Mirror { vertical: true, point: true, x: 100.0, ..Default::default() }));
    settle(&s);
    assert_eq!(mirror_axes(&s), vec![(V, 100), (H, 50)]);
    // The axes make no undo step and do not dirty the document.
    assert!(labels(&s).iter().all(|l| !l.contains("Guide")));
    // The Move tool drags an axis like any guide; the painting follows it.
    s.set_tool(&ToolId::new("gimp:move"));
    drag(&s, (102.0, 20.0), (120.0, 20.0));
    assert_eq!(mirror_axes(&s), vec![(V, 120), (H, 50)]);
    assert_eq!(s.model().mirror.x, 120.0);
    assert!(labels(&s).iter().all(|l| !l.contains("Guide")));
    // Dragged out of the image: the axis goes, and so do the vertical and the point symmetry (`_removed_cb`).
    drag(&s, (120.0, 20.0), (260.0, 20.0));
    let m = s.model().mirror;
    assert!(!m.vertical && !m.point && m.x == 0.0);
    // `gimp_mirror_guide_removed_cb`: the other axis goes too unless its own mirror still needs it.
    assert!(mirror_axes(&s).is_empty());
    // Turning the symmetry off removes the guides it owns.
    s.dispatch(Intent::SetMirror(Mirror::default()));
    settle(&s);
    assert!(mirror_axes(&s).is_empty());
}

fn paint_line(s: &Session, y: f32, xs: (f32, f32)) {
    let at = |x: f32, t| RawPointer::mouse(x, y, t);
    s.pointer_down(&at(xs.0, 0), Button::Primary);
    s.pointer_moved(&at(xs.1, 30_000));
    s.pointer_up(&at(xs.1, 60_000), Button::Primary);
    settle(s);
}

#[test]
fn a_mirror_axis_follows_the_pointer_while_it_is_dragged() {
    use gimp_engine::command::Mirror;
    let s = Session::new(200, 100);
    s.dispatch(Intent::SetMirror(Mirror { vertical: true, ..Default::default() }));
    settle(&s);
    s.set_tool(&ToolId::new("gimp:move"));
    let at = |x: f32, t| RawPointer::mouse(x, 20.0, t);
    s.pointer_down(&at(100.0, 0), Button::Primary);
    s.pointer_moved(&at(130.0, 20_000));
    settle(&s);
    // Still held, and the axis (and the symmetry) is already there.
    assert_eq!(mirror_axes(&s), vec![(V, 130)]);
    assert_eq!(s.model().mirror.x, 130.0);
    s.pointer_up(&at(130.0, 40_000), Button::Primary);
    settle(&s);
    assert_eq!(s.model().mirror.x, 130.0);
    // Escape-like cancel puts it back.
    s.pointer_down(&at(130.0, 0), Button::Primary);
    s.pointer_moved(&at(150.0, 20_000));
    settle(&s);
    assert_eq!(s.model().mirror.x, 150.0);
    s.pointer_lost(&at(150.0, 50_000));
    settle(&s);
    assert_eq!(s.model().mirror.x, 130.0);
}

#[test]
fn tools_snap_to_guides_within_eight_screen_pixels_except_the_move_tool() {
    let s = Session::new(200, 100);
    s.dispatch(Intent::AddGuide { orientation: V, position: 50 });
    s.dispatch(Intent::AddGuide { orientation: H, position: 40 });
    settle(&s);
    let doc = s.engine().documents()[0];
    let base = s.engine().flatten(doc).unwrap().data;
    let flat = || s.engine().flatten(doc).unwrap().data;
    // The flattened image is opaque: "painted" means different from the untouched image.
    let alpha = |d: &[u8], x: usize, y: usize| u8::from(d[(y * 200 + x) * 4..][..4] != base[(y * 200 + x) * 4..][..4]);
    s.set_tool(&ToolId::new("gimp:paintbrush"));
    s.dispatch(Intent::PickBrush("round".into()));
    s.set_tool_option("size", gimp_engine::Value::Float(2.0));
    // x = 53 is 3 px from the vertical guide: the stroke runs along x = 50 instead.
    paint_line(&s, 80.0, (53.0, 53.0));
    let hit = |d: &[u8], x: usize, y: usize| alpha(d, x - 1, y) > 0 || alpha(d, x, y) > 0;
    assert!(hit(&flat(), 50, 80) && !hit(&flat(), 53, 80), "snapped onto the guide");
    // 9 px away: not snapped.
    paint_line(&s, 10.0, (59.0, 59.0));
    assert!(hit(&flat(), 59, 10) && !hit(&flat(), 50, 10));
    // Switched off: not snapped.
    s.dispatch(Intent::SnapToGuides(false));
    paint_line(&s, 90.0, (53.0, 53.0));
    assert!(hit(&flat(), 53, 90) && !hit(&flat(), 50, 90));
}

#[test]
fn snapping_to_the_grid_and_the_canvas_edges_follows_gimps_order_and_ties() {
    use app_core::tool::guides::{snap_point, SnapTo};
    use gimp_engine::{Grid, Size};
    let size = Size { w: 100, h: 60 };
    let grid = Grid { xspacing: 10.0, yspacing: 20.0, xoffset: 3.0, ..Default::default() };
    let on = SnapTo { guides: true, grid: true, canvas: true, path: false, bbox: false, equidistance: false };
    let at = |x, y| snap_point(&data(&grid, size), on, x, y, 4.0, 4.0);
    // Nearest line is offset + RINT((x - offset) / spacing) * spacing.
    assert_eq!(at(14.0, 21.0), (13.0, 20.0, true));
    // Out of reach: not snapped (strictly less than the distance).
    assert_eq!(at(9.0, 10.0), (9.0, 10.0, false));
    assert_eq!(at(17.0, 10.0).2, false, "exactly 4 away is not within reach");
    // The canvas edge (x = 0, y = 0) wins over a grid line only when strictly nearer: 1 vs the line at 3.
    assert_eq!(at(1.0, 1.0), (0.0, 0.0, true));
    // Right and bottom edges are the size itself.
    assert_eq!((at(99.0, 59.0).0, at(99.0, 59.0).1), (100.0, 60.0));
    // A zero spacing means no lines in that direction; switched off means nothing snaps.
    let none = Grid { xspacing: 0.0, yspacing: 0.0, ..grid };
    assert_eq!(snap_point(&data(&none, size), SnapTo { guides: false, grid: true, canvas: false, path: false, bbox: false, equidistance: false }, 14.0, 21.0, 4.0, 4.0).2, false);
    assert_eq!(snap_point(&data(&grid, size), SnapTo { guides: true, grid: false, canvas: false, path: false, bbox: false, equidistance: false }, 14.0, 21.0, 4.0, 4.0).2, false);
    // Off the canvas by more than the snap distance: grid and edges are skipped.
    assert_eq!(snap_point(&data(&grid, size), on, -6.0, 5.0, 4.0, 4.0).2, false);
}

#[test]
fn the_grid_intent_is_one_undo_step_and_the_pencil_snaps_to_it() {
    use gimp_engine::{Grid, GridStyle};
    let s = Session::new(200, 100);
    let g = Grid { style: GridStyle::Intersections, xspacing: 25.0, yspacing: 25.0, xoffset: 0.0, yoffset: 0.0, color: [0; 3], bgcolor: [255; 3] };
    s.dispatch(Intent::SetGrid(g));
    settle(&s);
    assert_eq!(s.model().grid, g);
    assert_eq!(labels(&s).last().map(String::as_str), Some("Grid"));
    s.dispatch(Intent::SetGrid(g));
    settle(&s);
    assert_eq!(labels(&s).iter().filter(|l| *l == "Grid").count(), 1);
    // Off by default; once on, a stroke at x = 53 lands on the line at 50.
    let doc = s.engine().documents()[0];
    let base = s.engine().flatten(doc).unwrap().data;
    let painted = |x: usize, y: usize| {
        let d = s.engine().flatten(doc).unwrap().data;
        [x - 1, x].iter().any(|&x| d[(y * 200 + x) * 4..][..4] != base[(y * 200 + x) * 4..][..4])
    };
    s.set_tool(&ToolId::new("gimp:paintbrush"));
    s.dispatch(Intent::PickBrush("round".into()));
    s.set_tool_option("size", gimp_engine::Value::Float(2.0));
    s.dispatch(Intent::SnapToGrid(true));
    paint_line(&s, 80.0, (53.0, 53.0));
    assert!(painted(50, 75) && !painted(53, 80), "snapped to the grid point (50, 75)");
}

#[test]
fn a_dense_grid_is_drawn_every_nth_line_and_stays_on_the_grid() {
    use app_core::tool::guides::grid_multiplier as m;
    // Far enough apart: untouched. 8 px is the minimum, exactly 8 is enough.
    assert_eq!(m(10.0, 1.0, 8.0), 1);
    assert_eq!(m(8.0, 1.0, 8.0), 1);
    // 10 px grid at 25 % is 2.5 on screen: every 4th line (10 px) makes 10 on screen.
    assert_eq!(m(10.0, 0.25, 8.0), 4);
    // 10 px at 10 %: 1 on screen, needs 8x.
    assert_eq!(m(10.0, 0.1, 8.0), 8);
    // No grid in that direction.
    assert_eq!(m(0.0, 0.1, 8.0), 1);
    // The snapped grid is the drawn one: zoomed out to 25 % a pointer at x = 38 goes to 40 (multiples of 4 * 10).
    use app_core::tool::guides::{snap_point, SnapTo};
    let grid = gimp_engine::Grid { xspacing: 40.0, yspacing: 40.0, ..Default::default() };
    let on = SnapTo { guides: false, grid: true, canvas: false, path: false, bbox: false, equidistance: false };
    assert_eq!(snap_point(&data(&grid, gimp_engine::Size { w: 400, h: 400 }), on, 38.0, 100.0, 32.0, 32.0).0, 40.0);
}

fn data(grid: &gimp_engine::Grid, size: gimp_engine::Size) -> app_core::tool::guides::SnapData<'_> {
    app_core::tool::guides::SnapData { guides: &[], grid, size, path: &[], boxes: &[] }
}

/// `gimp_image_snap_point` 的路徑與圖層邊界:各軸吸附到路徑上最近的點;圖層的邊與中線只在游標落在該軸範圍內才算。
#[test]
fn snaps_to_the_active_path_and_layer_boxes() {
    use app_core::tool::guides::{snap_point, SnapData, SnapTo};
    use gimp_engine::{PathNode, PathStroke, Rect, Size};

    let grid = gimp_engine::Grid::default();
    let node = |x, y| PathNode { pos: (x, y), handle_in: (x, y), handle_out: (x, y) };
    let path = [PathStroke { nodes: vec![node(0.0, 50.0), node(100.0, 50.0)], closed: false }];
    let boxes = [Rect { x: 10, y: 10, w: 20, h: 40 }];
    let data = SnapData { guides: &[], grid: &grid, size: Size { w: 200, h: 200 }, path: &path, boxes: &boxes };
    let off = SnapTo { guides: false, grid: false, canvas: false, path: false, bbox: false, equidistance: false };
    assert_eq!(snap_point(&data, SnapTo { path: true, ..off }, 60.0, 53.0, 8.0, 8.0), (60.0, 50.0, true));
    let bbox = SnapTo { bbox: true, ..off };
    assert_eq!(snap_point(&data, bbox, 22.0, 13.0, 4.0, 4.0), (20.0, 10.0, true), "centre line and top edge");
    assert_eq!(snap_point(&data, bbox, 31.0, 120.0, 4.0, 4.0).2, false, "beside the box on both axes");
}


/// `gimp_image_snap_rectangle` 與 `gimp_image_snap_x` 的等距段:左邊兩個鄰居間隔 20,所以左邊界吸到 60。
#[test]
fn a_dragged_rectangle_snaps_by_its_edges_and_to_equal_gaps() {
    use app_core::tool::guides::{snap_rect, SnapData, SnapTo};
    use gimp_engine::{Grid, Size};
    let grid = Grid::default();
    let boxes = [Rect::new(0, 0, 10, 10), Rect::new(30, 0, 10, 10)];
    let data = SnapData { guides: &[], grid: &grid, size: Size { w: 200, h: 100 }, path: &[], boxes: &boxes };
    let off = SnapTo { guides: false, grid: false, canvas: false, path: false, bbox: false, equidistance: false };
    let equal = SnapTo { equidistance: true, ..off };
    assert_eq!(snap_rect(&data, equal, (62.0, 0.0), (72.0, 10.0), 8.0), (60.0, 0.0));
    // 不同排的圖層不算鄰居。
    assert_eq!(snap_rect(&data, equal, (62.0, 50.0), (72.0, 60.0), 8.0), (62.0, 50.0));
    // 右邊界貼到畫布右緣:矩形整個跟著移。
    assert_eq!(snap_rect(&data, SnapTo { canvas: true, ..off }, (187.0, 40.0), (197.0, 50.0), 8.0), (190.0, 40.0));
}

/// 移動工具用圖層的邊吸附(`gimp_tool_control_set_snap_offsets`),不是用指標。
#[test]
fn the_move_tool_snaps_the_layer_bounds_not_the_pointer() {
    let s = Session::new(200, 100);
    s.dispatch(Intent::AddGuide { orientation: V, position: 250 - 50 });
    s.dispatch(Intent::SnapToCanvas(true));
    settle(&s);
    s.set_tool(&ToolId::new("gimp:move"));
    // 抓在圖層中間拖 196 像素:左邊界離參考線 4 像素,吸到 200。
    drag(&s, (100.0, 50.0), (296.0, 50.0));
    let doc = s.engine().documents()[0];
    let info = s.engine().document(doc).unwrap();
    assert_eq!(info.layers.iter().find(|l| Some(l.id) == info.active_layer).unwrap().offset.x, 200);
}

/// `gimptoolrectangle.c`:拖邊角時吸附的是那個角,不是按下時離角有一段距離的指標。
#[test]
fn resizing_the_crop_frame_snaps_the_corner() {
    let s = Session::new(200, 100);
    s.dispatch(Intent::AddGuide { orientation: V, position: 150 });
    settle(&s);
    s.set_tool(&ToolId::new("gimp:rect-select"));
    drag(&s, (20.0, 20.0), (100.0, 80.0));
    s.set_tool(&ToolId::new("gimp:crop"));
    settle(&s);
    // 在右下角內側 5 像素按下,往右拖到角落離參考線 4 像素:角落吸到 150。
    drag(&s, (95.0, 75.0), (141.0, 75.0));
    s.tool_key(&app_core::tool::KeyEvent { key: app_core::tool::Key::Enter, mods: Default::default(), pressed: true });
    let start = std::time::Instant::now();
    while s.model().image_size == (200, 100) && start.elapsed() < std::time::Duration::from_secs(5) {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(s.model().image_size, (130, 60));
}
