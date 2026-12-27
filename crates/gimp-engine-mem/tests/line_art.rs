//! Bucket fill by line art: a gap in the outline is closed before filling, and the colour reaches under the line.

use gimp_engine::command::{LineArt, WandOptions};
use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Point, Rect, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn a_gap_in_the_outline_is_closed_and_the_fill_reaches_under_the_line() {
    let e = MemEngine::new();
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 200, h: 200 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(white), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    // A square outline 6 px thick with a 12 px gap in its top edge.
    for (x, y, w, h) in [(40, 40, 54, 6), (106, 40, 54, 6), (40, 154, 120, 6), (40, 40, 6, 120), (154, 40, 6, 120)] {
        e.execute(Command::Select { doc, shape: SelectionShape::Rect(Rect::new(x, y, w, h)), op: SelectionOp::Replace }).unwrap();
        e.execute(Command::Fill { doc, layer, color: black }).unwrap();
    }
    e.execute(Command::Select { doc, shape: SelectionShape::None, op: SelectionOp::Replace }).unwrap();
    let pixel = |e: &gimp_engine_mem::MemEngine, x: usize, y: usize| {
        let data = e.flatten(doc).unwrap().data;
        [data[(y * 200 + x) * 4], data[(y * 200 + x) * 4 + 1]]
    };
    let fill = |art: LineArt| {
        e.execute(Command::BucketFill { doc, layer, at: Some(Point { x: 100, y: 100 }), also: Vec::new(), color: red, opacity: 1.0, options: WandOptions { line_art: Some(art), antialias: false, ..Default::default() }, mode: Default::default(), border: None }).unwrap();
        let out = (pixel(&e, 100, 100), pixel(&e, 100, 10), pixel(&e, 46 - 2, 100), pixel(&e, 40, 100));
        e.undo(doc).unwrap();
        out
    };
    let (inside, outside, ..) = fill(LineArt { closure: false, ..Default::default() });
    assert_eq!((inside, outside), ([255, 0], [255, 0]), "without closure the fill leaks through the gap");
    // 手動封口:缺口處用很淺的填色畫一段(亮度高,不會被當成線),開 `fill_as_line_art` 才擋得住。
    let pale = Rgba { r: 1.0, g: 1.0, b: 0.6, a: 1.0 };
    e.execute(Command::Select { doc, shape: SelectionShape::Rect(Rect::new(92, 40, 16, 6)), op: SelectionOp::Replace }).unwrap();
    e.execute(Command::Fill { doc, layer, color: pale }).unwrap();
    e.execute(Command::Select { doc, shape: SelectionShape::None, op: SelectionOp::Replace }).unwrap();
    for fill_as_line_art in [Some(15.0 / 255.0), None] {
        let art = LineArt { closure: false, fill_as_line_art, ..Default::default() };
        e.execute(Command::BucketFill { doc, layer, at: Some(Point { x: 100, y: 100 }), also: Vec::new(), color: pale, opacity: 1.0, options: WandOptions { line_art: Some(art), antialias: false, ..Default::default() }, mode: Default::default(), border: None }).unwrap();
        let outside = e.flatten(doc).unwrap().data[(10 * 200 + 100) * 4 + 2];
        assert_eq!(outside == 255, fill_as_line_art.is_some(), "fill-coloured pixels close the gap only with the option");
        e.undo(doc).unwrap();
    }
    // 選取、填色、取消選取各是一個復原步驟。
    for _ in 0..3 {
        e.undo(doc).unwrap();
    }
    let (inside, outside, under, edge) = fill(LineArt::default());
    assert_eq!(inside, [255, 0]);
    assert_eq!(outside, [255, 255], "the closed gap keeps the outside white");
    assert_eq!((under, edge), ([255, 0], [0, 0]), "3 px of the line are painted over, its outer part is not");

    // *Stroke borders*:沿填色邊界描一圈,線被蓋得更多;累積的區域外仍不動,暫存圖層不留下。
    let brush = gimp_engine::command::BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
        mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
        aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 8.0, hardness: 1.0, spacing: 0.1, opacity: 1.0, incremental: false, hard: true, color: black, erase: false,
    };
    e.execute(Command::BucketFill { doc, layer, at: Some(Point { x: 100, y: 100 }), also: Vec::new(), color: red, opacity: 1.0, options: WandOptions { line_art: Some(LineArt::default()), antialias: false, ..Default::default() }, mode: Default::default(), border: Some(Box::new(brush)) }).unwrap();
    assert_eq!(pixel(&e, 41, 100), [255, 0], "the stroke reaches further into the line, in the fill colour");
    assert_eq!(pixel(&e, 100, 10), [255, 255]);
    let info = e.document(doc).unwrap();
    assert_eq!((info.layers.len(), info.selection_bounds.is_none()), (1, true));
}
