//! 群組圖層:樹狀結構、合成(群組的不透明度與可見性)、複製/刪除/移動連同子層、合併群組,以及群組沒有自己的像素。

use gimp_engine::command::{LayerPatch, LayerPosition};
use gimp_engine::{
    BlendSpace, ColorSpace, Command, DisplayFormat, DocId, Engine, LayerId, LayerKind, PixelFormat, Point, Rect, RenderRequest, Rgba,
    Size, TilePixels,
};
use gimp_engine_mem::MemEngine;

const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
const BLUE: Rgba = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };

fn doc(e: &MemEngine) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w: 100, h: 80 },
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

fn add(e: &MemEngine, d: DocId, name: &str, kind: LayerKind, at: LayerPosition) -> LayerId {
    e.execute(Command::AddLayer { doc: d, name: name.into(), kind, at }).unwrap().created_layers[0]
}

fn fill(e: &MemEngine, d: DocId, layer: LayerId, color: Rgba) {
    e.execute(Command::Fill { doc: d, layer, color }).unwrap();
}

/// 合成結果在 (5, 5) 的 RGB。
fn flat_px(e: &MemEngine, d: DocId) -> [u8; 3] {
    let f = e.flatten(d).unwrap();
    let i = ((5 * f.size.w + 5) * 4) as usize;
    [f.data[i], f.data[i + 1], f.data[i + 2]]
}

/// 經顯示管線(快取)渲染的 (5, 5) 的 RGB。
fn shown_px(e: &MemEngine, d: DocId) -> [u8; 3] {
    let request = RenderRequest { doc: d, level: 0, region: Rect::new(0, 0, 100, 80), format: DisplayFormat::Bgra8, output: ColorSpace::SRGB, include_pending: false, prefer_gpu: false };
    let batch = e.render_tiles(&request, &[]).unwrap();
    let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tiles") };
    let i = (5 * batch.tiles[0].width + 5) as usize * 4;
    [data[i + 2], data[i + 1], data[i]]
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 2)
}

/// 背景之上一個群組,裡面一個紅色圖層。
fn red_group(e: &MemEngine) -> (DocId, LayerId, LayerId) {
    let d = doc(e);
    let g = add(e, d, "Group", LayerKind::Group, LayerPosition::Top);
    let r = add(e, d, "Red", LayerKind::Raster, LayerPosition::IntoGroup(g));
    fill(e, d, r, RED);
    (d, g, r)
}

fn set(e: &MemEngine, d: DocId, layer: LayerId, patch: LayerPatch) {
    e.execute(Command::SetLayer { doc: d, layer, patch }).unwrap();
}

#[test]
fn the_document_reports_a_tree_and_the_group_bounds_follow_the_children() {
    let e = MemEngine::new();
    let (d, g, r) = red_group(&e);
    let info = e.document(d).unwrap();
    assert_eq!(info.layers.len(), 2, "the group and the background at the top level");
    assert_eq!((info.layers[0].id, info.layers[0].kind.clone()), (g, LayerKind::Group));
    assert_eq!(info.layers[0].children.iter().map(|c| c.id).collect::<Vec<_>>(), vec![r]);
    // 群組的範圍是子層範圍的聯集。
    assert_eq!((info.layers[0].offset, info.layers[0].size), (Point { x: 0, y: 0 }, Size { w: 100, h: 80 }));
    set(&e, d, r, LayerPatch { offset: Some(Point { x: 10, y: 20 }), ..Default::default() });
    let g_info = &e.document(d).unwrap().layers[0];
    assert_eq!((g_info.offset, g_info.size), (Point { x: 10, y: 20 }, Size { w: 100, h: 80 }));
}

#[test]
fn a_group_is_composited_as_one_layer_with_its_own_opacity_and_visibility() {
    let e = MemEngine::new();
    let (d, g, _) = red_group(&e);
    assert!(near(flat_px(&e, d), [255, 0, 0]));
    assert!(near(shown_px(&e, d), [255, 0, 0]));
    set(&e, d, g, LayerPatch { opacity: Some(0.5), ..Default::default() });
    assert!(near(flat_px(&e, d), [255, 128, 128]), "{:?}", flat_px(&e, d));
    assert!(near(shown_px(&e, d), [255, 128, 128]));
    set(&e, d, g, LayerPatch { visible: Some(false), ..Default::default() });
    assert!(near(flat_px(&e, d), [255, 255, 255]));
    assert!(near(shown_px(&e, d), [255, 255, 255]));
}

