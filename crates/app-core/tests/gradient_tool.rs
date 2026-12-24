//! The gradient tool's stop editing through `Session`: the two sides of a stop, colour types and the editor's undo.

use app_core::tool::builtin::gradient::GRADIENT;
use app_core::tool::{Button, RawPointer, ToolId};
use app_core::{Intent, Session};

fn settle(s: &Session) {
    for _ in 0..50 {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn click(s: &Session, from: f32, to: f32, time: u64) {
    s.pointer_down(&RawPointer::mouse(from, 5.0, time), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(to, 5.0, time + 16_000));
    s.pointer_up(&RawPointer::mouse(to, 5.0, time + 32_000), Button::Primary);
    settle(s);
}

#[test]
fn stop_sides_take_their_own_colour_type_and_edits_undo_in_the_tool() {
    let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let s = Session::new_blank((100, 10), gimp_engine::Resolution::default(), gimp_engine::Unit::Pixel, Some(white), gimp_engine::PixelFormat::RGBA8, gimp_engine::ColorSpace::SRGB, None);
    let e = s.engine();
    use gimp_engine::Engine;
    let doc = e.documents()[0];
    let red = |x: usize| {
        // Changing the tool applies the gradient.
        s.set_tool(&ToolId::new(app_core::tool::builtin::paint::PAINTBRUSH));
        settle(&s);
        let v = e.flatten(doc).unwrap().data[(5 * 100 + x) * 4];
        s.set_tool(&ToolId::new(GRADIENT));
        s.dispatch(Intent::Undo);
        settle(&s);
        v
    };
    s.set_tool(&ToolId::new(GRADIENT));
    // Black to white along the line, then a stop at a quarter whose left side takes the background colour (white).
    let draw = |time| {
        click(&s, 0.0, 99.0, time);
        click(&s, 25.0, 25.0, time + 1_000_000);
        s.tool_command("type-left-background");
        settle(&s);
    };
    draw(1_000_000);
    let v = red(22);
    assert!(v > 200, "the left side is white: {v}");
    draw(4_000_000);
    s.dispatch(Intent::Undo);
    settle(&s);
    let v = red(22);
    assert!(v < 150, "the colour type was taken back, the drawing was not: {v}");
}
