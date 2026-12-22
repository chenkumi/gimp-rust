//! 文字圖層:新增、改文字、Undo、複製與位置(排版細節見 `src/text.rs` 的測試)。

use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerKind, PixelFormat, Point, Rect, Rgba, Size, TextParams};
use gimp_engine_mem::MemEngine;

fn doc(e: &MemEngine) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w: 300, h: 200 },
        format: PixelFormat::RGBA8,
        color_space: ColorSpace::SRGB,
        blend_space: BlendSpace::Perceptual,
        background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
        resolution: Default::default(),
        unit: Default::default(),
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0]
}

fn text(s: &str) -> TextParams {
    TextParams { text: s.into(), size: 40.0, color: Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }, ..Default::default() }
}

#[test]
fn a_text_layer_is_added_above_the_active_layer_with_the_text_drawn() {
    let e = MemEngine::new();
    let d = doc(&e);
    let out = e.execute(Command::AddTextLayer { doc: d, text: text("Hello\nworld"), at: Point { x: 20, y: 30 } }).expect("a system font is needed");
    let id = out.created_layers[0];
    let info = e.document(d).unwrap();
    let layer = info.layers.iter().find(|l| l.id == id).unwrap();
    assert_eq!((layer.kind.clone(), layer.name.as_str(), layer.offset), (LayerKind::Text, "Hello", Point { x: 20, y: 30 }));
    assert_eq!(info.active_layer, Some(id));
    assert_eq!(info.layers[0].id, id, "above the background");
    assert_eq!(layer.text.as_ref().unwrap().text, "Hello\nworld");
    // 像素是文字顏色(紅),其餘透明。
    let (px, _) = e.read_layer(d, id, Rect::new(0, 0, layer.size.w, layer.size.h)).unwrap();
    let red = px.data.chunks_exact(4).filter(|p| p[0] > 200 && p[1] < 60 && p[3] > 200).count();
    let clear = px.data.chunks_exact(4).filter(|p| p[3] == 0).count();
    assert!(red > 100 && clear > red, "{red} {clear}");
    assert!(e.undo_state(d).unwrap().steps.last().unwrap().label == "Add Text Layer");
}

#[test]
fn editing_the_text_redraws_the_layer_in_place_and_undo_restores_it() {
    let e = MemEngine::new();
    let d = doc(&e);
    let out = e.execute(Command::AddTextLayer { doc: d, text: text("Hi"), at: Point { x: 5, y: 6 } }).expect("a system font is needed");
    let id = out.created_layers[0];
    let before = e.document(d).unwrap().layers[0].size;
    e.execute(Command::SetText { doc: d, layer: id, text: text("Hi there, a longer line") }).unwrap();
    let info = e.document(d).unwrap();
    let layer = &info.layers[0];
    assert!(layer.size.w > before.w * 3, "{:?} vs {before:?}", layer.size);
    assert_eq!((layer.offset, layer.name.as_str()), (Point { x: 5, y: 6 }, "Hi there, a longer line"));
    e.undo(d).unwrap();
    let back = &e.document(d).unwrap().layers[0];
    assert_eq!((back.size, back.text.as_ref().unwrap().text.as_str()), (before, "Hi"));
}

#[test]
fn bad_text_is_refused_and_only_text_layers_can_be_edited() {
    let e = MemEngine::new();
    let d = doc(&e);
    assert!(e.execute(Command::AddTextLayer { doc: d, text: text("  "), at: Point { x: 0, y: 0 } }).is_err());
    let background = e.document(d).unwrap().layers[0].id;
    assert!(e.execute(Command::SetText { doc: d, layer: background, text: text("x") }).is_err());
    assert_eq!(e.document(d).unwrap().layers.len(), 1);
}

#[test]
fn a_duplicated_text_layer_keeps_its_text() {
    let e = MemEngine::new();
    let d = doc(&e);
    let out = e.execute(Command::AddTextLayer { doc: d, text: text("Copy me"), at: Point { x: 0, y: 0 } }).expect("a system font is needed");
    e.execute(Command::DuplicateLayer { doc: d, layer: out.created_layers[0] }).unwrap();
    let info = e.document(d).unwrap();
    assert!(info.layers[0].text.is_some() && info.layers[1].text.is_some());
    assert_eq!(info.layers[0].kind, LayerKind::Text);
}

