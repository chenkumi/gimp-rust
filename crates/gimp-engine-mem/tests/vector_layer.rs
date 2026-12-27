//! Vector layers: drawn from a path, follow it, move it, turn into plain layers when painted on, and survive XCF.

use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, LayerKind, PathNode, PathStroke, PixelFormat, Point, Resolution, Rgba, Size, Unit, VectorParams, VectorStroke};
use gimp_engine::command::LayerPatch;
use gimp_engine_mem::MemEngine;

#[test]
fn a_vector_layer_follows_its_path() {
    let e = MemEngine::new();
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 100, h: 100 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(white), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let square = [(20.0, 20.0), (60.0, 20.0), (60.0, 60.0), (20.0, 60.0)].map(PathNode::corner).to_vec();
    e.execute(Command::EditPath { doc, strokes: vec![PathStroke { nodes: square, closed: true }] }).unwrap();
    let path = e.document(doc).unwrap().paths[0].id;
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let blue = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
    let params = VectorParams { path, fill: Some(red), fill_pattern: None, stroke: Some(VectorStroke { width: 4.0, color: blue, style: Default::default() }) };
    let layer = e.execute(Command::AddVectorLayer { doc, params: params.clone() }).unwrap().created_layers[0];
    let info = |e: &MemEngine| e.document(doc).unwrap().layers[0].clone();
    let pixel = |e: &MemEngine, x: usize, y: usize| e.flatten(doc).unwrap().data[(y * 100 + x) * 4..][..3].to_vec();
    let l = info(&e);
    assert_eq!((l.kind, l.offset, l.size), (LayerKind::Vector, Point { x: 18, y: 18 }, Size { w: 44, h: 44 }));
    assert_eq!(pixel(&e, 40, 40), [255, 0, 0], "fill");
    assert_eq!(pixel(&e, 20, 40), [0, 0, 255], "stroke");

    e.execute(Command::TransformPath { doc, matrix: gimp_engine::projective([1.0, 0.0, 0.0, 1.0, 10.0, 0.0]) }).unwrap();
    assert_eq!(info(&e).offset, Point { x: 28, y: 18 }, "redrawn where the path went");
    assert_eq!(pixel(&e, 20, 40), [255, 255, 255]);

    e.execute(Command::SetLayer { doc, layer, patch: LayerPatch { offset: Some(Point { x: 28, y: 30 }), ..Default::default() } }).unwrap();
    assert_eq!(e.document(doc).unwrap().paths[0].strokes[0].nodes[0].pos, (30.0, 32.0), "moving the layer moves the path");

    let file = std::env::temp_dir().join(format!("gimp-rust-vector-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc, path: file.clone() }).unwrap();
    let other = MemEngine::new();
    let opened = other.execute(Command::OpenDocument { path: file.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(file);
    let loaded = other.document(opened).unwrap();
    let v = loaded.layers[0].vector.clone().expect("still a vector layer");
    assert_eq!((v.path, v.fill, v.stroke.clone()), (loaded.paths[0].id, params.fill, params.stroke.clone()));
    assert_eq!(other.flatten(opened).unwrap().data, e.flatten(doc).unwrap().data);

    e.execute(Command::Fill { doc, layer, color: blue }).unwrap();
    assert_eq!((info(&e).kind, info(&e).vector), (LayerKind::Raster, None), "painting rasterizes");
    e.undo(doc).unwrap();
    assert_eq!(info(&e).kind, LayerKind::Vector);
}
