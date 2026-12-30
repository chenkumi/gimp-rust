//! 路徑:Select > To Path、Path to Selection、Fill / Stroke Path、編輯、Undo、跟著影像變換、XCF 往返。

use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, PathNode, PathStroke, PixelFormat, Rect, Rgba, Size};
use gimp_engine_mem::MemEngine;

const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };

fn doc(e: &MemEngine) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w: 20, h: 10 },
        format: PixelFormat::RGBA8,
        color_space: ColorSpace::SRGB,
        blend_space: BlendSpace::Perceptual,
        background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
        resolution: Default::default(),
        unit: Default::default(),
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0]
}

fn px(e: &MemEngine, d: DocId, x: u32, y: u32) -> [u8; 4] {
    let flat = e.flatten(d).unwrap();
    let at = ((y * flat.size.w + x) * 4) as usize;
    flat.data[at..at + 4].try_into().unwrap()
}

fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> PathStroke {
    PathStroke { nodes: vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)].into_iter().map(PathNode::corner).collect(), closed: true }
}

fn edit(e: &MemEngine, d: DocId, strokes: Vec<PathStroke>) {
    e.execute(Command::EditPath { doc: d, strokes }).unwrap();
}

#[test]
fn a_selection_becomes_a_path_and_back() {
    let e = MemEngine::new();
    let d = doc(&e);
    assert!(e.execute(Command::SelectionToPath { doc: d, options: Default::default() }).is_err(), "nothing to convert");
    let shape = SelectionShape::Rect(Rect::new(2, 3, 5, 4));
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape }).unwrap();
    e.execute(Command::SelectionToPath { doc: d, options: Default::default() }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!(info.paths.len(), 1);
    let p = &info.paths[0];
    assert_eq!((p.name.as_str(), p.visible, info.active_path), ("Selection", true, Some(p.id)));
    assert_eq!(p.strokes.len(), 1);
    assert!(p.strokes[0].closed);
    assert_eq!(p.strokes[0].nodes.len(), 4, "a rectangle keeps only its corners");
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::FromPath(p.id) }).unwrap();
    assert_eq!(e.document(d).unwrap().selection_bounds, Some(Rect::new(2, 3, 5, 4)));
}

#[test]
fn a_selection_with_a_hole_gives_two_strokes_that_fill_even_odd() {
    let e = MemEngine::new();
    let d = doc(&e);
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 10, 10)) }).unwrap();
    e.execute(Command::Select { doc: d, op: SelectionOp::Subtract, shape: SelectionShape::Rect(Rect::new(3, 3, 4, 4)) }).unwrap();
    e.execute(Command::SelectionToPath { doc: d, options: Default::default() }).unwrap();
    let p = e.document(d).unwrap().paths[0].clone();
    assert_eq!(p.strokes.len(), 2);
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    let layer = e.document(d).unwrap().layers[0].id;
    e.execute(Command::FillPath { doc: d, layer, path: p.id, color: RED }).unwrap();
    assert_eq!(px(&e, d, 1, 1), [255, 0, 0, 255]);
    assert_eq!(px(&e, d, 5, 5), [255, 255, 255, 255], "the hole stays");
    assert_eq!(px(&e, d, 12, 5), [255, 255, 255, 255]);
}

#[test]
fn editing_creates_the_active_path_and_undo_removes_it() {
    let e = MemEngine::new();
    let d = doc(&e);
    edit(&e, d, vec![square(1.0, 1.0, 5.0, 5.0)]);
    let info = e.document(d).unwrap();
    assert_eq!((info.paths[0].name.as_str(), info.active_path), ("Unnamed", Some(info.paths[0].id)));
    // 再編輯就是改同一條路徑。
    edit(&e, d, vec![square(1.0, 1.0, 9.0, 9.0)]);
    assert_eq!(e.document(d).unwrap().paths.len(), 1);
    e.undo(d).unwrap();
    assert_eq!(e.document(d).unwrap().paths[0].strokes[0].nodes[1].pos, (5.0, 1.0));
    e.undo(d).unwrap();
    let info = e.document(d).unwrap();
    assert!(info.paths.is_empty() && info.active_path.is_none());
}

