//! Selection intents through the application layer: model state, outline cache, modifiers' operations.

use app_core::{Intent, SelectionOp, Session};

fn session() -> Session {
    Session::new(400, 300)
}

/// Waits for the queued commands and drains their events.
fn settle(s: &Session) {
    s.host().executor().flush();
    s.pump();
}

#[test]
fn a_rect_select_shows_up_in_the_model_and_the_outline() {
    let s = session();
    assert_eq!(s.model().selection_bounds, None);
    assert!(s.selection_outline().loops.is_empty());

    s.dispatch(Intent::SelectRect { from: (50.0, 40.0), to: (150.2, 100.0), op: SelectionOp::Replace });
    s.pump();
    let m = s.model();
    let b = m.selection_bounds.expect("selection");
    // Corners snap outwards to whole pixels.
    assert_eq!((b.x, b.y, b.w, b.h), (50, 40, 101, 60));
    assert!(m.selection_gen > 0);
    assert_eq!(s.selection_outline().loops.len(), 1);
}

#[test]
fn the_outline_is_cached_until_the_selection_changes() {
    let s = session();
    s.dispatch(Intent::SelectEllipse { from: (10.0, 10.0), to: (200.0, 150.0), op: SelectionOp::Replace });
    s.pump();
    let a = s.selection_outline();
    let b = s.selection_outline();
    assert!(std::sync::Arc::ptr_eq(&a, &b), "same selection, same cached outline");

    s.dispatch(Intent::SelectInvert);
    settle(&s);
    let c = s.selection_outline();
    assert!(!std::sync::Arc::ptr_eq(&a, &c));
}

#[test]
fn add_and_subtract_combine_with_the_existing_selection() {
    let s = session();
    s.dispatch(Intent::SelectRect { from: (0.0, 0.0), to: (100.0, 100.0), op: SelectionOp::Replace });
    s.dispatch(Intent::SelectRect { from: (200.0, 0.0), to: (300.0, 100.0), op: SelectionOp::Add });
    s.pump();
    assert_eq!(s.selection_outline().loops.len(), 2, "two separate rectangles");
    s.dispatch(Intent::SelectRect { from: (0.0, 0.0), to: (100.0, 100.0), op: SelectionOp::Subtract });
    s.pump();
    assert_eq!(s.selection_outline().loops.len(), 1);
    s.dispatch(Intent::SelectNone);
    settle(&s);
    assert_eq!(s.model().selection_bounds, None);
    assert!(s.selection_outline().loops.is_empty());
}

#[test]
fn undo_brings_the_selection_back_and_updates_the_outline() {
    let s = session();
    s.dispatch(Intent::SelectAll);
    settle(&s);
    assert!(s.model().selection_bounds.is_some());
    s.dispatch(Intent::Undo);
    settle(&s);
    assert_eq!(s.model().selection_bounds, None);
    assert!(s.selection_outline().loops.is_empty());
    s.dispatch(Intent::Redo);
    settle(&s);
    assert_eq!(s.selection_outline().loops.len(), 1);
}

/// Pumps engine events until the background task is gone (or fails the test after 20 s).
fn wait_idle(s: &Session) {
    let t = std::time::Instant::now();
    loop {
        s.pump();
        if s.model().task.is_none() {
            return;
        }
        assert!(t.elapsed().as_secs() < 20, "task did not finish");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
fn the_wand_selects_from_the_active_layer_in_the_background() {
    let s = session();
    // The sketch layer is transparent except for strokes: a click on an empty spot selects the transparent area.
    s.dispatch(Intent::SelectWand { at: (2.0, 2.0), op: SelectionOp::Replace });
    wait_idle(&s);
    assert!(s.model().selection_bounds.is_some());
    assert!(!s.selection_outline().loops.is_empty());
}

#[test]
fn the_wand_reports_a_loading_label_the_moment_it_is_clicked() {
    let s = session();
    s.dispatch(Intent::SelectWand { at: (2.0, 2.0), op: SelectionOp::Replace });
    // No pump yet: the label must already be there, before the engine has said anything.
    let task = s.model().task.expect("a busy indicator right after the click");
    assert_eq!(task.label, "Magic wand");
    wait_idle(&s);
    assert!(s.model().task.is_none(), "the indicator goes away when the task finishes");
}

#[test]
fn a_second_wand_click_while_one_runs_is_refused_with_a_message() {
    let s = Session::new(4000, 3000);
    s.dispatch(Intent::SelectWand { at: (2.0, 2.0), op: SelectionOp::Replace });
    s.dispatch(Intent::SelectWand { at: (3.0, 3.0), op: SelectionOp::Add });
    assert_eq!(s.model().message.as_deref(), Some("a task is already running"));
    wait_idle(&s);
}