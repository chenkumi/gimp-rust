//! 逐像素、鄰域、串接與群組上的效果只重算受影響的分塊,結果與整層重算逐位元相同。

use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, LayerKind, PixelFormat, ProcedureCall, Rect, Resolution, Rgba, Size, Unit, Value};
use gimp_engine::command::LayerPosition;
use gimp_engine_mem::MemEngine;

fn new_doc(e: &MemEngine) -> (DocId, LayerId) {
    let grey = Rgba { r: 0.2, g: 0.4, b: 0.6, a: 1.0 };
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 700, h: 600 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(grey), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    (doc, e.document(doc).unwrap().layers[0].id)
}

fn paint(e: &MemEngine, doc: DocId, layer: LayerId) {
    // 跨過分塊交界的一小塊。
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(250, 250, 20, 20)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: Rgba { r: 1.0, g: 0.0, b: 0.0, a: 0.5 } }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
}

fn effects(e: &MemEngine, doc: DocId, layer: LayerId) {
    let mut bc = ProcedureCall::new("gimp:brightness-contrast");
    bc.args.push(("brightness".into(), Value::Float(40.0)));
    for filter in [bc, ProcedureCall::new("gimp:invert")] {
        e.execute(Command::AddEffect { doc, layer, filter, at: None }).unwrap();
    }
}

#[test]
fn partial_recompute_matches_the_full_one() {
    let e = MemEngine::new();
    let (partial, a) = new_doc(&e);
    effects(&e, partial, a);
    paint(&e, partial, a);
    let (full, b) = new_doc(&e);
    paint(&e, full, b);
    effects(&e, full, b);
    assert!(e.flatten(partial).unwrap().data == e.flatten(full).unwrap().data);
}

#[test]
fn a_neighbourhood_effect_recomputes_only_nearby_tiles_with_the_same_result() {
    let e = MemEngine::new();
    let big = |e: &MemEngine| {
        let grey = Rgba { r: 0.2, g: 0.4, b: 0.6, a: 1.0 };
        let doc = e
            .execute(Command::NewDocument { size: Size { w: 1500, h: 1500 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(grey), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
            .unwrap()
            .created_docs[0];
        (doc, e.document(doc).unwrap().layers[0].id)
    };
    for name in ["gimp:antialias", "gimp:pixelize", "gimp:noise-spread", "gimp:mean-curvature-blur"] {
        let add = |doc, layer| e.execute(Command::AddEffect { doc, layer, filter: ProcedureCall::new(name), at: None }).expect(name);
        let (partial, a) = big(&e);
        add(partial, a);
        paint(&e, partial, a);
        let (full, b) = big(&e);
        paint(&e, full, b);
        add(full, b);
        assert!(e.flatten(partial).unwrap().data == e.flatten(full).unwrap().data, "{name}");
    }
}

/// 串接(鄰域、逐像素、鄰域)與群組上的濾鏡:先套濾鏡再畫(走局部重算)和先畫再套濾鏡(整層)要相同。
#[test]
fn chained_and_group_effects_recompute_partially_with_the_same_result() {
    let e = MemEngine::new();
    for group in [false, true] {
        let build = |filtered_first: bool| {
            let grey = Rgba { r: 0.2, g: 0.4, b: 0.6, a: 1.0 };
            let doc = e
                .execute(Command::NewDocument { size: Size { w: 1500, h: 1500 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(grey), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
                .unwrap()
                .created_docs[0];
            let background = e.document(doc).unwrap().layers[0].id;
            let (target, painted) = if group {
                let add = |kind, at| e.execute(Command::AddLayer { doc, name: "L".into(), kind, at }).unwrap().created_layers[0];
                let g = add(LayerKind::Group, LayerPosition::Top);
                let child = add(LayerKind::Raster, LayerPosition::IntoGroup(g));
                e.execute(Command::Fill { doc, layer: child, color: grey }).unwrap();
                (g, child)
            } else {
                (background, background)
            };
            let filters = || {
                for name in ["gimp:antialias", "gimp:invert", "gimp:pixelize"] {
                    e.execute(Command::AddEffect { doc, layer: target, filter: ProcedureCall::new(name), at: None }).expect(name);
                }
            };
            if filtered_first {
                filters();
                paint(&e, doc, painted);
            } else {
                paint(&e, doc, painted);
                filters();
            }
            e.flatten(doc).unwrap().data
        };
        assert!(build(true) == build(false), "group {group}");
    }
}
