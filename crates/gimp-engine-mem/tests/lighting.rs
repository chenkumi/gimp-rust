//! Lighting Effects:預設的點光源讓靠近光源的角落比對角亮。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, ProcedureCall, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn the_default_light_comes_from_the_top_left() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 32, h: 32 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 0.6, g: 0.6, b: 0.6, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::ApplyFilter { doc, layer, filter: ProcedureCall::new("gimp:lighting-effects"), region: None }).unwrap();
    let flat = e.flatten(doc).unwrap().data;
    assert!(flat[0] > flat[flat.len() - 4], "{} {}", flat[0], flat[flat.len() - 4]);
}
