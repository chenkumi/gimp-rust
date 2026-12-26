//! New Layer、只在群組內合併、通道鎖定與只變形通道 / 遮罩。
use gimp_engine::command::{MergeType, TransformResize};
use gimp_engine::{BlendMode, BlendSpace, ColorSpace, Command, Engine, LayerKind, PixelFormat, Point, Rgba, Size, Unit};
use gimp_engine::command::LayerPosition;
use gimp_engine_mem::MemEngine;

fn doc() -> (MemEngine, gimp_engine::DocId) {
    let e = MemEngine::new();
    let d = e
        .execute(Command::NewDocument { size: Size { w: 8, h: 8 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    (e, d)
}

#[test]
fn new_layer_takes_the_dialog_values() {
    let (e, doc) = doc();
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let out = e.execute(Command::NewLayer { doc, name: "A".into(), at: LayerPosition::Top, size: Size { w: 4, h: 2 }, offset: Point { x: 1, y: 3 }, opacity: 0.5, blend: BlendMode::Multiply, fill: Some(red) }).unwrap();
    let info = e.document(doc).unwrap();
    let layer = info.layers.iter().find(|l| l.id == out.created_layers[0]).unwrap();
    assert_eq!((layer.size, layer.offset, layer.opacity, layer.blend), (Size { w: 4, h: 2 }, Point { x: 1, y: 3 }, 0.5, BlendMode::Multiply));
    assert_eq!(e.read_layer(doc, layer.id, gimp_engine::Rect::new(1, 3, 1, 1)).unwrap().0.data, [255, 0, 0, 255]);
}

#[test]
fn merging_within_a_group_leaves_the_rest() {
    let (e, doc) = doc();
    let group = e.execute(Command::AddLayer { doc, name: "G".into(), kind: LayerKind::Group, at: LayerPosition::Top }).unwrap().created_layers[0];
    for name in ["a", "b"] {
        e.execute(Command::AddLayer { doc, name: name.into(), kind: LayerKind::Raster, at: LayerPosition::IntoGroup(group) }).unwrap();
    }
    e.execute(Command::MergeVisibleLayers { doc, merge: MergeType::ExpandAsNecessary, discard_invisible: false, active_group_only: true }).unwrap();
    let info = e.document(doc).unwrap();
    // 背景與群組還在,群組裡剩合併後的一層。
    assert_eq!(info.layers.len(), 2);
    assert_eq!(info.layers.iter().find(|l| l.id == group).unwrap().children.len(), 1);
}

#[test]
fn channels_flip_alone_and_locks_are_kept() {
    let (e, doc) = doc();
    e.execute(Command::Select { doc, op: gimp_engine::command::SelectionOp::Replace, shape: gimp_engine::command::SelectionShape::Rect(gimp_engine::Rect::new(0, 0, 2, 8)) }).unwrap();
    e.execute(Command::SaveSelectionToChannel { doc }).unwrap();
    e.execute(Command::Select { doc, op: gimp_engine::command::SelectionOp::Replace, shape: gimp_engine::command::SelectionShape::None }).unwrap();
    let info = e.document(doc).unwrap();
    let (channel, layer) = (info.channels[0].id, info.layers[0].id);
    e.execute(Command::SetActiveChannel { doc, channel: Some(channel) }).unwrap();
    e.execute(Command::Flip { doc, layer, horizontal: true }).unwrap();
    e.execute(Command::Transform { doc, layer, matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0], interpolation: Default::default(), resize: TransformResize::Adjust }).unwrap();
    e.execute(Command::SetChannelLock { doc, channel, pixels: Some(true), position: None }).unwrap();
    assert!(e.document(doc).unwrap().channels[0].lock_pixels);
    assert!(e.execute(Command::FillChannel { doc, channel, value: 0 }).is_err(), "locked pixels refuse a fill");
    // 翻轉後通道在右邊兩欄;圖層不動。
    e.execute(Command::Select { doc, op: gimp_engine::command::SelectionOp::Replace, shape: gimp_engine::command::SelectionShape::FromChannel(channel) }).unwrap();
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(gimp_engine::Rect::new(6, 0, 2, 8)));
}
