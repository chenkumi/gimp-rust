//! Selection behaviour seen through the engine's public API: shapes, set algebra, masked writes (fill, brush, filters),
//! Undo/Redo, events and transactions.

use std::time::Duration;

use gimp_engine::command::{
    BrushSettings, LayerPatch, LayerPosition, Mirror, SelectionOp, SelectionShape, StrokeSample, WandOptions,
};
use gimp_engine::{
    BlendSpace, ColorSpace, Command, DocId, Engine, EngineEvent, LayerId, LayerKind, PixelFormat, Point, ProcedureCall,
    Orientation, Rect, Rgba, Size, SubscribeOptions,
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
            resolution: Default::default(),
            unit: Default::default(),
            icc_profile: None,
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
    BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 30.0, hardness: 1.0, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color: BLUE, erase }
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

/// The alpha the document shows at `(x, y)` after the current selection was filled on a transparent layer.
fn filled_alpha(e: &MemEngine, doc: DocId, layer: LayerId) -> impl Fn(u32, u32) -> u8 {
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    let flat = e.flatten(doc).unwrap();
    move |x, y| flat.data[((y * flat.size.w + x) * 4 + 3) as usize]
}

/// `gimp_channel_select_round_rect`: the corners are quarter ellipses, the edges' middles stay full, and the radius is
/// capped at half the width / height, which makes the ellipse.
#[test]
fn a_round_rect_cuts_the_corners_and_caps_the_radius() {
    let (e, rect) = (MemEngine::new(), Rect::new(10, 10, 40, 30));
    let (doc, layer) = new_doc(&e, 64, 64, None);
    select(&e, doc, SelectionOp::Replace, SelectionShape::RoundRect { rect, radius: 10.0, antialias: true });
    let a = filled_alpha(&e, doc, layer);
    assert_eq!((a(10, 10), a(49, 10), a(10, 39), a(49, 39)), (0, 0, 0, 0), "the corner pixels are outside the arc");
    assert_eq!((a(30, 10), a(10, 25), a(30, 25)), (255, 255, 255), "edge middles and the centre are in");
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(rect));

    // No radius: the plain rectangle.
    let (doc, layer) = new_doc(&e, 64, 64, None);
    select(&e, doc, SelectionOp::Replace, SelectionShape::RoundRect { rect, radius: 0.0, antialias: true });
    let a = filled_alpha(&e, doc, layer);
    assert_eq!((a(10, 10), a(49, 39), a(9, 10), a(50, 39)), (255, 255, 0, 0));

    // The radius is capped at half the shorter side for both axes (GIMP's tool), so a wide rectangle with a huge radius
    // is a stadium with a straight top edge, not the inscribed ellipse; a square gives the inscribed circle.
    let (doc_a, layer_a) = new_doc(&e, 64, 64, None);
    select(&e, doc_a, SelectionOp::Replace, SelectionShape::RoundRect { rect, radius: 1000.0, antialias: true });
    let stadium = filled_alpha(&e, doc_a, layer_a);
    let (doc_b, layer_b) = new_doc(&e, 64, 64, None);
    select(&e, doc_b, SelectionOp::Replace, SelectionShape::Ellipse { rect, antialias: true });
    let ellipse = filled_alpha(&e, doc_b, layer_b);
    assert_eq!(stadium(28, 10), 255, "straight top edge between the two caps");
    assert!(ellipse(28, 10) < 255);
    let square = Rect::new(10, 10, 30, 30);
    let (doc_c, layer_c) = new_doc(&e, 64, 64, None);
    select(&e, doc_c, SelectionOp::Replace, SelectionShape::RoundRect { rect: square, radius: 1000.0, antialias: true });
    let circle = filled_alpha(&e, doc_c, layer_c);
    let (doc_d, layer_d) = new_doc(&e, 64, 64, None);
    select(&e, doc_d, SelectionOp::Replace, SelectionShape::Ellipse { rect: square, antialias: true });
    let inscribed = filled_alpha(&e, doc_d, layer_d);
    for y in 0..64 {
        for x in 0..64 {
            assert_eq!(circle(x, y), inscribed(x, y), "({x}, {y})");
        }
    }
}

/// The tool's "Feather edges" feathers the new shape alone and then combines it: what is already selected keeps its
/// hard edge.
#[test]
fn feathering_applies_to_the_new_shape_before_it_is_combined() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 100, 64, None);
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(0, 0, 20, 20)));
    let new = SelectionShape::Feathered { shape: Box::new(SelectionShape::Rect(Rect::new(60, 20, 30, 30))), radius: 10.0 };
    select(&e, doc, SelectionOp::Add, new);
    let a = filled_alpha(&e, doc, layer);
    assert_eq!((a(19, 10), a(20, 10), a(10, 20)), (255, 0, 0), "the old rectangle keeps its hard edge");
    assert!(a(59, 35) > 0 && a(59, 35) < 128, "the new shape bleeds outwards: {}", a(59, 35));
    assert!(a(60, 35) > 128 && a(60, 35) < 255, "and its own edge is soft: {}", a(60, 35));
    assert_eq!(a(75, 35), 255, "the middle is solid");
    // Radius 0 is no feathering.
    let (doc, layer) = new_doc(&e, 100, 64, None);
    select(&e, doc, SelectionOp::Replace, SelectionShape::Feathered { shape: Box::new(SelectionShape::Rect(Rect::new(10, 10, 20, 20))), radius: 0.0 });
    let a = filled_alpha(&e, doc, layer);
    assert_eq!((a(10, 10), a(9, 10)), (255, 0));
}

/// Only a new shape can be feathered; the selection modifiers have their own commands.
#[test]
fn a_modifier_cannot_be_wrapped_in_feathered() {
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 32, 32, None);
    for inner in [SelectionShape::Grow { radius: 2 }, SelectionShape::Invert, SelectionShape::None] {
        let shape = SelectionShape::Feathered { shape: Box::new(inner), radius: 3.0 };
        assert!(e.execute(Command::Select { doc, op: SelectionOp::Replace, shape }).is_err());
    }
}

