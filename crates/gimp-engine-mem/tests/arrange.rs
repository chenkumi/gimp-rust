//! 影像與圖層的翻轉、旋轉、合併下去、整平、開成圖層(GIMP 的 `gimp_image_flip` / `gimp_image_rotate` /
//! `gimp_image_merge_down` / `gimp_image_flatten` / `gimp_image_add_layers`)。

use gimp_engine::command::{LayerPosition, SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, Orientation, PixelFormat, Point, Rect, Rgba, Rotation, Size};
use gimp_engine_mem::MemEngine;

const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
const BLUE: Rgba = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
const WHITE: Rgba = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

fn new_doc(e: &MemEngine, w: u32, h: u32, bg: Option<Rgba>) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w, h },
        format: PixelFormat::RGBA8,
        color_space: ColorSpace::SRGB,
        blend_space: BlendSpace::Perceptual,
        background: bg,
        resolution: Default::default(),
        unit: Default::default(),
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0]
}

/// 40×20 的白底,左上角 10×10 是紅色;回傳文件與背景圖層。
fn doc_with_block(e: &MemEngine) -> (DocId, LayerId) {
    let doc = new_doc(e, 40, 20, Some(WHITE));
    let layer = e.document(doc).unwrap().layers[0].id;
    select(e, doc, Rect::new(0, 0, 10, 10));
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    (doc, layer)
}

fn select(e: &MemEngine, doc: DocId, r: Rect) {
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(r) }).unwrap();
}

fn px(e: &MemEngine, doc: DocId, x: u32, y: u32) -> [u8; 4] {
    let flat = e.flatten(doc).unwrap();
    let i = ((y * flat.size.w + x) * 4) as usize;
    flat.data[i..i + 4].try_into().unwrap()
}

fn is_red(p: [u8; 4]) -> bool {
    p == [255, 0, 0, 255]
}

#[test]
fn flipping_the_image_moves_the_block_and_the_guides_and_the_selection() {
    let e = MemEngine::new();
    let (doc, _) = doc_with_block(&e);
    e.execute(Command::AddGuide { doc, orientation: Orientation::Vertical, position: 10 }).unwrap();
    select(&e, doc, Rect::new(0, 0, 10, 10));
    e.execute(Command::FlipImage { doc, horizontal: true }).unwrap();
    assert!(is_red(px(&e, doc, 35, 5)) && !is_red(px(&e, doc, 5, 5)), "the block is now on the right");
    let info = e.document(doc).unwrap();
    assert_eq!(info.selection_bounds, Some(Rect::new(30, 0, 10, 10)));
    assert_eq!(info.guides[0].position, 30, "the vertical guide moved to W - p");
    e.execute(Command::FlipImage { doc, horizontal: false }).unwrap();
    assert!(is_red(px(&e, doc, 35, 15)), "and now at the bottom");
    assert_eq!(e.document(doc).unwrap().guides[0].position, 30, "a vertical flip leaves a vertical guide alone");
}

#[test]
fn rotating_the_image_swaps_the_size_and_turns_everything() {
    let e = MemEngine::new();
    let (doc, _) = doc_with_block(&e);
    e.execute(Command::AddGuide { doc, orientation: Orientation::Horizontal, position: 5 }).unwrap();
    select(&e, doc, Rect::new(0, 0, 10, 10));
    e.execute(Command::RotateImage { doc, rotation: Rotation::Cw90 }).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!(info.size, Size { w: 20, h: 40 });
    assert!(is_red(px(&e, doc, 15, 5)) && !is_red(px(&e, doc, 5, 5)), "the top left block went to the top right");
    assert_eq!(info.selection_bounds, Some(Rect::new(10, 0, 10, 10)));
    let g = info.guides[0];
    assert_eq!((g.orientation, g.position), (Orientation::Vertical, 15), "a horizontal guide at p becomes a vertical one at H - p");
    e.execute(Command::RotateImage { doc, rotation: Rotation::Ccw90 }).unwrap();
    assert_eq!(e.document(doc).unwrap().size, Size { w: 40, h: 20 });
    assert!(is_red(px(&e, doc, 5, 5)), "back where it started");
    e.execute(Command::RotateImage { doc, rotation: Rotation::Half }).unwrap();
    assert!(is_red(px(&e, doc, 35, 15)), "half a turn puts it at the bottom right");
    e.undo(doc).unwrap();
    assert!(is_red(px(&e, doc, 5, 5)), "undo");
}

