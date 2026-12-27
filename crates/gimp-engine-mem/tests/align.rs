//! 圖層的對齊與分散(`gimpimage-arrange.c`)。

use gimp_engine::command::{AlignKind, AlignReference, LayerPatch, LayerPosition, SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, LayerKind, PixelFormat, Point, Rect, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

/// 100 × 60 的白底文件,外加每個 `(x, y)` 一個 10 × 10 的小圖層(整張塗黑)。
fn doc(e: &MemEngine, at: &[(i32, i32)]) -> (DocId, Vec<LayerId>) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 100, h: 60 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layers = at
        .iter()
        .map(|&(x, y)| {
            let add = Command::AddLayer { doc, name: "L".into(), kind: LayerKind::Raster, at: LayerPosition::Top };
            let id = e.execute(add).unwrap().created_layers[0];
            e.execute(Command::ResizeLayer { doc, layer: id, size: Size { w: 10, h: 10 }, offset: Point { x: 0, y: 0 }, fill: None }).unwrap();
            e.execute(Command::Fill { doc, layer: id, color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 } }).unwrap();
            let patch = LayerPatch { offset: Some(Point { x, y }), ..Default::default() };
            e.execute(Command::SetLayer { doc, layer: id, patch }).unwrap();
            id
        })
        .collect();
    (doc, layers)
}

fn offsets(e: &MemEngine, doc: DocId, ids: &[LayerId]) -> Vec<(i32, i32)> {
    let info = e.document(doc).unwrap();
    ids.iter().map(|id| info.layers.iter().find(|l| l.id == *id).map(|l| (l.offset.x, l.offset.y)).unwrap()).collect()
}

fn align(e: &MemEngine, doc: DocId, layers: &[LayerId], kind: AlignKind, reference: AlignReference, anchor: (f32, f32), contents: bool) {
    e.execute(Command::AlignLayers { doc, layers: layers.to_vec(), guides: vec![], paths: vec![], kind, reference, anchor, contents }).unwrap();
}

#[test]
fn alignment_moves_the_anchor_of_each_layer_to_the_edge_of_the_reference() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, &[(20, 5), (50, 30)]);
    // 預設錨點在中央:靠左對齊是把圖層中心放到影像左緣。
    align(&e, d, &l, AlignKind::Left, AlignReference::Image, (0.5, 0.5), false);
    assert_eq!(offsets(&e, d, &l), [(-5, 5), (-5, 30)]);
    align(&e, d, &l, AlignKind::Right, AlignReference::Image, (1.0, 0.5), false);
    assert_eq!(offsets(&e, d, &l), [(90, 5), (90, 30)]);
    align(&e, d, &l, AlignKind::VCenter, AlignReference::Image, (0.5, 0.5), false);
    assert_eq!(offsets(&e, d, &l), [(90, 25), (90, 25)]);
    assert_eq!(e.undo_state(d).unwrap().undo_label().map(str::to_owned).as_deref(), Some("Arrange Objects"));
    // 對齊到另一個圖層與選取範圍。
    let (d, l) = doc(&e, &[(20, 5), (50, 30)]);
    align(&e, d, &l[1..], AlignKind::Left, AlignReference::Layer(l[0]), (0.0, 0.0), false);
    assert_eq!(offsets(&e, d, &l), [(20, 5), (20, 30)]);
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(40, 10, 30, 40)) }).unwrap();
    align(&e, d, &l, AlignKind::Bottom, AlignReference::Selection, (0.0, 1.0), false);
    assert_eq!(offsets(&e, d, &l), [(20, 40), (20, 40)]);
}

#[test]
fn distribution_keeps_the_two_ends_and_needs_three_layers() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, &[(0, 0), (12, 0), (70, 0)]);
    align(&e, d, &l, AlignKind::DistributeHorizontally, AlignReference::Image, (0.5, 0.5), false);
    assert_eq!(offsets(&e, d, &l), [(0, 0), (35, 0), (70, 0)]);
    let (d, l) = doc(&e, &[(0, 0), (12, 0), (70, 0)]);
    align(&e, d, &l, AlignKind::HorizontalGap, AlignReference::Image, (0.5, 0.5), false);
    assert_eq!(offsets(&e, d, &l), [(0, 0), (35, 0), (70, 0)]);
    align(&e, d, &l[..2], AlignKind::HorizontalGap, AlignReference::Image, (0.5, 0.5), false);
    assert_eq!(offsets(&e, d, &l), [(0, 0), (35, 0), (70, 0)]);
}

#[test]
fn content_extents_ignore_transparent_borders() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, &[(30, 20)]);
    // 放大成 30 × 10,原本的黑色在中間,兩側透明。
    e.execute(Command::ResizeLayer { doc: d, layer: l[0], size: Size { w: 30, h: 10 }, offset: Point { x: 10, y: 0 }, fill: None }).unwrap();
    align(&e, d, &l, AlignKind::Left, AlignReference::Image, (0.0, 0.0), true);
    assert_eq!(offsets(&e, d, &l)[0].0, -10);
    align(&e, d, &l, AlignKind::Left, AlignReference::Image, (0.0, 0.0), false);
    assert_eq!(offsets(&e, d, &l)[0].0, 0);
}

#[test]
fn a_guide_as_reference_only_works_across_its_own_direction() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, &[(20, 5), (50, 30)]);
    e.execute(Command::AddGuide { doc: d, orientation: gimp_engine::Orientation::Vertical, position: 40 }).unwrap();
    let guide = e.document(d).unwrap().guides[0].id;
    // 垂直線:水平方向的對齊有效,錨點放到線上。
    align(&e, d, &l, AlignKind::Left, AlignReference::Guide(guide), (0.0, 0.0), false);
    assert_eq!(offsets(&e, d, &l), [(40, 5), (40, 30)]);
    align(&e, d, &l, AlignKind::HCenter, AlignReference::Guide(guide), (0.5, 0.5), false);
    assert_eq!(offsets(&e, d, &l), [(35, 5), (35, 30)]);
    // 垂直方向不理垂直線(`gimpimage-arrange.c` 直接返回)。
    align(&e, d, &l, AlignKind::Top, AlignReference::Guide(guide), (0.0, 0.0), false);
    assert_eq!(offsets(&e, d, &l), [(35, 5), (35, 30)]);
}
