//! The selection tools through `Session` and the tool framework: pointer events in, selection and undo history out.

use app_core::tool::{Button, Mods, RawPointer};
use app_core::tool::builtin::select;
use app_core::tool::ToolId;
use app_core::Intent;

fn session() -> app_core::Session {
    app_core::Session::new(400, 300)
}

fn at(x: f32, y: f32, t_ms: u64, mods: Mods) -> RawPointer {
    RawPointer { mods, ..RawPointer::mouse(x, y, t_ms * 1000) }
}

fn use_tool(s: &app_core::Session, id: &str) {
    s.set_tool(&ToolId::new(id));
}

/// Press, move, release, then wait for the executor and drain the engine events.
fn drag(s: &app_core::Session, from: (f32, f32), to: (f32, f32), mods: Mods) {
    s.pointer_down(&at(from.0, from.1, 0, mods), Button::Primary);
    s.pointer_moved(&at(to.0, to.1, 20, mods));
    s.pointer_up(&at(to.0, to.1, 40, mods), Button::Primary);
    settle(s);
}

fn click(s: &app_core::Session, p: (f32, f32), mods: Mods) {
    s.pointer_down(&at(p.0, p.1, 0, mods), Button::Primary);
    s.pointer_up(&at(p.0, p.1, 30, mods), Button::Primary);
    settle(s);
}