#[test]
fn a_layer_flips_and_rotates_about_its_own_centre_and_ignores_the_selection() {
    let e = MemEngine::new();
    let (doc, layer) = doc_with_block(&e);
    select(&e, doc, Rect::new(30, 10, 5, 5)); // 與紅塊無關的選取:圖層翻轉不看它
    e.execute(Command::FlipLayer { doc, layer, horizontal: true }).unwrap();
    assert!(is_red(px(&e, doc, 35, 5)), "the whole layer flipped, not just the selected part");
    let info = e.document(doc).unwrap();
    assert!(!info.layers.iter().any(|l| l.floating), "nothing was floated");
    e.execute(Command::RotateLayer { doc, layer, rotation: Rotation::Cw90 }).unwrap();
    let l = &e.document(doc).unwrap().layers[0];
    // 圖層 40×20 在 (0,0),中心 (20,10):轉 90° 後是 20×40,位移 (10,-10)。
    assert_eq!((l.size, l.offset), (Size { w: 20, h: 40 }, Point { x: 10, y: -10 }));
}

#[test]
fn merge_down_keeps_the_picture_and_takes_the_lower_layers_name() {
    let e = MemEngine::new();
    let (doc, bottom) = doc_with_block(&e);
    e.execute(Command::AddLayer { doc, name: "Top".into(), kind: gimp_engine::LayerKind::Raster, at: LayerPosition::Top }).unwrap();
    let top = e.document(doc).unwrap().layers[0].id;
    select(&e, doc, Rect::new(20, 10, 10, 10));
    e.execute(Command::Fill { doc, layer: top, color: BLUE }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    let before = e.flatten(doc).unwrap().data;
    e.execute(Command::MergeDown { doc, layer: top }).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!(info.layers.len(), 1);
    assert_eq!(info.layers[0].name, "Background");
    assert_ne!(info.layers[0].id, bottom);
    assert_eq!(e.flatten(doc).unwrap().data, before, "the composite does not change");
    assert!(e.execute(Command::MergeDown { doc, layer: info.layers[0].id }).is_err(), "nothing below the last layer");
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().layers.len(), 2);
}

#[test]
fn flatten_puts_the_background_colour_under_the_visible_layers_and_drops_the_hidden_ones() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 40, 20, None); // 透明的背景圖層
    let bg = e.document(doc).unwrap().layers[0].id;
    select(&e, doc, Rect::new(0, 0, 10, 10));
    e.execute(Command::Fill { doc, layer: bg, color: RED }).unwrap();
    e.execute(Command::AddLayer { doc, name: "Hidden".into(), kind: gimp_engine::LayerKind::Raster, at: LayerPosition::Top }).unwrap();
    let hidden = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Fill { doc, layer: hidden, color: WHITE }).unwrap();
    e.execute(Command::SetLayer { doc, layer: hidden, patch: gimp_engine::command::LayerPatch { visible: Some(false), ..Default::default() } }).unwrap();
    e.execute(Command::FlattenImage { doc, background: BLUE }).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!(info.layers.len(), 1);
    assert_eq!((info.layers[0].size, info.layers[0].offset), (Size { w: 40, h: 20 }, Point { x: 0, y: 0 }));
    assert!(is_red(px(&e, doc, 5, 5)));
    assert_eq!(px(&e, doc, 30, 15), [0, 0, 255, 255], "transparent areas show the background colour");
}

