//! JPEG 匯出選項:重啟標記、平滑與 CMYK。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

#[test]
fn restart_markers_and_cmyk_are_written() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 64, h: 64 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let dir = std::env::temp_dir().join(format!("gimp-rust-jpeg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let export = |name: &str, options: Vec<(&str, Value)>| {
        let path = dir.join(name);
        e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: options.into_iter().map(|(k, v)| (k.to_owned(), v)).collect() }).unwrap();
        std::fs::read(path).unwrap()
    };
    let has = |bytes: &[u8], marker: u8| bytes.windows(2).any(|w| w == [0xFF, marker]);
    let plain = export("a.jpg", vec![]);
    let cmyk = export("b.jpg", vec![("use-restart", Value::Bool(true)), ("restart", Value::Int(1)), ("cmyk", Value::Bool(true)), ("smoothing", Value::Float(0.5))]);
    assert!(!has(&plain, 0xDD) && has(&cmyk, 0xDD), "DRI");
    let d = e.execute(Command::OpenDocument { path: dir.join("b.jpg") }).unwrap().created_docs[0];
    let p = e.flatten(d).unwrap().data;
    assert!(p[0] > 240 && p[1] < 16 && p[2] < 16, "red stays red through CMYK: {:?}", &p[..4]);
    std::fs::remove_dir_all(&dir).unwrap();
}
