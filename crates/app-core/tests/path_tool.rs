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

fn drag(s: &app_core::Session, from: (f32, f32), to: (f32, f32), shift: bool, n: u64) {
    let mut down = at(from.0, from.1, n * 2000);
    down.mods.shift = shift;
    s.pointer_down(&down, Button::Primary);
    let mut mv = at(to.0, to.1, n * 2000 + 20);
    mv.mods.shift = shift;
    s.pointer_moved(&mv);
    let mut up = at(to.0, to.1, n * 2000 + 40);
    up.mods.shift = shift;
    s.pointer_up(&up, Button::Primary);
    settle(s);
}

fn shift_click(s: &app_core::Session, p: (f32, f32), n: u64) {
    drag(s, p, p, true, n);
}

fn mode(s: &app_core::Session, m: &str) {
    s.set_tool_option("path-mode", gimp_engine::Value::String(m.into()));
}

fn nodes(s: &app_core::Session) -> Vec<(f32, f32)> {
    s.model().paths.iter().find(|p| p.active).map(|p| p.strokes.iter().flat_map(|st| st.nodes.iter().map(|n| n.pos)).collect()).unwrap_or_default()
}

fn two_anchor_path(s: &app_core::Session) {
    click(s, (100.0, 100.0), 0);
    click(s, (200.0, 100.0), 1);
}

#[test]
fn edit_mode_inserts_an_anchor_on_a_segment_and_shift_deletes_an_anchor() {
    let s = session();
    two_anchor_path(&s);
    mode(&s, "edit");
    drag(&s, (150.0, 100.0), (150.0, 140.0), false, 2);
    let n = nodes(&s);
    assert_eq!(n.len(), 3);
    assert!((n[1].0 - 150.0).abs() < 0.1 && (n[1].1 - 140.0).abs() < 0.01, "{n:?}");
    assert_eq!(s.model().undo_label.as_deref(), Some("Edit Path"));
    // The inserted anchor keeps the curve's shape through its handles (they lie on the old line).
    let n = s.model().paths[0].strokes[0].nodes[1];
    assert!(n.handle_in != n.pos && n.handle_out != n.pos);
    shift_click(&s, (150.0, 140.0), 3);
    assert_eq!(nodes(&s), vec![(100.0, 100.0), (200.0, 100.0)]);
}

#[test]
fn edit_mode_shift_on_a_segment_opens_a_closed_component_and_splits_an_open_one() {
    let s = session();
    for (n, p) in [(100.0, 100.0), (200.0, 100.0), (200.0, 200.0)].into_iter().enumerate() {
        click(&s, p, n as u64);
    }
    click(&s, (101.0, 101.0), 3); // closes it
    assert!(s.model().paths[0].strokes[0].closed);
    mode(&s, "edit");
    // Deleting the segment from (200,100) to (200,200): the component opens, starting after the cut.
    shift_click(&s, (200.0, 150.0), 4);
    let st = &s.model().paths[0].strokes[0];
    assert!(!st.closed);
    assert_eq!(st.nodes.iter().map(|n| n.pos).collect::<Vec<_>>(), vec![(200.0, 200.0), (100.0, 100.0), (200.0, 100.0)]);
    // An open component splits in two where its segment is deleted.
    shift_click(&s, (150.0, 100.0), 5);
    let m = s.model();
    let strokes = &m.paths[0].strokes;
    assert_eq!(strokes.len(), 2);
    assert_eq!(strokes[0].nodes.len() + strokes[1].nodes.len(), 3);
}

#[test]
fn edit_mode_shift_on_a_handle_collapses_it_and_a_press_on_an_anchor_pulls_a_handle_out() {
    let s = session();
    // An anchor with handles: press, drag, release.
    drag(&s, (100.0, 100.0), (130.0, 100.0), false, 0);
    mode(&s, "edit");
    let n = s.model().paths[0].strokes[0].nodes[0];
    assert_eq!((n.handle_in, n.handle_out), ((70.0, 100.0), (130.0, 100.0)));
    shift_click(&s, (130.0, 100.0), 1);
    let n = s.model().paths[0].strokes[0].nodes[0];
    assert_eq!((n.handle_in, n.handle_out), ((70.0, 100.0), (100.0, 100.0)));
    // The in-handle is out and the out-handle is not: a drag from the anchor pulls the out-handle.
    drag(&s, (100.0, 100.0), (100.0, 160.0), false, 2);
    let n = s.model().paths[0].strokes[0].nodes[0];
    assert_eq!((n.pos, n.handle_in, n.handle_out), ((100.0, 100.0), (70.0, 100.0), (100.0, 160.0)));
}