#[test]
fn editing_a_child_updates_the_displayed_group() {
    let e = MemEngine::new();
    let (d, _, r) = red_group(&e);
    assert!(near(shown_px(&e, d), [255, 0, 0]));
    fill(&e, d, r, BLUE);
    assert!(near(shown_px(&e, d), [0, 0, 255]), "the cached projection must not be reused");
    e.undo(d).unwrap();
    assert!(near(shown_px(&e, d), [255, 0, 0]));
    // 子層設成看不見:群組變成空的,背景透出來。
    set(&e, d, r, LayerPatch { visible: Some(false), ..Default::default() });
    assert!(near(shown_px(&e, d), [255, 255, 255]));
}

#[test]
fn a_group_has_no_pixels_of_its_own() {
    let e = MemEngine::new();
    let (d, g, _) = red_group(&e);
    for cmd in [
        Command::Fill { doc: d, layer: g, color: BLUE },
        Command::FlipLayer { doc: d, layer: g, horizontal: true },
        Command::ApplyLayerMask { doc: d, layer: g },
    ] {
        assert!(matches!(e.execute(cmd), Err(gimp_engine::EngineError::NotAllowed(_))));
    }
}

#[test]
fn layers_can_move_into_and_out_of_a_group_but_not_a_group_into_itself() {
    let e = MemEngine::new();
    let (d, g, r) = red_group(&e);
    let bg = e.document(d).unwrap().layers[1].id;
    // 背景放進群組(放在紅色圖層下面):群組的子層變兩個。
    e.execute(Command::MoveLayer { doc: d, layer: bg, to: LayerPosition::Below(r) }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!(info.layers.len(), 1);
    assert_eq!(info.layers[0].children.iter().map(|c| c.id).collect::<Vec<_>>(), vec![r, bg]);
    // 紅色圖層搬到最上層。
    e.execute(Command::MoveLayer { doc: d, layer: r, to: LayerPosition::Top }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!(info.layers.iter().map(|l| l.id).collect::<Vec<_>>(), vec![r, g]);
    assert_eq!(info.layers[1].children.iter().map(|c| c.id).collect::<Vec<_>>(), vec![bg]);
    // 群組不能搬進自己。
    assert!(e.execute(Command::MoveLayer { doc: d, layer: g, to: LayerPosition::IntoGroup(g) }).is_err());
    assert!(e.execute(Command::MoveLayer { doc: d, layer: g, to: LayerPosition::Above(bg) }).is_err());
    // 搬動整個群組:子層跟著走。
    e.execute(Command::MoveLayer { doc: d, layer: g, to: LayerPosition::Top }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!(info.layers.iter().map(|l| l.id).collect::<Vec<_>>(), vec![g, r]);
    assert_eq!(info.layers[0].children.len(), 1);
    // 非群組圖層不能當 IntoGroup 的目標。
    assert!(e.execute(Command::MoveLayer { doc: d, layer: g, to: LayerPosition::IntoGroup(r) }).is_err());
}

#[test]
fn duplicating_and_removing_a_group_takes_the_children_along() {
    let e = MemEngine::new();
    let (d, g, r) = red_group(&e);
    let copy = e.execute(Command::DuplicateLayer { doc: d, layer: g }).unwrap().created_layers[0];
    let info = e.document(d).unwrap();
    assert_eq!(info.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), vec!["Group copy", "Group", "Background"]);
    assert_eq!(info.layers[0].id, copy);
    let kid = info.layers[0].children[0].id;
    assert_ne!(kid, r, "the copy's children are new layers");
    assert_eq!(info.layers[0].children[0].name, "Red");
    e.execute(Command::RemoveLayer { doc: d, layer: g }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!(info.layers.iter().map(|l| l.id).collect::<Vec<_>>().len(), 2);
    assert!(info.layers.iter().all(|l| l.id != g) && info.layers[0].children.iter().all(|c| c.id != r));
    e.undo(d).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!(info.layers.len(), 3);
    assert_eq!(info.layers[1].children[0].id, r, "undo restores the group with its child");
}

#[test]
fn merging_a_group_makes_one_raster_layer_that_keeps_the_group_attributes() {
    let e = MemEngine::new();
    let (d, g, _) = red_group(&e);
    set(&e, d, g, LayerPatch { opacity: Some(0.5), ..Default::default() });
    let before = flat_px(&e, d);
    let merged = e.execute(Command::MergeGroup { doc: d, layer: g }).unwrap().created_layers[0];
    let info = e.document(d).unwrap();
    assert_eq!(info.layers.len(), 2);
    let m = &info.layers[0];
    assert_eq!((m.id, m.kind.clone(), m.name.as_str(), m.opacity, m.children.len()), (merged, LayerKind::Raster, "Group", 0.5, 0));
    assert!(near(flat_px(&e, d), before));
    // 普通圖層不能「合併群組」。
    assert!(e.execute(Command::MergeGroup { doc: d, layer: merged }).is_err());
}

#[test]
fn flatten_image_flattens_groups() {
    let e = MemEngine::new();
    let (d, g, _) = red_group(&e);
    set(&e, d, g, LayerPatch { opacity: Some(0.5), ..Default::default() });
    let before = flat_px(&e, d);
    e.execute(Command::FlattenImage { doc: d, background: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!(info.layers.len(), 1);
    assert!(near(flat_px(&e, d), before));
}

#[test]
fn nested_groups_composite_inside_out() {
    let e = MemEngine::new();
    let d = doc(&e);
    let outer = add(&e, d, "Outer", LayerKind::Group, LayerPosition::Top);
    let inner = add(&e, d, "Inner", LayerKind::Group, LayerPosition::IntoGroup(outer));
    let r = add(&e, d, "Red", LayerKind::Raster, LayerPosition::IntoGroup(inner));
    fill(&e, d, r, RED);
    set(&e, d, inner, LayerPatch { opacity: Some(0.5), ..Default::default() });
    set(&e, d, outer, LayerPatch { opacity: Some(0.5), ..Default::default() });
    // 紅色以 50% 疊在群組內的透明上,再以 50% 疊在白底上:alpha = 0.25。
    assert!(near(flat_px(&e, d), [255, 191, 191]), "{:?}", flat_px(&e, d));
    assert!(near(shown_px(&e, d), [255, 191, 191]));
    let info = e.document(d).unwrap();
    assert_eq!(info.layers[0].children[0].children[0].id, r);
}

#[test]
fn groups_round_trip_through_xcf_with_their_tree_and_attributes() {
    let e = MemEngine::new();
    let d = doc(&e);
    let outer = add(&e, d, "Outer", LayerKind::Group, LayerPosition::Top);
    let inner = add(&e, d, "Inner", LayerKind::Group, LayerPosition::IntoGroup(outer));
    let r = add(&e, d, "Red", LayerKind::Raster, LayerPosition::IntoGroup(inner));
    fill(&e, d, r, RED);
    let b = add(&e, d, "Blue", LayerKind::Raster, LayerPosition::Below(inner));
    fill(&e, d, b, BLUE);
    let empty = add(&e, d, "Empty", LayerKind::Group, LayerPosition::Top);
    set(&e, d, outer, LayerPatch { opacity: Some(0.5), visible: Some(true), ..Default::default() });
    let path = std::env::temp_dir().join(format!("gimp-rust-group-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
    let e2 = MemEngine::new();
    let n = e2.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(&path);
    let names = |l: &gimp_engine::LayerInfo| -> (String, LayerKind, usize) { (l.name.clone(), l.kind.clone(), l.children.len()) };
    let info = e2.document(n).unwrap();
    assert_eq!(info.layers.iter().map(names).collect::<Vec<_>>(), vec![("Empty".into(), LayerKind::Group, 0), ("Outer".into(), LayerKind::Group, 2), ("Background".into(), LayerKind::Raster, 0)]);
    let outer_info = &info.layers[1];
    assert_eq!(outer_info.opacity, 0.5);
    assert_eq!(outer_info.children.iter().map(names).collect::<Vec<_>>(), vec![("Inner".into(), LayerKind::Group, 1), ("Blue".into(), LayerKind::Raster, 0)]);
    assert_eq!(outer_info.children[0].children[0].name, "Red");
    // 合成結果與存檔前相同(紅色在群組內,50% 疊在白底上)。
    assert!(near(flat_px(&e2, n), flat_px(&e, d)), "{:?} vs {:?}", flat_px(&e2, n), flat_px(&e, d));
    let _ = empty;
}

#[test]
fn a_pass_through_group_blends_its_children_with_the_layers_below() {
    use gimp_engine::BlendMode;
    let e = MemEngine::new();
    let d = doc(&e);
    let bg = e.document(d).unwrap().layers[0].id;
    fill(&e, d, bg, RED);
    let g = add(&e, d, "Group", LayerKind::Group, LayerPosition::Top);
    let child = add(&e, d, "Blue", LayerKind::Raster, LayerPosition::IntoGroup(g));
    fill(&e, d, child, BLUE);
    set(&e, d, child, LayerPatch { blend: Some(BlendMode::Multiply), ..Default::default() });
    // Multiply clips to the backdrop (GIMP's composite mode for it): inside an isolated group the backdrop is empty.
    assert!(near(flat_px(&e, d), [255, 0, 0]), "an isolated group hides the backdrop from its children: {:?}", flat_px(&e, d));
    set(&e, d, g, LayerPatch { blend: Some(BlendMode::PassThrough), ..Default::default() });
    assert!(near(flat_px(&e, d), [0, 0, 0]), "red × blue");
    assert!(near(shown_px(&e, d), [0, 0, 0]));
    // Opacity or a mask scales how much of the passed-through result replaces the backdrop (`gimp:pass-through` = REPLACE):
    // 50 % of (red → red × blue = black) over red is half red; a black mask keeps the backdrop; a white mask is just the opacity.
    set(&e, d, g, LayerPatch { opacity: Some(0.5), ..Default::default() });
    assert!(near(flat_px(&e, d), [128, 0, 0]), "{:?}", flat_px(&e, d));
    assert!(near(shown_px(&e, d), [128, 0, 0]), "{:?}", shown_px(&e, d));
    e.execute(Command::SetLayerMask { doc: d, layer: g, mask: Some(gimp_engine::command::MaskInit::White), invert: false }).unwrap();
    assert!(near(flat_px(&e, d), [128, 0, 0]), "{:?}", flat_px(&e, d));
    set(&e, d, g, LayerPatch { opacity: Some(1.0), ..Default::default() });
    e.execute(Command::SetLayerMask { doc: d, layer: g, mask: None, invert: false }).unwrap();
    e.execute(Command::SetLayerMask { doc: d, layer: g, mask: Some(gimp_engine::command::MaskInit::Black), invert: false }).unwrap();
    assert!(near(flat_px(&e, d), [255, 0, 0]), "{:?}", flat_px(&e, d));
    assert!(near(shown_px(&e, d), [255, 0, 0]), "{:?}", shown_px(&e, d));
    // Showing the mask turns the group into a plain Normal layer showing the mask's grey (`gimp_layer_update_effective_mode`):
    // the black mask is drawn black, not the red backdrop it leaves visible.
    e.execute(Command::SetMaskState { doc: d, layer: g, show: Some(true), edit: None, apply: None }).unwrap();
    assert!(near(shown_px(&e, d), [0, 0, 0]), "{:?}", shown_px(&e, d));
    e.execute(Command::SetMaskState { doc: d, layer: g, show: Some(false), edit: None, apply: None }).unwrap();
    assert!(near(shown_px(&e, d), [255, 0, 0]), "{:?}", shown_px(&e, d));
    // Children that are all Normal give the same result as an isolated group (GIMP strength-reduces it to one).
    set(&e, d, child, LayerPatch { blend: Some(BlendMode::Normal), ..Default::default() });
    e.execute(Command::SetLayerMask { doc: d, layer: g, mask: None, invert: false }).unwrap();
    set(&e, d, g, LayerPatch { opacity: Some(0.5), ..Default::default() });
    assert!(near(flat_px(&e, d), [128, 0, 128]), "{:?}", flat_px(&e, d));
    // Only a group can pass through.
    assert!(e.execute(Command::SetLayer { doc: d, layer: child, patch: LayerPatch { blend: Some(BlendMode::PassThrough), ..Default::default() } }).is_err());
}

#[test]
fn a_group_mask_hides_the_group_and_follows_the_group_when_it_grows() {
    use gimp_engine::command::MaskInit;
    let e = MemEngine::new();
    let (d, g, r) = red_group(&e);
    e.execute(Command::SetLayerMask { doc: d, layer: g, mask: Some(MaskInit::Black), invert: false }).unwrap();
    assert!(near(flat_px(&e, d), [255, 255, 255]), "a black mask hides the group");
    assert!(near(shown_px(&e, d), [255, 255, 255]));
    e.execute(Command::FillMask { doc: d, layer: g, value: 255 }).unwrap();
    assert!(near(flat_px(&e, d), [255, 0, 0]));
    e.execute(Command::SetMaskState { doc: d, layer: g, show: None, edit: None, apply: Some(false) }).unwrap();
    assert!(near(flat_px(&e, d), [255, 0, 0]), "a disabled mask does nothing");
    assert!(e.execute(Command::ApplyLayerMask { doc: d, layer: g }).is_err(), "a group has no pixels to apply it to");
    // Moving the child so the group's rectangle changes keeps the mask where it was in the document.
    e.execute(Command::FillMask { doc: d, layer: g, value: 0 }).unwrap();
    set(&e, d, r, LayerPatch { offset: Some(Point { x: 10, y: 0 }), ..Default::default() });
    e.execute(Command::SetMaskState { doc: d, layer: g, show: None, edit: None, apply: Some(true) }).unwrap();
    assert!(near(flat_px(&e, d), [255, 255, 255]), "the black mask still covers the group");
}


#[test]
fn merge_down_and_merge_visible_treat_a_group_as_one_layer() {
    use gimp_engine::command::MergeType;
    let e = MemEngine::new();
    let (d, g, _) = red_group(&e);
    let before = flat_px(&e, d);
    // Merge down the group onto the background: one raster layer, the same picture.
    e.execute(Command::MergeDown { doc: d, layer: g }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!((info.layers.len(), info.layers[0].kind.clone()), (1, LayerKind::Raster));
    assert!(near(flat_px(&e, d), before));
    // A group above a raster layer: merge visible takes the whole top level, children included.
    let (d, g, _) = red_group(&e);
    let blue = add(&e, d, "Blue", LayerKind::Raster, LayerPosition::Top);
    fill(&e, d, blue, BLUE);
    e.execute(Command::MoveLayer { doc: d, layer: blue, to: LayerPosition::Above(g) }).unwrap();
    let before = flat_px(&e, d);
    e.execute(Command::MergeVisibleLayers { doc: d, merge: MergeType::ExpandAsNecessary, discard_invisible: false, active_group_only: false }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!(info.layers.len(), 1);
    assert!(near(flat_px(&e, d), before));
    // A pass-through group cannot be merged down (GIMP says so too).
    let (d, g, _) = red_group(&e);
    set(&e, d, g, LayerPatch { blend: Some(gimp_engine::BlendMode::PassThrough), ..Default::default() });
    assert!(e.execute(Command::MergeDown { doc: d, layer: g }).is_err());
}

#[test]
fn a_group_mask_and_the_pass_through_mode_survive_xcf() {
    use gimp_engine::command::MaskInit;
    let e = MemEngine::new();
    let (d, g, _) = red_group(&e);
    e.execute(Command::SetLayerMask { doc: d, layer: g, mask: Some(MaskInit::Black), invert: false }).unwrap();
    let path = std::env::temp_dir().join(format!("gimp-rust-group-mask-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
    let e2 = MemEngine::new();
    let n = e2.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(&path);
    assert!(near(flat_px(&e2, n), [255, 255, 255]), "the black mask is still there: {:?}", flat_px(&e2, n));
    let g2 = e2.document(n).unwrap().layers[0].id;
    e2.execute(Command::SetLayer { doc: n, layer: g2, patch: LayerPatch { blend: Some(gimp_engine::BlendMode::PassThrough), ..Default::default() } }).unwrap();
    e2.execute(Command::SetLayerMask { doc: n, layer: g2, mask: None, invert: false }).unwrap();
    let path = std::env::temp_dir().join(format!("gimp-rust-group-pt-{}.xcf", std::process::id()));
    e2.execute(Command::SaveDocument { doc: n, path: path.clone() }).unwrap();
    let e3 = MemEngine::new();
    let n3 = e3.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(&path);
    assert_eq!(e3.document(n3).unwrap().layers[0].blend, gimp_engine::BlendMode::PassThrough);
}

#[test]
fn open_as_layers_keeps_the_groups_of_the_file() {
    let e = MemEngine::new();
    let (src, _, _) = red_group(&e);
    let path = std::env::temp_dir().join(format!("gimp-rust-group-import-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: src, path: path.clone() }).unwrap();
    let d = doc(&e);
    let below = e.document(d).unwrap().layers[0].id;
    e.execute(Command::ImportLayers { doc: d, path: path.clone(), at: LayerPosition::Above(below) }).unwrap();
    let _ = std::fs::remove_file(path);
    let info = e.document(d).unwrap();
    let group = info.layers.iter().find(|l| l.kind == LayerKind::Group).expect("the group came along");
    assert_eq!(group.children.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["Red"]);
    assert!(near(flat_px(&e, d), [255, 0, 0]));
}

#[test]
fn fill_paints_the_group_mask_when_the_mask_is_the_edit_target() {
    use gimp_engine::command::MaskInit;
    let e = MemEngine::new();
    let (d, g, _) = red_group(&e);
    e.execute(Command::SetLayerMask { doc: d, layer: g, mask: Some(MaskInit::Black), invert: false }).unwrap();
    assert!(near(flat_px(&e, d), [255, 255, 255]));
    e.execute(Command::Fill { doc: d, layer: g, color: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } }).unwrap();
    assert!(near(flat_px(&e, d), [255, 0, 0]), "a white fill on the mask shows the group");
    e.undo(d).unwrap();
    assert!(near(flat_px(&e, d), [255, 255, 255]));
    // With the edit target back on the pixels a group refuses the fill again.
    e.execute(Command::SetMaskState { doc: d, layer: g, show: None, edit: Some(false), apply: None }).unwrap();
    assert!(e.execute(Command::Fill { doc: d, layer: g, color: RED }).is_err());
}

#[test]
fn merge_visible_and_flatten_keep_what_a_pass_through_group_does_with_the_layers_below() {
    use gimp_engine::command::MergeType;
    use gimp_engine::BlendMode;
    let build = || {
        let e = MemEngine::new();
        let d = doc(&e);
        let bg = e.document(d).unwrap().layers[0].id;
        fill(&e, d, bg, RED);
        let g = add(&e, d, "Group", LayerKind::Group, LayerPosition::Top);
        let child = add(&e, d, "Blue", LayerKind::Raster, LayerPosition::IntoGroup(g));
        fill(&e, d, child, BLUE);
        set(&e, d, child, LayerPatch { blend: Some(BlendMode::Multiply), ..Default::default() });
        set(&e, d, g, LayerPatch { blend: Some(BlendMode::PassThrough), ..Default::default() });
        // Half opaque so the group is not simply expanded into its children.
        set(&e, d, g, LayerPatch { opacity: Some(0.5), ..Default::default() });
        (e, d)
    };
    let (e, d) = build();
    let shown = flat_px(&e, d);
    assert!(near(shown, [128, 0, 0]), "{shown:?}");
    e.execute(Command::MergeVisibleLayers { doc: d, merge: MergeType::ExpandAsNecessary, discard_invisible: false, active_group_only: false }).unwrap();
    assert_eq!(e.document(d).unwrap().layers.len(), 1);
    assert!(near(flat_px(&e, d), shown), "merged: {:?}", flat_px(&e, d));
    let (e, d) = build();
    e.execute(Command::FlattenImage { doc: d, background: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } }).unwrap();
    assert!(near(flat_px(&e, d), shown), "flattened: {:?}", flat_px(&e, d));
}

/// GIMP 3 的群組圖層可以掛非破壞性濾鏡:濾鏡套在子層合成的結果上,子層改變時跟著重算,群組本身沒有像素可合併。
#[test]
fn a_filter_on_a_group_applies_to_what_its_children_compose() {
    let e = MemEngine::new();
    let (d, group, child) = red_group(&e);
    let filter = gimp_engine::command::ProcedureCall { name: "gimp:invert".into(), args: vec![] };
    let effect = e.execute(Command::AddEffect { doc: d, layer: group, filter, at: None }).unwrap().created_effects[0];
    assert!(near(flat_px(&e, d), [0, 255, 255]), "{:?}", flat_px(&e, d));
    fill(&e, d, child, Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
    assert!(near(flat_px(&e, d), [255, 255, 0]), "a child edit recomputes the filter: {:?}", flat_px(&e, d));
    assert!(e.execute(Command::MergeEffects { doc: d, layer: group, effect: None }).is_err());

    let path = std::env::temp_dir().join(format!("gimp-rust-group-effect-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
    let other = MemEngine::new();
    let loaded = other.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    std::fs::remove_file(path).unwrap();
    assert!(near(flat_px(&other, loaded), [255, 255, 0]), "{:?}", flat_px(&other, loaded));
    assert_eq!(other.document(loaded).unwrap().layers[0].effects.len(), 1);

    e.execute(Command::RemoveEffect { doc: d, layer: group, effect }).unwrap();
    assert!(near(flat_px(&e, d), [0, 0, 255]), "{:?}", flat_px(&e, d));
}


/// View > Show All(`render_bounds`):畫布外的圖層像素也畫得出來,座標相對於範圍的左上角。
#[test]
fn render_bounds_shows_what_is_outside_the_canvas() {
    let e = MemEngine::new();
    let d = doc(&e);
    let background = e.document(d).unwrap().layers[0].id;
    let layer = add(&e, d, "red", LayerKind::Raster, LayerPosition::Top);
    e.execute(Command::SetLayer { doc: d, layer: background, patch: LayerPatch { visible: Some(false), ..Default::default() } }).unwrap();
    e.execute(Command::Fill { doc: d, layer, color: RED }).unwrap();
    e.execute(Command::SetLayer { doc: d, layer, patch: LayerPatch { offset: Some(Point { x: -4, y: 0 }), ..Default::default() } }).unwrap();
    let bounds = Rect::new(-4, 0, 104, 80);
    let request = RenderRequest { doc: d, level: 0, region: Rect::new(0, 0, 104, 80), format: DisplayFormat::Bgra8, output: ColorSpace::SRGB, include_pending: false, prefer_gpu: false };
    let batch = e.render_bounds(bounds, &request, &[]).unwrap();
    let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tile") };
    let alpha = |x: usize| data[x * 4 + 3];
    assert_eq!((batch.tiles[0].width, alpha(0), alpha(99), alpha(100)), (104, 255, 255, 0));

    // 尚未套用的變形(往左再移 10)也畫得到畫布外,外框用來擴大顯示範圍。
    e.preview_transform(d, Some((layer, [1.0, 0.0, 0.0, 1.0, -10.0, 0.0, 0.0, 0.0], gimp_engine::Interpolation::None))).unwrap();
    assert_eq!(e.transform_preview_extent(d), Some(Rect::new(-14, 0, 100, 80)));
    let wide = Rect::new(-14, 0, 114, 80);
    let request = RenderRequest { region: Rect::new(0, 0, 114, 80), include_pending: true, ..request };
    let batch = e.render_bounds(wide, &request, &[]).unwrap();
    let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tile") };
    assert_eq!((data[3], data[99 * 4 + 3], data[100 * 4 + 3]), (255, 255, 0), "the preview is drawn left of the canvas");
}

/// 16 位元文件的群組與 8 位元的結果一致:不透明度、群組內的混合模式、群組遮罩、穿透。
#[test]
fn a_16_bit_group_composites_like_an_8_bit_one() {
    use gimp_engine::BlendMode;
    let run = |format: PixelFormat, blend: BlendMode| {
        let e = MemEngine::new();
        let d = e
            .execute(Command::NewDocument {
                size: Size { w: 100, h: 80 },
                format,
                color_space: ColorSpace::SRGB,
                blend_space: BlendSpace::Linear,
                background: Some(Rgba { r: 0.5, g: 0.8, b: 0.2, a: 1.0 }),
                resolution: Default::default(),
                unit: Default::default(),
                icc_profile: None,
            })
            .unwrap()
            .created_docs[0];
        let g = add(&e, d, "Group", LayerKind::Group, LayerPosition::Top);
        let r = add(&e, d, "Red", LayerKind::Raster, LayerPosition::IntoGroup(g));
        fill(&e, d, r, Rgba { r: 0.9, g: 0.4, b: 0.6, a: 1.0 });
        set(&e, d, r, LayerPatch { blend: Some(BlendMode::Multiply), ..Default::default() });
        set(&e, d, g, LayerPatch { opacity: Some(0.5), blend: Some(blend), ..Default::default() });
        let f = e.flatten(d).unwrap();
        let at = (5 * 100 + 5) * if format == PixelFormat::RGBA16 { 8 } else { 4 };
        let px: [u8; 3] = std::array::from_fn(|c| if format == PixelFormat::RGBA16 { (u16::from_le_bytes([f.data[at + c * 2], f.data[at + c * 2 + 1]]) as u32 * 255 / 65535) as u8 } else { f.data[at + c] });
        (px, shown_px(&e, d))
    };
    for blend in [BlendMode::Normal, BlendMode::PassThrough, BlendMode::Difference] {
        let (eight, sixteen) = (run(PixelFormat::RGBA8, blend), run(PixelFormat::RGBA16, blend));
        assert!(near(eight.0, sixteen.0), "{blend:?} flattened: {eight:?} vs {sixteen:?}");
        assert!(near(eight.1, sixteen.1), "{blend:?} displayed: {eight:?} vs {sixteen:?}");
    }
}

/// 穿透群組上的濾鏡看得到群組外的下方圖層(GIMP 3:有可見濾鏡的穿透群組不化簡成 Normal)。
#[test]
fn a_filter_on_a_pass_through_group_reaches_the_layers_below() {
    let e = MemEngine::new();
    let d = doc(&e);
    let g = add(&e, d, "Group", LayerKind::Group, LayerPosition::Top);
    let patch = LayerPatch { blend: Some(gimp_engine::BlendMode::PassThrough), ..Default::default() };
    e.execute(Command::SetLayer { doc: d, layer: g, patch }).unwrap();
    assert_eq!(flat_px(&e, d), [255, 255, 255]);
    e.execute(Command::AddEffect { doc: d, layer: g, filter: gimp_engine::ProcedureCall::new("gimp:invert"), at: None }).unwrap();
    assert_eq!(flat_px(&e, d), [0, 0, 0], "the white background below the group is inverted");
}

/// 只含調整的穿透群組沒有子層像素,範圍是整個畫布,調整作用到下方。
#[test]
fn an_empty_pass_through_group_with_an_adjustment_reaches_the_backdrop() {
    let e = MemEngine::new();
    let d = doc(&e);
    let g = add(&e, d, "Adjust", LayerKind::Group, LayerPosition::Top);
    set(&e, d, g, LayerPatch { blend: Some(gimp_engine::BlendMode::PassThrough), ..Default::default() });
    let filter = gimp_engine::command::ProcedureCall { name: "gimp:invert".into(), args: vec![] };
    e.execute(Command::AddEffect { doc: d, layer: g, filter, at: None }).unwrap();
    assert_eq!(e.document(d).unwrap().layers[0].size, Size { w: 100, h: 80 });
    assert_eq!(flat_px(&e, d), [0, 0, 0]);
}
