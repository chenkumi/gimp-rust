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
