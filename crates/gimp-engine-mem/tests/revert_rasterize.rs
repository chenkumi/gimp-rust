//! Layer > Revert Rasterize:點陣化的文字圖層變回文字圖層,之後畫上去的不留。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, LayerKind, PixelFormat, Point, Rgba, Size, TextParams, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn a_rasterized_text_layer_becomes_text_again() {
    let e = MemEngine::new();
    let d = e
        .execute(Command::NewDocument { size: Size { w: 100, h: 60 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let text = TextParams { text: "Hi".into(), ..Default::default() };
    e.execute(Command::AddTextLayer { doc: d, at: Point { x: 5, y: 5 }, text: text.clone() }).unwrap();
    let top = || e.document(d).unwrap().layers[0].clone();
    let layer = top().id;
    let drawn = e.flatten(d).unwrap().data;
    assert!(e.execute(Command::RevertRasterize { doc: d, layer }).is_err(), "not rasterized yet");
    e.execute(Command::Rasterize { doc: d, layer }).unwrap();
    assert_eq!(top().kind, LayerKind::Raster);
    e.execute(Command::RevertRasterize { doc: d, layer }).unwrap();
    assert_eq!((top().kind, top().text.as_deref().map(|t| t.text.clone())), (LayerKind::Text, Some("Hi".into())));
    assert_eq!(e.flatten(d).unwrap().data, drawn);
}
