//! DDS:未壓縮往返、BC1 壓縮與 mipmap。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

#[test]
fn uncompressed_and_bc1_with_mipmaps_round_trip() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 8, h: 4 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let dir = std::env::temp_dir().join(format!("gimp-rust-dds-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let open = |name: &str, options: Vec<(&str, &str)>| {
        let path = dir.join(name);
        e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: options.into_iter().map(|(k, v)| (k.to_owned(), Value::String(v.to_owned()))).collect() }).unwrap();
        e.execute(Command::OpenDocument { path }).unwrap().created_docs[0]
    };
    let plain = open("a.dds", vec![]);
    assert_eq!(e.flatten(plain).unwrap().data, e.flatten(doc).unwrap().data);
    let packed = open("b.dds", vec![("compression-format", "bc1"), ("mipmaps", "generate")]);
    let info = e.document(packed).unwrap();
    let names: Vec<_> = info.layers.iter().map(|l| (l.name.as_str(), l.size.w)).collect();
    assert_eq!(names, [("mipmap 3", 1), ("mipmap 2", 2), ("mipmap 1", 4), ("main surface", 8)]);
    assert_eq!(&e.flatten(packed).unwrap().data[..4], [255, 0, 0, 255]);
    std::fs::remove_dir_all(&dir).unwrap();
}
