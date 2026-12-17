//! Selection behaviour seen through the engine's public API: shapes, set algebra, masked writes (fill, brush, filters),
//! Undo/Redo, events and transactions.

use std::time::Duration;

use gimp_engine::command::{
    BrushSettings, LayerPatch, LayerPosition, SelectionOp, SelectionShape, StrokeSample, WandOptions,
};
use gimp_engine::{
    BlendSpace, ColorSpace, Command, DocId, Engine, EngineEvent, LayerId, LayerKind, PixelFormat, Point, ProcedureCall,
    Rect, Rgba, Size, SubscribeOptions,
};
use gimp_engine_mem::MemEngine;

const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
const BLUE: Rgba = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };

fn new_doc(e: &MemEngine, w: u32, h: u32, bg: Option<Rgba>) -> (DocId, LayerId) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w, h },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: bg,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    (doc, layer)
}

fn select(e: &MemEngine, doc: DocId, op: SelectionOp, shape: SelectionShape) {
    e.execute(Command::Select { doc, op, shape }).unwrap();
}

fn px(e: &MemEngine, doc: DocId, x: u32, y: u32) -> [u8; 4] {
    let f = e.flatten(doc).unwrap();
    let i = ((y * f.size.w + x) * 4) as usize;
    [f.data[i], f.data[i + 1], f.data[i + 2], f.data[i + 3]]
}

fn brush(erase: bool) -> BrushSettings {
    BrushSettings { brush: "round".into(), size: 30.0, hardness: 1.0, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color: BLUE, erase }
}

fn sample(x: f32, y: f32) -> StrokeSample {
    StrokeSample { pos: (x, y), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 }
}

const R_RED: [u8; 4] = [255, 0, 0, 255];
const R_BLUE: [u8; 4] = [0, 0, 255, 255];

#[test]
fn fill_only_touches_the_selected_rectangle() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 200, 200, Some(RED));
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(50, 50, 100, 100)));
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    assert_eq!(px(&e, doc, 50, 50), R_BLUE);
    assert_eq!(px(&e, doc, 149, 149), R_BLUE);
    assert_eq!(px(&e, doc, 49, 50), R_RED);
    assert_eq!(px(&e, doc, 150, 149), R_RED);
    assert_eq!(px(&e, doc, 10, 10), R_RED);
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(50, 50, 100, 100)));
}

#[test]
fn fill_at_an_antialiased_edge_blends_proportionally() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 300, 300, Some(RED));
    select(&e, doc, SelectionOp::Replace, SelectionShape::Ellipse { rect: Rect::new(50, 50, 200, 200), antialias: true });
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    assert_eq!(px(&e, doc, 150, 150), R_BLUE, "centre is fully selected");
    assert_eq!(px(&e, doc, 52, 52), R_RED, "outside the circle (inside the bounding box)");
    // 圓的邊緣有很多紅藍混合的像素。(只合成一次,逐像素呼叫 `px` 會是平方級。)
    let flat = e.flatten(doc).unwrap();
    let blended = flat.data.chunks_exact(4).filter(|p| p[0] > 20 && p[0] < 235 && p[2] > 20 && p[2] < 235).count();
    assert!(blended > 100, "an antialiased circle edge has many blended pixels, got {blended}");
}

#[test]
fn brush_strokes_are_clipped_by_the_selection() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 200, 100, Some(RED));
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(100, 0, 100, 100)));
    let mut tx = e.transaction(doc, "stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush: brush(false) }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![sample(20.0, 50.0), sample(180.0, 50.0)] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    assert_eq!(px(&e, doc, 150, 50), R_BLUE, "painted inside the selection");
    assert_eq!(px(&e, doc, 60, 50), R_RED, "same stroke, but outside the selection: untouched");
    assert_eq!(px(&e, doc, 99, 50), R_RED);
    assert_eq!(px(&e, doc, 100, 50), R_BLUE);
}

#[test]
fn a_filter_only_changes_pixels_inside_the_selection() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 200, 200, Some(RED));
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(0, 0, 100, 200)));
    e.execute(Command::ApplyFilter { doc, layer, filter: ProcedureCall::new("gimp:invert"), region: None }).unwrap();
    assert_eq!(px(&e, doc, 50, 100), [0, 255, 255, 255], "inverted red is cyan");
    assert_eq!(px(&e, doc, 150, 100), R_RED);
    assert_eq!(px(&e, doc, 99, 0), [0, 255, 255, 255]);
    assert_eq!(px(&e, doc, 100, 0), R_RED);
}

