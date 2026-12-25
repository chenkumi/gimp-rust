//! Smudge, Blur / Sharpen and Dodge / Burn through `Session`.

use app_core::tool::builtin::retouch_tool::{CONVOLVE, DODGE_BURN, SMUDGE};
use app_core::tool::{Button, Mods, RawPointer, ToolId};
use gimp_engine::{ColorSpace, PixelFormat, Resolution, Rgba, Unit, Value};

/// Grey 200 × 40 with a black dab at x = 20.
fn session(tool: &str) -> app_core::Session {
    let grey = Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 };
    let s = app_core::Session::new_blank((200, 40), Resolution::default(), Unit::Pixel, Some(grey), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    s.set_tool(&ToolId::new(app_core::tool::builtin::paint::PENCIL));
    s.set_tool_option("size", Value::Float(9.0));
    drag(&s, 20.0, 20.0);
    s.set_tool(&ToolId::new(tool));
    s.set_tool_option("size", Value::Float(9.0));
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

fn red(s: &app_core::Session, x: i32) -> f32 {
    s.color_at((x, 20)).unwrap().r
}

#[test]
fn a_smudge_drag_carries_the_dab_along_as_one_undo_step() {
    let s = session(SMUDGE);
    let before = red(&s, 30);
    drag(&s, 20.0, 40.0);
    assert!(red(&s, 30) < before - 0.05, "{} {before}", red(&s, 30));
    assert_eq!(s.model().undo_label.as_deref(), Some("Smudge"));
}

#[test]
fn ctrl_swaps_the_type_of_blur_sharpen_and_dodge_burn() {
    for (tool, plain, swapped) in [(CONVOLVE, "Blur", "Sharpen"), (DODGE_BURN, "Dodge", "Burn")] {
        let s = session(tool);
        drag(&s, 60.0, 60.0);
        assert_eq!(s.model().undo_label.as_deref(), Some(plain));
        let p = RawPointer { mods: Mods { ctrl: true, ..Mods::default() }, ..RawPointer::mouse(100.0, 20.0, 0) };
        s.pointer_down(&p, Button::Primary);
        s.pointer_up(&p, Button::Primary);
        settle(&s);
        assert_eq!(s.model().undo_label.as_deref(), Some(swapped));
    }
    let s = session(DODGE_BURN);
    drag(&s, 60.0, 60.0);
    assert!(red(&s, 60) > red(&s, 150), "dodge lightens");
}

/// 筆劃中途按下 Ctrl:之後的印章改用另一種類型(這裡是 Dodge 下筆、中途變 Burn)。
#[test]
fn pressing_ctrl_during_a_stroke_switches_the_type_from_there_on() {
    let s = session(DODGE_BURN);
    let grey = red(&s, 150);
    s.pointer_down(&RawPointer::mouse(60.0, 20.0, 0), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(80.0, 20.0, 20_000));
    let ctrl = |x: f32, t: u64| RawPointer { mods: Mods { ctrl: true, ..Mods::default() }, ..RawPointer::mouse(x, 20.0, t) };
    s.pointer_moved(&ctrl(140.0, 40_000));
    s.pointer_up(&ctrl(140.0, 60_000), Button::Primary);
    settle(&s);
    assert!(red(&s, 62) > grey, "dodged before Ctrl");
    assert!(red(&s, 130) < grey, "burned after Ctrl");
}
