//! Layer / Select 選單的命令:New from Visible、Crop to Content、Copy and Float。

use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, PixelFormat, Point, Resolution, Rgba, Size, Unit};
use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine_mem::MemEngine;

const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };

fn doc(e: &MemEngine, background: Option<Rgba>) -> (DocId, LayerId) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 8, h: 8 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background,
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    (doc, layer)
}

fn select(e: &MemEngine, doc: DocId) {
    let shape = SelectionShape::Rect(gimp_engine::Rect::new(2, 3, 4, 2));
    e.execute(Command::Select { doc, shape, op: SelectionOp::Replace }).unwrap();
}

#[test]
fn crop_to_content_shrinks_to_the_painted_pixels() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e, None);
    select(&e, d);
    e.execute(Command::Fill { doc: d, layer, color: RED }).unwrap();
    e.execute(Command::CropLayerToContent { doc: d, layer }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!((info.layers[0].size, info.layers[0].offset), (Size { w: 4, h: 2 }, Point { x: 2, y: 3 }));
    assert!(e.execute(Command::CropLayerToContent { doc: d, layer }).is_err(), "already cropped");
}

#[test]
fn copy_and_float_keeps_the_source_and_new_from_visible_matches_the_picture() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e, Some(RED));
    select(&e, d);
    e.execute(Command::CopyFloatSelection { doc: d, layer }).unwrap();
    e.execute(Command::CancelFloating { doc: d }).unwrap();
    let before = e.flatten(d).unwrap().data.to_vec();
    assert_eq!(before[(3 * 8 + 2) * 4..][..4], [255, 0, 0, 255], "the source was not cut");
    e.execute(Command::NewLayerFromVisible { doc: d }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!(info.layers.len(), 2);
    assert_eq!(info.layers[0].name, "Visible");
    assert_eq!(e.flatten(d).unwrap().data.to_vec(), before);
}

#[test]
fn save_a_copy_keeps_the_document_unsaved_and_copy_visible_fills_the_clipboard() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e, Some(RED));
    e.execute(Command::Fill { doc: d, layer, color: Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 } }).unwrap();
    let path = std::env::temp_dir().join(format!("gimp-rust-copy-{}.xcf", std::process::id()));
    e.execute(Command::SaveCopy { doc: d, path: path.clone() }).unwrap();
    assert!(path.exists());
    std::fs::remove_file(path).ok();
    assert!(e.document(d).unwrap().is_dirty(), "a copy does not count as saving");
    select(&e, d);
    e.execute(Command::CopyVisible { doc: d }).unwrap();
    let pasted = e.execute(Command::PasteAsNewImage).unwrap().created_docs[0];
    assert_eq!(e.document(pasted).unwrap().size, Size { w: 4, h: 2 });
}

#[test]
fn crop_image_to_content_uses_what_is_visible() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e, None);
    select(&e, d);
    e.execute(Command::Fill { doc: d, layer, color: RED }).unwrap();
    e.execute(Command::CropImageToContent { doc: d }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!(info.size, Size { w: 4, h: 2 });
    assert_eq!(info.layers[0].offset, Point { x: 0, y: 0 });
}

#[test]
fn paste_into_stays_inside_the_selection_even_after_moving() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e, Some(RED));
    let green = Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 };
    let (src, src_layer) = doc(&e, Some(green));
    e.execute(Command::Copy { doc: src, layer: src_layer }).unwrap();
    select(&e, d); // x 2..6, y 3..5
    e.execute(Command::PasteInto { doc: d, in_place: true }).unwrap();
    let px = |x: usize, y: usize| e.flatten(d).unwrap().data[(y * 8 + x) * 4..][..3].to_vec();
    assert_eq!((px(2, 3), px(1, 3)), (vec![0, 255, 0], vec![255, 0, 0]), "clipped to the selection");
    let floating = e.document(d).unwrap().layers[0].id;
    assert!(!e.document(d).unwrap().layers[0].has_mask, "the clip is not a layer mask");
    e.execute(Command::SetLayer { doc: d, layer: floating, patch: gimp_engine::command::LayerPatch { offset: Some(Point { x: 3, y: 0 }), ..Default::default() } }).unwrap();
    assert_eq!((px(3, 3), px(6, 3), px(2, 3)), (vec![0, 255, 0], vec![255, 0, 0], vec![255, 0, 0]), "the clip stays where it was");
    e.execute(Command::AnchorFloating { doc: d }).unwrap();
    assert_eq!((px(3, 3), px(6, 3), px(0, 0)), (vec![0, 255, 0], vec![255, 0, 0], vec![255, 0, 0]));
    let _ = layer;
}