#[test]
fn handles_bend_the_curve_and_fill_is_limited_to_the_selection() {
    let e = MemEngine::new();
    let d = doc(&e);
    // 上緣的兩個錨點有向上的控制柄:整條線往上鼓出(y 比兩端的 4 還小)。
    let mut s = square(2.0, 4.0, 14.0, 8.0);
    s.nodes[0].handle_out = (2.0, 0.0);
    s.nodes[1].handle_in = (14.0, 0.0);
    edit(&e, d, vec![s]);
    let id = e.document(d).unwrap().paths[0].id;
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::FromPath(id) }).unwrap();
    assert!(e.document(d).unwrap().selection_bounds.unwrap().y < 3, "the bulge reaches above the corners");
    // 選取範圍限制填色:只有 x < 8 的部分被填。
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 8, 10)) }).unwrap();
    let layer = e.document(d).unwrap().layers[0].id;
    e.execute(Command::FillPath { doc: d, layer, path: id, color: RED }).unwrap();
    assert_eq!(px(&e, d, 5, 6), [255, 0, 0, 255]);
    assert_eq!(px(&e, d, 11, 6), [255, 255, 255, 255]);
}

#[test]
fn stroking_an_open_path_draws_a_line_of_the_given_width() {
    let e = MemEngine::new();
    let d = doc(&e);
    edit(&e, d, vec![PathStroke { nodes: vec![PathNode::corner((2.0, 5.0)), PathNode::corner((18.0, 5.0))], closed: false }]);
    let (layer, path) = (e.document(d).unwrap().layers[0].id, e.document(d).unwrap().paths[0].id);
    e.execute(Command::StrokePath { doc: d, layer, path, width: 2, color: RED, style: Default::default() }).unwrap();
    assert_eq!(px(&e, d, 10, 4), [255, 0, 0, 255]);
    assert_eq!(px(&e, d, 10, 5), [255, 0, 0, 255]);
    assert_eq!(px(&e, d, 10, 3), [255, 255, 255, 255]);
    assert_eq!(px(&e, d, 10, 6), [255, 255, 255, 255]);
    assert_eq!(px(&e, d, 0, 5), [255, 255, 255, 255], "nothing before the start");
    // 沒有筆劃的路徑不能填也不能描。
    edit(&e, d, vec![]);
    assert!(e.execute(Command::StrokePath { doc: d, layer, path, width: 2, color: RED, style: Default::default() }).is_err());
    assert!(e.execute(Command::FillPath { doc: d, layer, path, color: RED }).is_err());
}