#[test]
fn open_as_layers_centres_the_file_above_the_active_layer() {
    let e = MemEngine::new();
    let (src, _) = doc_with_block(&e);
    let path = std::env::temp_dir().join("gimp-rust-arrange-test.png");
    e.execute(Command::ExportImage { doc: src, path: path.clone(), format: None, options: vec![] }).unwrap();
    let doc = new_doc(&e, 100, 70, Some(WHITE));
    let below = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::ImportLayers { doc, path: path.clone(), at: LayerPosition::Above(below) }).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!(info.layers.len(), 2);
    let l = &info.layers[0];
    assert_eq!((l.size, l.offset), (Size { w: 40, h: 20 }, Point { x: 30, y: 25 }), "centred like gimp_image_add_layers");
    assert_eq!(info.active_layer, Some(l.id));
    assert!(is_red(px(&e, doc, 35, 30)));
    let _ = std::fs::remove_file(path);
}

#[test]
fn resizing_a_layer_keeps_the_picture_and_moves_its_boundary() {
    let e = MemEngine::new();
    let (doc, layer) = doc_with_block(&e);
    let before = e.flatten(doc).unwrap().data;
    // 放大:舊圖層左上角在新圖層的 (5,5),圖層位移變成 (-5,-5),文件上的像素不動。
    e.execute(Command::ResizeLayer { doc, layer, size: Size { w: 60, h: 30 }, offset: Point { x: 5, y: 5 }, fill: None }).unwrap();
    let l = e.document(doc).unwrap().layers[0].clone();
    assert_eq!((l.size, l.offset), (Size { w: 60, h: 30 }, Point { x: -5, y: -5 }));
    assert_eq!(e.flatten(doc).unwrap().data, before);
    // Layers to Image Size:新圖層是影像大小,舊圖層左上角在新圖層的 (layer offset)。
    e.execute(Command::ResizeLayer { doc, layer, size: Size { w: 40, h: 20 }, offset: l.offset, fill: None }).unwrap();
    let l = e.document(doc).unwrap().layers[0].clone();
    assert_eq!((l.size, l.offset), (Size { w: 40, h: 20 }, Point { x: 0, y: 0 }));
    assert_eq!(e.flatten(doc).unwrap().data, before);
    // 縮小會裁掉超出的像素。
    e.execute(Command::ResizeLayer { doc, layer, size: Size { w: 20, h: 20 }, offset: Point { x: 0, y: 0 }, fill: None }).unwrap();
    assert_eq!(px(&e, doc, 30, 5)[3], 0, "outside the smaller layer there is nothing");
    e.undo(doc).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data, before);
}

#[test]
fn filling_with_transparent_clears_in_proportion_to_the_selection() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 40, 20, Some(WHITE));
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::AddAlphaChannel { doc, layer }).unwrap(); // Background 沒有 Alpha 色版時清除會填背景色
    select(&e, doc, Rect::new(10, 5, 20, 10));
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Feather { radius: 4.0 } }).unwrap();
    e.execute(Command::Fill { doc, layer, color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 } }).unwrap();
    assert_eq!(px(&e, doc, 20, 10)[3], 0, "the middle is cleared");
    assert_eq!(px(&e, doc, 0, 0)[3], 255, "outside is untouched");
    let edge = (0..40).map(|x| px(&e, doc, x, 10)[3]).find(|&a| a > 0 && a < 255);
    assert!(edge.is_some(), "the soft edge is cleared only in part");
}

#[test]
fn merge_visible_layers_joins_the_visible_ones_in_place() {
    use gimp_engine::command::MergeType;
    let e = MemEngine::new();
    let (doc, bottom) = doc_with_block(&e);
    let add = |name: &str| {
        e.execute(Command::AddLayer { doc, name: name.into(), kind: gimp_engine::LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0]
    };
    let (mid, top) = (add("Mid"), add("Top"));
    e.execute(Command::Fill { doc, layer: top, color: BLUE }).unwrap();
    e.execute(Command::SetLayer { doc, layer: mid, patch: gimp_engine::command::LayerPatch { visible: Some(false), ..Default::default() } }).unwrap();
    let before = e.flatten(doc).unwrap().data;
    e.execute(Command::MergeVisibleLayers { doc, merge: MergeType::ExpandAsNecessary, discard_invisible: false, active_group_only: false }).unwrap();
    let info = e.document(doc).unwrap();
    let names: Vec<_> = info.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Mid", "Background"], "the hidden layer stays; the result takes the bottom layer's name and place");
    assert_eq!(e.flatten(doc).unwrap().data, before);
    assert!(info.layers.iter().all(|l| l.id != bottom && l.id != top));
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().layers.len(), 3);
    e.execute(Command::MergeVisibleLayers { doc, merge: MergeType::ClipToBottomLayer, discard_invisible: true, active_group_only: false }).unwrap();
    assert_eq!(e.document(doc).unwrap().layers.len(), 1, "discarding drops the hidden layer");
}

