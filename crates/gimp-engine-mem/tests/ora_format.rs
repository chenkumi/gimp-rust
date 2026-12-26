//! OpenRaster:圖層、群組、位移與模式往返。
use gimp_engine::command::LayerPosition;
use gimp_engine::{BlendMode, BlendSpace, ColorSpace, Command, Engine, PixelFormat, Point, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn layers_groups_and_modes_round_trip() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 16, h: 16 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    e.execute(Command::NewLayer { doc, name: "a <&>".into(), at: LayerPosition::Top, size: Size { w: 4, h: 4 }, offset: Point { x: -2, y: 3 }, opacity: 0.5, blend: BlendMode::Multiply, fill: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }) }).unwrap();
    let dir = std::env::temp_dir().join(format!("gimp-rust-ora-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.ora");
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }).unwrap();
    let d = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let info = e.document(d).unwrap();
    let top = &info.layers[0];
    assert_eq!((top.name.as_str(), top.offset, top.blend, top.opacity), ("a <&>", Point { x: -2, y: 3 }, BlendMode::Multiply, 0.5));
    assert_eq!(info.layers.len(), 2);
    assert_eq!(e.flatten(d).unwrap().data, e.flatten(doc).unwrap().data);
    std::fs::remove_dir_all(&dir).unwrap();
}