#[test]
fn consecutive_text_edits_of_one_layer_are_one_undo_step() {
    let e = MemEngine::new();
    let d = doc(&e);
    let out = e.execute(Command::AddTextLayer { doc: d, text: text("a"), at: Point { x: 0, y: 0 } }).expect("a system font is needed");
    let id = out.created_layers[0];
    let steps = || e.undo_state(d).unwrap().steps.len();
    let base = steps();
    for t in ["ab", "abc", "abcd"] {
        e.execute(Command::SetText { doc: d, layer: id, text: text(t) }).unwrap();
    }
    assert_eq!(steps(), base + 1, "three edits, one step");
    // The merged step has its own history id (a document saved before it is dirty), and Undo goes back to "a".
    e.undo(d).unwrap();
    assert_eq!(e.document(d).unwrap().layers[0].text.as_ref().unwrap().text, "a");
    // After an Undo the next edit starts a new step instead of merging into the past.
    e.execute(Command::SetText { doc: d, layer: id, text: text("z") }).unwrap();
    assert_eq!(steps(), base + 1);
    e.undo(d).unwrap();
    assert_eq!(e.document(d).unwrap().layers[0].text.as_ref().unwrap().text, "a");
}

#[test]
fn a_text_layer_keeps_its_text_through_xcf() {
    let e = MemEngine::new();
    let d = doc(&e);
    let params = TextParams { justify: gimp_engine::TextJustify::Center, line_spacing: 3.0, ..text("Hi\\there\nline two") };
    e.execute(Command::AddTextLayer { doc: d, text: params.clone(), at: Point { x: 5, y: 6 } }).expect("a system font is needed");
    let path = std::env::temp_dir().join(format!("gimp-rust-text-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
    // GIMP keeps text layers editable through its own parasite (`gimp-text-layer`, a GimpConfig text), not a private one.
    let bytes = std::fs::read(&path).unwrap();
    let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    assert!(has(b"gimp-text-layer") && has(b"(font-size-unit pixels)") && !has(b"gimp-rust-text-layer"));
    let e2 = MemEngine::new();
    let n = e2.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(&path);
    let info = e2.document(n).unwrap();
    let layer = &info.layers[0];
    assert_eq!(layer.kind, LayerKind::Text);
    // The engine records the document's resolution (300 ppi here) in the parameters.
    assert_eq!(layer.text.as_deref(), Some(&TextParams { dpi: 300.0, ..params.clone() }));
    // Still editable: the pixels are redrawn from the restored parameters.
    e2.execute(Command::SetText { doc: n, layer: layer.id, text: TextParams { text: "New".into(), ..params } }).unwrap();
}

#[test]
fn the_box_padding_survives_xcf_in_its_own_parasite_and_is_not_written_when_zero() {
    let save_and_load = |padding: f32| {
        let e = MemEngine::new();
        let d = doc(&e);
        let params = TextParams { padding, box_size: Some((120.0, 60.0)), ..text("Pad") };
        e.execute(Command::AddTextLayer { doc: d, text: params, at: Point { x: 5, y: 6 } }).expect("a system font is needed");
        let path = std::env::temp_dir().join(format!("gimp-rust-pad-{}-{}.xcf", std::process::id(), padding));
        e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let e2 = MemEngine::new();
        let n = e2.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
        let _ = std::fs::remove_file(&path);
        let loaded = e2.document(n).unwrap().layers[0].text.as_ref().unwrap().padding;
        (bytes.windows(22).any(|w| w == b"gimp-rust-text-padding"), loaded)
    };
    assert_eq!(save_and_load(7.0), (true, 7.0));
    assert_eq!(save_and_load(0.0), (false, 0.0));
}

#[test]
fn text_to_path_makes_closed_bezier_outlines_at_the_layer_position_and_undoes() {
    let e = MemEngine::new();
    let d = doc(&e);
    let id = e.execute(Command::AddTextLayer { doc: d, text: text("Io"), at: Point { x: 20, y: 30 } }).expect("a system font is needed").created_layers[0];
    assert!(e.execute(Command::TextToPath { doc: d, layer: gimp_engine::LayerId(9999), along: None }).is_err());
    e.execute(Command::TextToPath { doc: d, layer: id, along: None }).unwrap();
    let info = e.document(d).unwrap();
    let path = info.paths.iter().find(|p| Some(p.id) == info.active_path).expect("the new path is the active one");
    assert_eq!(path.name, "Io", "named after the layer");
    // "I" is one outline, "o" two (outer and inner), all closed.
    assert!(path.strokes.len() >= 3 && path.strokes.iter().all(|s| s.closed));
    // The outlines are in image coordinates: inside the layer's rectangle.
    let layer = info.layers.iter().find(|l| l.id == id).unwrap();
    let (x0, y0) = (layer.offset.x as f32, layer.offset.y as f32);
    for n in path.strokes.iter().flat_map(|s| &s.nodes) {
        assert!(n.pos.0 >= x0 - 1.0 && n.pos.0 <= x0 + layer.size.w as f32 + 1.0 && n.pos.1 >= y0 - 1.0 && n.pos.1 <= y0 + layer.size.h as f32 + 1.0);
    }
    // The "o" is made of curves (handles away from the anchors), the "I" of straight lines.
    assert!(path.strokes.iter().any(|s| s.nodes.iter().any(|n| n.handle_out != n.pos)), "curves keep their handles");
    assert!(path.strokes.iter().any(|s| s.nodes.iter().all(|n| n.handle_out == n.pos && n.handle_in == n.pos)), "straight outlines have none");
    e.undo(d).unwrap();
    assert!(e.document(d).unwrap().paths.is_empty());
}

#[test]
fn text_along_path_bends_the_outlines_onto_the_path_with_the_vertical_centre_on_it() {
    use gimp_engine::{PathNode, PathStroke};
    let e = MemEngine::new();
    let d = doc(&e);
    let id = e.execute(Command::AddTextLayer { doc: d, text: text("Io"), at: Point { x: 20, y: 30 } }).expect("a system font is needed").created_layers[0];
    e.execute(Command::TextToPath { doc: d, layer: id, along: None }).unwrap();
    let flat = e.document(d).unwrap();
    let plain = flat.paths.last().unwrap().clone();
    let layer = flat.layers.iter().find(|l| l.id == id).unwrap();
    let (ox, oy, h) = (layer.offset.x as f32, layer.offset.y as f32, layer.size.h as f32);
    // Along a long straight horizontal path: the same shape, shifted so that the middle of the layer's height is on the path.
    let line = |a: (f32, f32), b: (f32, f32)| vec![PathStroke { nodes: vec![PathNode::corner(a), PathNode::corner(b)], closed: false }];
    e.execute(Command::EditPath { doc: d, strokes: line((100.0, 200.0), (700.0, 200.0)) }).unwrap();
    let target = e.document(d).unwrap().active_path.unwrap();
    e.execute(Command::TextToPath { doc: d, layer: id, along: Some(target) }).unwrap();
    let info = e.document(d).unwrap();
    let bent = info.paths.last().unwrap();
    assert_eq!(bent.name, "Io");
    assert_eq!(bent.strokes.len(), plain.strokes.len());
    for (a, b) in plain.strokes.iter().flat_map(|s| &s.nodes).zip(bent.strokes.iter().flat_map(|s| &s.nodes)) {
        let (lx, ly) = (a.pos.0 - ox, a.pos.1 - oy);
        assert!((b.pos.0 - (100.0 + lx)).abs() < 0.1 && (b.pos.1 - (200.0 + ly - 0.5 * h)).abs() < 0.1, "{:?} -> {:?}", a.pos, b.pos);
    }
    // Along a vertical path going down, the text turns a quarter: the glyph's top (y above the centre) ends up on the right.
    e.execute(Command::EditPath { doc: d, strokes: line((300.0, 50.0), (300.0, 650.0)) }).unwrap();
    let down = e.document(d).unwrap().active_path.unwrap();
    e.execute(Command::TextToPath { doc: d, layer: id, along: Some(down) }).unwrap();
    let info = e.document(d).unwrap();
    let turned = info.paths.last().unwrap();
    for (a, b) in plain.strokes.iter().flat_map(|s| &s.nodes).zip(turned.strokes.iter().flat_map(|s| &s.nodes)) {
        let (lx, ly) = (a.pos.0 - ox, a.pos.1 - oy);
        assert!((b.pos.1 - (50.0 + lx)).abs() < 0.1 && (b.pos.0 - (300.0 - (ly - 0.5 * h))).abs() < 0.1);
    }
    // A path without strokes is refused.
    e.execute(Command::EditPath { doc: d, strokes: vec![] }).unwrap();
    let empty = e.document(d).unwrap().active_path.unwrap();
    assert!(e.execute(Command::TextToPath { doc: d, layer: id, along: Some(empty) }).is_err());
}
