//! Colour picker and zoom through `Session` and the tool framework.

use app_core::tool::builtin::{bucket_fill, color_picker, crop_tool, flip_tool, magnify, move_tool, paint, quad_tool, transform_tool};
use app_core::tool::{Button, Dir, Key, KeyEvent, Mods, PointerSource, RawPointer, ToolId, ViewAction};
use app_core::{Session, TileWorker, Viewport};
use gimp_engine::Engine;
use std::time::{Duration, Instant};

fn click(s: &Session, p: (f32, f32)) {
    s.pointer_down(&RawPointer::mouse(p.0, p.1, 0), Button::Primary);
    s.pointer_up(&RawPointer::mouse(p.0, p.1, 30_000), Button::Primary);
}

#[test]
fn the_picker_sets_the_foreground_from_the_composite_without_an_undo_step() {
    let s = Session::new(400, 300);
    s.set_tool(&ToolId::new(color_picker::COLOR_PICKER));
    let before = s.model().revision;
    assert_eq!(s.model().foreground, [0, 0, 0]);
    let flat = s.engine().flatten(s.engine().documents()[0]).unwrap();
    let i = (10 * 400 + 390) * 4;
    let expected = [flat.data[i], flat.data[i + 1], flat.data[i + 2]];
    click(&s, (390.0, 10.0));
    assert_eq!(s.model().foreground, expected);
    s.pump();
    assert_eq!(s.model().revision, before);
    click(&s, (-5.0, 10.0));
    assert_eq!(s.model().foreground, expected, "outside: unchanged");
}

#[test]
fn the_picker_fills_the_info_window_only_when_asked() {
    let s = Session::new(400, 300);
    s.set_tool(&ToolId::new(color_picker::COLOR_PICKER));
    click(&s, (390.0, 10.0));
    s.pump();
    assert!(s.model().tool_info.is_empty());
    s.set_tool_option("use-info-window", gimp_engine::Value::Bool(true));
    click(&s, (390.0, 10.0));
    s.pump();
    let [r, g, b] = s.model().foreground;
    let info = s.model().tool_info.clone();
    assert_eq!(info[0], ("X, Y".to_string(), "390, 10".to_string()));
    assert!(info.contains(&("Hex".to_string(), format!("{r:02x}{g:02x}{b:02x}"))), "{info:?}");
    s.set_tool(&ToolId::new(magnify::MAGNIFY));
    s.pump();
    assert!(s.model().tool_info.is_empty());
}

#[test]
fn a_zoom_click_keeps_the_point_and_a_drag_fills_the_view() {
    let s = Session::new(400, 300);
    s.set_tool(&ToolId::new(magnify::MAGNIFY));
    click(&s, (100.0, 80.0));
    let actions = s.take_view_actions();
    assert_eq!(actions, [ViewAction::ZoomAt { at: (100.0, 80.0), factor: 1.5 }]);
    let mut vp = Viewport::default();
    actions[0].apply(&mut vp, (800.0, 600.0), (400.0, 300.0));
    assert_eq!((vp.zoom, vp.screen_to_image(100.0, 80.0)), (1.5, (100.0, 80.0)));

    let mut vp = Viewport::default();
    ViewAction::ZoomToRect { from: (100.0, 100.0), to: (300.0, 200.0), out: false }.apply(&mut vp, (800.0, 600.0), (400.0, 300.0));
    assert_eq!(vp.zoom, 4.0);
    assert_eq!(vp.screen_to_image(400.0, 300.0), (200.0, 150.0));
}

