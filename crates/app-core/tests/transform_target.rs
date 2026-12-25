//! Rotate / Scale with *Transform: Selection* and *Path* (through `Session`).

use app_core::tool::builtin::{flip_tool, paint, quad_tool, transform_tool};
use app_core::tool::{Button, Key, KeyEvent, Mods, RawPointer, ToolId};
use app_core::{Intent, Session};
use gimp_engine::{Command, Engine, PathNode, PathStroke, Value};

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

fn enter(s: &Session) {
    s.tool_key(&KeyEvent { key: Key::Enter, mods: Mods::default(), pressed: true });
    settle(s);
}

#[test]
fn scaling_a_path_or_the_selection_leaves_the_layer_alone() {
    let s = Session::new(200, 100);
    let doc = s.engine().documents()[0];
    let node = |x: f32, y: f32| PathNode { pos: (x, y), handle_in: (x, y), handle_out: (x, y) };
    let strokes = vec![PathStroke { nodes: vec![node(10.0, 10.0), node(30.0, 20.0)], closed: false }];
    s.engine().execute(Command::EditPath { doc, strokes }).unwrap();
    s.dispatch(Intent::SelectAll);
    settle(&s);

    // The pencil first, so that the tool is framed from a settled document.
    s.set_tool(&ToolId::new(paint::PENCIL));
    s.pointer_down(&RawPointer::mouse(5.0, 5.0, 0), Button::Primary);
    s.pointer_up(&RawPointer::mouse(5.0, 5.0, 30_000), Button::Primary);
    settle(&s);
    s.set_tool(&ToolId::new(transform_tool::SCALE));
    s.set_tool_option("transform-type", Value::String("path".into()));
    settle(&s);
    // With everything selected the frame is the selection (200 × 100): half the width, about the middle.
    s.set_tool_field("width", 100.0);
    enter(&s);
    let info = s.engine().document(doc).unwrap();
    let points: Vec<_> = info.paths[0].strokes[0].nodes.iter().map(|n| n.pos).collect();
    assert!((points[0].0 - 55.0).abs() < 1e-3 && (points[1].0 - 65.0).abs() < 1e-3, "{points:?}");
    assert_eq!(info.layers[0].size.w, 200, "the layer was not transformed");

    s.set_tool_option("transform-type", Value::String("selection".into()));
    settle(&s);
    s.set_tool_field("width", 100.0);
    enter(&s);
    let info = s.engine().document(doc).unwrap();
    let bounds = info.selection_bounds.expect("still selected");
    assert!(bounds.w.abs_diff(100) <= 2 && bounds.x.abs_diff(50) <= 1, "{bounds:?}");
    assert_eq!(info.layers[0].size.w, 200);
}

#[test]
fn flipping_a_path_mirrors_it_in_its_own_box() {
    let s = Session::new(200, 100);
    let doc = s.engine().documents()[0];
    let node = |x: f32, y: f32| PathNode { pos: (x, y), handle_in: (x, y), handle_out: (x, y) };
    let strokes = vec![PathStroke { nodes: vec![node(10.0, 10.0), node(30.0, 20.0)], closed: false }];
    s.engine().execute(Command::EditPath { doc, strokes }).unwrap();
    s.set_tool(&ToolId::new(flip_tool::FLIP));
    s.set_tool_option("transform-type", Value::String("path".into()));
    settle(&s);
    s.pointer_down(&RawPointer::mouse(5.0, 5.0, 0), Button::Primary);
    s.pointer_up(&RawPointer::mouse(5.0, 5.0, 30_000), Button::Primary);
    settle(&s);
    let points: Vec<_> = s.engine().document(doc).unwrap().paths[0].strokes[0].nodes.iter().map(|n| n.pos).collect();
    assert_eq!(points, [(30.0, 10.0), (10.0, 20.0)]);
}

#[test]
fn shearing_a_path_leaves_the_layer_alone() {
    let s = Session::new(200, 100);
    let doc = s.engine().documents()[0];
    let node = |x: f32, y: f32| PathNode { pos: (x, y), handle_in: (x, y), handle_out: (x, y) };
    let strokes = vec![PathStroke { nodes: vec![node(10.0, 10.0), node(30.0, 30.0)], closed: false }];
    s.engine().execute(Command::EditPath { doc, strokes }).unwrap();
    s.set_tool(&ToolId::new(quad_tool::SHEAR));
    s.set_tool_option("transform-type", Value::String("path".into()));
    settle(&s);
    // Frame = the path's box (10..30); a horizontal shear of 10 moves the top left by 5 one way, the bottom the other.
    s.set_tool_field("shear-x", 10.0);
    enter(&s);
    let points: Vec<_> = s.engine().document(doc).unwrap().paths[0].strokes[0].nodes.iter().map(|n| n.pos).collect();
    assert!((points[0].0 - 5.0).abs() < 1e-3 && (points[1].0 - 35.0).abs() < 1e-3, "{points:?}");
    assert!((points[0].1 - 10.0).abs() < 1e-3 && (points[1].1 - 30.0).abs() < 1e-3, "{points:?}");
}

#[test]
fn perspective_moves_one_corner_of_the_paths_box() {
    let s = Session::new(200, 100);
    let doc = s.engine().documents()[0];
    let node = |x: f32, y: f32| PathNode { pos: (x, y), handle_in: (x, y), handle_out: (x, y) };
    let strokes = vec![PathStroke { nodes: vec![node(40.0, 20.0), node(120.0, 80.0)], closed: false }];
    s.engine().execute(Command::EditPath { doc, strokes }).unwrap();
    s.set_tool(&ToolId::new(quad_tool::PERSPECTIVE));
    s.set_tool_option("transform-type", Value::String("path".into()));
    settle(&s);
    s.pointer_down(&RawPointer::mouse(40.0, 20.0, 0), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(60.0, 30.0, 20_000));
    s.pointer_up(&RawPointer::mouse(60.0, 30.0, 40_000), Button::Primary);
    settle(&s);
    enter(&s);
    let info = s.engine().document(doc).unwrap();
    let points: Vec<_> = info.paths[0].strokes[0].nodes.iter().map(|n| n.pos).collect();
    assert!((points[0].0 - 60.0).abs() < 1e-2 && (points[0].1 - 30.0).abs() < 1e-2, "{points:?}");
    assert!((points[1].0 - 120.0).abs() < 1e-2 && (points[1].1 - 80.0).abs() < 1e-2, "the opposite corner stays: {points:?}");
    assert_eq!(info.layers[0].size.w, 200);
}
