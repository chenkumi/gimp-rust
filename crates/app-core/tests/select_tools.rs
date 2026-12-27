//! The selection tools through `Session` and the tool framework: pointer events in, selection and undo history out.

use app_core::tool::{Button, Mods, OverlayShape, OverlayStyle, RawPointer};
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

/// The rubber band (not the handles of the adjustable rectangle, which stay).
fn band_shown(s: &app_core::Session) -> bool {
    s.host().overlay().shapes.iter().any(|(style, _)| *style == OverlayStyle::Rubber)
}

/// The rubber band goes once the marching ants can replace it.
fn wait_for_handover(s: &app_core::Session) {
    let t = std::time::Instant::now();
    while band_shown(s) {
        s.pump();
        assert!(t.elapsed().as_secs() < 20, "the band never handed over");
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
    assert!(!band_shown(&s), "the rubber band is gone after the release");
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
    assert_eq!(names, ["threshold", "antialias", "select_transparent", "sample_merged", "select-criterion", "feather", "feather-radius", "draw-mask"]);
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
    assert_eq!(names, ["threshold", "antialias", "select_transparent", "sample_merged", "select-criterion", "feather", "feather-radius", "diagonal", "contiguous", "draw-mask"]);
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
        assert!(t.elapsed().as_secs() < 20, "the outline never arrived");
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
    while band_shown(&s) {
        s.pump();
        assert!(t.elapsed().as_secs() < 20, "the band never handed over");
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
        assert!(t.elapsed().as_secs() < 20, "no preview outline");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(s.model().undo_label, before, "previewing selects nothing");
    s.pointer_up(&at(95.0, 60.0, 60, Mods::default()), Button::Primary);
    settle(&s);
    assert_eq!(s.model().undo_label.as_deref(), Some("Fuzzy Select"));
    let t = std::time::Instant::now();
    while s.region_preview().is_some() {
        s.pump();
        assert!(t.elapsed().as_secs() < 20, "the preview never handed over");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    // The option keeps its value.
    let option = s.model().tool_options.iter().find(|o| o.name == "threshold").unwrap().value.clone();
    assert!(matches!(option, app_core::OptionValue::Float { value, .. } if value == 15.0));
}

mod free_select_tests {
    use super::*;
    use app_core::tool::builtin::free_select::FREE_SELECT;
    use gimp_engine::Engine;
    use app_core::tool::{Key, KeyEvent, OverlayShape};

    fn press(s: &app_core::Session, p: (f32, f32), t: u64, mods: Mods) {
        s.pointer_down(&at(p.0, p.1, t, mods), Button::Primary);
    }
    fn release(s: &app_core::Session, p: (f32, f32), t: u64, mods: Mods) {
        s.pointer_up(&at(p.0, p.1, t, mods), Button::Primary);
    }
    /// A click far enough in time from the previous one not to be a double click.
    fn vertex(s: &app_core::Session, p: (f32, f32), n: u64, mods: Mods) {
        press(s, p, n * 2000, mods);
        release(s, p, n * 2000 + 30, mods);
    }
    fn key(s: &app_core::Session, key: Key) -> bool {
        s.tool_key(&KeyEvent { key, mods: Mods::default(), pressed: true })
    }
    fn polyline(s: &app_core::Session) -> Option<(usize, bool)> {
        s.host().overlay().shapes.iter().find_map(|(_, sh)| match sh {
            OverlayShape::Polyline { points, closed } => Some((points.len(), *closed)),
            _ => None,
        })
    }
    fn handles(s: &app_core::Session) -> usize {
        s.host().overlay().shapes.iter().filter(|(_, sh)| matches!(sh, OverlayShape::Handle { .. })).count()
    }

    #[test]
    fn clicks_make_vertices_a_click_on_the_first_closes_and_enter_selects_in_one_step() {
        let s = session();
        use_tool(&s, FREE_SELECT);
        let before = s.engine().undo_state(s.engine().documents()[0]).unwrap().steps.len();
        for (n, p) in [(50.0, 50.0), (150.0, 50.0), (150.0, 130.0)].into_iter().enumerate() {
            vertex(&s, p, n as u64, Mods::default());
        }
        assert_eq!((polyline(&s), handles(&s)), (Some((3, false)), 3));
        // Not applied yet.
        assert_eq!(s.model().selection_bounds, None);
        // A click within the grab radius of the first point closes the shape.
        vertex(&s, (52.0, 51.0), 3, Mods::default());
        assert_eq!(polyline(&s), Some((3, true)), "closed, and the click did not add a vertex");
        assert!(key(&s, Key::Enter));
        settle(&s);
        wait_for_handover(&s);
        let b = s.model().selection_bounds.expect("selection");
        assert_eq!((b.x, b.y, b.w, b.h), (50, 50, 100, 80));
        assert_eq!(s.model().undo_label.as_deref(), Some("Free Select"));
        let after = s.engine().undo_state(s.engine().documents()[0]).unwrap().steps.len();
        assert_eq!(after, before + 1);
        s.dispatch(Intent::Undo);
        settle(&s);
        assert_eq!(s.model().selection_bounds, None);
    }

    #[test]
    fn backspace_removes_the_last_vertex_reopens_a_closed_shape_and_escape_cancels() {
        let s = session();
        use_tool(&s, FREE_SELECT);
        for (n, p) in [(50.0, 50.0), (150.0, 50.0), (150.0, 130.0), (60.0, 120.0)].into_iter().enumerate() {
            vertex(&s, p, n as u64, Mods::default());
        }
        assert!(key(&s, Key::Backspace));
        assert_eq!(polyline(&s), Some((3, false)));
        vertex(&s, (50.0, 50.0), 9, Mods::default());
        assert_eq!(polyline(&s), Some((3, true)));
        assert!(key(&s, Key::Backspace));
        assert_eq!(polyline(&s), Some((3, false)), "re-opened, nothing removed");
        assert!(key(&s, Key::Escape));
        assert!(s.host().overlay().is_empty());
        assert!(!key(&s, Key::Escape), "nothing to cancel any more");
        settle(&s);
        // The shape selected as it closed; Esc drops the outline and leaves that selection (`gimp_free_select_tool_halt`).
        assert_eq!(s.model().selection_bounds, Some(gimp_engine::Rect::new(50, 50, 100, 80)));
    }

    #[test]
    fn a_drag_adds_a_free_segment_and_a_tiny_movement_in_a_click_adds_nothing() {
        let s = session();
        use_tool(&s, FREE_SELECT);
        vertex(&s, (50.0, 50.0), 0, Mods::default());
        press(&s, (100.0, 50.0), 2000, Mods::default());
        for i in 1..=5 {
            s.pointer_moved(&at(100.0 + 10.0 * i as f32, 50.0 + 6.0 * i as f32, 2000 + 20 * i, Mods::default()));
        }
        release(&s, (150.0, 80.0), 2200, Mods::default());
        let (points, closed) = polyline(&s).unwrap();
        assert!(!closed);
        assert_eq!(points, 2 + 5, "the vertex, the press and a point per motion");
        // A click that wobbled by a pixel is a vertex, without the free points.
        press(&s, (150.0, 140.0), 4000, Mods::default());
        s.pointer_moved(&at(151.0, 141.0, 4010, Mods::default()));
        release(&s, (151.0, 141.0), 4030, Mods::default());
        assert_eq!(polyline(&s).unwrap().0, 8);
    }

    #[test]
    fn a_vertex_of_the_closed_shape_can_be_dragged_before_it_is_selected() {
        let s = session();
        use_tool(&s, FREE_SELECT);
        for (n, p) in [(50.0, 50.0), (150.0, 50.0), (150.0, 130.0)].into_iter().enumerate() {
            vertex(&s, p, n as u64, Mods::default());
        }
        vertex(&s, (50.0, 50.0), 3, Mods::default());
        assert_eq!(polyline(&s), Some((3, true)));
        // Drag the vertex at (150, 130) to (200, 200).
        press(&s, (150.0, 130.0), 9000, Mods::default());
        s.pointer_moved(&at(200.0, 200.0, 9020, Mods::default()));
        release(&s, (200.0, 200.0), 9040, Mods::default());
        assert_eq!(polyline(&s), Some((3, true)), "moving a vertex neither adds one nor re-opens the shape");
        key(&s, Key::Enter);
        settle(&s);
        wait_for_handover(&s);
        let b = s.model().selection_bounds.unwrap();
        assert_eq!((b.x, b.y, b.w, b.h), (50, 50, 150, 150));
    }

    #[test]
    fn changing_the_tool_selects_an_unclosed_shape_and_shift_at_the_first_press_adds() {
        let s = session();
        use_tool(&s, select::RECT_SELECT);
        drag(&s, (10.0, 10.0), (40.0, 40.0), Mods::default());
        wait_for_handover(&s);
        use_tool(&s, FREE_SELECT);
        for (n, p) in [(200.0, 100.0), (260.0, 100.0), (260.0, 160.0)].into_iter().enumerate() {
            vertex(&s, p, n as u64, if n == 0 { SHIFT } else { Mods::default() });
        }
        use_tool(&s, select::RECT_SELECT);
        settle(&s);
        wait_for_handover(&s);
        let b = s.model().selection_bounds.unwrap();
        assert_eq!((b.x, b.y, b.x + b.w as i32, b.y + b.h as i32), (10, 10, 260, 160), "added to the rectangle");
    }

    #[test]
    fn fewer_than_three_points_select_nothing() {
        let s = session();
        use_tool(&s, FREE_SELECT);
        vertex(&s, (50.0, 50.0), 0, Mods::default());
        vertex(&s, (150.0, 50.0), 1, Mods::default());
        key(&s, Key::Enter);
        settle(&s);
        assert!(s.host().overlay().is_empty());
        assert_eq!(s.model().selection_bounds, None);
    }
}

/// 放開後矩形仍可調整(`gimptoolrectangle.c`):拖右邊只改寬度,且整個矩形仍只有一個復原步驟。
#[test]
fn the_released_rectangle_can_be_resized_and_moved() {
    let s = session();
    use_tool(&s, select::RECT_SELECT);
    drag(&s, (50.0, 40.0), (150.0, 100.0), Mods::default());
    wait_for_handover(&s);
    s.pump();
    drag(&s, (150.0, 70.0), (200.0, 70.0), Mods::default());
    s.pump();
    let b = s.model().selection_bounds.expect("selection");
    assert_eq!((b.x, b.y, b.w, b.h), (50, 40, 150, 60));
    drag(&s, (100.0, 70.0), (110.0, 90.0), Mods::default());
    s.pump();
    let b = s.model().selection_bounds.expect("selection");
    assert_eq!((b.x, b.y, b.w, b.h), (60, 60, 150, 60));
    s.dispatch(Intent::Undo);
    settle(&s);
    assert_eq!(s.model().selection_bounds, None, "the adjustments replaced the first step");
}

mod scissors_tests {
    use super::*;
    use app_core::tool::builtin::iscissors::ISCISSORS;
    use app_core::tool::{Key, KeyEvent};

    fn key(s: &app_core::Session, key: Key) -> bool {
        s.tool_key(&KeyEvent { key, mods: Mods::default(), pressed: true })
    }

    /// Clicks on a blank image (every path costs the same): three points, two Enters.
    #[test]
    fn clicks_place_points_enter_closes_the_curve_and_a_second_enter_selects() {
        let s = session();
        use_tool(&s, ISCISSORS);
        for (n, p) in [(50.0, 50.0), (150.0, 50.0), (150.0, 130.0)].into_iter().enumerate() {
            s.pointer_down(&at(p.0, p.1, n as u64 * 2000, SHIFT), Button::Primary);
            s.pointer_up(&at(p.0, p.1, n as u64 * 2000 + 30, SHIFT), Button::Primary);
        }
        assert!(key(&s, Key::Enter));
        settle(&s);
        assert_eq!(s.model().selection_bounds, None, "the first Enter only closes the curve");
        assert!(key(&s, Key::Enter));
        settle(&s);
        wait_for_handover(&s);
        let b = s.model().selection_bounds.expect("selection");
        assert!((45..=55).contains(&b.x) && (140..=160).contains(&(b.x + b.w as i32)), "{b:?}");
        assert!((45..=55).contains(&b.y) && (120..=140).contains(&(b.y + b.h as i32)), "{b:?}");
        assert_eq!(s.model().undo_label.as_deref(), Some("Scissors Select"));
    }
}

#[test]
fn free_select_shows_a_pending_segment_under_the_pointer() {
    let s = session();
    use_tool(&s, app_core::tool::builtin::free_select::FREE_SELECT);
    let none = Mods::default();
    // Nothing placed yet: hovering draws nothing.
    s.pointer_hover(&at(30.0, 30.0, 0, none));
    assert!(s.host().overlay().is_empty());
    click(&s, (100.0, 100.0), none);
    click(&s, (200.0, 100.0), none);
    click(&s, (200.0, 200.0), none);
    let last = |s: &app_core::Session| s.host().overlay().shapes.iter().rev().find_map(|(_, shape)| match shape {
        OverlayShape::Polyline { points, .. } => Some(points.clone()),
        _ => None,
    });
    assert!(s.pointer_hover(&at(150.0, 180.0, 100, none)));
    assert_eq!(last(&s), Some(vec![(200.0, 200.0), (150.0, 180.0)]));
    // Within the grab radius of the first point the segment ends on it.
    s.pointer_hover(&at(102.0, 101.0, 120, none));
    assert_eq!(last(&s), Some(vec![(200.0, 200.0), (100.0, 100.0)]));
}

#[test]
fn iscissors_undoes_and_redoes_its_curve_and_tells_what_a_click_does() {
    let s = session();
    use_tool(&s, app_core::tool::builtin::iscissors::ISCISSORS);
    let none = Mods::default();
    let vertices = |s: &app_core::Session| s.host().overlay().shapes.iter().filter(|(style, _)| *style == OverlayStyle::Handle).count();
    click(&s, (100.0, 100.0), none);
    click(&s, (200.0, 100.0), none);
    click(&s, (200.0, 200.0), none);
    assert_eq!(vertices(&s), 3);
    s.pointer_hover(&at(100.0, 100.0, 100, none));
    assert_eq!(s.host().status(), Some("Click to close the curve"));
    s.dispatch(Intent::Undo);
    assert_eq!(vertices(&s), 2);
    s.dispatch(Intent::Redo);
    assert_eq!(vertices(&s), 3);
    // Undone to the start: nothing is drawn, and redo brings the curve back.
    for _ in 0..3 {
        s.dispatch(Intent::Undo);
    }
    assert_eq!(vertices(&s), 0);
    s.dispatch(Intent::Redo);
    // The first point alone: a segment whose two ends coincide.
    assert_eq!(vertices(&s), 2);
}

#[test]
fn crop_selected_layers_only_resizes_the_layer_and_fills_what_is_new() {
    let s = session();
    use_tool(&s, select::RECT_SELECT);
    drag(&s, (10.0, 10.0), (110.0, 60.0), Mods::default());
    use_tool(&s, app_core::tool::builtin::crop_tool::CROP);
    s.set_tool_option("layer-only", gimp_engine::Value::Bool(true));
    s.tool_key(&app_core::tool::KeyEvent { key: app_core::tool::Key::Enter, mods: Mods::default(), pressed: true });
    settle(&s);
    let m = s.model();
    let layer = m.layers.iter().find(|l| l.active).unwrap();
    assert_eq!((layer.offset, layer.size), (gimp_engine::Point { x: 10, y: 10 }, gimp_engine::Size { w: 100, h: 50 }));
}

#[test]
fn foreground_select_takes_what_is_painted_on_enter() {
    use app_core::tool::builtin::foreground_tool::FOREGROUND_SELECT;
    use gimp_engine::Engine;
    let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let s = app_core::Session::new_blank((400, 300), gimp_engine::Resolution::default(), gimp_engine::Unit::Pixel, Some(white), gimp_engine::PixelFormat::RGBA8, gimp_engine::ColorSpace::SRGB, None);
    // A black square on the white background, then a loose outline around it and one stroke inside.
    use_tool(&s, select::RECT_SELECT);
    drag(&s, (100.0, 100.0), (150.0, 150.0), Mods::default());
    s.dispatch(Intent::FillWithColor { foreground: true });
    s.dispatch(Intent::SelectNone);
    settle(&s);
    use_tool(&s, FOREGROUND_SELECT);
    s.pointer_down(&at(80.0, 80.0, 0, Mods::default()), Button::Primary);
    for (i, p) in [(170.0, 80.0), (170.0, 170.0), (80.0, 170.0), (80.0, 82.0)].into_iter().enumerate() {
        s.pointer_moved(&at(p.0, p.1, 10 + i as u64, Mods::default()));
    }
    s.pointer_up(&at(80.0, 82.0, 40, Mods::default()), Button::Primary);
    settle(&s);
    drag(&s, (110.0, 125.0), (140.0, 125.0), Mods::default());
    // The first Enter shows the mask (selection + Quick Mask, not committed), the second applies it.
    let enter = || {
        s.tool_key(&app_core::tool::KeyEvent { key: app_core::tool::Key::Enter, pressed: true, mods: Mods::default() });
        settle(&s);
    };
    let doc = s.engine().documents()[0];
    let steps = s.engine().undo_state(doc).unwrap().steps.len();
    enter();
    assert_eq!(s.engine().undo_state(doc).unwrap().steps.len(), steps, "the preview is not in the history");
    assert_eq!(s.engine().document(doc).unwrap().selection_bounds, None);
    enter();
    let info = s.engine().document(doc).unwrap();
    assert!(!info.quick_mask);
    assert_eq!(s.engine().undo_state(doc).unwrap().steps.len(), steps + 1);
    let b = info.selection_bounds.expect("selection");
    assert_eq!((b.x, b.y, b.w, b.h), (100, 100, 50, 50));
}

/// Abort 排在耗時計算後面時,那個計算要略過且不算失敗。用 waker 讓執行緒停在 Begin 完成處,順序就是確定的。
#[test]
fn an_abort_skips_the_task_waiting_in_front_of_it() {
    use gimp_engine::command::{Command, SelectionOp, SelectionShape};
    let s = app_core::Session::new(200, 200);
    let doc = gimp_engine::Engine::documents(s.engine())[0];
    settle(&s);
    let (release, blocked) = std::sync::mpsc::channel::<()>();
    let blocked = std::sync::Mutex::new(Some(blocked));
    let host = s.host();
    let executor = host.executor();
    executor.set_waker(move || {
        if let Some(b) = blocked.lock().unwrap().take() {
            let _ = b.recv();
        }
    });
    let i = executor.new_interaction();
    executor.begin_transaction(i, "Test");
    // 這個命令真的執行的話會失敗(沒有這個圖層)。
    let shape = SelectionShape::Matting { layer: gimp_engine::LayerId(u64::MAX), outline: vec![], strokes: vec![], engine: Default::default(), iterations: 2, levels: 2, active_levels: 2 };
    executor.tx_task(i, "Task", Command::Select { doc, op: SelectionOp::Replace, shape });
    executor.abort_transaction(i);
    release.send(()).unwrap();
    executor.flush();
    let done = executor.poll();
    assert_eq!(done.len(), 3);
    assert!(done.iter().all(|c| c.result.is_ok()), "a superseded task is not a failure: {done:?}");
}

/// 改選項要立刻反映在已放下的矩形上,不必等下一個指標事件。
#[test]
fn turning_highlight_on_shades_the_pending_rectangle_at_once() {
    let s = session();
    use_tool(&s, select::RECT_SELECT);
    drag(&s, (50.0, 40.0), (150.0, 100.0), Mods::default());
    wait_for_handover(&s);
    let shaded = || s.host().overlay().shapes.iter().any(|(_, sh)| matches!(sh, OverlayShape::Shade { .. }));
    assert!(!shaded());
    s.set_tool_option("highlight", gimp_engine::Value::Bool(true));
    assert!(shaded(), "the outside is darkened right after the option changes");
}