#[test]
fn a_blur_does_not_leak_outside_the_selection() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 300, 100, Some(RED));
    // 右半邊先塗藍,左半邊紅;只選左半邊再模糊,交界不能被模糊拉成漸層。
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(150, 0, 150, 100)));
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(0, 0, 150, 100)));
    let mut call = ProcedureCall::new("gimp:gaussian-blur");
    call.args.push(("radius".into(), gimp_engine::Value::Float(10.0)));
    e.execute(Command::ApplyFilter { doc, layer, filter: call, region: None }).unwrap();
    for x in 150..300 {
        assert_eq!(px(&e, doc, x, 50), R_BLUE, "blue half must be untouched at x = {x}");
    }
    // 選取內靠交界的像素確實被模糊影響(混入藍色)。
    assert!(px(&e, doc, 148, 50)[2] > 5, "the blur still works inside the selection");
}

#[test]
fn add_subtract_intersect_and_invert_through_the_engine() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 200, 200, Some(RED));
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(0, 0, 100, 100)));
    select(&e, doc, SelectionOp::Add, SelectionShape::Rect(Rect::new(100, 100, 100, 100)));
    select(&e, doc, SelectionOp::Subtract, SelectionShape::Rect(Rect::new(50, 50, 100, 100)));
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    // 剩下:左上方塊去掉 (50..100)² 與右下方塊去掉 (100..150)²。
    let inside = [(10, 10), (60, 10), (10, 60), (160, 160), (190, 120), (120, 190)];
    let outside = [(60, 60), (120, 120), (150, 20), (20, 150)];
    for (x, y) in inside {
        assert_eq!(px(&e, doc, x, y), R_BLUE, "({x},{y}) should be selected");
    }
    for (x, y) in outside {
        assert_eq!(px(&e, doc, x, y), R_RED, "({x},{y}) should not be selected");
    }
    // 反選後再填紅:剛才沒選到的地方變紅,藍色區域不變。
    select(&e, doc, SelectionOp::Replace, SelectionShape::Invert);
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    for (x, y) in inside {
        assert_eq!(px(&e, doc, x, y), R_BLUE);
    }
    // 交集:選取 ∩ 一個只涵蓋右半的矩形。
    select(&e, doc, SelectionOp::Replace, SelectionShape::All);
    select(&e, doc, SelectionOp::Intersect, SelectionShape::Rect(Rect::new(100, 0, 100, 200)));
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(100, 0, 100, 200)));
}

#[test]
fn select_none_removes_the_restriction_and_all_keeps_it_unrestricted() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 100, 100, Some(RED));
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(0, 0, 10, 10)));
    select(&e, doc, SelectionOp::Replace, SelectionShape::None);
    assert_eq!(e.document(doc).unwrap().selection_bounds, None);
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    assert_eq!(px(&e, doc, 90, 90), R_BLUE);
    select(&e, doc, SelectionOp::Replace, SelectionShape::All);
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    assert_eq!(px(&e, doc, 90, 90), R_RED);
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(0, 0, 100, 100)));
}

#[test]
fn undo_and_redo_restore_the_selection_and_report_it() {
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 200, 200, Some(RED));
    let rx = e.subscribe(SubscribeOptions::default());
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(20, 20, 60, 60)));
    select(&e, doc, SelectionOp::Add, SelectionShape::Rect(Rect::new(100, 100, 50, 50)));
    let both = e.document(doc).unwrap().selection_bounds;
    assert_eq!(both, Some(Rect::new(20, 20, 130, 130)));
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(20, 20, 60, 60)));
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().selection_bounds, None);
    e.redo(doc).unwrap();
    e.redo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().selection_bounds, both);
    let labels: Vec<String> = e.undo_state(doc).unwrap().steps.iter().map(|s| s.label.clone()).collect();
    assert_eq!(labels, ["Rectangle Select", "Rectangle Select"]);
    // 兩次選取 + 兩次 undo + 兩次 redo = 六個 SelectionChanged(同類事件可能被合併,所以至少要有)。
    let mut seen = 0;
    while let Ok(ev) = rx.recv_timeout(Duration::from_millis(50)) {
        if matches!(ev, EngineEvent::SelectionChanged { doc: d, .. } if d == doc) {
            seen += 1;
        }
    }
    assert!(seen >= 1, "SelectionChanged must be delivered");
}