/// Same level, same revision, every tile already held: the consumer still needs the new list of tiles to draw.
#[test]
fn the_worker_reports_a_changed_set_of_visible_tiles() {
    let s = Session::new(2048, 1536);
    let worker = TileWorker::spawn(s.clone());
    let wait = |vp: Viewport, view: (f32, f32), count: usize| {
        worker.set_view(vp, view);
        let start = Instant::now();
        while !worker.poll().iter().any(|f| f.visible.len() == count) {
            assert!(start.elapsed() < Duration::from_secs(20), "no frame with {count} visible tiles");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let all = (Viewport::default(), (2048.0, 1536.0));
    let corner = (Viewport::default(), (400.0, 300.0));
    wait(all.0, all.1, 12);
    wait(corner.0, corner.1, 1);
    wait(all.0, all.1, 12);
}

#[test]
fn repeated_zoom_out_drags_cannot_push_the_image_out_of_view() {
    let (view, image) = ((800.0, 600.0), (400.0, 300.0));
    let mut vp = Viewport { zoom: 1.0, pan_x: 200.0, pan_y: 150.0 };
    for _ in 0..50 {
        // A small rectangle near the bottom-right corner of the view.
        let (from, to) = (vp.screen_to_image(700.0, 500.0), vp.screen_to_image(760.0, 560.0));
        ViewAction::ZoomToRect { from, to, out: true }.apply(&mut vp, view, image);
    }
    let centre = (vp.pan_x + 200.0 * vp.zoom, vp.pan_y + 150.0 * vp.zoom);
    assert!((0.0..=view.0).contains(&centre.0) && (0.0..=view.1).contains(&centre.1), "{centre:?}");
    ViewAction::ActualSize.apply(&mut vp, view, image);
    assert!(vp.pan_x < view.0 && vp.pan_x + image.0 > 0.0 && vp.pan_y < view.1 && vp.pan_y + image.1 > 0.0);
}

#[test]
fn the_zoom_buttons_keep_a_fitting_image_centred_and_return_to_full_size() {
    let (view, image) = ((800.0, 600.0), (400.0, 300.0));
    // The image sits off-centre but entirely visible.
    let mut vp = Viewport { zoom: 1.0, pan_x: 20.0, pan_y: 30.0 };
    ViewAction::Step { out: false }.apply(&mut vp, view, image);
    assert_eq!(vp.zoom, 1.5);
    assert_eq!(vp.screen_to_image(220.0, 180.0), (200.0, 150.0), "the image centre stays put");
    // Too large to fit: the view centre stays put.
    vp = Viewport { zoom: 4.0, pan_x: -100.0, pan_y: -100.0 };
    let centre = vp.screen_to_image(400.0, 300.0);
    ViewAction::ActualSize.apply(&mut vp, view, image);
    assert_eq!(vp.zoom, 1.0);
    assert_eq!(vp.screen_to_image(400.0, 300.0), centre);
}

#[test]
fn the_pen_eraser_end_switches_to_the_eraser_and_the_tip_switches_back() {
    let s = Session::new(400, 300);
    let press = |source| {
        let raw = RawPointer { source, ..RawPointer::mouse(10.0, 10.0, 0) };
        s.pointer_down(&raw, Button::Primary);
        s.pointer_up(&raw, Button::Primary);
        s.model().tool_id
    };
    let id = |name| Some(ToolId::new(name));
    assert_eq!(press(PointerSource::Eraser), id(paint::ERASER));
    assert_eq!(press(PointerSource::Pen), id(paint::PAINTBRUSH));
    // A tool the user picks while the eraser is active stays.
    press(PointerSource::Eraser);
    s.set_tool(&ToolId::new(magnify::MAGNIFY));
    assert_eq!(press(PointerSource::Pen), id(magnify::MAGNIFY));
}

#[test]
fn the_move_tool_moves_the_active_or_the_picked_layer_in_one_undo_step_each() {
    let s = Session::new(400, 300);
    let settle = || {
        s.host().executor().flush();
        s.pump();
        s.model()
    };
    let offset = |m: &app_core::Model, name: &str| {
        let l = m.layers.iter().find(|l| l.name == name).unwrap();
        (l.offset.x, l.offset.y)
    };
    let active = |m: &app_core::Model| m.layers.iter().find(|l| l.active).unwrap().name.clone();
    s.set_tool(&ToolId::new(move_tool::MOVE));
    s.set_tool_option("move-current", gimp_engine::Value::Bool(true));
    let drag = |from: (f32, f32), to: (f32, f32)| {
        s.pointer_down(&RawPointer::mouse(from.0, from.1, 0), Button::Primary);
        s.pointer_moved(&RawPointer::mouse(to.0, to.1, 10_000));
        s.pointer_up(&RawPointer::mouse(to.0, to.1, 20_000), Button::Primary);
    };
    let arrow = |pressed| s.tool_key(&KeyEvent { key: Key::Arrow(Dir::Right), mods: Mods::default(), pressed });
    drag((0.0, 0.0), (30.0, -20.0));
    // Right away: the arrow must count from the drag even if that has not been applied yet.
    // A held key (two repeats), then its release; zoomed out to 50%, one screen pixel is two image pixels.
    s.set_view_scale(2.0);
    arrow(true);
    arrow(true);
    arrow(false);
    let m = settle();
    assert_eq!((active(&m).as_str(), offset(&m, "Sketch")), ("Sketch", (34, -20)), "the active layer moves");
    assert_eq!(m.undo_label.as_deref(), Some("Move Layer"));
    s.dispatch(app_core::Intent::Undo);
    s.dispatch(app_core::Intent::Undo);
    assert_eq!(offset(&settle(), "Sketch"), (0, 0), "one step for the drag, one for the held key");

    // Picking: the topmost layer with a pixel under the pointer, here the overlay.
    s.set_tool_option("move-current", gimp_engine::Value::Bool(false));
    drag((0.0, 0.0), (5.0, 0.0));
    let m = settle();
    assert_eq!((active(&m).as_str(), offset(&m, "Overlay")), ("Overlay", (5, 0)));
}

#[test]
fn the_flip_tool_flips_on_a_click_or_an_arrow_key() {
    let s = Session::new(400, 300);
    let settle = || {
        s.host().executor().flush();
        s.pump();
        s.model()
    };
    s.set_tool(&ToolId::new(flip_tool::FLIP));
    click(&s, (10.0, 10.0));
    assert_eq!(settle().undo_label.as_deref(), Some("Flip horizontally"));
    s.set_tool_option("flip-type", gimp_engine::Value::String("vertical".into()));
    click(&s, (10.0, 10.0));
    assert_eq!(settle().undo_label.as_deref(), Some("Flip vertically"));
    // An arrow picks its own direction and leaves the option alone.
    s.tool_key(&KeyEvent { key: Key::Arrow(Dir::Left), mods: Mods::default(), pressed: true });
    assert_eq!(settle().undo_label.as_deref(), Some("Flip horizontally"));
}

#[test]
fn the_bucket_fill_tool_fills_on_release_in_one_undo_step() {
    let s = Session::new(400, 300);
    s.set_tool(&ToolId::new(bucket_fill::BUCKET_FILL));
    click(&s, (390.0, 10.0));
    // The fill runs as a background task: wait for its undo step rather than a fixed time.
    let t = std::time::Instant::now();
    while s.model().undo_label.as_deref() != Some("Bucket Fill") && t.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(10));
        s.pump();
    }
    assert_eq!(s.model().undo_label.as_deref(), Some("Bucket Fill"));
}