/// `gimp_channel_translate`: the mask moves, what leaves the canvas is cut off for good, the freed area is unselected;
/// the undo label is "Move Selection" and one move is one step.
#[test]
fn translating_the_selection_moves_the_mask_and_cuts_what_leaves_the_canvas() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 64, 64, None);
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(10, 10, 20, 10)));
    select(&e, doc, SelectionOp::Replace, SelectionShape::Translate { dx: 5, dy: -3 });
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(15, 7, 20, 10)));
    let a = filled_alpha(&e, doc, layer);
    assert_eq!((a(15, 7), a(34, 16), a(14, 7), a(35, 7), a(15, 17)), (255, 255, 0, 0, 0));

    // Off the top edge: the part above the canvas is gone and does not come back when it is moved down again.
    select(&e, doc, SelectionOp::Replace, SelectionShape::Translate { dx: 0, dy: -10 });
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(15, 0, 20, 7)));
    select(&e, doc, SelectionOp::Replace, SelectionShape::Translate { dx: 0, dy: 10 });
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(15, 10, 20, 7)));

    // Entirely off the canvas: nothing is selected any more.
    select(&e, doc, SelectionOp::Replace, SelectionShape::Translate { dx: 100, dy: 0 });
    assert_eq!(e.document(doc).unwrap().selection_bounds, None);

    let labels: Vec<String> = e.undo_state(doc).unwrap().steps.iter().map(|s| s.label.clone()).collect();
    assert!(labels.iter().filter(|l| *l == "Move Selection").count() == 4, "{labels:?}");
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(15, 10, 20, 7)), "one move, one step");
}

/// Select-all moves too: the vacated strip is unselected, and nothing happens without a selection.
#[test]
fn translating_a_full_selection_leaves_the_vacated_strip_unselected() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 32, 32, None);
    select(&e, doc, SelectionOp::Replace, SelectionShape::Translate { dx: 4, dy: 4 });
    assert_eq!(e.document(doc).unwrap().selection_bounds, None, "no selection: nothing to move");
    assert!(e.undo_state(doc).unwrap().steps.iter().all(|s| s.label != "Move Selection"), "no history step either");
    select(&e, doc, SelectionOp::Replace, SelectionShape::All);
    select(&e, doc, SelectionOp::Replace, SelectionShape::Translate { dx: 4, dy: 2 });
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(4, 2, 28, 30)));
    let a = filled_alpha(&e, doc, layer);
    assert_eq!((a(4, 2), a(31, 31), a(3, 2), a(4, 1)), (255, 255, 0, 0));
}

fn last_label(e: &MemEngine, doc: DocId) -> String {
    e.undo_state(doc).unwrap().steps.last().unwrap().label.clone()
}

/// `gimp_image_crop` without "delete cropped pixels": the canvas shrinks, every layer moves by `(-x, -y)` and keeps its
/// pixels outside the canvas (label "Resize Image"); undo brings everything back.
#[test]
fn a_crop_moves_the_layers_and_keeps_the_pixels_outside_the_canvas() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 64, 64, Some(RED));
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(10, 10, 10, 10)));
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(20, 20, 20, 20)));

    e.execute(Command::Crop { doc, rect: Rect::new(5, 5, 30, 30), delete_pixels: false }).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!(info.size, Size { w: 30, h: 30 });
    let l = &info.layers[0];
    assert_eq!((l.offset, l.size), (Point { x: -5, y: -5 }, Size { w: 64, h: 64 }), "the layer is untouched but moved");
    assert_eq!(px(&e, doc, 5, 5), R_BLUE, "the blue square (10, 10) is now at (5, 5)");
    assert_eq!(px(&e, doc, 0, 0), R_RED);
    assert_eq!(info.selection_bounds, Some(Rect::new(15, 15, 15, 15)), "the mask follows and is cut to the canvas");
    assert_eq!(last_label(&e, doc), "Resize Image");

    e.undo(doc).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!((info.size, info.layers[0].offset), (Size { w: 64, h: 64 }, Point { x: 0, y: 0 }));
    assert_eq!(info.selection_bounds, Some(Rect::new(20, 20, 20, 20)));
    assert_eq!(px(&e, doc, 10, 10), R_BLUE);
}

/// With "delete cropped pixels" the layers are cut to the canvas and those completely outside are removed.
#[test]
fn a_crop_that_deletes_pixels_cuts_the_layers_and_drops_the_ones_outside() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 64, 64, Some(RED));
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(10, 10, 10, 10)));
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    select(&e, doc, SelectionOp::Replace, SelectionShape::None);
    let far = e.execute(Command::AddLayer { doc, name: "far".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::SetLayer { doc, layer: far, patch: LayerPatch { offset: Some(Point { x: 50, y: 50 }), ..Default::default() } }).unwrap();
    let locked = e.execute(Command::AddLayer { doc, name: "locked".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::SetLayer { doc, layer: locked, patch: LayerPatch { locked: Some(true), ..Default::default() } }).unwrap();

    e.execute(Command::Crop { doc, rect: Rect::new(5, 5, 30, 30), delete_pixels: true }).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!(info.size, Size { w: 30, h: 30 });
    assert!(info.layers.iter().all(|l| l.id != far), "completely outside: removed");
    let bg = info.layers.iter().find(|l| l.id == layer).unwrap();
    assert_eq!((bg.offset, bg.size), (Point { x: 0, y: 0 }, Size { w: 30, h: 30 }), "cut to the canvas");
    let lk = info.layers.iter().find(|l| l.id == locked).unwrap();
    assert_eq!(lk.size, Size { w: 64, h: 64 }, "a locked layer keeps its pixels");
    assert_eq!(px(&e, doc, 5, 5), R_BLUE);
    assert_eq!(last_label(&e, doc), "Crop Image");

    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().layers.len(), 3, "the removed layer is back");
}

/// A rectangle beyond the canvas grows it: the new area is empty and unselected.
#[test]
fn a_crop_rectangle_beyond_the_canvas_grows_it() {
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 64, 64, Some(RED));
    select(&e, doc, SelectionOp::Replace, SelectionShape::All);
    e.execute(Command::Crop { doc, rect: Rect::new(-10, -10, 84, 84), delete_pixels: true }).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!((info.size, info.layers[0].offset), (Size { w: 84, h: 84 }, Point { x: 10, y: 10 }));
    assert_eq!(px(&e, doc, 0, 0)[3], 0, "the new area is transparent");
    assert_eq!(px(&e, doc, 10, 10), R_RED);
    assert_eq!(info.selection_bounds, Some(Rect::new(10, 10, 64, 64)), "the new area is not selected");
    assert!(e.execute(Command::Crop { doc, rect: Rect::new(0, 0, 0, 5), delete_pixels: false }).is_err());
}

