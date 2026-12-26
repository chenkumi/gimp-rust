//! 匯入設定:提升為 32 位元線性浮點、補 Alpha;不留復原紀錄,XCF 不做。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Precision, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

#[test]
fn an_imported_png_is_promoted_without_an_undo_step() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 4, h: 4 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let dir = std::env::temp_dir().join(format!("gimp-rust-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.png");
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }).unwrap();
    let options = ["import-promote-float", "import-promote-dither", "import-add-alpha"].map(|k| (k.to_owned(), Value::Bool(true))).into();
    let d = e.execute(Command::OpenDocumentWith { path, options }).unwrap().created_docs[0];
    let info = e.document(d).unwrap();
    assert_eq!((info.format.precision, info.color_space.transfer == gimp_engine::TransferFunction::Linear, info.layers[0].has_alpha), (Precision::F32, true, true));
    assert!(!info.is_dirty() && e.undo_state(d).unwrap().steps.is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}
