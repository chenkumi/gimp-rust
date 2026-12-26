//! TGA、QOI、PNM、ICO 的往返。

use gimp_engine::command::Command;
use gimp_engine::{Engine, Size, Value};
use gimp_engine_mem::MemEngine;

fn dir() -> std::path::PathBuf {
    let d = std::env::temp_dir().join("gimp-rust-simple-formats");
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn image(e: &MemEngine, color: [f32; 4]) -> gimp_engine::DocId {
    let [r, g, b, a] = color;
    e.execute(Command::NewDocument {
        size: Size { w: 19, h: 3 },
        format: gimp_engine::PixelFormat::RGBA8,
        color_space: gimp_engine::ColorSpace::SRGB,
        blend_space: gimp_engine::BlendSpace::Perceptual,
        background: Some(gimp_engine::Rgba { r, g, b, a }),
        resolution: Default::default(),
        unit: Default::default(),
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0]
}

/// 匯出後重開,回傳第一個像素。
fn round_trip(e: &MemEngine, doc: gimp_engine::DocId, name: &str, options: Vec<(String, Value)>) -> [u8; 4] {
    let path = dir().join(name);
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options }).unwrap();
    let back = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e.document(back).unwrap().size, Size { w: 19, h: 3 }, "{name}");
    let p = e.flatten(back).unwrap();
    p.data[..4].try_into().unwrap()
}

#[test]
fn opaque_pixels_survive_every_format() {
    let e = MemEngine::new();
    let doc = image(&e, [1.0, 0.0, 0.0, 1.0]);
    for name in ["a.tga", "a.qoi", "a.ppm", "a.pam", "a.ico"] {
        assert_eq!(round_trip(&e, doc, name, Vec::new()), [255, 0, 0, 255], "{name}");
    }
    let plain = vec![("rle".into(), Value::Bool(false)), ("origin".into(), Value::String("top-left".into()))];
    assert_eq!(round_trip(&e, doc, "b.tga", plain), [255, 0, 0, 255]);
    let ascii = || vec![("raw".into(), Value::Bool(false))];
    assert_eq!(round_trip(&e, doc, "b.ppm", ascii()), [255, 0, 0, 255]);
    // 紅色的亮度 54:PGM 是灰,PBM 是黑。
    assert_eq!(round_trip(&e, doc, "a.pgm", Vec::new()), [54, 54, 54, 255]);
    assert_eq!(round_trip(&e, doc, "b.pgm", ascii()), [54, 54, 54, 255]);
    assert_eq!(round_trip(&e, doc, "a.pbm", Vec::new()), [0, 0, 0, 255]);
    assert_eq!(round_trip(&e, doc, "b.pbm", ascii()), [0, 0, 0, 255]);
}

#[test]
fn alpha_survives_where_the_format_has_it() {
    let e = MemEngine::new();
    let doc = image(&e, [0.0, 0.0, 1.0, 0.0]);
    for name in ["c.tga", "c.qoi", "c.pam", "c.ico"] {
        assert_eq!(round_trip(&e, doc, name, Vec::new())[3], 0, "{name}");
    }
    // 沒有 alpha 的格式壓在白底上。
    assert_eq!(round_trip(&e, doc, "c.ppm", Vec::new()), [255, 255, 255, 255]);
}