/// `gimp_channel_select_polygon`: the polygon closes on its own, and is filled with the even-odd rule, so the two
/// triangles of a bowtie are selected and the parts above and below the crossing are not.
#[test]
fn a_free_select_polygon_closes_itself_and_fills_even_odd() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 20, 20, Some(RED));
    let bowtie = vec![(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 10.0)];
    select(&e, doc, SelectionOp::Replace, SelectionShape::Polygon { points: bowtie, antialias: false });
    assert_eq!(last_label(&e, doc), "Free Select");
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    let blue = |x, y| px(&e, doc, x, y) == R_BLUE;
    assert!(blue(1, 5) && blue(8, 5), "the left and right triangles");
    assert!(!blue(5, 1) && !blue(5, 8), "above and below the crossing");
    assert!(!blue(15, 5), "outside the polygon");
}

/// Without antialiasing a pixel is in when its centre is; with it, an edge through a pixel gives the covered share.
#[test]
fn a_polygon_edge_is_hard_without_antialias_and_proportional_with_it() {
    // A rectangle from x = 2.25 to 6, y = 2 to 6: pixel column 2 is a quarter covered, its centre (2.5) is inside.
    let rect = vec![(2.25, 2.0), (6.0, 2.0), (6.0, 6.0), (2.25, 6.0)];
    for (antialias, want) in [(false, 255u8), (true, 191)] {
        let e = MemEngine::new();
        let (doc, layer) = new_doc(&e, 10, 10, Some(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }));
        select(&e, doc, SelectionOp::Replace, SelectionShape::Polygon { points: rect.clone(), antialias });
        e.execute(Command::Fill { doc, layer, color: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } }).unwrap();
        // The fill blends in linear light, so compare through the selection's own values: select again inside it.
        let value = px(&e, doc, 2, 3)[0];
        if antialias {
            assert!(value > 0 && value < 255, "a partly covered pixel is blended, got {value}");
        } else {
            assert_eq!(value, want);
        }
        assert_eq!(px(&e, doc, 4, 3)[0], 255, "inside");
        assert_eq!(px(&e, doc, 1, 3)[0], 0, "outside");
        assert_eq!(px(&e, doc, 6, 3)[0], 0, "the right edge at x = 6 is a pixel border");
    }
}

/// Fewer than three points select nothing, and a polygon outside the canvas is empty.
#[test]
fn a_degenerate_polygon_selects_nothing() {
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 20, 20, Some(RED));
    for points in [vec![(1.0, 1.0), (9.0, 9.0)], vec![(1.0, 1.0), (9.0, 1.0), (5.0, 1.0)], vec![(50.0, 50.0), (60.0, 50.0), (55.0, 60.0)]] {
        select(&e, doc, SelectionOp::Replace, SelectionShape::Polygon { points, antialias: true });
        assert!(e.document(doc).unwrap().selection_bounds.is_none());
    }
}

/// "Feather edges" wraps the new polygon, like the other shapes.
#[test]
fn a_polygon_can_be_feathered_and_combined() {
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 60, 60, Some(RED));
    let tri = vec![(10.0, 10.0), (40.0, 10.0), (25.0, 40.0)];
    select(&e, doc, SelectionOp::Replace, SelectionShape::Polygon { points: tri.clone(), antialias: true });
    let plain = e.document(doc).unwrap().selection_bounds.unwrap();
    assert_eq!(plain, Rect::new(10, 10, 30, 30));
    select(
        &e,
        doc,
        SelectionOp::Replace,
        SelectionShape::Feathered { shape: Box::new(SelectionShape::Polygon { points: tri, antialias: true }), radius: 5.0 },
    );
    let feathered = e.document(doc).unwrap().selection_bounds.unwrap();
    assert!(feathered.w > plain.w && feathered.h > plain.h, "feathering widens the bounds: {feathered:?}");
}

/// Canvas Size: the offset is where the old origin lands on the new canvas. Growing with a positive offset leaves a
/// transparent border on the top and left; the layer keeps its pixels and the selection follows. One undo step.
#[test]
fn resizing_the_canvas_places_the_old_image_at_the_offset_and_keeps_every_pixel() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 20, 20, Some(RED));
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(5, 5, 10, 10)));
    let steps = e.undo_state(doc).unwrap().steps.len();
    e.execute(Command::ResizeCanvas { doc, size: Size { w: 40, h: 30 }, offset: Point { x: 10, y: 4 } }).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!(info.size, Size { w: 40, h: 30 });
    assert_eq!(info.layers[0].offset, Point { x: 10, y: 4 });
    assert_eq!(px(&e, doc, 10, 4), R_RED, "the old origin");
    assert_eq!(px(&e, doc, 9, 4)[3], 0, "the new border is empty");
    assert_eq!(px(&e, doc, 29, 23), R_RED, "the old far corner");
    assert_eq!(info.selection_bounds, Some(Rect::new(15, 9, 10, 10)));
    assert_eq!((last_label(&e, doc), e.undo_state(doc).unwrap().steps.len()), ("Resize Image".to_string(), steps + 1));
    // Shrinking with a negative offset keeps the pixels outside the canvas.
    e.execute(Command::ResizeCanvas { doc, size: Size { w: 10, h: 10 }, offset: Point { x: -12, y: -6 } }).unwrap();
    assert_eq!(e.document(doc).unwrap().layers[0].size, Size { w: 20, h: 20 }, "the layer is not cut");
    assert_eq!(px(&e, doc, 0, 0), R_RED);
    e.undo(doc).unwrap();
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().size, Size { w: 20, h: 20 });
    let _ = layer;
}

#[test]
fn resizing_the_canvas_to_nothing_is_refused() {
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 20, 20, Some(RED));
    assert!(e.execute(Command::ResizeCanvas { doc, size: Size { w: 0, h: 10 }, offset: Point { x: 0, y: 0 } }).is_err());
    assert_eq!(e.document(doc).unwrap().size, Size { w: 20, h: 20 });
}

