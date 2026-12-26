//! Several layers selected in the panel: the layer intents, Move and Align act on all of them.

use app_core::tool::builtin::{move_tool, paint};
use app_core::tool::{Button, RawPointer, ToolId};
use app_core::{Intent, Session};
use gimp_engine::{LayerId, Point};

fn settle(s: &Session) {
    s.host().executor().flush();
    s.pump();
}

/// A session with three layers; returns them top to bottom (the last one is the background).
fn three() -> (Session, Vec<LayerId>) {
    let s = Session::new(100, 100);
    // The demo document comes with some layers: keep the bottom one.
    s.dispatch(Intent::AddLayer);
    s.dispatch(Intent::AddLayer);
    settle(&s);
    let ids: Vec<LayerId> = s.model().layers.iter().map(|l| l.id).collect();
    for &id in &ids[2..ids.len() - 1] {
        s.dispatch(Intent::RemoveLayer(id));
    }
    s.dispatch(Intent::SelectLayer(ids[0]));
    settle(&s);
    let ids: Vec<LayerId> = s.model().layers.iter().map(|l| l.id).collect();
    assert_eq!(ids.len(), 3);
    (s, ids)
}

fn selected(s: &Session) -> Vec<LayerId> {
    s.model().layers.iter().filter(|l| l.selected).map(|l| l.id).collect()
}

fn order(s: &Session) -> Vec<LayerId> {
    s.model().layers.iter().map(|l| l.id).collect()
}

#[test]
fn ctrl_toggles_and_shift_extends_and_a_new_layer_collapses_the_selection() {
    let (s, ids) = three();
    assert_eq!(selected(&s), [ids[0]]);
    let steps = s.model().history_current;
    s.dispatch(Intent::ToggleLayerSelected(ids[2]));
    assert_eq!(selected(&s), [ids[0], ids[2]]);
    s.dispatch(Intent::SelectLayer(ids[2]));
    assert_eq!(s.model().history_current, steps, "choosing layers is not an undo step");
    s.dispatch(Intent::SelectLayer(ids[0]));
    s.dispatch(Intent::ToggleLayerSelected(ids[2]));
    s.dispatch(Intent::ToggleLayerSelected(ids[2]));
    assert_eq!(selected(&s), [ids[0]]);
    s.dispatch(Intent::ToggleLayerSelected(ids[0]));
    assert_eq!(selected(&s), [ids[0]], "the last one stays");
    s.dispatch(Intent::ExtendLayerSelection(ids[2]));
    assert_eq!(selected(&s), ids);
    s.dispatch(Intent::AddLayer);
    settle(&s);
    assert_eq!(selected(&s).len(), 1);
}

#[test]
fn stacking_duplicating_and_removing_act_on_all_selected_in_one_step() {
    let (s, ids) = three();
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    s.dispatch(Intent::ToggleLayerSelected(b));
    let steps = s.model().history_current;
    // The top one is selected: Raise does nothing.
    s.dispatch(Intent::RaiseLayer);
    settle(&s);
    assert_eq!((order(&s), s.model().history_current), (vec![a, b, c], steps));
    s.dispatch(Intent::LowerLayer);
    settle(&s);
    assert_eq!(order(&s), [c, a, b]);
    s.dispatch(Intent::LayerToTop);
    settle(&s);
    assert_eq!((order(&s), s.model().history_current), (vec![a, b, c], steps + 2));

    s.dispatch(Intent::DuplicateLayer(selected(&s)[0]));
    settle(&s);
    assert_eq!(s.model().layers.len(), 5);
    let copies = selected(&s);
    assert!(copies.len() == 2 && copies.iter().all(|id| !ids.contains(id)), "{copies:?}");
    assert_eq!(s.model().history_current, steps + 3);
    s.dispatch(Intent::RemoveLayer(copies[0]));
    settle(&s);
    assert_eq!((order(&s), s.model().history_current), (vec![a, b, c], steps + 4));
}

#[test]
fn move_takes_all_selected_layers_and_painting_refuses() {
    let (s, ids) = three();
    s.dispatch(Intent::ToggleLayerSelected(ids[1]));
    s.set_tool(&ToolId::new(paint::PENCIL));
    let steps = s.model().history_current;
    s.pointer_down(&RawPointer::mouse(10.0, 10.0, 0), Button::Primary);
    s.pointer_up(&RawPointer::mouse(10.0, 10.0, 30_000), Button::Primary);
    settle(&s);
    assert_eq!(s.model().history_current, steps);
    assert_eq!(s.model().message.as_deref(), Some("Select only one layer"));

    s.set_tool(&ToolId::new(move_tool::MOVE));
    s.set_tool_option("move-current", gimp_engine::Value::Bool(true));
    s.pointer_down(&RawPointer::mouse(10.0, 10.0, 100_000), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(25.0, 30.0, 130_000));
    s.pointer_up(&RawPointer::mouse(25.0, 30.0, 160_000), Button::Primary);
    settle(&s);
    let offsets: Vec<Point> = s.model().layers.iter().map(|l| l.offset).collect();
    let moved = Point { x: 15, y: 20 };
    assert_eq!(offsets, [moved, moved, Point { x: 0, y: 0 }]);
    assert_eq!(s.model().history_current, steps + 1);
}

