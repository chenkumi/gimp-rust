//! Clone and Heal through `Session`: setting the source with Ctrl+click and the alignments.

use app_core::tool::builtin::clone_tool::CLONE;
use app_core::tool::{Button, Mods, RawPointer, ToolId};
use gimp_engine::{ColorSpace, PixelFormat, Resolution, Rgba, Unit, Value};

/// White 200 × 40 with a black dab at x = 20.
fn session() -> app_core::Session {
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let s = app_core::Session::new_blank((200, 40), Resolution::default(), Unit::Pixel, Some(white), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    s.set_tool(&ToolId::new(app_core::tool::builtin::paint::PENCIL));
    s.set_tool_option("size", Value::Float(9.0));
    drag(&s, 20.0, 20.0);
    s.set_tool(&ToolId::new(CLONE));
    s.set_tool_option("size", Value::Float(9.0));
    // A hard brush, so a copy of a copy is still black.
    s.set_tool_option("hardness", Value::Float(1.0));
    s
}

fn settle(s: &app_core::Session) {
    let t = std::time::Instant::now();
    loop {
        s.host().executor().flush();
        s.pump();
        if s.model().task.is_none() && s.host().executor().in_flight() == 0 {
            return;
        }
        assert!(t.elapsed().as_secs() < 10, "the task did not finish");
    }
}

fn drag(s: &app_core::Session, from: f32, to: f32) {
    s.pointer_down(&RawPointer::mouse(from, 20.0, 0), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(to, 20.0, 20_000));
    s.pointer_up(&RawPointer::mouse(to, 20.0, 40_000), Button::Primary);
    settle(s);
}

fn ctrl_click(s: &app_core::Session, x: f32) {
    let p = RawPointer { mods: Mods { ctrl: true, ..Mods::default() }, ..RawPointer::mouse(x, 20.0, 0) };
    s.pointer_down(&p, Button::Primary);
    s.pointer_up(&p, Button::Primary);
    settle(s);
}

fn black(s: &app_core::Session, x: i32) -> bool {
    s.color_at((x, 20)).unwrap().r < 0.5
}

#[test]
fn nothing_is_painted_before_a_source_is_set_and_ctrl_click_paints_nothing() {
    let s = session();
    let steps = s.model().history_current;
    drag(&s, 60.0, 60.0);
    ctrl_click(&s, 20.0);
    assert_eq!(s.model().history_current, steps);
    drag(&s, 60.0, 60.0);
    assert_eq!(s.model().undo_label.as_deref(), Some("Clone"));
    assert!(black(&s, 60) && !black(&s, 100));
}

#[test]
fn none_alignment_restarts_at_the_source_and_aligned_keeps_the_offset() {
    let s = session();
    ctrl_click(&s, 20.0);
    drag(&s, 60.0, 60.0);
    drag(&s, 100.0, 100.0);
    assert!(black(&s, 100), "every stroke starts at the source point again");

    let s = session();
    s.set_tool_option("align-mode", Value::String("aligned".into()));
    ctrl_click(&s, 20.0);
    drag(&s, 60.0, 60.0);
    drag(&s, 100.0, 100.0);
    // The offset stays -40: the second stroke reads x = 60, which the first one painted black.
    assert!(black(&s, 100));
    drag(&s, 150.0, 150.0);
    assert!(!black(&s, 150), "x = 110 is white");
}

#[test]
fn the_source_survives_switching_tools() {
    let s = session();
    ctrl_click(&s, 20.0);
    s.set_tool(&ToolId::new(app_core::tool::builtin::paint::PAINTBRUSH));
    s.set_tool(&ToolId::new(CLONE));
    s.set_tool_option("size", Value::Float(9.0));
    drag(&s, 60.0, 60.0);
    assert!(black(&s, 60));
}

#[test]
fn registered_alignment_reads_the_same_coordinates_of_the_source_layer() {
    let s = session();
    ctrl_click(&s, 100.0);
    // A new transparent layer on top; the source layer stays the one that was Ctrl-clicked.
    s.dispatch(app_core::Intent::AddLayer);
    settle(&s);
    s.set_tool_option("align-mode", Value::String("registered".into()));
    drag(&s, 20.0, 20.0);
    assert_eq!(s.model().undo_label.as_deref(), Some("Clone"));
    // x = 20 reads x = 20 (the black dab), not the point that was clicked (white): hiding the background shows it.
    let background = s.model().layers.iter().find(|l| !l.active).unwrap().id;
    s.dispatch(app_core::Intent::ToggleVisible(background));
    settle(&s);
    assert!(black(&s, 20));
}

#[test]
fn the_source_may_be_in_another_open_image() {
    let first = session();
    ctrl_click(&first, 20.0);
    let workspace = app_core::Workspace::new(first);
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let second = app_core::Session::new_blank((200, 40), Resolution::default(), Unit::Pixel, Some(white), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    workspace.add(second.clone());
    second.set_tool(&ToolId::new(CLONE));
    second.set_tool_option("size", Value::Float(9.0));
    second.set_tool_option("hardness", Value::Float(1.0));
    drag(&second, 100.0, 100.0);
    assert_eq!(second.color_at((100, 20)).unwrap().r, 0.0, "the black dab of the first image");
    workspace.close(0);
    drag(&second, 150.0, 150.0);
    assert_eq!(second.color_at((150, 20)).unwrap().r, 1.0, "the source went away with its image");
}

#[test]
fn perspective_clone_follows_the_frame() {
    let s = session();
    let tool = ToolId::new(app_core::tool::builtin::clone_tool::PERSPECTIVE_CLONE);
    s.set_tool(&tool);
    s.set_tool_option("size", Value::Float(9.0));
    s.set_tool_option("hardness", Value::Float(1.0));
    // The right edge of the frame is pulled in to half the height: in the front view, x = 20 and x = 60 are far apart.
    let pull = |from: (f32, f32), to: (f32, f32)| {
        s.pointer_down(&RawPointer::mouse(from.0, from.1, 0), Button::Primary);
        s.pointer_moved(&RawPointer::mouse(to.0, to.1, 20_000));
        s.pointer_up(&RawPointer::mouse(to.0, to.1, 40_000), Button::Primary);
        settle(&s);
    };
    let steps = s.model().history_current;
    pull((200.0, 0.0), (200.0, 10.0));
    pull((200.0, 40.0), (200.0, 30.0));
    assert_eq!(s.model().history_current, steps, "adjusting the frame paints nothing");
    s.set_tool_option("clone-mode", Value::String("clone".into()));
    ctrl_click(&s, 20.0);
    drag(&s, 60.0, 60.0);
    assert_eq!(s.model().undo_label.as_deref(), Some("Clone"));
    assert!(black(&s, 60), "the point pressed on reads the source point");
}

#[test]
fn seamless_clone_pastes_the_clipboard_in_the_colour_around_it() {
    let s = session();
    // Copy a square around the black dab, then lay it 100 px to the right.
    s.set_tool(&ToolId::new(app_core::tool::builtin::select::RECT_SELECT));
    s.pointer_down(&RawPointer::mouse(8.0, 8.0, 0), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(32.0, 32.0, 20_000));
    s.pointer_up(&RawPointer::mouse(32.0, 32.0, 40_000), Button::Primary);
    settle(&s);
    s.dispatch(app_core::Intent::Copy);
    s.dispatch(app_core::Intent::SelectNone);
    settle(&s);
    s.set_tool(&ToolId::new(app_core::tool::builtin::seamless_tool::SEAMLESS_CLONE));
    let steps = s.model().history_current;
    drag(&s, 100.0, 120.0);
    assert_eq!(s.model().history_current, steps, "still pending");
    s.set_tool(&ToolId::new(CLONE));
    settle(&s);
    assert_eq!(s.model().undo_label.as_deref(), Some("Seamless Clone"));
    assert!(black(&s, 120) && !black(&s, 100));
}