#[test]
fn paths_can_be_renamed_duplicated_hidden_and_deleted() {
    let e = MemEngine::new();
    let d = doc(&e);
    edit(&e, d, vec![square(1.0, 1.0, 5.0, 5.0)]);
    let a = e.document(d).unwrap().paths[0].id;
    e.execute(Command::RenamePath { doc: d, path: a, name: "Frame".into() }).unwrap();
    assert!(e.execute(Command::RenamePath { doc: d, path: a, name: " ".into() }).is_err());
    e.execute(Command::DuplicatePath { doc: d, path: a }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!(info.paths.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Frame", "Frame copy"]);
    let b = info.paths[1].id;
    assert_eq!(info.active_path, Some(b), "the copy becomes the active path");
    e.execute(Command::SetPathVisible { doc: d, path: b, visible: false }).unwrap();
    assert!(!e.document(d).unwrap().paths[1].visible);
    e.execute(Command::SetActivePath { doc: d, path: Some(a) }).unwrap();
    e.execute(Command::DeletePath { doc: d, path: a }).unwrap();
    let info = e.document(d).unwrap();
    assert_eq!((info.paths.len(), info.active_path), (1, None));
    assert!(e.execute(Command::DeletePath { doc: d, path: a }).is_err());
}

#[test]
fn paths_follow_a_flip_and_a_crop() {
    let e = MemEngine::new();
    let d = doc(&e);
    edit(&e, d, vec![square(2.0, 1.0, 6.0, 4.0)]);
    e.execute(Command::FlipImage { doc: d, horizontal: true }).unwrap();
    let first = e.document(d).unwrap().paths[0].strokes[0].nodes[0].pos;
    assert_eq!(first, (18.0, 1.0), "x becomes width - x");
    e.execute(Command::Crop { doc: d, rect: Rect::new(10, 0, 10, 10), delete_pixels: false }).unwrap();
    assert_eq!(e.document(d).unwrap().paths[0].strokes[0].nodes[0].pos, (8.0, 1.0));
}

#[test]
fn paths_survive_an_xcf_round_trip() {
    let e = MemEngine::new();
    let d = doc(&e);
    let mut s = square(2.0, 1.0, 6.0, 4.0);
    s.nodes[1].handle_out = (7.5, 2.5);
    s.closed = false;
    edit(&e, d, vec![s.clone(), square(8.0, 2.0, 9.0, 3.0)]);
    let a = e.document(d).unwrap().paths[0].id;
    e.execute(Command::RenamePath { doc: d, path: a, name: "Curve".into() }).unwrap();
    e.execute(Command::DuplicatePath { doc: d, path: a }).unwrap();
    let copy = e.document(d).unwrap().paths[1].id;
    e.execute(Command::SetPathVisible { doc: d, path: copy, visible: false }).unwrap();
    e.execute(Command::SetActivePath { doc: d, path: Some(a) }).unwrap();
    let path = std::env::temp_dir().join(format!("gimp-rust-path-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
    let n = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(&path);
    let info = e.document(n).unwrap();
    assert_eq!(info.paths.len(), 2);
    assert_eq!((info.paths[0].name.as_str(), info.paths[0].visible), ("Curve", true));
    assert_eq!((info.paths[1].name.as_str(), info.paths[1].visible), ("Curve copy", false));
    assert_eq!(info.active_path, Some(info.paths[0].id));
    assert_eq!(info.paths[0].strokes[0], s, "handles, order and openness are kept");
    assert!(info.paths[0].strokes[1].closed);
}

fn stroke_with(width: u32, line: &[(f32, f32)], style: gimp_engine::StrokeStyle) -> (MemEngine, DocId) {
    let e = MemEngine::new();
    let d = doc(&e);
    edit(&e, d, vec![PathStroke { nodes: line.iter().copied().map(PathNode::corner).collect(), closed: false }]);
    let (layer, path) = (e.document(d).unwrap().layers[0].id, e.document(d).unwrap().paths[0].id);
    e.execute(Command::StrokePath { doc: d, layer, path, width, color: RED, style }).unwrap();
    (e, d)
}

const WHITE: [u8; 4] = [255, 255, 255, 255];
const RED8: [u8; 4] = [255, 0, 0, 255];

#[test]
fn stroke_caps_default_to_butt_and_square_and_round_extend_the_line() {
    use gimp_engine::{StrokeCap, StrokeStyle};
    let line = [(5.0, 5.0), (15.0, 5.0)];
    let (e, d) = stroke_with(4, &line, StrokeStyle::default());
    assert_eq!((px(&e, d, 4, 5), px(&e, d, 5, 5)), (WHITE, RED8), "butt ends at the anchor");
    let (e, d) = stroke_with(4, &line, StrokeStyle { cap: StrokeCap::Square, ..Default::default() });
    assert_eq!((px(&e, d, 3, 3), px(&e, d, 3, 6), px(&e, d, 2, 5)), (RED8, RED8, WHITE), "square extends half the width, corners included");
    let (e, d) = stroke_with(4, &line, StrokeStyle { cap: StrokeCap::Round, ..Default::default() });
    assert_ne!(px(&e, d, 3, 5), WHITE, "round reaches half a width past the anchor");
    assert_eq!(px(&e, d, 2, 5), WHITE);
    assert_ne!(px(&e, d, 3, 3), RED8, "round leaves the corner out");
}

#[test]
fn stroke_joins_miter_bevel_round_and_the_miter_limit() {
    use gimp_engine::{StrokeJoin, StrokeStyle};
    let line = [(3.0, 7.0), (10.0, 7.0), (10.0, 0.0)];
    let outer = |style| {
        let (e, d) = stroke_with(4, &line, style);
        px(&e, d, 11, 8)
    };
    assert_eq!(outer(StrokeStyle::default()), RED8, "miter fills the outer corner");
    assert_eq!(outer(StrokeStyle { join: StrokeJoin::Bevel, ..Default::default() }), WHITE);
    assert_ne!(outer(StrokeStyle { join: StrokeJoin::Round, ..Default::default() }), RED8);
    // A right angle's miter is 1.414 line widths long: a limit of 1 turns it into a bevel, 1.5 keeps it.
    assert_eq!(outer(StrokeStyle { miter_limit: 1.0, ..Default::default() }), WHITE);
    assert_eq!(outer(StrokeStyle { miter_limit: 1.5, ..Default::default() }), RED8);
}

#[test]
fn stroke_dashes_are_in_line_widths_and_the_offset_shifts_them() {
    use gimp_engine::StrokeStyle;
    let line = [(0.0, 5.0), (20.0, 5.0)];
    // Width 2, dash 1 / gap 1 line widths = 2 px on, 2 px off.
    let (e, d) = stroke_with(2, &line, StrokeStyle { dashes: vec![1.0, 1.0], ..Default::default() });
    let row: Vec<bool> = (0..8).map(|x| px(&e, d, x, 5) == RED8).collect();
    assert_eq!(row, [true, true, false, false, true, true, false, false]);
    // Offset 1 line width = 2 px: the pattern starts in the gap's place.
    let (e, d) = stroke_with(2, &line, StrokeStyle { dashes: vec![1.0, 1.0], dash_offset: 1.0, ..Default::default() });
    let row: Vec<bool> = (0..8).map(|x| px(&e, d, x, 5) == RED8).collect();
    assert_eq!(row, [false, false, true, true, false, false, true, true]);
}

#[test]
fn a_round_selection_becomes_a_few_curved_anchors_that_trace_the_disc() {
    let e = MemEngine::new();
    let d = e
        .execute(Command::NewDocument {
            size: Size { w: 80, h: 80 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
            resolution: Default::default(),
            unit: Default::default(),
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Ellipse { rect: Rect::new(10, 10, 60, 60), antialias: false } }).unwrap();
    e.execute(Command::SelectionToPath { doc: d, options: Default::default() }).unwrap();
    let p = e.document(d).unwrap().paths[0].clone();
    assert_eq!(p.strokes.len(), 1);
    let st = &p.strokes[0];
    // The pixel outline has ~240 steps; the fit keeps a handful of anchors with handles.
    assert!(st.nodes.len() >= 4 && st.nodes.len() <= 40, "{} anchors", st.nodes.len());
    assert!(st.nodes.iter().any(|n| n.handle_in != n.pos && n.handle_out != n.pos), "the arcs are curves");
    // Every point of the curve stays within a pixel of the circle (centre 40,40; radius 30).
    for (x, y) in st.flatten() {
        let r = ((x - 40.0).powi(2) + (y - 40.0).powi(2)).sqrt();
        assert!((r - 30.0).abs() < 1.5, "({x}, {y}) is {r} from the centre");
    }
}

#[test]
fn stroking_with_the_paint_tool_paints_dabs_along_a_path_and_a_selection_in_one_undo_step() {
    use gimp_engine::command::BrushSettings;
    use gimp_engine::StrokeSource;
    let e = MemEngine::new();
    let d = doc(&e);
    let layer = e.document(d).unwrap().layers[0].id;
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 3.0, hardness: 1.0, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color: RED, erase: false };
    assert!(e.execute(Command::StrokeWithBrush { doc: d, layer, source: StrokeSource::Selection, brush: brush.clone(), emulate_dynamics: false }).is_err(), "no selection");
    edit(&e, d, vec![PathStroke { nodes: vec![PathNode::corner((2.0, 5.0)), PathNode::corner((18.0, 5.0))], closed: false }]);
    let path = e.document(d).unwrap().paths[0].id;
    e.execute(Command::StrokeWithBrush { doc: d, layer, source: StrokeSource::Path(path), brush: brush.clone(), emulate_dynamics: false }).unwrap();
    assert_eq!(px(&e, d, 10, 5), RED8);
    assert_eq!(px(&e, d, 10, 9), WHITE);
    e.undo(d).unwrap();
    assert_eq!(px(&e, d, 10, 5), WHITE);
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(4, 2, 10, 6)) }).unwrap();
    e.execute(Command::StrokeWithBrush { doc: d, layer, source: StrokeSource::Selection, brush, emulate_dynamics: false }).unwrap();
    assert_eq!((px(&e, d, 9, 2), px(&e, d, 9, 7), px(&e, d, 9, 5)), (RED8, RED8, WHITE), "the boundary is painted, the middle is not");
}

#[test]
fn emulated_brush_dynamics_thin_both_ends_of_a_stroked_path() {
    use gimp_engine::command::BrushSettings;
    use gimp_engine::StrokeSource;
    let e = MemEngine::new();
    let d = doc(&e);
    let layer = e.document(d).unwrap().layers[0].id;
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 7.0, hardness: 1.0, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color: RED, erase: false };
    edit(&e, d, vec![PathStroke { nodes: vec![PathNode::corner((1.0, 5.0)), PathNode::corner((19.0, 5.0))], closed: false }]);
    let path = e.document(d).unwrap().paths[0].id;
    let height = |x: u32| (0..10).filter(|&y| px(&e, d, x, y) != WHITE).count();
    let stroke = |emulate_dynamics| e.execute(Command::StrokeWithBrush { doc: d, layer, source: StrokeSource::Path(path), brush: brush.clone(), emulate_dynamics }).unwrap();
    stroke(false);
    assert_eq!(height(3), height(10), "constant pressure draws an even line");
    e.undo(d).unwrap();
    stroke(true);
    assert!(height(2) < height(10) && height(18) < height(10), "thin at both ends: {} {} {}", height(2), height(10), height(18));
}

