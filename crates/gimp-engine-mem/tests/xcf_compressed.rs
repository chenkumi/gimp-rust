//! 壓縮的 XCF:三種壓縮都能存回並打開。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn compressed_xcf_round_trips() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 40, h: 30 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let dir = std::env::temp_dir().join(format!("gimp-rust-xcfz-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, magic) in [("a.xcf.gz", &b"\x1f\x8b"[..]), ("a.xcfbz2", b"BZh"), ("a.xcf.xz", b"\xfd7zXZ")] {
        let path = dir.join(name);
        e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
        assert!(std::fs::read(&path).unwrap().starts_with(magic), "{name}");
        let d = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
        assert_eq!(e.document(d).unwrap().name, "a");
        assert_eq!(&e.flatten(d).unwrap().data[..4], [255, 0, 0, 255], "{name}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