/// Rotate / Scale: dragging only previews; Enter applies one undo step, Escape and Undo drop what is pending.
#[test]
fn a_transform_drag_is_applied_by_enter() {
    let s = Session::new(400, 300);
    let doc = s.engine().documents()[0];
    let size = || {
        s.host().executor().flush();
        s.pump();
        let l = s.engine().document(doc).unwrap().layers.clone();
        let row = s.model().layers.iter().find(|l| l.active).unwrap().id;
        let l = l.into_iter().find(|l| l.id == row).unwrap();
        (l.offset.x, l.offset.y, l.size.w, l.size.h)
    };
    let steps = || s.engine().undo_state(doc).unwrap().steps.len();
    let key = |key| s.tool_key(&KeyEvent { key, mods: Mods::default(), pressed: true });
    let drag = |from: (f32, f32), to: (f32, f32)| {
        s.pointer_down(&RawPointer::mouse(from.0, from.1, 0), Button::Primary);
        s.pointer_moved(&RawPointer::mouse(to.0, to.1, 10_000));
        s.pointer_up(&RawPointer::mouse(to.0, to.1, 20_000), Button::Primary);
    };
    s.set_tool(&ToolId::new(transform_tool::SCALE));
    s.set_tool_option("frompivot", gimp_engine::Value::Bool(false)); // corner anchored, see the around-center test
    let (before, initial) = (size(), steps());
    // The bottom-right corner to half way: keep aspect is on.
    drag((400.0, 300.0), (200.0, 150.0));
    assert_eq!((size(), steps()), (before, initial), "nothing is applied yet");
    assert!(key(Key::Escape));
    assert!(!key(Key::Enter), "nothing left to apply");
    drag((400.0, 300.0), (200.0, 150.0));
    s.dispatch(app_core::Intent::Undo);
    assert_eq!((size(), steps()), (before, initial), "undo only dropped the pending scale");
    drag((400.0, 300.0), (200.0, 150.0));
    assert!(key(Key::Enter));
    assert_eq!((size(), steps()), ((0, 0, 200, 150), initial + 1));

    // A quarter turn; switching tools applies it.
    s.set_tool(&ToolId::new(transform_tool::ROTATE));
    drag((200.0, 75.0), (100.0, 175.0));
    s.set_tool(&ToolId::new(transform_tool::SCALE));
    assert_eq!((size(), steps()), ((25, -25, 150, 200), initial + 2));
}

/// The typed values, the draggable pivot, and the corner a scale drag takes when it is not on a handle.
#[test]
fn transform_values_can_be_typed() {
    let s = Session::new(400, 300);
    let field = |name: &str| s.tool_fields().into_iter().find(|f| f.name == name).map(|f| f.value);
    let drag = |from: (f32, f32), to: (f32, f32)| {
        s.pointer_down(&RawPointer::mouse(from.0, from.1, 0), Button::Primary);
        s.pointer_moved(&RawPointer::mouse(to.0, to.1, 10_000));
        s.pointer_up(&RawPointer::mouse(to.0, to.1, 20_000), Button::Primary);
    };
    s.set_tool(&ToolId::new(transform_tool::SCALE));
    s.set_tool_option("frompivot", gimp_engine::Value::Bool(false)); // corner anchored, see the around-center test
    assert_eq!((field("width"), field("height")), (Some(400.0), Some(300.0)), "the frame shows before any click");
    // Inside the frame, away from every handle: the bottom right corner is the nearest one.
    drag((300.0, 200.0), (100.0, 50.0));
    assert_eq!((field("width"), field("height")), (Some(200.0), Some(150.0)));
    s.set_tool_field("width", 100.0);
    assert_eq!((field("width"), field("height")), (Some(100.0), Some(75.0)), "keep aspect");
    assert!(s.tool_key(&KeyEvent { key: Key::Escape, mods: Mods::default(), pressed: true }));
    assert_eq!(field("width"), Some(400.0), "back to the untransformed frame");

    s.set_tool(&ToolId::new(transform_tool::ROTATE));
    drag((390.0, 150.0), (390.0, 150.0));
    s.set_tool_field("angle", 30.0);
    assert_eq!((field("angle"), field("center-x"), field("center-y")), (Some(30.0), Some(200.0), Some(150.0)));
    // Dragging the centre moves the pivot and keeps the angle.
    drag((200.0, 150.0), (0.0, 0.0));
    assert_eq!((field("angle"), field("center-x"), field("center-y")), (Some(30.0), Some(0.0), Some(0.0)));
    // Zoomed out to 1/8: the reach is in screen pixels, so 40 image pixels off the centre still grabs it.
    let zoomed = |x: f32, y: f32, at| RawPointer { image_per_screen: 8.0, ..RawPointer::mouse(x, y, at) };
    s.pointer_down(&zoomed(40.0, 0.0, 0), Button::Primary);
    s.pointer_moved(&zoomed(140.0, 0.0, 10_000));
    s.pointer_up(&zoomed(140.0, 0.0, 20_000), Button::Primary);
    assert_eq!((field("angle"), field("center-x"), field("center-y")), (Some(30.0), Some(100.0), Some(0.0)));
}

