//! Align through `Session`: picking layers on the canvas and the buttons.

use app_core::tool::builtin::{align_tool, paint};
use app_core::tool::{Button, RawPointer, ToolId};
use app_core::{Intent, Session};
use gimp_engine::Value;

fn settle(s: &Session) {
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

fn click(s: &Session, at: (f32, f32)) {
    s.pointer_down(&RawPointer::mouse(at.0, at.1, 0), Button::Primary);
    s.pointer_up(&RawPointer::mouse(at.0, at.1, 30_000), Button::Primary);
    settle(s);
}

#[test]
fn a_picked_layer_is_aligned_by_the_buttons() {
    let s = Session::new(200, 100);
    s.dispatch(Intent::AddLayer);
    settle(&s);
    s.set_tool(&ToolId::new(paint::PENCIL));
    s.set_tool_option("size", Value::Float(10.0));
    click(&s, (50.0, 50.0));
    s.set_tool(&ToolId::new(align_tool::ALIGN));
    s.set_tool_option("anchor-x", Value::String("start".into()));
    settle(&s);
    click(&s, (50.0, 50.0));
    let steps = s.model().history_current;
    s.tool_command("align-left");
    settle(&s);
    assert_eq!(s.model().history_current, steps + 1);
    assert_eq!(s.model().undo_label.as_deref(), Some("Arrange Objects"));
    // The content of the layer (the dab) now starts at the left edge.
    let x = s.model().layers.iter().find(|l| l.active).unwrap().offset.x;
    assert!((-46..=-44).contains(&x), "offset {x}");
    s.tool_command("distribute-horizontally");
    settle(&s);
    assert_eq!(s.model().history_current, steps + 1, "needs three layers");
}
