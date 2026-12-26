//! JPEG XL:無損往返。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn a_lossless_jxl_round_trips() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 16, h: 8 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(Rgba { r: 1.0, g: 0.5, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let dir = std::env::temp_dir().join(format!("gimp-rust-jxl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.jxl");
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }).unwrap();
    let back = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e.flatten(back).unwrap().data, e.flatten(doc).unwrap().data);
    std::fs::remove_dir_all(&dir).unwrap();
}
