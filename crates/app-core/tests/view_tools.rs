//! Colour picker and zoom through `Session` and the tool framework.

use app_core::tool::builtin::{color_picker, magnify};
use app_core::tool::{Button, RawPointer, ToolId, ViewAction};
use app_core::{Session, Viewport};
use gimp_engine::Engine;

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