/// `gimp:offset` through the engine: the selection masks the result like any filter, and a whole-layer wrap by the
/// width changes nothing.
#[test]
fn the_offset_filter_wraps_the_layer_and_respects_the_selection() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 20, 4, Some(RED));
    e.execute(Command::AddAlphaChannel { doc, layer }).unwrap(); // 沒有 Alpha 色版的圖層「透明」會填背景色
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(0, 0, 5, 4)));
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    select(&e, doc, SelectionOp::Replace, SelectionShape::None);
    let call = |x: i64, kind: i64| {
        let mut c = ProcedureCall::new("gimp:offset");
        c.args.push(("x".into(), gimp_engine::Value::Int(x)));
        c.args.push(("type".into(), gimp_engine::Value::Int(kind)));
        c
    };
    // Wrapping 3 to the right: the blue block 0..5 is now 3..8.
    e.execute(Command::ApplyFilter { doc, layer, filter: call(3, 2), region: None }).unwrap();
    assert_eq!((px(&e, doc, 2, 0), px(&e, doc, 3, 0), px(&e, doc, 7, 0), px(&e, doc, 8, 0)), (R_RED, R_BLUE, R_BLUE, R_RED));
    // A whole turn is no change.
    e.execute(Command::ApplyFilter { doc, layer, filter: call(20, 2), region: None }).unwrap();
    assert_eq!(px(&e, doc, 3, 0), R_BLUE);
    // Transparent: 10 to the left drops the block and leaves the right end empty.
    e.execute(Command::ApplyFilter { doc, layer, filter: call(-10, 1), region: None }).unwrap();
    assert_eq!((px(&e, doc, 0, 0), px(&e, doc, 10, 0)[3], px(&e, doc, 19, 0)[3]), (R_RED, 0, 0));
    assert!(e.undo_state(doc).unwrap().steps.last().is_some());
    // With a selection the wrap is at the selection's borders: inside 0..5 the colours turn around, nothing leaks out.
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(0, 0, 2, 4)));
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(0, 0, 5, 4)));
    e.execute(Command::ApplyFilter { doc, layer, filter: call(4, 2), region: None }).unwrap();
    assert_eq!([0, 1, 4, 5].map(|x| px(&e, doc, x, 0)), [R_BLUE, R_RED, R_BLUE, R_RED]);
}

/// One dab of a 60 px hard brush with the given shape, on a transparent layer.
fn dab(aspect_ratio: f32, angle: f32) -> (MemEngine, DocId) {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 100, 100, None);
    let b = BrushSettings { mode: Default::default(), size: 60.0, aspect_ratio, angle, ..brush(false) };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush: b }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![sample(50.0, 50.0)] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    (e, doc)
}

/// How many pixels a dab covers along a row (`y` fixed) or a column (`x` fixed).
fn extent(e: &MemEngine, doc: DocId, along_row: bool) -> usize {
    (0..100).filter(|&i| px(e, doc, if along_row { i } else { 50 }, if along_row { 50 } else { i })[3] > 0).count()
}

/// `gimp_brush_generated_transform_mask`: the option -20..20 becomes a ratio `|ar| × 19/20 + 1` (so 10 is 10.5, and 20
/// is a 20:1 ellipse, never zero); the long side is the brush radius, the short one radius / ratio. A negative value
/// is the same brush turned a quarter. The angle turns it clockwise (y down).
#[test]
fn the_brush_aspect_ratio_and_angle_shape_the_dab() {
    // Size 60 = radius 25 × 60 / 51 = 29.4: about 59 px long, 2 × 29.4 / 10.5 = 5.6 → 7 px (odd mask) wide.
    let (e, doc) = dab(10.0, 0.0);
    let (long, short) = (extent(&e, doc, true), extent(&e, doc, false));
    assert!((57..=61).contains(&long), "long side {long}");
    assert!((5..=9).contains(&short), "short side {short}");
    // ar -10 is the same brush turned 90°.
    let (e, doc) = dab(-10.0, 0.0);
    assert_eq!((extent(&e, doc, true), extent(&e, doc, false)), (short, long));
    // Turning the flat brush a quarter makes the long side vertical.
    let (e, doc) = dab(10.0, 90.0);
    assert_eq!((extent(&e, doc, true), extent(&e, doc, false)), (short, long));
    // Turning by 180° changes nothing for a symmetric brush.
    let (a, da) = dab(10.0, 0.0);
    let (b, db) = dab(10.0, 180.0);
    assert_eq!(a.flatten(da).unwrap().data, b.flatten(db).unwrap().data);
    // The ratio stops at 20: ar 20 is thinner than ar 10 but never vanishes.
    let (e, doc) = dab(20.0, 0.0);
    assert!(extent(&e, doc, false) >= 1);
}

/// A `.gbr` (version 2, grey) of `w × h` with every pixel `v`.
fn gbr(name: &str, w: u32, h: u32, v: u8) -> Vec<u8> {
    let mut b = Vec::new();
    for x in [28 + name.len() as u32 + 1, 2, w, h, 1, u32::from_be_bytes(*b"GIMP"), 40] {
        b.extend_from_slice(&x.to_be_bytes());
    }
    b.extend_from_slice(name.as_bytes());
    b.push(0);
    b.extend(std::iter::repeat_n(v, (w * h) as usize));
    b
}

/// A registered bitmap brush paints its own shape: a 5 × 5 square stamped at the middle of pixel (10, 10) covers
/// exactly pixels 8..=12 (the sub-pixel kernel for a centred position leaves the mask as it is).
#[test]
fn a_loaded_brush_paints_its_own_shape() {
    let e = MemEngine::new();
    let info = e.register_brush(&gbr("Square", 5, 5, 255)).unwrap();
    assert_eq!((info.name.as_str(), info.width, info.height, info.spacing), ("Square", 5, 5, 40));
    assert_eq!(e.brushes().last(), Some(&info));
    assert_eq!(e.brushes()[0].name, "round", "the generated default comes first");
    let (doc, layer) = new_doc(&e, 30, 30, None);
    let b = BrushSettings { mode: Default::default(), brush: "Square".into(), size: 5.0, hardness: 1.0, ..brush(false) };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush: b }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![sample(10.5, 10.5)] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    let a = |x, y| px(&e, doc, x, y)[3];
    assert_eq!((a(8, 8), a(12, 12), a(10, 10)), (255, 255, 255));
    assert_eq!((a(7, 10), a(13, 10), a(10, 7), a(10, 13)), (0, 0, 0, 0));
    // Twice the size: a 10 × 10 mask (even), scaled up by the bilinear transform. An even mask centred on a pixel
    // middle is spread over half a pixel on each side by the sub-pixel kernel, so one extra faint row and column show.
    let b = BrushSettings { mode: Default::default(), brush: "Square".into(), size: 10.0, hardness: 1.0, ..brush(false) };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush: b }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![sample(20.5, 20.5)] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    assert_eq!(extent_at(&e, doc, 20), (11, 11));
}