#[test]
fn duplicating_a_document_copies_pixels_and_leaves_the_original_alone() {
    let a = MemEngine::new();
    let (doc, _) = doc_with_block(&a);
    let b = MemEngine::new();
    let copy = b.duplicate_from(&a, doc).unwrap();
    assert_eq!(b.flatten(copy).unwrap().data, a.flatten(doc).unwrap().data);
    assert!(b.document(copy).unwrap().is_dirty(), "a duplicate has never been saved");
    let layer = b.document(copy).unwrap().layers[0].id;
    b.execute(Command::Fill { doc: copy, layer, color: BLUE }).unwrap();
    assert!(is_red(px(&a, doc, 2, 2)), "editing the copy does not touch the original");
}

fn has_alpha(e: &MemEngine, doc: DocId, layer: LayerId) -> bool {
    e.document(doc).unwrap().layers.iter().find(|l| l.id == layer).unwrap().has_alpha
}

#[test]
fn a_layer_without_alpha_fills_new_area_with_the_background_and_selects_everything() {
    let e = MemEngine::new();
    e.set_background(BLUE);
    let (doc, layer) = doc_with_block(&e);
    assert!(!has_alpha(&e, doc, layer), "a Background filled with an opaque colour has no alpha channel");
    let clear = new_doc(&e, 8, 8, None);
    assert!(has_alpha(&e, clear, e.document(clear).unwrap().layers[0].id), "a transparent one does");
    // 圖層右移 10 之後放大回影像左緣:左邊新增的 10 欄填背景色(不是透明),原內容跟著移動。
    e.execute(Command::SetLayer { doc, layer, patch: gimp_engine::command::LayerPatch { offset: Some(Point { x: 10, y: 0 }), ..Default::default() } }).unwrap();
    assert_eq!(px(&e, doc, 5, 5)[3], 0, "uncovered canvas is transparent");
    e.execute(Command::ResizeLayer { doc, layer, size: Size { w: 50, h: 20 }, offset: Point { x: 10, y: 0 }, fill: None }).unwrap();
    assert_eq!(px(&e, doc, 5, 5), [0, 0, 255, 255], "the new area is the opaque background colour");
    assert!(is_red(px(&e, doc, 15, 5)));
    // Alpha to selection:沒有 Alpha 色版 = 整層。
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::FromLayerAlpha(layer) }).unwrap();
    let b = e.document(doc).unwrap().selection_bounds.unwrap();
    assert_eq!((b.w, b.h), (40, 20), "the whole layer, clipped to the canvas");
}

