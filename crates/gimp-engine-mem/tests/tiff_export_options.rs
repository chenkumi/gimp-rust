//! TIFF 匯出選項:不存圖層、裁切圖層。
use gimp_engine::{BlendMode, BlendSpace, ColorSpace, Command, Engine, PixelFormat, Point, Rgba, Size, Unit, Value};
use gimp_engine::command::LayerPosition;
use gimp_engine_mem::MemEngine;

#[test]
fn layers_can_be_merged_or_cropped() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 8, h: 8 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    e.execute(Command::NewLayer { doc, name: "over".into(), at: LayerPosition::Top, size: Size { w: 8, h: 8 }, offset: Point { x: -4, y: 2 }, opacity: 1.0, blend: BlendMode::Normal, fill: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 0.5 }) }).unwrap();
    let dir = std::env::temp_dir().join(format!("gimp-rust-tiff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let export_and_open = |name: &str, options: Vec<(&str, Value)>| {
        let path = dir.join(name);
        e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: options.into_iter().map(|(k, v)| (k.to_owned(), v)).collect() }).unwrap();
        let d = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
        e.document(d).unwrap()
    };
    let cropped = export_and_open("a.tif", vec![]);
    assert_eq!(cropped.layers.len(), 2);
    assert_eq!((cropped.layers[0].size, cropped.layers[0].offset), (Size { w: 4, h: 6 }, Point { x: 0, y: 2 }));
    let merged = export_and_open("b.tif", vec![("save-layers", Value::Bool(false)), ("save-transparent-pixels", Value::Bool(false))]);
    assert_eq!((merged.layers.len(), merged.size), (1, Size { w: 8, h: 8 }));
    std::fs::remove_dir_all(&dir).unwrap();
}
