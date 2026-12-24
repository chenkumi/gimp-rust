//! Layer groups through `Session`: rows in tree order, new layers go into the active group, raise/lower stay among siblings.

use app_core::{Intent, Session};
use gimp_engine::{ColorSpace, PixelFormat, Resolution, Rgba, Unit};

fn blank() -> Session {
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    Session::new_blank((100, 80), Resolution::default(), Unit::Pixel, Some(white), PixelFormat::RGBA8, ColorSpace::SRGB, None)
}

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

/// "name:depth" of every row, top to bottom.
fn rows(s: &Session) -> Vec<String> {
    s.model().layers.iter().map(|l| format!("{}:{}", l.name, l.depth)).collect()
}

fn do_intent(s: &Session, i: Intent) {
    s.dispatch(i);
    settle(s);
}

#[test]
fn new_layers_go_into_the_active_group_and_raise_lower_stay_among_siblings() {
    let s = blank();
    do_intent(&s, Intent::AddLayerGroup);
    let m = s.model();
    let g = m.layers.iter().find(|l| l.group).expect("a group row");
    assert!(g.active && g.depth == 0 && g.parent.is_none());
    assert_eq!(rows(&s), vec!["Layer Group 1:0", "Background:0"]);

    do_intent(&s, Intent::AddLayer); // into the active group
    do_intent(&s, Intent::AddLayer); // above the active layer, same group
    let names = rows(&s);
    assert_eq!(names.len(), 4, "{names:?}");
    assert_eq!(&names[1..3], ["Layer 4:1", "Layer 3:1"], "{names:?}");
    let m = s.model();
    assert!(m.layers[1].parent == Some(m.layers[0].id) && m.layers[1].active);

    // Lowering the top child swaps it with its only sibling; the group and the background stay where they are.
    do_intent(&s, Intent::LowerLayer);
    assert_eq!(rows(&s), vec!["Layer Group 1:0", "Layer 3:1", "Layer 4:1", "Background:0"]);
    // Already the lowest child: nothing happens (it does not leave the group).
    do_intent(&s, Intent::LayerToBottom);
    assert_eq!(rows(&s), vec!["Layer Group 1:0", "Layer 3:1", "Layer 4:1", "Background:0"]);
}

#[test]
fn merging_a_group_leaves_one_layer() {
    let s = blank();
    do_intent(&s, Intent::AddLayerGroup);
    do_intent(&s, Intent::AddLayer);
    do_intent(&s, Intent::SelectLayer(s.model().layers[0].id)); // the group
    do_intent(&s, Intent::MergeGroup);
    let m = s.model();
    assert!(m.layers.iter().all(|l| !l.group && l.depth == 0), "{:?}", rows(&s));
    assert_eq!(m.layers.len(), 2);
}

#[test]
fn the_duplicate_becomes_the_active_layer() {
    let s = blank();
    let id = s.model().layers[0].id;
    do_intent(&s, Intent::DuplicateLayer(id));
    let m = s.model();
    let active: Vec<_> = m.layers.iter().filter(|l| l.active).map(|l| l.name.as_str()).collect();
    assert_eq!(active, ["Background copy"], "{:?}", rows(&s));
}

#[test]
fn selecting_by_name_takes_every_layer_whose_words_start_with_the_term() {
    let s = blank();
    do_intent(&s, Intent::AddLayer);
    do_intent(&s, Intent::AddLayer);
    do_intent(&s, Intent::SelectLayersByName("lay".into()));
    let selected: Vec<_> = s.model().layers.iter().filter(|l| l.selected).map(|l| l.name.clone()).collect();
    assert_eq!(selected, ["Layer 3", "Layer 2"], "{:?}", rows(&s));
    assert!(app_core::name_matches("GROUND back", "back-ground") && !app_core::name_matches("ground", "Background"));
}
