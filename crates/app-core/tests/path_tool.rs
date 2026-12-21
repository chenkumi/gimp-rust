//! The Paths tool through `Session`: pointer and key events in, the path in the model and the undo history out.

use app_core::tool::builtin::path_tool::PATH;
use app_core::tool::{Button, Key, KeyEvent, Mods, RawPointer, ToolId};
use app_core::Intent;

fn session() -> app_core::Session {
    let s = app_core::Session::new(400, 300);
    s.set_tool(&ToolId::new(PATH));
    s
}

fn at(x: f32, y: f32, t_ms: u64) -> RawPointer {
    RawPointer::mouse(x, y, t_ms * 1000)
}

fn settle(s: &app_core::Session) {
    s.host().executor().flush();
    s.pump();
}

/// A click far enough in time from the previous one not to be a double click.
fn click(s: &app_core::Session, p: (f32, f32), n: u64) {
    s.pointer_down(&at(p.0, p.1, n * 2000), Button::Primary);
    s.pointer_up(&at(p.0, p.1, n * 2000 + 30), Button::Primary);
    settle(s);
}

fn press_key(s: &app_core::Session, key: Key) -> bool {
    let handled = s.tool_key(&KeyEvent { key, mods: Mods::default(), pressed: true });
    settle(s);
    handled
}

#[test]
fn clicks_add_anchors_a_click_on_the_first_closes_and_enter_selects() {
    let s = session();
    for (n, p) in [(50.0, 50.0), (150.0, 50.0), (150.0, 130.0)].into_iter().enumerate() {
        click(&s, p, n as u64);
    }
    let m = s.model();
    assert_eq!(m.paths.len(), 1);
    assert_eq!((m.paths[0].name.as_str(), m.paths[0].active), ("Unnamed", true));
    assert_eq!((m.paths[0].strokes[0].nodes.len(), m.paths[0].strokes[0].closed), (3, false));
    assert_eq!(m.undo_label.as_deref(), Some("Edit Path"));
    // A click within the grab radius of the first anchor closes the component without adding one.
    click(&s, (52.0, 51.0), 3);
    let stroke = &s.model().paths[0].strokes[0];
    assert_eq!((stroke.nodes.len(), stroke.closed), (3, true));
    assert!(press_key(&s, Key::Enter));
    let t = std::time::Instant::now();
    while s.model().selection_bounds.is_none() {
        s.pump();
        assert!(t.elapsed().as_secs() < 5, "no selection came");
    }
    let b = s.model().selection_bounds.unwrap();
    assert_eq!((b.x, b.y, b.w, b.h), (50, 50, 100, 80));
}

#[test]
fn dragging_a_new_anchor_pulls_out_symmetric_handles() {
    let s = session();
    s.pointer_down(&at(100.0, 100.0, 0), Button::Primary);
    s.pointer_moved(&at(130.0, 100.0, 20));
    s.pointer_up(&at(130.0, 100.0, 40), Button::Primary);
    settle(&s);
    let n = s.model().paths[0].strokes[0].nodes[0];
    assert_eq!((n.pos, n.handle_out, n.handle_in), ((100.0, 100.0), (130.0, 100.0), (70.0, 100.0)));
}

#[test]
fn dragging_an_anchor_moves_its_handles_and_delete_removes_it() {
    let s = session();
    click(&s, (100.0, 100.0), 0);
    click(&s, (200.0, 100.0), 1);
    s.pointer_down(&at(200.0, 100.0, 4000), Button::Primary);
    s.pointer_moved(&at(210.0, 120.0, 4020));
    s.pointer_up(&at(210.0, 120.0, 4040), Button::Primary);
    settle(&s);
    let nodes = s.model().paths[0].strokes[0].nodes.clone();
    assert_eq!((nodes[0].pos, nodes[1].pos), ((100.0, 100.0), (210.0, 120.0)));
    assert!(press_key(&s, Key::Delete));
    assert_eq!(s.model().paths[0].strokes[0].nodes.len(), 1);
    click(&s, (100.0, 100.0), 3);
    assert!(press_key(&s, Key::Delete));
    assert!(s.model().paths[0].strokes.is_empty(), "the last anchor takes its component with it");
}

#[test]
fn the_paths_panel_intents_rename_hide_duplicate_and_delete() {
    let s = session();
    click(&s, (50.0, 50.0), 0);
    let id = s.model().paths[0].id;
    s.dispatch(Intent::RenamePath(id, "Outline".into()));
    s.dispatch(Intent::SetPathVisible(id, false));
    s.dispatch(Intent::DuplicatePath(id));
    settle(&s);
    let m = s.model();
    assert_eq!(m.paths.iter().map(|p| (p.name.as_str(), p.visible)).collect::<Vec<_>>(), [("Outline", false), ("Outline copy", false)]);
    s.dispatch(Intent::DeletePath(id));
    settle(&s);
    assert_eq!(s.model().paths.len(), 1);
}