#[test]
fn dragging_a_curve_reshapes_it_through_the_two_handles() {
    let s = session();
    two_anchor_path(&s);
    // Halfway along the segment both handles take the drag with the same weight (1 / (3 t (1 - t)^2) at t = 1/2).
    drag(&s, (150.0, 100.0), (150.0, 130.0), false, 2);
    let st = &s.model().paths[0].strokes[0];
    let (a, b) = (st.nodes[0], st.nodes[1]);
    assert_eq!((a.pos, b.pos), ((100.0, 100.0), (200.0, 100.0)));
    assert!((a.handle_out.1 - 140.0).abs() < 0.01 && (b.handle_in.1 - 140.0).abs() < 0.01, "{:?} {:?}", a.handle_out, b.handle_in);
    assert_eq!((a.handle_out.0, b.handle_in.0), (100.0, 200.0));
    // The curve now bulges by 3/4 of the 40 px the handles moved.
    let mid = st.flatten().into_iter().map(|p| p.1).fold(0.0f32, f32::max);
    assert!((mid - 130.0).abs() < 1.0, "{mid}");
}

#[test]
fn shift_adds_anchors_to_the_selection_and_a_drag_moves_them_all() {
    let s = session();
    for (n, p) in [(100.0, 100.0), (200.0, 100.0), (300.0, 100.0)].into_iter().enumerate() {
        click(&s, p, n as u64);
    }
    click(&s, (100.0, 100.0), 3);
    shift_click(&s, (200.0, 100.0), 4);
    drag(&s, (200.0, 100.0), (210.0, 130.0), false, 5);
    assert_eq!(nodes(&s), vec![(110.0, 130.0), (210.0, 130.0), (300.0, 100.0)]);
    // Shift on a selected anchor takes it out again; the other one moves alone.
    shift_click(&s, (110.0, 130.0), 6);
    drag(&s, (210.0, 130.0), (210.0, 150.0), false, 7);
    assert_eq!(nodes(&s), vec![(110.0, 130.0), (210.0, 150.0), (300.0, 100.0)]);
}

#[test]
fn an_end_anchor_connects_to_another_component_s_end_and_a_new_component_starts_with_shift() {
    let s = session();
    two_anchor_path(&s); // (100,100) – (200,100)
    shift_click(&s, (100.0, 200.0), 2); // a second component
    click(&s, (200.0, 200.0), 3);
    assert_eq!(s.model().paths[0].strokes.len(), 2);
    // The second component's end is selected: a click on the first one's end joins them.
    click(&s, (200.0, 100.0), 4);
    let st = &s.model().paths[0].strokes;
    assert_eq!(st.len(), 1);
    assert_eq!(st[0].nodes.iter().map(|n| n.pos).collect::<Vec<_>>(), vec![(100.0, 200.0), (200.0, 200.0), (200.0, 100.0), (100.0, 100.0)]);
    assert!(!st[0].closed);
}

#[test]
fn move_mode_drags_a_component_or_the_whole_path() {
    let s = session();
    two_anchor_path(&s);
    shift_click(&s, (100.0, 200.0), 2);
    click(&s, (200.0, 200.0), 3);
    mode(&s, "move");
    // On the second component: only it moves.
    drag(&s, (150.0, 200.0), (150.0, 230.0), false, 4);
    assert_eq!(nodes(&s), vec![(100.0, 100.0), (200.0, 100.0), (100.0, 230.0), (200.0, 230.0)]);
    // On empty canvas: the whole path.
    drag(&s, (300.0, 50.0), (310.0, 60.0), false, 5);
    assert_eq!(nodes(&s), vec![(110.0, 110.0), (210.0, 110.0), (110.0, 240.0), (210.0, 240.0)]);
}

#[test]
fn with_no_active_path_a_click_on_another_path_picks_it_and_escape_leaves_the_path() {
    let s = session();
    two_anchor_path(&s);
    let first = s.model().paths[0].id;
    assert!(press_key(&s, Key::Escape)); // deselects the anchor
    assert!(press_key(&s, Key::Escape)); // leaves the path
    assert!(s.model().paths.iter().all(|p| !p.active));
    click(&s, (100.0, 250.0), 2); // starts a second path
    click(&s, (200.0, 250.0), 3);
    let m = s.model();
    assert_eq!(m.paths.len(), 2);
    let second = m.paths.iter().find(|p| p.active).unwrap().id;
    assert_ne!(first, second);
    assert!(press_key(&s, Key::Escape));
    assert!(press_key(&s, Key::Escape));
    // A click on the first path's curve makes it the active path instead of starting a component.
    click(&s, (150.0, 100.0), 4);
    let m = s.model();
    assert_eq!(m.paths.len(), 2);
    assert_eq!(m.paths.iter().find(|p| p.active).map(|p| p.id), Some(first));
}