#[test]
fn transform_path_moves_every_anchor_and_handle_of_the_active_path_in_one_undo_step() {
    let e = MemEngine::new();
    let d = doc(&e);
    assert!(e.execute(Command::TransformPath { doc: d, matrix: gimp_engine::projective([1.0, 0.0, 0.0, 1.0, 3.0, 2.0]) }).is_err(), "no active path");
    let mut stroke = square(1.0, 1.0, 5.0, 4.0);
    stroke.nodes[0].handle_out = (2.0, 1.0);
    edit(&e, d, vec![stroke]);
    // Scale by 2 about the origin, then 1 right and 2 down.
    e.execute(Command::TransformPath { doc: d, matrix: gimp_engine::projective([2.0, 0.0, 0.0, 2.0, 1.0, 2.0]) }).unwrap();
    let nodes = e.document(d).unwrap().paths[0].strokes[0].nodes.clone();
    assert_eq!((nodes[0].pos, nodes[0].handle_out, nodes[0].handle_in), ((3.0, 4.0), (5.0, 4.0), (3.0, 4.0)));
    assert_eq!(nodes[2].pos, (11.0, 10.0));
    e.undo(d).unwrap();
    assert_eq!(e.document(d).unwrap().paths[0].strokes[0].nodes[0].pos, (1.0, 1.0));
}