/// The rubber band goes once the marching ants can replace it.
fn wait_for_handover(s: &app_core::Session) {
    let t = std::time::Instant::now();
    while !s.host().overlay().is_empty() {
        s.pump();
        assert!(t.elapsed().as_secs() < 5, "the band never handed over");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn settle(s: &app_core::Session) {
    s.host().executor().flush();
    s.pump();
}

const SHIFT: Mods = Mods { shift: true, ctrl: false, alt: false };
const CTRL: Mods = Mods { shift: false, ctrl: true, alt: false };

#[test]
fn a_rect_drag_selects_with_one_undo_step() {
    let s = session();
    use_tool(&s, select::RECT_SELECT);
    drag(&s, (50.2, 40.4), (150.6, 100.0), Mods::default());
    wait_for_handover(&s);
    let b = s.model().selection_bounds.expect("selection");
    // PIXEL_BORDER rounding: 50.2 -> 50, 150.6 -> 151, 40.4 -> 40.
    assert_eq!((b.x, b.y, b.w, b.h), (50, 40, 101, 60));
    assert!(s.host().overlay().is_empty(), "the rubber band is gone after the release");
    assert_eq!(s.model().undo_label.as_deref(), Some("Rectangle Select"));
    s.dispatch(Intent::Undo);
    settle(&s);
    assert_eq!(s.model().selection_bounds, None);
}

#[test]
fn shift_adds_and_a_click_outside_clears() {
    let s = session();
    use_tool(&s, select::RECT_SELECT);
    drag(&s, (10.0, 10.0), (50.0, 50.0), Mods::default());
    drag(&s, (100.0, 100.0), (140.0, 140.0), SHIFT);
    s.pump();
    assert_eq!(s.selection_outline().loops.len(), 2, "two separate rectangles");
    // A click outside both: Replace clears.
    click(&s, (300.0, 250.0), Mods::default());
    assert_eq!(s.model().selection_bounds, None);
}

#[test]
fn ctrl_subtracts_from_the_selection() {
    let s = session();
    use_tool(&s, select::RECT_SELECT);
    drag(&s, (10.0, 10.0), (50.0, 50.0), Mods::default());
    drag(&s, (100.0, 100.0), (140.0, 140.0), SHIFT);
    drag(&s, (10.0, 10.0), (50.0, 50.0), CTRL);
    assert_eq!(s.selection_outline().loops.len(), 1);
}

#[test]
fn select_by_color_uses_its_own_undo_label() {
    let s = session();
    use_tool(&s, select::BY_COLOR_SELECT);
    let names: Vec<_> = s.model().tool_options.iter().map(|o| o.name.clone()).collect();
    assert_eq!(names, ["threshold", "antialias", "select_transparent", "sample_merged", "feather", "feather-radius"]);
    click(&s, (200.0, 150.0), Mods::default());
    assert!(s.model().selection_bounds.is_some());
    assert_eq!(s.model().undo_label.as_deref(), Some("Select by Color"));
}

#[test]
fn a_shift_click_outside_keeps_the_selection() {
    let s = session();
    use_tool(&s, select::RECT_SELECT);
    drag(&s, (10.0, 10.0), (50.0, 50.0), Mods::default());
    let before = s.model().undo_label.clone();
    click(&s, (300.0, 250.0), SHIFT);
    assert!(s.model().selection_bounds.is_some());
    assert_eq!(s.model().undo_label, before, "no new undo step");
}

#[test]
fn the_wand_selects_the_uniform_layer_and_its_options_reach_the_command() {
    let s = session();
    use_tool(&s, select::FUZZY_SELECT);
    let names: Vec<_> = s.model().tool_options.iter().map(|o| o.name.clone()).collect();
    assert_eq!(names, ["threshold", "antialias", "select_transparent", "sample_merged", "feather", "feather-radius", "diagonal", "contiguous"]);
    click(&s, (200.0, 150.0), Mods::default());
    let b = s.model().selection_bounds.expect("the wand selected something");
    assert!(b.w > 0 && b.h > 0);
    assert_eq!(s.model().undo_label.as_deref(), Some("Fuzzy Select"));
}

#[test]
fn escape_during_a_drag_selects_nothing() {
    let s = session();
    use_tool(&s, select::RECT_SELECT);
    s.pointer_down(&at(10.0, 10.0, 0, Mods::default()), Button::Primary);
    s.pointer_moved(&at(60.0, 60.0, 20, Mods::default()));
    assert!(s.model().stroking, "a drag is in progress");
    assert!(!s.host().overlay().is_empty());
    let esc = app_core::tool::KeyEvent { key: app_core::tool::Key::Escape, mods: Mods::default(), pressed: true };
    assert!(s.tool_key(&esc));
    s.pointer_up(&at(60.0, 60.0, 40, Mods::default()), Button::Primary);
    settle(&s);
    assert_eq!(s.model().selection_bounds, None);
    assert!(s.host().overlay().is_empty());
}

#[test]
fn the_outline_is_prepared_in_the_background() {
    let s = session();
    use_tool(&s, select::RECT_SELECT);
    drag(&s, (10.0, 10.0), (50.0, 50.0), Mods::default());
    // The first call may return the previous (empty) outline while the computation runs; it must arrive soon.
    let t = std::time::Instant::now();
    while s.selection_outline_ready().loops.is_empty() {
        assert!(t.elapsed().as_secs() < 5, "the outline never arrived");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(s.selection_outline_ready().loops.len(), 1);
}

#[test]
fn the_rubber_band_stays_until_the_new_selection_can_be_drawn() {
    let s = session();
    use_tool(&s, select::RECT_SELECT);
    s.pointer_down(&at(10.0, 10.0, 0, Mods::default()), Button::Primary);
    s.pointer_moved(&at(60.0, 60.0, 20, Mods::default()));
    s.pointer_up(&at(60.0, 60.0, 40, Mods::default()), Button::Primary);
    assert!(!s.host().overlay().is_empty(), "the band is still there right after the release");
    s.host().executor().flush();
    // Until the outline is ready the band is kept; once it is, the result reaches the tool and the band goes.
    let t = std::time::Instant::now();
    while !s.host().overlay().is_empty() {
        s.pump();
        assert!(t.elapsed().as_secs() < 5, "the band never handed over");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(s.selection_outline_ready().loops.len(), 1, "the ants are ready when the band goes");
}

#[test]
fn a_cleared_selection_leaves_no_old_outline_for_the_next_one() {
    let s = session();
    use_tool(&s, select::RECT_SELECT);
    drag(&s, (10.0, 10.0), (50.0, 50.0), Mods::default());
    wait_for_handover(&s);
    while s.selection_outline_ready().loops.is_empty() {
        s.pump();
    }
    click(&s, (300.0, 250.0), Mods::default()); // clears
    wait_for_handover(&s);
    s.pump();
    assert_eq!(s.model().selection_bounds, None);
    // The next selection must not start out with the cleared one's outline.
    s.pointer_down(&at(100.0, 100.0, 0, Mods::default()), Button::Primary);
    s.pointer_moved(&at(140.0, 140.0, 20, Mods::default()));
    s.pointer_up(&at(140.0, 140.0, 40, Mods::default()), Button::Primary);
    s.host().executor().flush();
    s.pump();
    for _ in 0..200 {
        let o = s.selection_outline_ready();
        if let Some(l) = o.loops.first() {
            assert!(l.iter().all(|p| p.x >= 100), "an outline of the earlier selection showed up: {l:?}");
        }
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn the_wand_after_a_clear_does_not_show_the_cleared_outline_either() {
    let s = session();
    use_tool(&s, select::RECT_SELECT);
    drag(&s, (10.0, 10.0), (50.0, 50.0), Mods::default());
    wait_for_handover(&s);
    while s.selection_outline_ready().loops.is_empty() {
        s.pump();
    }
    click(&s, (300.0, 250.0), Mods::default()); // clears
    wait_for_handover(&s);
    assert_eq!(s.model().selection_bounds, None);
    use_tool(&s, select::FUZZY_SELECT);
    click(&s, (200.0, 150.0), Mods::default());
    for _ in 0..200 {
        let o = s.selection_outline_ready();
        // The uniform layer is selected whole: its outline is never the earlier 40x40 square.
        assert!(o.loops.iter().all(|l| l.iter().any(|p| p.x > 60 || p.y > 60)), "the cleared selection's outline showed up");
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(s.model().selection_bounds.is_some());
}

#[test]
fn undo_pressed_while_the_wand_is_still_computing_undoes_the_wand() {
    let s = app_core::Session::new(4000, 3000);
    use_tool(&s, select::FUZZY_SELECT);
    let at_start = s.model().undo_label;
    s.pointer_down(&at(2.0, 2.0, 0, Mods::default()), Button::Primary);
    s.pointer_up(&at(2.0, 2.0, 30, Mods::default()), Button::Primary);
    s.dispatch(Intent::Undo); // no waiting: queued behind the wand
    settle(&s);
    assert_eq!(s.model().selection_bounds, None);
    assert_eq!(s.model().undo_label, at_start);
    assert!(s.model().can_redo);
}

#[test]
fn dragging_the_wand_changes_the_threshold_previews_and_selects_on_release() {
    let s = session();
    use_tool(&s, select::FUZZY_SELECT);
    let threshold = |s: &app_core::Session| s.host().region_preview().map(|r| r.options.threshold);
    let before = s.model().undo_label.clone();
    s.pointer_down(&at(100.0, 100.0, 0, Mods::default()), Button::Primary);
    assert_eq!(threshold(&s), Some(15.0));
    // One step per two pixels along the longer axis.
    s.pointer_moved(&at(140.0, 110.0, 20, Mods::default()));
    assert_eq!(threshold(&s), Some(35.0));
    s.pointer_moved(&at(95.0, 60.0, 40, Mods::default()));
    assert_eq!(threshold(&s), Some(0.0), "up and left lower it, clamped");
    let t = std::time::Instant::now();
    while s.region_preview().is_none() {
        assert!(t.elapsed().as_secs() < 5, "no preview outline");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(s.model().undo_label, before, "previewing selects nothing");
    s.pointer_up(&at(95.0, 60.0, 60, Mods::default()), Button::Primary);
    settle(&s);
    assert_eq!(s.model().undo_label.as_deref(), Some("Fuzzy Select"));
    let t = std::time::Instant::now();
    while s.region_preview().is_some() {
        s.pump();
        assert!(t.elapsed().as_secs() < 5, "the preview never handed over");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    // The option keeps its value.
    let option = s.model().tool_options.iter().find(|o| o.name == "threshold").unwrap().value.clone();
    assert!(matches!(option, app_core::OptionValue::Float { value, .. } if value == 15.0));
}