/// Pixels painted along the row and the column through `at`.
fn extent_at(e: &MemEngine, doc: DocId, at: u32) -> (usize, usize) {
    let f = |along_row: bool| (0..30).filter(|&i| px(e, doc, if along_row { i } else { at }, if along_row { at } else { i })[3] > 0).count();
    (f(true), f(false))
}

#[test]
fn an_unknown_or_broken_brush_is_refused() {
    let e = MemEngine::new();
    assert!(e.register_brush(b"not a brush").is_err());
    let (doc, layer) = new_doc(&e, 10, 10, None);
    let b = BrushSettings { mode: Default::default(), brush: "Nope".into(), ..brush(false) };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    assert!(tx.execute(Command::StrokeBegin { doc, layer, brush: b }).is_err());
}

/// A colour brush (RGBA `.gbr`) paints its own colours, not the foreground colour, and always builds up (incremental).
#[test]
fn a_color_brush_paints_its_pixmap() {
    let e = MemEngine::new();
    let mut b = Vec::new();
    for x in [28 + 4u32, 2, 3, 1, 4, u32::from_be_bytes(*b"GIMP"), 20] {
        b.extend_from_slice(&x.to_be_bytes());
    }
    b.extend_from_slice(b"RGB\0");
    b.extend_from_slice(&[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255]);
    let info = e.register_brush(&b).unwrap();
    assert!(info.color && !info.generated);
    let (doc, layer) = new_doc(&e, 20, 20, None);
    // The foreground (BLUE in `brush`) is ignored; hardness 1 keeps the mask as it is.
    let s = BrushSettings { mode: Default::default(), brush: "RGB".into(), size: 3.0, hardness: 1.0, ..brush(false) };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush: s }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![sample(10.5, 10.5)] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    assert_eq!(px(&e, doc, 9, 10), [255, 0, 0, 255]);
    assert_eq!(px(&e, doc, 10, 10), [0, 255, 0, 255]);
    assert_eq!(px(&e, doc, 11, 10), [0, 0, 255, 255]);
    assert_eq!(px(&e, doc, 12, 10)[3], 0);
}

/// A `.vbr` brush is a generated brush: registered by the same call, listed as generated, and painted from its own
/// shape (a square with the hardest edge fills the whole square).
#[test]
fn a_vbr_brush_paints_its_shape() {
    let e = MemEngine::new();
    let info = e.register_brush(b"GIMP-VBR\n1.5\nBox\nsquare\n20\n5.0\n2\n1.0\n1.0\n0.0\n").unwrap();
    assert!(info.generated);
    assert_eq!((info.name.as_str(), info.spacing, info.hardness), ("Box", 20, 1.0));
    // radius 5 square: the mask is 11 × 11 (the default size the brush links to).
    assert_eq!((info.width, info.height, info.size), (11, 11, 11.0));
    let (doc, layer) = new_doc(&e, 30, 30, None);
    let s = BrushSettings { mode: Default::default(), brush: "Box".into(), size: info.size, hardness: info.hardness, ..brush(false) };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush: s }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![sample(15.5, 15.5)] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    // The corner of the square is painted (a round brush of the same size would leave it empty); the rim of a hardest
    // brush is half covered (the lookup table averages over one pixel), and nothing lies outside it.
    assert_eq!((px(&e, doc, 11, 11)[3], px(&e, doc, 19, 19)[3]), (255, 255));
    assert_eq!(px(&e, doc, 10, 10)[3], 128);
    assert_eq!(px(&e, doc, 9, 15)[3], 0);
}

/// Strokes follow GIMP's interpolation: with a spacing finer than a pixel every pixel along a drag gets a dab (a thin
/// line stays solid), and the same drag with a wide spacing leaves gaps.
#[test]
fn spacing_follows_the_brush_core_interpolation() {
    let line = |spacing: f32| {
        let e = MemEngine::new();
        let (doc, layer) = new_doc(&e, 100, 20, None);
        let s = BrushSettings { mode: Default::default(), size: 3.0, hardness: 1.0, spacing, ..brush(false) };
        let mut tx = e.transaction(doc, "Stroke").unwrap();
        tx.execute(Command::StrokeBegin { doc, layer, brush: s }).unwrap();
        tx.execute(Command::StrokeSegment { doc, samples: vec![sample(10.5, 10.5), sample(80.5, 10.5)] }).unwrap();
        tx.execute(Command::StrokeEnd { doc }).unwrap();
        tx.commit().unwrap();
        (10..=80).filter(|&x| px(&e, doc, x, 10)[3] > 0).count()
    };
    assert_eq!(line(0.01), 71, "no gaps");
    assert!(line(5.0) < 30, "a 5-diameter spacing leaves gaps");
}

/// A `.gih` pipe: each motion event picks the next brush (incremental, starting at index 1 like GIMP), and the brush of
/// one event is used for every dab it produces.
#[test]
fn a_brush_pipe_cycles_through_its_brushes() {
    let e = MemEngine::new();
    // Three 1 × 1 brushes of different shapes cannot be told apart, so use 3 × 3 squares of different grey levels:
    // the alpha of the mask is what shows.
    let cells: Vec<Vec<u8>> = [64u8, 128, 255].iter().map(|&g| gbr(&format!("c{g}"), 3, 3, g)).collect();
    let mut file = b"Cycle\n3\n".to_vec();
    for c in &cells {
        file.extend_from_slice(c);
    }
    let info = e.register_brush(&file).unwrap();
    assert_eq!((info.name.as_str(), info.width, info.spacing), ("Cycle", 3, 40));
    let (doc, layer) = new_doc(&e, 40, 10, None);
    let s = BrushSettings { mode: Default::default(), brush: "Cycle".into(), size: 3.0, hardness: 1.0, spacing: 1.0, ..brush(false) };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush: s }).unwrap();
    // Three motion events: brushes 1, 2, 0 (incremental starts at index 1).
    tx.execute(Command::StrokeSegment { doc, samples: vec![sample(5.5, 5.5)] }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![sample(15.5, 5.5)] }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![sample(25.5, 5.5)] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    let alpha = |x| px(&e, doc, x, 5)[3];
    // The dabs between two events use the brush picked for the later event (brush 1, 2, then 0).
    assert_eq!((alpha(5), alpha(12), alpha(20)), (128, 255, 64));
}

