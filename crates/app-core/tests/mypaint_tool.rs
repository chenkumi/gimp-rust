//! MyPaint Brush through `Session`: strokes paint the layer as one undo step, and choosing a brush loads its values.

use app_core::tool::builtin::mypaint_tool::MYPAINT;
use app_core::tool::{Button, RawPointer, ToolId};
use app_core::Session;
use gimp_engine::{Engine, Value};

fn settle(s: &Session) {
    for _ in 0..50 {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn stroke(s: &Session, y: f32) {
    s.pointer_down(&RawPointer::mouse(20.0, y, 1_000_000), Button::Primary);
    for i in 1..=20 {
        s.pointer_moved(&RawPointer::mouse(20.0 + 8.0 * i as f32, y, 1_000_000 + i * 16_000));
    }
    s.pointer_up(&RawPointer::mouse(180.0, y, 1_400_000), Button::Primary);
    settle(s);
}

#[test]
fn strokes_paint_and_smudge_the_layer() {
    let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let s = Session::new_blank((200, 100), gimp_engine::Resolution::default(), gimp_engine::Unit::Pixel, Some(white), gimp_engine::PixelFormat::RGBA8, gimp_engine::ColorSpace::SRGB, None);
    let e = s.engine();
    let doc = e.documents()[0];
    let pixel = |x: usize, y: usize| {
        let data = e.flatten(doc).unwrap().data;
        [data[(y * 200 + x) * 4], data[(y * 200 + x) * 4 + 1], data[(y * 200 + x) * 4 + 2]]
    };
    s.set_tool(&ToolId::new(MYPAINT));
    stroke(&s, 50.0);
    assert_eq!(e.undo_state(doc).unwrap().undo_label(), Some("MyPaint Brush"));
    assert!(pixel(100, 50).iter().all(|&c| c < 40), "the black foreground was painted: {:?}", pixel(100, 50));
    assert_eq!(pixel(100, 10), [255; 3]);

    // A vertical drag with "Wet Paint" (a smudging brush) carries the black line downwards.
    s.set_tool_option("brush", Value::String("Wet Paint".into()));
    s.pointer_down(&RawPointer::mouse(100.0, 40.0, 3_000_000), Button::Primary);
    for i in 1..=20 {
        s.pointer_moved(&RawPointer::mouse(100.0, 40.0 + 2.5 * i as f32, 3_000_000 + i * 16_000));
    }
    s.pointer_up(&RawPointer::mouse(100.0, 90.0, 3_400_000), Button::Primary);
    settle(&s);
    assert!(pixel(100, 68)[0] < 250, "black was carried below the line: {:?}", pixel(100, 68));
}

#[test]
fn ink_and_mypaint_strokes_are_mirrored() {
    for tool in [app_core::tool::builtin::paint::INK, MYPAINT] {
        let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
        let s = Session::new_blank((200, 100), gimp_engine::Resolution::default(), gimp_engine::Unit::Pixel, Some(white), gimp_engine::PixelFormat::RGBA8, gimp_engine::ColorSpace::SRGB, None);
        let doc = s.engine().documents()[0];
        s.set_tool(&ToolId::new(tool));
        s.set_mirror(gimp_engine::command::Mirror { horizontal: true, ..Default::default() });
        stroke(&s, 20.0);
        let data = s.engine().flatten(doc).unwrap().data;
        let red = |y: usize| data[(y * 200 + 100) * 4];
        assert!(red(20) < 100, "{tool} paints: {}", red(20));
        assert!(red(80) < 100, "{tool} mirrors: {}", red(80));
        assert_eq!(red(50), 255, "{tool}");
    }
}