/// With a selection, Move, Rotate and Scale share one pending transformation: switching between them applies nothing,
/// and the whole chain is one resample and one undo step. Without a selection switching applies (see the test above).
#[test]
fn move_rotate_scale_on_a_selection_make_one_undo_step() {
    let s = Session::new(400, 300);
    let doc = s.engine().documents()[0];
    let settle = || {
        s.host().executor().flush();
        s.pump();
    };
    let steps = || s.engine().undo_state(doc).unwrap().steps.len();
    let key = |key| s.tool_key(&KeyEvent { key, mods: Mods::default(), pressed: true });
    let drag = |from: (f32, f32), to: (f32, f32)| {
        s.pointer_down(&RawPointer::mouse(from.0, from.1, 0), Button::Primary);
        s.pointer_moved(&RawPointer::mouse(to.0, to.1, 10_000));
        s.pointer_up(&RawPointer::mouse(to.0, to.1, 20_000), Button::Primary);
    };
    let field = |name: &str| s.tool_fields().into_iter().find(|f| f.name == name).map(|f| f.value);
    s.dispatch(app_core::Intent::SelectAll);
    s.dispatch(app_core::Intent::SetSelectRadius(100));
    s.dispatch(app_core::Intent::ShrinkSelection); // the selection is (100, 100, 200, 100)
    settle();
    let initial = steps();

    s.set_tool(&ToolId::new(transform_tool::SCALE));
    s.set_tool_option("frompivot", gimp_engine::Value::Bool(false)); // corner anchored, see the around-center test
    s.set_tool_field("width", 100.0); // keep aspect: 100 x 50, the top left stays
    s.set_tool(&ToolId::new(move_tool::MOVE));
    drag((120.0, 120.0), (170.0, 140.0));
    s.set_tool(&ToolId::new(transform_tool::ROTATE));
    settle();
    let info = s.engine().document(doc).unwrap();
    assert!(info.selection_bounds.is_some(), "nothing is applied while switching");
    assert!(!info.layers.iter().any(|l| l.floating));
    assert_eq!(steps(), initial);
    // The rotate tool carries on from the moved, scaled frame: it is centred at (100 + 50 + 50, 100 + 25 + 20).
    assert_eq!((field("center-x"), field("center-y")), (Some(200.0), Some(145.0)));
    s.set_tool_field("angle", 90.0);

    assert!(key(Key::Enter));
    settle();
    assert_eq!(steps(), initial + 1, "move, scale and rotate are one step");
    // One Enter is enough: nothing is left floating, the pixels are on the layer, turned a quarter about (200, 145).
    let info = s.engine().document(doc).unwrap();
    assert!(!info.layers.iter().any(|l| l.floating), "anchored in the same step");
    assert_eq!(steps(), initial + 1, "move, scale, rotate and the anchoring are one step");
    s.dispatch(app_core::Intent::Undo);
    settle();
    assert!(s.engine().document(doc).unwrap().selection_bounds.is_some(), "one undo returns to the selection");
    assert!(!s.engine().document(doc).unwrap().layers.iter().any(|l| l.floating));
}

#[test]
fn deselecting_removes_the_move_tools_selection_frame() {
    let s = Session::new(400, 300);
    let settle = || {
        s.host().executor().flush();
        s.pump();
    };
    s.dispatch(app_core::Intent::SelectAll);
    settle();
    s.set_tool(&ToolId::new(move_tool::MOVE));
    s.pointer_down(&RawPointer::mouse(120.0, 120.0, 0), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(170.0, 140.0, 10_000));
    s.pointer_up(&RawPointer::mouse(170.0, 140.0, 20_000), Button::Primary);
    settle();
    assert!(s.tool_key(&KeyEvent { key: Key::Escape, mods: Mods::default(), pressed: true }));
    settle();
    assert!(!s.host().overlay().is_empty(), "the frame is shown while there is a selection");
    s.dispatch(app_core::Intent::SelectNone);
    settle();
    assert!(s.host().overlay().is_empty(), "no selection, no frame");
}

/// Scale is around the centre by default (GIMP `frompivot-scale`, off there): the opposite side moves the other way.
/// Ctrl turns it off for one drag.
#[test]
fn scale_goes_around_the_center_by_default() {
    let s = Session::new(400, 300);
    let field = |name: &str| s.tool_fields().into_iter().find(|f| f.name == name).map(|f| f.value);
    let drag = |from: (f32, f32), to: (f32, f32)| {
        s.pointer_down(&RawPointer::mouse(from.0, from.1, 0), Button::Primary);
        s.pointer_moved(&RawPointer::mouse(to.0, to.1, 10_000));
        s.pointer_up(&RawPointer::mouse(to.0, to.1, 20_000), Button::Primary);
    };
    s.set_tool(&ToolId::new(transform_tool::SCALE));
    // The bottom right corner 100 left and 75 up: keep aspect, both sides move, the middle stays.
    drag((400.0, 300.0), (300.0, 225.0));
    assert_eq!((field("width"), field("height")), (Some(200.0), Some(150.0)));
    s.tool_key(&KeyEvent { key: Key::Escape, mods: Mods::default(), pressed: true });
    // An edge handle: the right side 50 in, the left side 50 in too, the height is untouched (keep aspect off).
    s.set_tool_option("constrain", gimp_engine::Value::Bool(false));
    drag((400.0, 150.0), (350.0, 150.0));
    assert_eq!((field("width"), field("height")), (Some(300.0), Some(300.0)));
    // Typing a width keeps the middle too: the first field is the width of 300 -> 100, height by hand.
    s.set_tool_field("width", 100.0);
    assert_eq!((field("width"), field("height")), (Some(100.0), Some(300.0)));
    s.set_tool_option("frompivot", gimp_engine::Value::Bool(false));
    s.tool_key(&KeyEvent { key: Key::Escape, mods: Mods::default(), pressed: true });
    drag((400.0, 150.0), (350.0, 150.0));
    assert_eq!((field("width"), field("height")), (Some(350.0), Some(300.0)), "only the dragged side moves");
}