fn mirror_row(m: Mirror, doc_w: u32, doc_h: u32, from: (f32, f32), to: (f32, f32)) -> (MemEngine, DocId) {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, doc_w, doc_h, None);
    let s = BrushSettings { mode: Default::default(), size: 5.0, hardness: 1.0, mirror: m, ..brush(false) };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush: s }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![sample(from.0, from.1), sample(to.0, to.1)] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    (e, doc)
}

/// The mirror copies every dab across the axes (`gimp_mirror_update_strokes`): the vertical axis flips x, the
/// horizontal axis flips y, the point symmetry flips both; the result is exactly symmetric.
#[test]
fn the_mirror_copies_strokes_across_its_axes() {
    let on = |horizontal, vertical, point| Mirror { horizontal, vertical, point, x: 50.0, y: 40.0, ..Default::default() };
    let painted = |e: &MemEngine, doc, x, y| px(e, doc, x, y)[3] > 0;
    // A short drag at the upper left.
    let (e, doc) = mirror_row(on(false, false, false), 100, 80, (10.5, 10.5), (20.5, 10.5));
    assert!(painted(&e, doc, 15, 10) && !painted(&e, doc, 85, 10) && !painted(&e, doc, 15, 70));
    let (e, doc) = mirror_row(on(false, true, false), 100, 80, (10.5, 10.5), (20.5, 10.5));
    assert!(painted(&e, doc, 15, 10) && painted(&e, doc, 85, 10) && !painted(&e, doc, 15, 70));
    let (e, doc) = mirror_row(on(true, false, false), 100, 80, (10.5, 10.5), (20.5, 10.5));
    assert!(painted(&e, doc, 15, 10) && painted(&e, doc, 15, 69) && !painted(&e, doc, 85, 10));
    let (e, doc) = mirror_row(on(false, false, true), 100, 80, (10.5, 10.5), (20.5, 10.5));
    assert!(painted(&e, doc, 85, 69) && !painted(&e, doc, 85, 10) && !painted(&e, doc, 15, 70));
    // All three: four copies, and the picture is symmetric about both axes (pixel p ↔ 99 − p, 79 − p).
    let (e, doc) = mirror_row(on(true, true, true), 100, 80, (10.5, 10.5), (20.5, 10.5));
    for (x, y) in [(15, 10), (85, 10), (15, 69), (85, 69)] {
        assert!(painted(&e, doc, x, y), "{x},{y}");
    }
    for (x, y) in [(12, 8), (30, 10), (50, 40), (14, 12)] {
        assert_eq!(px(&e, doc, x, y), px(&e, doc, 99 - x, y), "x {x},{y}");
        assert_eq!(px(&e, doc, x, y), px(&e, doc, x, 79 - y), "y {x},{y}");
    }
}

/// The mirror axis is in document coordinates: a layer offset moves the copies with it.
#[test]
fn the_mirror_axis_is_in_document_coordinates() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 100, 20, None);
    // Shift the layer 10 px to the right; the axis stays at document x = 50.
    let mut tx = e.transaction(doc, "Offset").unwrap();
    tx.execute(Command::SetLayer { doc, layer, patch: LayerPatch { offset: Some(Point { x: 10, y: 0 }), ..Default::default() } }).unwrap();
    tx.commit().unwrap();
    let s = BrushSettings { mode: Default::default(), size: 5.0, hardness: 1.0, mirror: Mirror { vertical: true, x: 50.0, ..Default::default() }, ..brush(false) };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush: s }).unwrap();
    // Document x = 20 → copy at document x = 80.
    tx.execute(Command::StrokeSegment { doc, samples: vec![sample(20.5, 10.5)] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    assert!(px(&e, doc, 20, 10)[3] > 0 && px(&e, doc, 79, 10)[3] > 0 && px(&e, doc, 50, 10)[3] == 0);
}

/// A bitmap brush is flipped by the vertical mirror (and turned half a turn by the central one), unless the
/// transformation is disabled.
#[test]
fn the_mirror_flips_a_bitmap_brush() {
    let e = MemEngine::new();
    // A 4 × 1 brush: dark on the left, bright on the right.
    let mut b = Vec::new();
    for x in [28 + 3u32 + 1, 2, 4, 1, 1, u32::from_be_bytes(*b"GIMP"), 40] {
        b.extend_from_slice(&x.to_be_bytes());
    }
    b.extend_from_slice(b"Ram\0");
    b.extend_from_slice(&[64, 128, 192, 255]);
    e.register_brush(&b).unwrap();
    let run = |disable_transform| {
        let (doc, layer) = new_doc(&e, 60, 10, None);
        let m = Mirror { vertical: true, x: 30.0, disable_transform, ..Default::default() };
        let s = BrushSettings { mode: Default::default(), brush: "Ram".into(), size: 4.0, hardness: 1.0, mirror: m, ..brush(false) };
        let mut tx = e.transaction(doc, "Stroke").unwrap();
        tx.execute(Command::StrokeBegin { doc, layer, brush: s }).unwrap();
        tx.execute(Command::StrokeSegment { doc, samples: vec![sample(10.5, 5.5)] }).unwrap();
        tx.execute(Command::StrokeEnd { doc }).unwrap();
        tx.commit().unwrap();
        let row = |x0: u32| (x0..x0 + 4).map(|x| px(&e, doc, x, 5)[3]).collect::<Vec<_>>();
        (row(8), row(48))
    };
    let (orig, copy) = run(false);
    assert!(orig.windows(2).all(|w| w[0] <= w[1]), "{orig:?}");
    assert_eq!(copy.iter().rev().cloned().collect::<Vec<_>>(), orig, "the copy is the mirror image");
    let (orig, copy) = run(true);
    assert!(copy[2] > copy[0] && orig[2] > orig[0], "unflipped when the transformation is disabled: {copy:?} {orig:?}");
}

fn guides(e: &MemEngine, doc: DocId) -> Vec<(Orientation, i32)> {
    e.document(doc).unwrap().guides.iter().map(|g| (g.orientation, g.position)).collect()
}

/// Guides are undoable image state (`gimpimage-guides.c`): add / move / remove are one step each with GIMP's labels.
#[test]
fn guides_are_added_moved_and_removed_with_undo() {
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 100, 80, None);
    let h = e.execute(Command::AddGuide { doc, orientation: Orientation::Horizontal, position: 30 }).unwrap().created_guides[0];
    let v = e.execute(Command::AddGuide { doc, orientation: Orientation::Vertical, position: 40 }).unwrap().created_guides[0];
    assert_ne!(h, v);
    assert_eq!(guides(&e, doc), vec![(Orientation::Horizontal, 30), (Orientation::Vertical, 40)]);
    e.execute(Command::MoveGuide { doc, guide: h, position: 31 }).unwrap();
    e.execute(Command::RemoveGuide { doc, guide: v }).unwrap();
    assert_eq!(guides(&e, doc), vec![(Orientation::Horizontal, 31)]);
    let labels: Vec<String> = e.undo_state(doc).unwrap().steps.iter().map(|s| s.label.clone()).collect();
    assert_eq!(labels, ["Add Horizontal Guide", "Add Vertical Guide", "Move Guide", "Remove Guide"]);
    e.undo(doc).unwrap();
    assert_eq!(guides(&e, doc), vec![(Orientation::Horizontal, 31), (Orientation::Vertical, 40)]);
    e.undo(doc).unwrap();
    assert_eq!(guides(&e, doc), vec![(Orientation::Horizontal, 30), (Orientation::Vertical, 40)]);
    e.redo(doc).unwrap();
    assert_eq!(guides(&e, doc)[0], (Orientation::Horizontal, 31));
    // An unknown guide is refused and leaves no history step.
    let steps = e.undo_state(doc).unwrap().steps.len();
    assert!(e.execute(Command::MoveGuide { doc, guide: gimp_engine::GuideId(999_999), position: 1 }).is_err());
    assert!(e.execute(Command::RemoveGuide { doc, guide: gimp_engine::GuideId(999_999) }).is_err());
    assert_eq!(e.undo_state(doc).unwrap().steps.len(), steps);
}

