//! 逐像素效果只重算變動的分塊,結果與整層重算逐位元相同。

use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, PixelFormat, ProcedureCall, Rect, Resolution, Rgba, Size, Unit, Value};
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