#[test]
fn named_buffers_stay_apart_and_fill_outline_ignores_partial_selection() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e, Some(RED));
    select(&e, d); // x 2..6, y 3..5
    e.execute(Command::CopyNamed { doc: d, layer: Some(layer), name: "swatch".into() }).unwrap();
    e.execute(Command::CopyNamed { doc: d, layer: None, name: "swatch".into() }).unwrap();
    assert_eq!(gimp_engine_mem::buffer_names(), ["swatch", "swatch #1"]);
    gimp_engine_mem::delete_buffer("swatch #1");
    let pasted = e.execute(Command::PasteNamed { doc: d, name: "swatch".into(), floating: false, in_place: true }).unwrap().created_layers[0];
    let l = e.document(d).unwrap().layers.iter().find(|l| l.id == pasted).unwrap().clone();
    assert_eq!((l.size, l.offset), (Size { w: 4, h: 2 }, Point { x: 2, y: 3 }));

    let (d, layer) = doc(&e, Some(RED));
    select(&e, d);
    e.execute(Command::Select { doc: d, shape: SelectionShape::Feather { radius: 1.0 }, op: SelectionOp::Replace }).unwrap();
    let blue = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
    e.execute(Command::FillSelectionOutline { doc: d, layer, color: blue }).unwrap();
    let data = e.flatten(d).unwrap().data.to_vec();
    assert!(data.chunks(4).all(|p| p == [255, 0, 0, 255] || p == [0, 0, 255, 255]), "no partial pixels");
    assert_eq!(data[(3 * 8 + 3) * 4..][..4], [0, 0, 255, 255]);
    assert_eq!(e.document(d).unwrap().selection_bounds.map(|b| b.w > 4), Some(true), "the soft selection is untouched");
}

#[test]
fn arbitrary_rotation_grows_the_canvas_and_takes_guides_and_selection() {
    let e = MemEngine::new();
    let (d, _) = doc(&e, Some(RED));
    e.execute(Command::AddGuide { doc: d, orientation: gimp_engine::Orientation::Horizontal, position: 2 }).unwrap();
    select(&e, d); // x 2..6, y 3..5
    e.execute(Command::RotateImageBy { doc: d, degrees: 90.0, interpolation: Default::default() }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!(info.size, Size { w: 8, h: 8 });
    assert_eq!((info.guides[0].orientation, info.guides[0].position), (gimp_engine::Orientation::Vertical, 6));
    assert_eq!(info.selection_bounds, Some(gimp_engine::Rect::new(3, 2, 2, 4)));
    e.execute(Command::RotateImageBy { doc: d, degrees: 45.0, interpolation: Default::default() }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!((info.size, info.layers[0].size), (Size { w: 12, h: 12 }, Size { w: 12, h: 12 }));
    let data = e.flatten(d).unwrap().data.to_vec();
    assert_eq!((data[3], data[(6 * 12 + 6) * 4..][..4].to_vec()), (0, vec![255, 0, 0, 255]), "the corner is empty, the middle is red");
    assert!(info.guides.iter().all(|g| (0..=12).contains(&g.position)));
}

#[test]
fn clearing_the_undo_history_keeps_the_picture_and_the_unsaved_state() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e, Some(RED));
    e.execute(Command::Fill { doc: d, layer, color: Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 } }).unwrap();
    let before = e.flatten(d).unwrap().data.to_vec();
    e.clear_history(d).unwrap();
    assert!(e.undo_state(d).unwrap().steps.is_empty());
    e.undo(d).unwrap();
    assert_eq!(e.flatten(d).unwrap().data.to_vec(), before);
    assert!(e.document(d).unwrap().is_dirty());
}