/// Move: Selection moves only the mask: the pixels stay, a drag is one "Move Selection" step, an arrow key too.
#[test]
fn move_selection_moves_the_mask_and_not_the_pixels() {
    let s = Session::new(400, 300);
    let doc = s.engine().documents()[0];
    let settle = || {
        s.host().executor().flush();
        s.pump();
    };
    let bounds = || s.engine().document(doc).unwrap().selection_bounds;
    let labels = || s.engine().undo_state(doc).unwrap().steps.iter().map(|x| x.label.clone()).collect::<Vec<_>>();
    s.set_tool(&ToolId::new(move_tool::MOVE));
    s.set_tool_option("move-type", gimp_engine::Value::String("selection".into()));
    // Nothing selected: nothing moves and no step is made.
    let before = labels().len();
    s.pointer_down(&RawPointer::mouse(10.0, 10.0, 0), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(30.0, 30.0, 10_000));
    s.pointer_up(&RawPointer::mouse(30.0, 30.0, 20_000), Button::Primary);
    settle();
    assert_eq!(labels().len(), before);

    s.dispatch(app_core::Intent::SelectAll);
    s.dispatch(app_core::Intent::SetSelectRadius(100));
    s.dispatch(app_core::Intent::ShrinkSelection); // (100, 100, 200, 100)
    settle();
    let layers = s.engine().document(doc).unwrap().layers.iter().map(|l| (l.offset.x, l.offset.y)).collect::<Vec<_>>();
    s.pointer_down(&RawPointer::mouse(150.0, 150.0, 0), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(170.0, 140.0, 10_000));
    assert_eq!(bounds(), Some(gimp_engine::Rect::new(100, 100, 200, 100)), "the mask moves on release");
    s.pointer_up(&RawPointer::mouse(170.0, 140.0, 20_000), Button::Primary);
    settle();
    assert_eq!(bounds(), Some(gimp_engine::Rect::new(120, 90, 200, 100)));
    assert_eq!(labels().last().map(String::as_str), Some("Move Selection"));
    let now = s.engine().document(doc).unwrap().layers.iter().map(|l| (l.offset.x, l.offset.y)).collect::<Vec<_>>();
    assert_eq!(now, layers, "the layers stay where they are");
    assert!(!s.engine().document(doc).unwrap().layers.iter().any(|l| l.floating), "nothing floats");

    // A held arrow key is one step.
    let steps = labels().len();
    let arrow = |pressed| s.tool_key(&KeyEvent { key: Key::Arrow(Dir::Right), mods: Mods::default(), pressed });
    arrow(true);
    arrow(true);
    arrow(false);
    settle();
    assert_eq!(bounds(), Some(gimp_engine::Rect::new(122, 90, 200, 100)));
    assert_eq!(labels().len(), steps + 1);
}

