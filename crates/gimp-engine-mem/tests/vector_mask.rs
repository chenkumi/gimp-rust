//! 向量遮罩(本專案自己的功能):由路徑圍成、可羽化的圖層遮罩。
use gimp_engine::command::{LayerPatch, SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DisplayFormat, DocId, Engine, LayerId, PathNode, PathStroke, Point, Rect, RenderRequest, Rgba, TilePixels};
use gimp_engine_mem::MemEngine;

fn square(x: f32, y: f32, side: f32) -> PathStroke {
    let corners = [(x, y), (x + side, y), (x + side, y + side), (x, y + side)];
    PathStroke { nodes: corners.map(PathNode::corner).to_vec(), closed: true }
}

fn alpha(e: &MemEngine, doc: DocId, x: u32, y: u32) -> u8 {
    let request = RenderRequest { doc, level: 0, region: Rect::new(0, 0, 200, 200), format: DisplayFormat::Bgra8, output: ColorSpace::SRGB, include_pending: false, prefer_gpu: false };
    let batch = e.render_tiles(&request, &[]).unwrap();
    let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!() };
    data[((y * batch.tiles[0].width + x) * 4 + 3) as usize]
}

fn setup() -> (MemEngine, DocId, LayerId) {
    let e = MemEngine::new();
    let doc = e.execute(Command::NewDocument { size: gimp_engine::Size { w: 200, h: 200 }, format: gimp_engine::PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Default::default(), icc_profile: None }).unwrap().created_docs[0];
    let layer = e.document(doc).unwrap().active_layer.unwrap();
    e.execute(Command::EditPath { doc, strokes: vec![square(40.0, 40.0, 60.0)] }).unwrap();
    (e, doc, layer)
}

#[test]
fn mask_follows_the_path_and_feather_is_editable() {
    let (e, doc, layer) = setup();
    let path = e.document(doc).unwrap().paths[0].id;
    let set = |feather| e.execute(Command::SetVectorMask { doc, layer, path, feather }).unwrap();
    set(0.0);
    assert_eq!((alpha(&e, doc, 70, 70), alpha(&e, doc, 20, 70), alpha(&e, doc, 40, 70)), (255, 0, 255), "hard edge");
    set(10.0);
    let edge = alpha(&e, doc, 40, 70);
    assert!(edge > 60 && edge < 200, "feathered edge: {edge}");
    e.execute(Command::EditPath { doc, strokes: vec![square(100.0, 100.0, 60.0)] }).unwrap();
    assert_eq!((alpha(&e, doc, 130, 130), alpha(&e, doc, 70, 70)), (255, 0), "follows the path");
    assert_eq!(e.document(doc).unwrap().layers[0].vector_mask, Some((path, 10.0)));
    // 圖層移動時遮罩留在路徑的位置。
    e.execute(Command::SetLayer { doc, layer, patch: LayerPatch { offset: Some(Point { x: 10, y: 0 }), ..Default::default() } }).unwrap();
    assert_eq!(alpha(&e, doc, 130, 130), 255);
    // 直接改遮罩像素:解除連結,之後改路徑不再影響。
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(120, 120, 20, 20)) }).unwrap();
    e.execute(Command::FillMask { doc, layer, value: 0 }).unwrap();
    assert_eq!(e.document(doc).unwrap().layers[0].vector_mask, None);
    e.execute(Command::EditPath { doc, strokes: vec![square(40.0, 40.0, 60.0)] }).unwrap();
    assert_eq!((alpha(&e, doc, 150, 150), alpha(&e, doc, 70, 70)), (255, 0));
}

#[test]
fn xcf_keeps_the_link() {
    let (e, doc, layer) = setup();
    let path = e.document(doc).unwrap().paths[0].id;
    e.execute(Command::SetVectorMask { doc, layer, path, feather: 7.0 }).unwrap();
    let file = std::env::temp_dir().join(format!("gimp-rust-vector-mask-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc, path: file.clone() }).unwrap();
    let opened = e.execute(Command::OpenDocument { path: file.clone() }).unwrap().created_docs[0];
    std::fs::remove_file(file).ok();
    let info = e.document(opened).unwrap();
    assert_eq!(info.layers[0].vector_mask, Some((info.paths[0].id, 7.0)));
    e.execute(Command::EditPath { doc: opened, strokes: vec![square(100.0, 100.0, 60.0)] }).unwrap();
    assert_eq!((alpha(&e, opened, 130, 130), alpha(&e, opened, 70, 70)), (255, 0), "still follows after reopening");
}
