//! Colour picker and zoom through `Session` and the tool framework.

use app_core::tool::builtin::{bucket_fill, color_picker, flip_tool, magnify, move_tool, paint, transform_tool};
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
        std::thread::sleep(Duration::from_millis(200));
        s.pump();
        s.model()
    };
    let offset = |m: &app_core::Model, name: &str| {
        let l = m.layers.iter().find(|l| l.name == name).unwrap();
        (l.offset.x, l.offset.y)
    };
    let active = |m: &app_core::Model| m.layers.iter().find(|l| l.active).unwrap().name.clone();
    s.set_tool(&ToolId::new(move_tool::MOVE));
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
        std::thread::sleep(Duration::from_millis(200));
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
    std::thread::sleep(Duration::from_millis(500));
    s.pump();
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

/// A transform of a selection leaves a floating selection, so the next transform tool works on the same content.
#[test]
fn switching_transform_tools_continues_on_the_floating_selection() {
    let s = Session::new(400, 300);
    let doc = s.engine().documents()[0];
    let settle = || {
        s.host().executor().flush();
        s.pump();
    };
    s.dispatch(app_core::Intent::SelectAll);
    s.dispatch(app_core::Intent::SetSelectRadius(100));
    s.dispatch(app_core::Intent::ShrinkSelection);
    settle();
    s.set_tool(&ToolId::new(transform_tool::SCALE));
    s.set_tool_field("width", 100.0);
    s.set_tool(&ToolId::new(transform_tool::ROTATE));
    settle();
    let info = s.engine().document(doc).unwrap();
    assert!(info.selection_bounds.is_none());
    let floating = info.layers.iter().find(|l| l.floating).expect("the selection floats");
    assert_eq!((floating.offset.x, floating.offset.y, floating.size.w, floating.size.h), (100, 100, 100, 50));
    assert_eq!(info.active_layer, Some(floating.id));
    assert!(s.tool_fields().iter().any(|f| f.name == "center-x" && f.value == 150.0), "framed on the floating layer");

    // What the tool leaves alone goes to the floating selection: Esc drops it, Enter (or Ctrl+H) merges it.
    let key = |key, ctrl| s.tool_key(&KeyEvent { key, mods: Mods { ctrl, ..Mods::default() }, pressed: true });
    let floats = || s.engine().document(doc).unwrap().layers.iter().any(|l| l.floating);
    key(Key::Escape, false);
    settle();
    assert!(!floats());
    assert!(s.engine().document(doc).unwrap().selection_bounds.is_some(), "the selection is back");
    s.dispatch(app_core::Intent::FloatSelection);
    settle();
    assert!(floats());
    key(Key::Enter, false);
    settle();
    assert!(!floats());
    s.dispatch(app_core::Intent::FloatSelection);
    settle();
    key(Key::Char('h'), true);
    settle();
    assert!(!floats());
}