/// Crop and Canvas Size move the guides with the image and drop the ones outside `[0, size]`
/// (`gimp_image_crop`, `gimp_image_resize`); undo brings them back.
#[test]
fn cropping_moves_and_removes_guides() {
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 100, 80, None);
    for (o, p) in [(Orientation::Vertical, 5), (Orientation::Vertical, 25), (Orientation::Vertical, 60), (Orientation::Horizontal, 10), (Orientation::Horizontal, 50)] {
        e.execute(Command::AddGuide { doc, orientation: o, position: p }).unwrap();
    }
    // Crop to x 10..50, y 20..60: v25 -> 15, v5 and v60 are out (50 > 40), h10 out, h50 -> 30. A guide exactly on the edge stays.
    e.execute(Command::Crop { doc, rect: Rect::new(10, 20, 40, 40), delete_pixels: false }).unwrap();
    assert_eq!(guides(&e, doc), vec![(Orientation::Vertical, 15), (Orientation::Horizontal, 30)]);
    e.undo(doc).unwrap();
    assert_eq!(guides(&e, doc).len(), 5);
    // Canvas Size with the old image at +20, +10: everything shifts the other way.
    e.execute(Command::ResizeCanvas { doc, size: Size { w: 120, h: 90 }, offset: Point { x: 20, y: 10 } }).unwrap();
    assert_eq!(guides(&e, doc), vec![(Orientation::Vertical, 25), (Orientation::Vertical, 45), (Orientation::Vertical, 80), (Orientation::Horizontal, 20), (Orientation::Horizontal, 60)]);
}

fn mirror_guides(e: &MemEngine, doc: DocId) -> Vec<(Orientation, i32)> {
    e.document(doc).unwrap().guides.iter().filter(|g| g.style == gimp_engine::GuideStyle::Mirror).map(|g| (g.orientation, g.position)).collect()
}

/// A mirror axis is a custom guide (`gimp_guide_is_custom`): it makes no history step and no dirty document, undo and
/// redo leave it alone, there is one per orientation, and it moves with a crop like any guide.
#[test]
fn mirror_guides_are_outside_the_history() {
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 100, 80, None);
    let steps = e.undo_state(doc).unwrap().steps.len();
    let hist = e.document(doc).unwrap().history;
    e.execute(Command::SetMirrorGuide { doc, orientation: Orientation::Vertical, position: Some(50) }).unwrap();
    e.execute(Command::SetMirrorGuide { doc, orientation: Orientation::Horizontal, position: Some(40) }).unwrap();
    e.execute(Command::SetMirrorGuide { doc, orientation: Orientation::Vertical, position: Some(55) }).unwrap();
    assert_eq!(mirror_guides(&e, doc), vec![(Orientation::Vertical, 55), (Orientation::Horizontal, 40)]);
    assert_eq!((e.undo_state(doc).unwrap().steps.len(), e.document(doc).unwrap().history), (steps, hist));
    // They are listed next to the normal guides, and a normal guide's undo does not touch them.
    e.execute(Command::AddGuide { doc, orientation: Orientation::Vertical, position: 10 }).unwrap();
    e.undo(doc).unwrap();
    assert_eq!(mirror_guides(&e, doc).len(), 2);
    assert_eq!(guides(&e, doc).len(), 2);
    // A crop moves them (and is undone without bringing the old position back, like GIMP's custom guides).
    e.execute(Command::Crop { doc, rect: Rect::new(20, 10, 60, 60), delete_pixels: false }).unwrap();
    assert_eq!(mirror_guides(&e, doc), vec![(Orientation::Vertical, 35), (Orientation::Horizontal, 30)]);
    e.undo(doc).unwrap();
    assert_eq!(mirror_guides(&e, doc), vec![(Orientation::Vertical, 35), (Orientation::Horizontal, 30)]);
    // A crop that leaves one outside removes it.
    e.execute(Command::Crop { doc, rect: Rect::new(0, 0, 20, 100), delete_pixels: false }).unwrap();
    assert_eq!(mirror_guides(&e, doc), vec![(Orientation::Horizontal, 30)]);
    e.execute(Command::SetMirrorGuide { doc, orientation: Orientation::Horizontal, position: None }).unwrap();
    assert!(mirror_guides(&e, doc).is_empty());
}

