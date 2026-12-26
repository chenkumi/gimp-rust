//! PCX:RGB 影像往返。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn an_rgb_image_round_trips_through_pcx() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 7, h: 3 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let dir = std::env::temp_dir().join(format!("gimp-rust-pcx-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.pcx");
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }).unwrap();
    let d = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e.flatten(d).unwrap().data, e.flatten(doc).unwrap().data);
    std::fs::remove_dir_all(&dir).unwrap();
}
