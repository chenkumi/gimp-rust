//! Selection intents through the application layer: model state, outline cache, modifiers' operations.

use app_core::{Intent, Session};

fn session() -> Session {
    Session::new(400, 300)
}

/// Waits for the queued commands and drains their events.
fn settle(s: &Session) {
    s.host().executor().flush();
    s.pump();
}

#[test]
fn the_outline_is_cached_until_the_selection_changes() {
    let s = session();
    s.dispatch(Intent::SelectAll);
    settle(&s);
    let a = s.selection_outline();
    let b = s.selection_outline();
    assert!(std::sync::Arc::ptr_eq(&a, &b), "same selection, same cached outline");

    s.dispatch(Intent::SelectInvert);
    settle(&s);
    let c = s.selection_outline();
    assert!(!std::sync::Arc::ptr_eq(&a, &c));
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
