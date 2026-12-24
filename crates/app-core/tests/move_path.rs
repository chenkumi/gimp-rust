//! Move tool with move type Path: a drag moves the active path as one undo step.

use app_core::tool::builtin::move_tool::MOVE;
use app_core::tool::builtin::path_tool::PATH;
use app_core::tool::{Button, RawPointer, ToolId};
use app_core::Session;
use gimp_engine::{Engine, Value};

fn settle(s: &Session) {
    for _ in 0..50 {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn drag(s: &Session, from: (f32, f32), to: (f32, f32), time: u64) {
    s.pointer_down(&RawPointer::mouse(from.0, from.1, time), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(to.0, to.1, time + 16_000));
    s.pointer_up(&RawPointer::mouse(to.0, to.1, time + 32_000), Button::Primary);
    settle(s);
}

#[test]
fn dragging_moves_the_active_path() {
    let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let s = Session::new_blank((100, 100), gimp_engine::Resolution::default(), gimp_engine::Unit::Pixel, Some(white), gimp_engine::PixelFormat::RGBA8, gimp_engine::ColorSpace::SRGB, None);
    let doc = s.engine().documents()[0];
    let anchors = || -> Vec<(f32, f32)> { s.engine().document(doc).unwrap().paths.iter().flat_map(|p| p.strokes.iter().flat_map(|k| k.nodes.iter().map(|n| n.pos))).collect() };
    s.set_tool(&ToolId::new(PATH));
    drag(&s, (10.0, 10.0), (10.0, 10.0), 1_000_000);
    drag(&s, (40.0, 10.0), (40.0, 10.0), 2_000_000);
    assert_eq!(anchors(), [(10.0, 10.0), (40.0, 10.0)]);
    s.set_tool(&ToolId::new(MOVE));
    s.set_tool_option("move-type", Value::String("path".into()));
    drag(&s, (50.0, 50.0), (55.0, 70.0), 3_000_000);
    assert_eq!(anchors(), [(15.0, 30.0), (45.0, 30.0)]);
}
