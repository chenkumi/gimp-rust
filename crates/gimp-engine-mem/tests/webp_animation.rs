//! WebP 動畫:一層一格,名稱帶延遲;匯入讀回各格。
use gimp_engine::command::LayerPosition;
use gimp_engine::{BlendMode, BlendSpace, ColorSpace, Command, Engine, PixelFormat, Point, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

#[test]
fn layers_become_frames_and_back() {
    let e = MemEngine::new();
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let blue = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 8, h: 8 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(red), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    e.execute(Command::NewLayer { doc, name: "b (50ms) (replace)".into(), at: LayerPosition::Top, size: Size { w: 4, h: 4 }, offset: Point { x: 0, y: 0 }, opacity: 1.0, blend: BlendMode::Normal, fill: Some(blue) }).unwrap();
    let dir = std::env::temp_dir().join(format!("gimp-rust-webp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.webp");
    let options = [("animation", Value::Bool(true)), ("lossless", Value::Bool(true))];
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: options.into_iter().map(|(k, v)| (k.to_owned(), v)).collect() }).unwrap();
    let d = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let info = e.document(d).unwrap();
    let names: Vec<_> = info.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Frame 2 (50ms)", "Frame 1 (200ms)"]);
    std::fs::remove_dir_all(&dir).unwrap();
}
