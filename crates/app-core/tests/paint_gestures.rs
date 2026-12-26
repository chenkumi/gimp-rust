//! Shift+click 畫直線與 Ctrl 吸色(`gimppainttool.c`)。

use app_core::tool::builtin::paint::{ERASER, PENCIL};
use app_core::tool::{Button, Mods, RawPointer, ToolId};
use app_core::Session;
use gimp_engine::Value;

fn click(s: &Session, at: (f32, f32), mods: Mods, time: u64) {
    let raw = RawPointer { mods, ..RawPointer::mouse(at.0, at.1, time) };
    s.pointer_down(&raw, Button::Primary);
    s.pointer_up(&raw, Button::Primary);
    s.host().executor().flush();
    s.pump();
}

fn pencil() -> Session {
    let s = Session::new(200, 100);
    s.set_tool(&ToolId::new(PENCIL));
    s.set_tool_option("size", Value::Float(3.0));
    s
}

fn red(s: &Session, at: (i32, i32)) -> f32 {
    s.color_at(at).unwrap().r
}

#[test]
fn a_shift_click_paints_a_line_from_the_last_stroke_and_control_constrains_it() {
    let s = pencil();
    let shift = Mods { shift: true, ..Default::default() };
    // The image is not one colour: every pixel is compared with itself before painting.
    let (middle, below) = (red(&s, (60, 20)), red(&s, (100, 27)));
    // Without an earlier stroke a Shift+click is a plain dab.
    click(&s, (20.0, 20.0), shift, 0);
    assert_eq!(red(&s, (60, 20)), middle);
    click(&s, (180.0, 20.0), shift, 1_000_000);
    assert!(red(&s, (100, 20)) < 0.1, "the line passes through the middle");
    // 180,20 -> 100,27 is 5° below the horizontal: constrained to 15° steps it stays horizontal.
    click(&s, (100.0, 27.0), Mods { shift: true, ctrl: true, ..Default::default() }, 2_000_000);
    assert_eq!(red(&s, (100, 27)), below);
    click(&s, (100.0, 80.0), shift, 3_000_000);
    assert!(red(&s, (100, 50)) < 0.1, "the next line starts where the constrained one ended");
}

#[test]
fn control_click_picks_the_colour_without_painting() {
    let s = pencil();
    let black = s.model().foreground;
    let steps = s.model().undo_label.clone();
    click(&s, (50.0, 50.0), Mods { ctrl: true, ..Default::default() }, 0);
    assert_ne!(s.model().foreground, black, "the image under the pointer");
    assert_eq!(s.model().undo_label, steps, "nothing was painted");
    // The eraser picks the background colour.
    s.set_tool(&ToolId::new(ERASER));
    let fg = s.model().foreground;
    click(&s, (50.0, 50.0), Mods { ctrl: true, ..Default::default() }, 1_000_000);
    assert_eq!(s.model().foreground, fg);
}