#[test]
fn add_and_remove_alpha_channel_round_trip_and_survive_xcf() {
    let e = MemEngine::new();
    e.set_background(RED);
    let doc = new_doc(&e, 20, 10, None);
    let layer = e.document(doc).unwrap().layers[0].id;
    select(&e, doc, Rect::new(0, 0, 10, 10));
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    assert_eq!(px(&e, doc, 15, 5)[3], 0);
    e.execute(Command::RemoveAlphaChannel { doc, layer }).unwrap();
    assert!(!has_alpha(&e, doc, layer));
    assert_eq!(px(&e, doc, 15, 5), [255, 0, 0, 255], "transparent pixels become the background colour");
    assert_eq!(px(&e, doc, 2, 2), [0, 0, 255, 255]);
    let path = std::env::temp_dir().join(format!("noalpha-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let back = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let l = e.document(back).unwrap().layers[0].clone();
    assert!(!l.has_alpha, "the XCF layer type (RGB) round-trips");
    assert_eq!(px(&e, back, 15, 5), [255, 0, 0, 255]);
    let _ = std::fs::remove_file(path);
    e.execute(Command::AddAlphaChannel { doc, layer }).unwrap();
    assert!(has_alpha(&e, doc, layer));
    assert_eq!(px(&e, doc, 15, 5)[3], 255, "existing pixels stay opaque");
    e.undo(doc).unwrap();
    assert!(!has_alpha(&e, doc, layer));
    // 整平的結果沒有 Alpha 色版。
    e.execute(Command::FlattenImage { doc, background: WHITE }).unwrap();
    let flat = e.document(doc).unwrap().layers[0].clone();
    assert!(!flat.has_alpha);
}

#[test]
fn operations_never_leave_transparency_in_a_layer_without_alpha() {
    let e = MemEngine::new();
    e.set_background(BLUE);
    let doc = new_doc(&e, 100, 100, Some(WHITE));
    let layer = e.document(doc).unwrap().layers[0].id;
    assert!(!has_alpha(&e, doc, layer));
    // 縮小一半再轉 45 度:菱形外、外框內的角落填背景色(GIMP 變形時沒有 alpha 的圖層用背景色)。
    let (c, s) = (std::f32::consts::FRAC_1_SQRT_2 * 0.5, std::f32::consts::FRAC_1_SQRT_2 * 0.5);
    let m = [c, s, -s, c, 50.0 - 50.0 * c + 50.0 * s, 50.0 - 50.0 * s - 50.0 * c];
    e.execute(Command::Transform { doc, layer, matrix: gimp_engine::projective(m), interpolation: gimp_engine::command::Interpolation::None, resize: Default::default() }).unwrap();
    assert_eq!(px(&e, doc, 50, 50), [255, 255, 255, 255], "the diamond keeps its pixels");
    assert_eq!(px(&e, doc, 18, 18), [0, 0, 255, 255], "inside the bounding box, outside the diamond: background");
    assert_eq!(px(&e, doc, 2, 2)[3], 0, "outside the layer there is simply no layer");
    // 選取剪下(浮動選取)留下的洞是背景色;取消浮動就還原。
    let doc2 = new_doc(&e, 40, 20, Some(WHITE));
    let l2 = e.document(doc2).unwrap().layers[0].id;
    select(&e, doc2, Rect::new(5, 5, 10, 10));
    e.execute(Command::FloatSelection { doc: doc2, layer: l2 }).unwrap();
    assert_eq!(px(&e, doc2, 20, 15), [255, 255, 255, 255]);
    let flat = e.flatten(doc2).unwrap();
    assert!(flat.data.chunks_exact(4).all(|p| p[3] == 255), "no transparent pixel anywhere");
    // 濾鏡:模糊之後仍然不透明。
    let mut call = gimp_engine::command::ProcedureCall::new("gimp:gaussian-blur");
    call.args.push(("radius".into(), gimp_engine::Value::Float(6.0)));
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    e.execute(Command::ApplyFilter { doc, layer, filter: call, region: None }).unwrap();
    let l = e.document(doc).unwrap().layers[0].clone();
    let inside = px(&e, doc, l.offset.x.max(0) as u32 + 1, l.offset.y.max(0) as u32 + 1);
    assert_eq!(inside[3], 255);
}

#[test]
fn resize_layer_can_fill_what_is_new() {
    let e = MemEngine::new();
    let (doc, layer) = doc_with_block(&e);
    let green = Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 };
    // 40x20 的圖層右邊多出 10 像素:只有新增的部分是綠色。
    e.execute(Command::ResizeLayer { doc, layer, size: Size { w: 50, h: 20 }, offset: Point { x: 0, y: 0 }, fill: Some(green) }).unwrap();
    e.execute(Command::ResizeCanvas { doc, size: Size { w: 50, h: 20 }, offset: Point { x: 0, y: 0 } }).unwrap();
    assert_eq!(px(&e, doc, 45, 10), [0, 255, 0, 255]);
    assert_ne!(px(&e, doc, 39, 19), [0, 255, 0, 255]);
}