/// Crop: the frame starts as the selection's bounds, has eight handles, darkens what is cut off, and Enter or a click
/// inside it crops to the frame (one step); the selection follows the new canvas.
#[test]
fn the_crop_tool_crops_to_an_adjustable_frame_taken_from_the_selection() {
    use app_core::tool::OverlayShape;
    let s = Session::new(400, 300);
    let doc = s.engine().documents()[0];
    let settle = || {
        s.host().executor().flush();
        s.pump();
    };
    let size = || s.engine().document(doc).unwrap().size;
    let steps = || s.engine().undo_state(doc).unwrap().steps.len();
    let key = |key| s.tool_key(&KeyEvent { key, mods: Mods::default(), pressed: true });
    let drag = |from: (f32, f32), to: (f32, f32)| {
        s.pointer_down(&RawPointer::mouse(from.0, from.1, 0), Button::Primary);
        s.pointer_moved(&RawPointer::mouse(to.0, to.1, 10_000));
        s.pointer_up(&RawPointer::mouse(to.0, to.1, 20_000), Button::Primary);
    };
    let handles = || s.host().overlay().shapes.iter().filter(|(_, sh)| matches!(sh, OverlayShape::Handle { .. })).count();
    let shade = || s.host().overlay().shapes.iter().find_map(|(_, sh)| match sh {
        OverlayShape::Shade { keep, .. } => Some(*keep),
        _ => None,
    });
    s.set_tool(&ToolId::new(crop_tool::CROP));

    // Nothing selected: nothing happens, no step.
    let before = steps();
    assert!(!key(Key::Enter));
    click(&s, (10.0, 10.0));
    settle();
    assert_eq!((size(), steps()), (gimp_engine::Size { w: 400, h: 300 }, before));

    s.dispatch(app_core::Intent::SelectAll);
    s.dispatch(app_core::Intent::SetSelectRadius(50));
    s.dispatch(app_core::Intent::ShrinkSelection); // (50, 50, 300, 200)
    settle();
    let initial = steps();
    s.host().refresh_tool();
    assert_eq!(handles(), 8, "eight handles");
    assert_eq!(shade(), Some(((50.0, 50.0), (350.0, 250.0))), "what stays; the rest is darkened");
    // A press outside the frame does nothing.
    click(&s, (5.0, 5.0));
    assert_eq!(shade(), Some(((50.0, 50.0), (350.0, 250.0))));

    // The bottom right corner 100 left and 50 up, then the top edge 20 down.
    drag((350.0, 250.0), (250.0, 200.0));
    assert_eq!(shade(), Some(((50.0, 50.0), (250.0, 200.0))));
    drag((150.0, 50.0), (150.0, 70.0));
    assert_eq!(shade(), Some(((50.0, 70.0), (250.0, 200.0))));
    // Dragging inside moves it, and it stays in the image.
    drag((100.0, 100.0), (800.0, 100.0));
    assert_eq!(shade(), Some(((200.0, 70.0), (400.0, 200.0))));
    // Esc puts it back on the selection.
    assert!(key(Key::Escape));
    assert_eq!(shade(), Some(((50.0, 50.0), (350.0, 250.0))));
    assert_eq!((size(), steps()), (gimp_engine::Size { w: 400, h: 300 }, initial), "nothing was cropped");

    drag((350.0, 250.0), (250.0, 200.0));
    assert!(key(Key::Enter));
    settle();
    assert_eq!(size(), gimp_engine::Size { w: 200, h: 150 }, "the adjusted frame, not the selection");
    assert_eq!(steps(), initial + 1);
    assert_eq!(s.image_size(), (200, 150), "the session follows the document");
    assert_eq!(s.model().undo_label.as_deref(), Some("Resize Image"));
    s.host().refresh_tool();
    assert!(s.host().overlay().is_empty(), "the frame is closed after the crop, and stays closed");
    assert!(s.engine().document(doc).unwrap().selection_bounds.is_some(), "the selection stays");
    // A new selection gets a frame again.
    s.dispatch(app_core::Intent::ShrinkSelection); // radius 50: (50, 50, 100, 50)
    settle();
    s.host().refresh_tool();
    assert_eq!(shade(), Some(((50.0, 50.0), (150.0, 100.0))), "a new selection is framed");

    // A click inside the frame crops (here to the whole image, a no-op in size); undo goes back to 400 x 300.
    s.dispatch(app_core::Intent::Undo); // the shrink
    s.dispatch(app_core::Intent::Undo); // the crop
    settle();
    assert_eq!(s.image_size(), (400, 300));
    s.host().refresh_tool();
    click(&s, (100.0, 100.0));
    settle();
    assert_eq!(size(), gimp_engine::Size { w: 300, h: 200 });

    // "Delete cropped pixels" changes the label.
    s.dispatch(app_core::Intent::Undo);
    settle();
    s.host().refresh_tool();
    s.set_tool_option("delete-pixels", gimp_engine::Value::Bool(true));
    assert!(key(Key::Enter));
    settle();
    assert_eq!(s.model().undo_label.as_deref(), Some("Crop Image"));
}

/// An identity transform (a click, or a drag back to the start) must not leave a display preview installed: it would
/// win over the live rendering until the next commit.
#[test]
fn an_identity_transform_leaves_no_preview_behind() {
    use gimp_engine::render::{DisplayFormat, RenderRequest};
    use gimp_engine::ColorSpace;
    use gimp_engine::Rect;
    let s = Session::new(400, 300);
    let doc = s.engine().documents()[0];
    let preview_active = || {
        s.host().executor().flush();
        let request = RenderRequest {
            doc,
            level: 0,
            region: Rect::new(0, 0, 400, 300),
            format: DisplayFormat::Bgra8,
            output: ColorSpace::SRGB,
            include_pending: true,
            prefer_gpu: false,
        };
        s.engine().render_tiles(&request, &[]).unwrap().pending
    };
    let at = |p: (f32, f32), t| RawPointer::mouse(p.0, p.1, t);
    s.set_tool(&ToolId::new(transform_tool::SCALE));
    // A click on the corner without moving.
    s.pointer_down(&at((400.0, 300.0), 0), Button::Primary);
    s.pointer_up(&at((400.0, 300.0), 10_000), Button::Primary);
    assert!(!preview_active(), "a click is the identity");
    // Drag away: previewing. Back to the start: nothing to preview any more.
    s.pointer_down(&at((400.0, 300.0), 20_000), Button::Primary);
    s.pointer_moved(&at((200.0, 150.0), 30_000));
    assert!(preview_active());
    s.pointer_moved(&at((400.0, 300.0), 40_000));
    s.pointer_up(&at((400.0, 300.0), 50_000), Button::Primary);
    assert!(!preview_active(), "dragging back to the original frame clears the preview");
}

