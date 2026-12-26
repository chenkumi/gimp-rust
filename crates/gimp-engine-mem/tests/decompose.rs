//! Decompose 之後 Compose 回原來的影像。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn decompose_into_layers_and_compose_back() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 8, h: 8 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 0.8, g: 0.4, b: 0.2, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    let parts = e.execute(Command::Decompose { doc, layer, kind: 5, as_layers: true }).unwrap().created_docs;
    assert_eq!(parts.len(), 1);
    let names: Vec<String> = e.document(parts[0]).unwrap().layers.iter().map(|l| l.name.clone()).collect();
    assert_eq!(names, ["cyan", "magenta", "yellow", "black"]);
    let back = e.execute(Command::Compose { doc: parts[0], kind: 5 }).unwrap().created_docs[0];
    let (a, b) = (e.flatten(doc).unwrap().data, e.flatten(back).unwrap().data);
    assert!(a.iter().zip(b.iter()).all(|(x, y)| x.abs_diff(*y) <= 2), "{:?} {:?}", &a[..4], &b[..4]);
    assert_eq!(e.execute(Command::Decompose { doc, layer, kind: 0, as_layers: false }).unwrap().created_docs.len(), 3);
}
