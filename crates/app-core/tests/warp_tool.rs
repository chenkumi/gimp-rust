//! Warp tool through `Session`: strokes preview, Enter commits, undo takes a stroke back.

use app_core::tool::builtin::warp_tool::WARP;
use app_core::tool::{Button, Key, KeyEvent, Mods, RawPointer, ToolId};
use app_core::{Intent, Session};
use gimp_engine::{Engine, Value};

fn flat(s: &Session) -> Vec<u8> {
    s.engine().flatten(s.engine().documents()[0]).unwrap().data
}

fn settle(s: &Session) {
    for _ in 0..50 {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn drag(s: &Session, from: (f32, f32), to: (f32, f32)) {
    s.pointer_down(&RawPointer::mouse(from.0, from.1, 1_000_000), Button::Primary);
    for i in 1..=10 {
        let t = i as f32 / 10.0;
        s.pointer_moved(&RawPointer::mouse(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t, 1_000_000 + i * 20_000));
    }
    s.pointer_up(&RawPointer::mouse(to.0, to.1, 2_000_000), Button::Primary);
    s.pump();
}

fn enter(s: &Session) {
    s.tool_key(&KeyEvent { key: Key::Enter, mods: Mods::default(), pressed: true });
    settle(s);
}

/// A session with a red bar (x 90…110) on the background.
fn bar_session() -> Session {
    use gimp_engine::command::{SelectionOp, SelectionShape};
    use gimp_engine::{Command, Rect, Rgba};
    let s = Session::new(200, 200);
    let e = s.engine();
    let doc = e.documents()[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(90, 0, 20, 200)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 } }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    settle(&s);
    s.set_tool(&ToolId::new(WARP));
    s.set_tool_option("effect-size", Value::Float(60.0));
    s.set_tool_option("effect-strength", Value::Float(100.0));
    s
}

#[test]
fn a_stroke_alone_does_not_touch_the_document_and_enter_commits_it_as_one_step() {
    let s = bar_session();
    let before = flat(&s);
    drag(&s, (100.0, 100.0), (140.0, 100.0));
    settle(&s);
    assert_eq!(flat(&s), before, "a pending warp is only a preview");
    let steps = s.engine().undo_state(s.engine().documents()[0]).unwrap().current;
    enter(&s);
    assert_ne!(flat(&s), before, "the bar was dragged to the right");
    let after = s.engine().undo_state(s.engine().documents()[0]).unwrap();
    assert_eq!((after.current, after.undo_label()), (steps + 1, Some("Warp transform")));
}

#[test]
fn undo_takes_the_last_stroke_back_and_redo_returns_it() {
    let s = bar_session();
    let before = flat(&s);
    let steps = || s.engine().undo_state(s.engine().documents()[0]).unwrap().current;
    let base = steps();
    drag(&s, (100.0, 100.0), (140.0, 100.0));
    s.dispatch(Intent::Undo);
    settle(&s);
    enter(&s);
    assert_eq!(flat(&s), before, "nothing left to commit after undoing the only stroke");
    assert_eq!(steps(), base, "undo went to the tool, not the document");

    drag(&s, (100.0, 100.0), (140.0, 100.0));
    s.dispatch(Intent::Undo);
    s.dispatch(Intent::Redo);
    settle(&s);
    enter(&s);
    assert_ne!(flat(&s), before);
}

#[test]
fn erase_and_smooth_need_an_existing_warp() {
    let s = bar_session();
    s.set_tool_option("behavior", Value::String("erase".into()));
    drag(&s, (100.0, 100.0), (140.0, 100.0));
    assert_eq!(s.model().message.as_deref(), Some("No warp to erase."));
    s.set_tool_option("behavior", Value::String("smooth".into()));
    drag(&s, (100.0, 100.0), (140.0, 100.0));
    assert_eq!(s.model().message.as_deref(), Some("No warp to smooth."));
}