#[test]
fn selecting_nothing_again_creates_no_history_step() {
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 50, 50, Some(RED));
    let before = e.undo_state(doc).unwrap().steps.len();
    select(&e, doc, SelectionOp::Replace, SelectionShape::None);
    select(&e, doc, SelectionOp::Subtract, SelectionShape::Rect(Rect::new(0, 0, 10, 10)));
    assert_eq!(e.undo_state(doc).unwrap().steps.len(), before, "no selection → no change → no undo step");
}

#[test]
fn dropping_a_transaction_discards_its_selection_change() {
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 100, 100, Some(RED));
    {
        let mut tx = e.transaction(doc, "select").unwrap();
        tx.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(5, 5, 20, 20)) })
            .unwrap();
        // 不提交就丟棄。
    }
    assert_eq!(e.document(doc).unwrap().selection_bounds, None);
}

#[test]
fn the_wand_selects_a_region_in_document_coordinates_even_when_the_layer_is_offset() {
    let e = MemEngine::new();
    let (doc, base) = new_doc(&e, 300, 300, Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
    // 新圖層位移 (40, 30),整層塗紅,再在中間挖一塊藍。
    let top = e
        .execute(Command::AddLayer { doc, name: "top".into(), kind: LayerKind::Raster, at: LayerPosition::Top })
        .unwrap()
        .created_layers[0];
    e.execute(Command::SetLayer {
        doc,
        layer: top,
        patch: LayerPatch { offset: Some(Point { x: 40, y: 30 }), ..Default::default() },
    })
    .unwrap();
    e.execute(Command::Fill { doc, layer: top, color: RED }).unwrap();
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(100, 100, 50, 50)));
    e.execute(Command::Fill { doc, layer: top, color: BLUE }).unwrap();
    select(&e, doc, SelectionOp::Replace, SelectionShape::None);

    // 點在藍色方塊內 → 選到整個藍色方塊,不多不少。
    select(
        &e,
        doc,
        SelectionOp::Replace,
        SelectionShape::Wand { layer: top, at: Point { x: 120, y: 120 }, options: WandOptions { threshold: 8.0, antialias: false, ..Default::default() } },
    );
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(100, 100, 50, 50)));
    // 用魔術棒的結果填色:只有藍色方塊變綠。
    let green = Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 };
    e.execute(Command::Fill { doc, layer: top, color: green }).unwrap();
    assert_eq!(px(&e, doc, 120, 120), [0, 255, 0, 255]);
    assert_eq!(px(&e, doc, 99, 120), R_RED);
    assert_eq!(px(&e, doc, 150, 120), R_RED);
    let _ = base;
}

#[test]
fn a_large_rectangle_selection_stays_sparse() {
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 8000, 6000, None);
    let t = std::time::Instant::now();
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(100, 100, 7000, 5000)));
    select(&e, doc, SelectionOp::Subtract, SelectionShape::Ellipse { rect: Rect::new(2000, 1500, 3000, 2500), antialias: true });
    let ms = t.elapsed().as_millis();
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(100, 100, 7000, 5000)));
    assert!(ms < 2000, "two selections on an 8000×6000 document took {ms} ms");
}

#[test]
fn the_outline_query_follows_the_selection_through_undo_and_redo() {
    use gimp_engine::Engine;
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 100, 100, Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
    let none = e.selection_outline(doc).unwrap();
    assert!(none.loops.is_empty());

    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(10, 10, 30, 20)));
    let one = e.selection_outline(doc).unwrap();
    assert_eq!(one.loops.len(), 1);
    assert_eq!(one.loops[0].len(), 4);
    assert_eq!(one.revision, e.document(doc).unwrap().revision, "outline carries the revision it was taken at");

    e.undo(doc).unwrap();
    let undone = e.selection_outline(doc).unwrap();
    assert!(undone.loops.is_empty());
    assert!(undone.revision > one.revision);
    e.redo(doc).unwrap();
    assert_eq!(e.selection_outline(doc).unwrap().loops, one.loops);
}