/// Image > Canvas Size and Layer > Transform > Offset through the session.
#[test]
fn canvas_size_and_offset_are_one_undo_step_each() {
    use app_core::{Intent, OffsetEdge};
    use gimp_engine::Engine;
    let s = Session::new(400, 300);
    let doc = s.engine().documents()[0];
    let settle = || {
        s.host().executor().flush();
        let t = std::time::Instant::now();
        while s.model().task.is_some() {
            s.pump();
            assert!(t.elapsed().as_secs() < 20, "the task never finished");
            std::thread::sleep(Duration::from_millis(2));
        }
        s.pump();
    };
    // `current`, not the length: undone steps stay listed until a new one replaces them.
    let steps = || s.engine().undo_state(doc).unwrap().current;
    let alpha = |x: u32, y: u32| {
        let f = s.engine().flatten(doc).unwrap();
        f.data[((y * f.size.w + x) * 4 + 3) as usize]
    };

    // Only one opaque layer is visible, so the composite shows what the layer holds.
    for l in s.model().layers {
        let patch = gimp_engine::command::LayerPatch { visible: Some(false), ..Default::default() };
        s.engine().execute(gimp_engine::Command::SetLayer { doc, layer: l.id, patch }).unwrap();
    }
    let solid = s
        .engine()
        .execute(gimp_engine::Command::AddLayer {
            doc,
            name: "solid".into(),
            kind: gimp_engine::LayerKind::Raster,
            at: gimp_engine::command::LayerPosition::Top,
        })
        .unwrap()
        .created_layers[0];
    let blue = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
    s.engine().execute(gimp_engine::Command::Fill { doc, layer: solid, color: blue }).unwrap();
    s.engine().execute(gimp_engine::Command::SetActiveLayer { doc, layer: solid }).unwrap();
    s.pump();

    let before = steps();
    s.dispatch(Intent::ResizeCanvas { width: 500, height: 400, offset_x: 50, offset_y: 20 });
    settle();
    assert_eq!((s.image_size(), steps()), ((500, 400), before + 1));
    assert_eq!(s.model().undo_label.as_deref(), Some("Resize Image"));
    assert_eq!(alpha(0, 0), 0, "the new border is empty");
    assert_eq!(alpha(50, 20), 255, "the old image starts at the offset");
    s.dispatch(Intent::Undo);
    settle();
    assert_eq!(s.image_size(), (400, 300));

    // Offset by 100 to the right with a transparent edge: the left 100 columns are empty.
    let before = steps();
    s.dispatch(Intent::OffsetLayer { x: 100, y: 0, edge: OffsetEdge::Transparent });
    settle();
    assert_eq!(steps(), before + 1);
    assert_eq!((alpha(99, 10), alpha(100, 10)), (0, 255));
    // Wrapping by the whole width changes nothing and leaves no step.
    let before = steps();
    s.dispatch(Intent::OffsetLayer { x: 400, y: 0, edge: OffsetEdge::Wrap });
    settle();
    assert_eq!(steps(), before, "a whole turn is no change");
}

#[test]
fn the_measure_tool_reports_the_length_and_angle_of_the_dragged_line() {
    use app_core::tool::builtin::measure_tool::MEASURE;
    use app_core::tool::{Button, RawPointer, ToolId};
    let s = app_core::Session::new(200, 200);
    s.dispatch(app_core::Intent::SetResolution(gimp_engine::Resolution { x: 72.0, y: 72.0 }, gimp_engine::Unit::Pixel));
    s.pump();
    s.set_tool(&ToolId::new(MEASURE));
    let drag = |to: (f32, f32)| {
        s.pointer_down(&RawPointer::mouse(10.0, 10.0, 1_000_000), Button::Primary);
        s.pointer_moved(&RawPointer::mouse(to.0, to.1, 2_000_000));
        s.pointer_up(&RawPointer::mouse(to.0, to.1, 3_000_000), Button::Primary);
        s.pump();
    };
    drag((40.0, 50.0));
    // Auto orientation: 53.13° from the horizontal is 36.87° from the vertical.
    assert_eq!(s.model().message.as_deref(), Some("50.0 pixels, 36.87\u{b0} (30 \u{d7} 40)"));
    // Straighten rotates the active layer by that angle about the first point and the tool lets go of the line.
    let size = |s: &app_core::Session| s.model().layers.iter().find(|l| l.active).unwrap().size;
    let before = size(&s);
    drag((110.0, 20.0));
    s.tool_command("straighten");
    let t = std::time::Instant::now();
    while size(&s) == before && t.elapsed().as_secs() < 10 {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_ne!(size(&s), before, "the layer was turned by the angle of the line (5.71°), so its bounds grow");
}

#[test]
fn straighten_follows_the_transform_option_selection_and_path() {
    use app_core::tool::builtin::measure_tool::MEASURE;
    use app_core::tool::{Button, RawPointer, ToolId};
    use gimp_engine::command::{SelectionOp, SelectionShape};
    let s = app_core::Session::new(200, 200);
    let settle = || {
        let t = std::time::Instant::now();
        loop {
            s.host().executor().flush();
            s.pump();
            if s.host().executor().in_flight() == 0 || t.elapsed().as_secs() > 10 {
                return;
            }
        }
    };
    let doc = s.engine().documents()[0];
    s.engine().execute(gimp_engine::Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(gimp_engine::Rect::new(60, 60, 40, 20)) }).unwrap();
    s.engine().execute(gimp_engine::Command::EditPath { doc, strokes: vec![gimp_engine::PathStroke { nodes: vec![(60.0, 60.0), (100.0, 60.0), (100.0, 80.0)].into_iter().map(gimp_engine::PathNode::corner).collect(), closed: true }] }).unwrap();
    s.pump();
    s.set_tool(&ToolId::new(MEASURE));
    // A line 10 units long going up 5: 26.57° from the horizontal, about its first point (10, 10).
    let line = || {
        s.pointer_down(&RawPointer::mouse(10.0, 10.0, 1_000_000), Button::Primary);
        s.pointer_moved(&RawPointer::mouse(30.0, 20.0, 2_000_000));
        s.pointer_up(&RawPointer::mouse(30.0, 20.0, 3_000_000), Button::Primary);
    };
    let first_node = || s.engine().document(doc).unwrap().paths[0].strokes[0].nodes[0].pos;
    s.set_tool_option("transform-type", gimp_engine::Value::String("selection".into()));
    line();
    s.tool_command("straighten");
    settle();
    let b = s.engine().document(doc).unwrap().selection_bounds.unwrap();
    assert_ne!(b, gimp_engine::Rect::new(60, 60, 40, 20), "the selection was turned");
    assert_eq!(first_node(), (60.0, 60.0), "the path was left alone");
    s.set_tool_option("transform-type", gimp_engine::Value::String("path".into()));
    line();
    s.tool_command("straighten");
    settle();
    assert_ne!(first_node(), (60.0, 60.0), "the path was turned");
    assert_eq!(s.engine().document(doc).unwrap().selection_bounds.unwrap(), b, "the selection stayed");
}

