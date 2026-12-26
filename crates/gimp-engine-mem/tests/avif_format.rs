//! AVIF:往返後顏色在有損誤差內。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn an_avif_round_trips() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 16, h: 8 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(Rgba { r: 1.0, g: 0.5, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let dir = std::env::temp_dir().join(format!("gimp-rust-avif-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.avif");
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }).unwrap();
    let back = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let (a, b) = (e.flatten(back).unwrap().data, e.flatten(doc).unwrap().data);
    assert_eq!(a.len(), b.len());
    assert!(a.iter().zip(b.iter()).all(|(x, y)| x.abs_diff(*y) <= 6), "{:?} {:?}", &a[..4], &b[..4]);
    std::fs::remove_dir_all(&dir).unwrap();
}
