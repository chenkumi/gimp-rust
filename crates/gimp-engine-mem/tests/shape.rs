//! 形狀(`gimpshapetool.c`):直接畫在圖層上或新的向量圖層上;先填滿再描邊。

use gimp_engine::command::StrokeStyle;
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, LayerKind, PathNode, PathStroke, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn a_shape_goes_on_a_new_layer_filled_then_stroked_in_one_undo_step() {
    let e = MemEngine::new();
    let gray = |v| Rgba { r: v, g: v, b: v, a: 1.0 };
    let created = e
        .execute(Command::NewDocument {
            size: Size { w: 40, h: 40 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(gray(1.0)),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap();
    let doc = created.created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    let square = PathStroke { nodes: [(10.0, 10.0), (30.0, 10.0), (30.0, 30.0), (10.0, 30.0)].map(PathNode::corner).to_vec(), closed: true };
    let out = e
        .execute(Command::DrawShape {
            doc,
            layer,
            new_layer: Some("Rectangle".into()),
            fallback: "Rectangle".into(),
            fill_pattern: None,
            strokes: vec![square],
            fill: Some(gray(0.0)),
            stroke: Some((Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }, 4.0, StrokeStyle::default())),
        })
        .unwrap();
    let added = out.created_layers[0];
    let info = e.document(doc).unwrap();
    assert_eq!((info.layers.len(), info.layers.iter().find(|l| l.id == added).unwrap().name.as_str()), (2, "Rectangle"));
    assert_eq!(info.layers.iter().find(|l| l.id == added).unwrap().kind, LayerKind::Vector);
    assert_eq!((info.paths.len(), info.paths[0].name.as_str()), (1, "Rectangle"));
    e.undo(doc).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!((info.layers.len(), info.paths.len()), (1, 0), "one undo step");
}