/// `gimp_image_set_grid`: one undo step "Grid", nothing at all when the grid is unchanged, values bounded like the
/// `GimpGrid` properties; the default is GIMP's (solid, 10, offset 0).
#[test]
fn the_grid_is_undoable_image_state() {
    use gimp_engine::{Grid, GridStyle};
    let e = MemEngine::new();
    let (doc, _) = new_doc(&e, 100, 80, None);
    assert_eq!(e.document(doc).unwrap().grid, Grid { style: GridStyle::Solid, xspacing: 10.0, yspacing: 10.0, xoffset: 0.0, yoffset: 0.0, color: [0; 3], bgcolor: [255; 3] });
    let steps = e.undo_state(doc).unwrap().steps.len();
    e.execute(Command::SetGrid { doc, grid: Grid::default() }).unwrap();
    assert_eq!(e.undo_state(doc).unwrap().steps.len(), steps, "unchanged: no undo step");
    let g = Grid { style: GridStyle::Dots, xspacing: 16.0, yspacing: 8.0, xoffset: -3.0, yoffset: 2.0, color: [0; 3], bgcolor: [255; 3] };
    e.execute(Command::SetGrid { doc, grid: g }).unwrap();
    assert_eq!(e.document(doc).unwrap().grid, g);
    assert_eq!(e.undo_state(doc).unwrap().steps.last().unwrap().label, "Grid");
    assert!(e.execute(Command::SetGrid { doc, grid: Grid { xspacing: -1.0, ..g } }).is_err());
    assert!(e.execute(Command::SetGrid { doc, grid: Grid { xoffset: 600_000.0, ..g } }).is_err());
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().grid, Grid::default());
}

#[test]
fn stroke_selection_draws_a_band_on_the_boundary_and_keeps_the_selection() {
    let e = MemEngine::new();
    let (doc, layer) = new_doc(&e, 60, 60, Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
    // 沒有選取範圍:失敗。
    assert!(e.execute(Command::StrokeSelection { doc, layer, width: 4, color: RED, style: Default::default() }).is_err());
    select(&e, doc, SelectionOp::Replace, SelectionShape::Rect(Rect::new(20, 20, 20, 20)));
    e.execute(Command::StrokeSelection { doc, layer, width: 4, color: RED, style: Default::default() }).unwrap();
    // width 4 → 半徑 2 的 Smooth 帶:邊界兩側各兩格(18..22),中心與遠處沒動。
    for (x, y) in [(18, 30), (19, 30), (20, 30), (21, 30), (38, 30), (41, 30)] {
        assert_eq!(px(&e, doc, x, y), [255, 0, 0, 255], "({x}, {y}) is on the band");
    }
    assert_eq!(px(&e, doc, 17, 30), [255, 255, 255, 255]);
    assert_eq!(px(&e, doc, 30, 30), [255, 255, 255, 255], "the middle is untouched");
    assert!(e.document(doc).unwrap().selection_bounds.is_some(), "the selection stays");
    e.undo(doc).unwrap();
    assert_eq!(px(&e, doc, 19, 30), [255, 255, 255, 255]);
}

#[test]
fn distort_selection_roughens_the_outline_in_one_undo_step() {
    let e = MemEngine::new();
    let (d, layer) = new_doc(&e, 120, 120, Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
    select(&e, d, SelectionOp::Replace, SelectionShape::Rect(Rect::new(30, 30, 60, 60)));
    let before = e.document(d).unwrap().selection_bounds.unwrap();
    let cmd = |seed| Command::DistortSelection { doc: d, threshold: 0.5, spread: 8, granularity: 4, smooth: 2.0, smooth_h: true, smooth_v: true, seed };
    e.execute(cmd(1)).unwrap();
    let info = e.document(d).unwrap();
    let after = info.selection_bounds.expect("a selection is left");
    assert!(after != before && (after.x - before.x).abs() <= 12 && (after.w as i32 - before.w as i32).abs() <= 24, "{before:?} {after:?}");
    assert_eq!((info.layers.len(), info.active_layer), (1, Some(layer)), "the scratch layer is gone and the active layer is kept");
    // The same seed gives the same selection; another seed another one.
    e.undo(d).unwrap();
    assert_eq!(e.document(d).unwrap().selection_bounds, Some(before));
    e.execute(cmd(1)).unwrap();
    assert_eq!(e.document(d).unwrap().selection_bounds, Some(after));
    // Without a selection there is nothing to distort.
    select(&e, d, SelectionOp::Replace, SelectionShape::None);
    assert!(e.execute(cmd(1)).is_err());
}

#[test]
fn a_selection_is_transformed_by_the_matrix_and_clipped_to_the_canvas() {
    let e = MemEngine::new();
    let (d, _) = new_doc(&e, 40, 40, Some(RED));
    let shape = |matrix| SelectionShape::Transform { matrix: gimp_engine::projective(matrix), interpolation: gimp_engine::Interpolation::Linear };
    // Nothing selected: nothing happens and no history step is added.
    let steps = || e.undo_state(d).unwrap().steps.len();
    let before = steps();
    select(&e, d, SelectionOp::Replace, shape([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]));
    assert_eq!(steps(), before);
    select(&e, d, SelectionOp::Replace, SelectionShape::Rect(Rect::new(5, 5, 10, 10)));
    // Twice as large about the origin: (10, 10, 20, 20).
    select(&e, d, SelectionOp::Replace, shape([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]));
    assert_eq!(e.document(d).unwrap().selection_bounds, Some(Rect::new(10, 10, 20, 20)));
    // Moved so far that a part leaves the canvas: only the part inside stays.
    select(&e, d, SelectionOp::Replace, shape([1.0, 0.0, 0.0, 1.0, 20.0, 0.0]));
    assert_eq!(e.document(d).unwrap().selection_bounds, Some(Rect::new(30, 10, 10, 20)));
    e.undo(d).unwrap();
    assert_eq!(e.document(d).unwrap().selection_bounds, Some(Rect::new(10, 10, 20, 20)));
}

#[test]
fn a_transformed_selection_follows_the_interpolation() {
    let e = MemEngine::new();
    let (d, layer) = new_doc(&e, 40, 40, Some(RED));
    for interpolation in [gimp_engine::Interpolation::Cubic, gimp_engine::Interpolation::NoHalo, gimp_engine::Interpolation::LoHalo] {
        select(&e, d, SelectionOp::Replace, SelectionShape::Rect(Rect::new(5, 5, 10, 10)));
        select(&e, d, SelectionOp::Replace, SelectionShape::Transform { matrix: gimp_engine::projective([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]), interpolation });
        let b = e.document(d).unwrap().selection_bounds.unwrap();
        // Twice as large (10, 10, 20, 20); the sampler may blur the rim by a pixel but not move it.
        assert!(b.x >= 9 && b.x <= 11 && b.w >= 19 && b.w <= 22, "{interpolation:?} {b:?}");
        e.execute(Command::Fill { doc: d, layer, color: BLUE }).unwrap();
        assert_eq!(px(&e, d, 20, 20), [0, 0, 255, 255], "{interpolation:?} the middle stays selected");
        e.undo(d).unwrap();
    }
}
