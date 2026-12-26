//! HEIC:經 Windows 影像元件往返(沒裝擴充功能的機器上略過)。
#![cfg(windows)]
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn a_heic_round_trips() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 128, h: 64 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(Rgba { r: 1.0, g: 0.5, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let dir = std::env::temp_dir().join(format!("gimp-rust-heic-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.heic");
    if let Err(error) = e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }) {
        assert!(format!("{error:?}").contains("HEVC"), "{error:?}");
        eprintln!("skipped: no HEVC codec");
        return;
    }
    let back = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let (a, b) = (e.flatten(back).unwrap().data, e.flatten(doc).unwrap().data);
    assert_eq!(a.len(), b.len());
    assert!(a.iter().zip(b.iter()).all(|(x, y)| x.abs_diff(*y) <= 8), "{:?} {:?}", &a[..4], &b[..4]);
    std::fs::remove_dir_all(&dir).unwrap();
}
