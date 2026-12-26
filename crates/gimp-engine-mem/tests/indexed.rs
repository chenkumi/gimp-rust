//! 索引色影像:轉換、之後的編輯對回色表、轉回 RGB、XCF 往返。

use gimp_engine::command::{IndexedDither, IndexedPalette};
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn an_indexed_document_keeps_to_its_colormap_and_survives_xcf() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 300, h: 20 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    let convert = Command::ConvertToIndexed { doc, palette: IndexedPalette::Mono, dither: IndexedDither::None, dither_alpha: false, dither_text: false, remove_unused: true };
    e.execute(convert.clone()).unwrap();
    assert_eq!(e.document(doc).unwrap().colormap, Some(vec![[0, 0, 0], [255, 255, 255]]));
    assert!(e.execute(convert).is_err(), "already indexed");

    // A dark grey fill lands on the black entry of the colormap.
    e.execute(Command::Fill { doc, layer, color: Rgba { r: 0.2, g: 0.2, b: 0.2, a: 1.0 } }).unwrap();
    let flat = e.flatten(doc).unwrap().data;
    assert_eq!(&flat[..4], &[0, 0, 0, 255]);

    let dir = std::env::temp_dir().join("gimp-rust-indexed-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("indexed.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let e2 = MemEngine::new();
    let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d2).unwrap().colormap, e.document(doc).unwrap().colormap);
    assert_eq!(e2.flatten(d2).unwrap().data, flat);

    e2.execute(Command::ConvertToRgb { doc: d2 }).unwrap();
    assert_eq!(e2.document(d2).unwrap().colormap, None);
    assert_eq!(e2.flatten(d2).unwrap().data, flat);

    // Undo goes back to the RGB image before the conversion.
    e.undo(doc).unwrap();
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().colormap, None);
}
