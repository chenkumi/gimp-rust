//! 浮動選取期間的圖層操作限制與邊界。

use gimp_engine::command::{LayerPosition, SelectionOp, SelectionShape};
use gimp_engine::*;
use gimp_engine_mem::MemEngine;

#[test]
fn layer_operations_wait_for_the_anchor_and_the_boundary_follows_the_pixels() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 40, h: 40 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    assert!(e.floating_outline(doc).unwrap().loops.is_empty());
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(10, 10, 8, 6)) }).unwrap();
    let floating = e.execute(Command::FloatSelection { doc, layer }).unwrap().created_layers[0];

    let outline = e.floating_outline(doc).unwrap();
    assert_eq!(outline.loops.len(), 1);
    assert!(outline.loops[0].iter().all(|p| (10..=18).contains(&p.x) && (10..=16).contains(&p.y)));

    assert!(e.execute(Command::DuplicateLayer { doc, layer: floating }).is_err());
    assert!(e.execute(Command::MergeDown { doc, layer: floating }).is_err());
    assert!(e.execute(Command::MergeVisibleLayers { doc, merge: gimp_engine::command::MergeType::ExpandAsNecessary, discard_invisible: false, active_group_only: false }).is_err());
    assert!(e.execute(Command::FlattenImage { doc, background: gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } }).is_err());
    // 「新增圖層」把浮動選取變成一般圖層。
    let new = e.execute(Command::AddLayer { doc, name: "n".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    assert_eq!(new, floating);
    let d = e.document(doc).unwrap();
    assert!(d.layers.iter().all(|l| !l.floating));
    assert_eq!(d.layers.len(), 2);
}