/// 裁切框的固定比例與 Allow growing(`gimp_tool_rectangle_apply_fixed_rule`、`gimp_crop_tool_get_constraint`)。
#[test]
fn the_crop_frame_keeps_a_fixed_ratio_and_may_grow() {
    use app_core::tool::OverlayShape;
    use gimp_engine::Value;
    let s = Session::new(400, 300);
    let settle = || {
        s.host().executor().flush();
        s.pump();
    };
    let shade = || s.host().overlay().shapes.iter().find_map(|(_, sh)| match sh {
        OverlayShape::Shade { keep, .. } => Some(*keep),
        _ => None,
    });
    let drag = |from: (f32, f32), to: (f32, f32)| {
        s.pointer_down(&RawPointer::mouse(from.0, from.1, 0), Button::Primary);
        s.pointer_moved(&RawPointer::mouse(to.0, to.1, 10_000));
        s.pointer_up(&RawPointer::mouse(to.0, to.1, 20_000), Button::Primary);
    };
    s.set_tool(&ToolId::new(crop_tool::CROP));
    s.dispatch(app_core::Intent::SelectAll);
    s.dispatch(app_core::Intent::SetSelectRadius(50));
    s.dispatch(app_core::Intent::ShrinkSelection); // (50, 50, 300, 200)
    settle();
    s.host().refresh_tool();
    // 1:1 keeps the centre and shrinks the longer side.
    s.set_tool_option("fixed-rule-active", Value::Bool(true));
    assert_eq!(shade(), Some(((50.0, 0.0), (350.0, 300.0))), "the shorter side grows to 300");
    drag((350.0, 300.0), (250.0, 250.0));
    let ((x0, y0), (x1, y1)) = shade().unwrap();
    assert_eq!(x1 - x0, y1 - y0, "still square after a corner drag");
    // Growing: the frame may leave the image, and the crop enlarges the canvas.
    s.set_tool_option("fixed-rule-active", Value::Bool(false));
    s.set_tool_option("allow-growing", Value::Bool(true));
    let ((x0, y0), (x1, y1)) = shade().unwrap();
    drag((x1, (y0 + y1) / 2.0), (450.0, (y0 + y1) / 2.0));
    assert_eq!(shade(), Some(((x0, y0), (450.0, y1))));
    assert!(s.tool_key(&KeyEvent { key: Key::Enter, mods: Mods::default(), pressed: true }));
    settle();
    let doc = s.engine().documents()[0];
    assert_eq!(s.engine().document(doc).unwrap().size.w, (450.0 - x0) as u32);
}

/// 有選取時,傾斜的待定變形交給旋轉工具繼續累積,套用時只有一個復原步驟。
#[test]
fn a_pending_shear_is_carried_on_by_rotate() {
    let s = Session::new(400, 300);
    let doc = s.engine().documents()[0];
    let settle = || {
        s.host().executor().flush();
        s.pump();
    };
    let steps = || s.engine().undo_state(doc).unwrap().steps.len();
    let value = |name: &str| s.tool_fields().into_iter().find(|f| f.name == name).map(|f| f.value);
    s.dispatch(app_core::Intent::SelectAll);
    s.dispatch(app_core::Intent::SetSelectRadius(50));
    s.dispatch(app_core::Intent::ShrinkSelection); // (50, 50, 300, 200)
    settle();
    let initial = steps();
    s.set_tool(&ToolId::new(quad_tool::SHEAR));
    s.host().refresh_tool();
    s.set_tool_field("shear-x", 100.0);
    assert_eq!((value("shear-x"), value("shear-y")), (Some(100.0), Some(0.0)));
    s.set_tool(&ToolId::new(transform_tool::ROTATE));
    s.host().refresh_tool();
    // The frame is the box around the sheared corners: 100 pixels wider.
    let outline = s.host().overlay().shapes.iter().find_map(|(_, sh)| match sh {
        app_core::tool::OverlayShape::Polyline { points, .. } => Some(points.clone()),
        _ => None,
    });
    assert_eq!(outline.map(|p| (p[0], p[2])), Some(((0.0, 50.0), (400.0, 250.0))));
    s.set_tool_field("angle", 90.0);
    assert!(s.tool_key(&KeyEvent { key: Key::Enter, mods: Mods::default(), pressed: true }));
    settle();
    assert_eq!(steps(), initial + 1, "one resample, one undo step");
}