#[test]
fn flip_and_merge_down_take_every_selected_layer_in_one_step() {
    let (s, ids) = three();
    s.dispatch(Intent::ToggleLayerSelected(ids[1]));
    let steps = s.model().history_current;
    s.dispatch(Intent::FlipLayer { horizontal: true });
    s.dispatch(Intent::RotateLayer(gimp_engine::Rotation::Half));
    settle(&s);
    assert_eq!(s.model().history_current, steps + 2);
    // The two selected layers and the one below them become one.
    s.dispatch(Intent::MergeDown);
    settle(&s);
    assert_eq!(s.model().history_current, steps + 3);
    assert_eq!(s.model().layers.len(), 1);
    assert_eq!(selected(&s).len(), 1);
}

#[test]
fn the_flip_and_rotate_tools_take_every_selected_layer() {
    let (s, ids) = three();
    // Move the top layer aside, then flip both: it changes places about the middle of the two.
    s.set_tool(&ToolId::new(move_tool::MOVE));
    s.set_tool_option("move-current", gimp_engine::Value::Bool(true));
    s.pointer_down(&RawPointer::mouse(10.0, 10.0, 0), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(30.0, 10.0, 30_000));
    s.pointer_up(&RawPointer::mouse(30.0, 10.0, 60_000), Button::Primary);
    settle(&s);
    s.dispatch(Intent::ToggleLayerSelected(ids[1]));
    let steps = s.model().history_current;
    s.set_tool(&ToolId::new(app_core::tool::builtin::flip_tool::FLIP));
    s.pointer_down(&RawPointer::mouse(10.0, 10.0, 100_000), Button::Primary);
    s.pointer_up(&RawPointer::mouse(10.0, 10.0, 130_000), Button::Primary);
    settle(&s);
    let x = |s: &Session| s.model().layers.iter().map(|l| l.offset.x).collect::<Vec<_>>();
    assert_eq!((x(&s), s.model().history_current), (vec![0, 20, 0], steps + 1));

    s.set_tool(&ToolId::new(app_core::tool::builtin::transform_tool::SCALE));
    s.set_tool_field("width", 240.0);
    s.tool_key(&app_core::tool::KeyEvent { key: app_core::tool::Key::Enter, mods: Default::default(), pressed: true });
    settle(&s);
    assert_eq!(s.model().history_current, steps + 2);
    let widths: Vec<u32> = s.model().layers.iter().take(2).map(|l| l.size.w).collect();
    assert_eq!(widths, [200, 200], "both doubled");
}

#[test]
fn the_mask_actions_work_on_every_selected_layer() {
    let (s, ids) = three();
    s.dispatch(Intent::ToggleLayerSelected(ids[1]));
    let masks = |s: &Session| s.model().layers.iter().map(|l| l.has_mask).collect::<Vec<_>>();
    s.dispatch(Intent::AddLayerMask(gimp_engine::command::MaskInit::White, false));
    settle(&s);
    assert_eq!(masks(&s), [true, true, false]);
    s.dispatch(Intent::DeleteLayerMask);
    settle(&s);
    assert_eq!(masks(&s), [false, false, false]);
}

#[test]
fn renaming_a_layer_keeps_names_unique_as_gimp_does() {
    let (s, ids) = three();
    let name = |id| s.model().layers.iter().find(|l| l.id == id).unwrap().name.clone();
    for (id, given, got) in [(ids[0], "Sky  ", "Sky"), (ids[1], "Sky", "Sky #1"), (ids[2], "Sky #1", "Sky #2")] {
        s.dispatch(Intent::RenameLayer(id, given.into()));
        settle(&s);
        assert_eq!(name(id), got);
    }
    // An empty name falls back to the default.
    s.dispatch(Intent::RenameLayer(ids[0], String::new()));
    settle(&s);
    assert_eq!(name(ids[0]), "Layer");
}

#[test]
fn a_lock_or_colour_tag_goes_to_every_selected_layer() {
    use app_core::LayerLock;
    let (s, ids) = three();
    s.dispatch(Intent::ToggleLayerSelected(ids[1]));
    s.dispatch(Intent::ToggleLock(ids[0], LayerLock::Alpha));
    s.dispatch(Intent::SetColorTag(ids[0], 3));
    settle(&s);
    let got: Vec<(bool, u8)> = s.model().layers.iter().map(|l| (l.flags.lock_alpha, l.flags.color_tag)).collect();
    assert_eq!(got, [(true, 3), (true, 3), (false, 0)]);
}

#[test]
fn dropping_layers_reorders_them_and_moves_them_in_and_out_of_a_group() {
    use app_core::DropPlace;
    let (s, ids) = three();
    let [a, b, c] = [ids[0], ids[1], ids[2]];
    let drop = |layer, target, place| {
        s.dispatch(Intent::DropLayer { layer, target, place });
        settle(&s);
    };
    drop(a, c, DropPlace::Below);
    assert_eq!(order(&s), [b, c, a]);
    // The whole selection goes along and keeps its order.
    s.dispatch(Intent::SelectLayer(b));
    s.dispatch(Intent::ToggleLayerSelected(c));
    drop(c, a, DropPlace::Below);
    assert_eq!(order(&s), [a, b, c]);
    s.dispatch(Intent::SelectLayer(c));
    s.dispatch(Intent::AddLayerGroup);
    settle(&s);
    let group = s.model().layers.iter().find(|l| l.group).unwrap().id;
    drop(a, group, DropPlace::Into);
    let parent = |id| s.model().layers.iter().find(|l| l.id == id).unwrap().parent;
    assert_eq!(parent(a), Some(group));
    // Not into itself.
    let before = order(&s);
    drop(group, a, DropPlace::Above);
    assert_eq!(order(&s), before);
    drop(a, b, DropPlace::Above);
    assert_eq!(parent(a), None);
}
