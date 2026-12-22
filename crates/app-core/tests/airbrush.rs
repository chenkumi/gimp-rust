//! The airbrush keeps painting while the pointer rests.

use app_core::tool::builtin::paint::AIRBRUSH;
use app_core::tool::{Button, RawPointer, ToolId};
use app_core::Session;
use gimp_engine::Value;

fn settle(s: &Session) {
    s.host().executor().flush();
    s.pump();
}

/// The red value at the press after the pointer has rested for `ticks` timer ticks of 40 ms.
fn rest(motion_only: bool, ticks: u64) -> f32 {
    let s = Session::new(200, 100);
    s.set_tool(&ToolId::new(AIRBRUSH));
    s.set_tool_option("hardness", Value::Float(1.0));
    s.set_tool_option("motion-only", Value::Bool(motion_only));
    s.pointer_down(&RawPointer::mouse(50.0, 50.0, 0), Button::Primary);
    for i in 0..ticks {
        s.tool_tick(1000 + i * 40);
    }
    s.pointer_up(&RawPointer::mouse(50.0, 50.0, 1_000_000), Button::Primary);
    settle(&s);
    assert_eq!(s.model().undo_label.as_deref(), Some("Airbrush"));
    s.color_at((50, 50)).unwrap().r
}

#[test]
fn resting_builds_up_paint_unless_motion_only() {
    let once = rest(false, 1);
    assert!(rest(false, 20) < once - 0.2, "{} {once}", rest(false, 20));
    assert_eq!(rest(true, 20), once);
}
