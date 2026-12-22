//! 仿製與修復(`gimpsourcecore.c`、`gimpclone.c`、`gimpheal.c`)。

use gimp_engine::command::{BrushSettings, CloneSource, SelectionOp, SelectionShape, SourceMap, StrokeSample};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, PixelFormat, Rect, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

/// 100 × 40,底色 `bg`,左半邊 `x < 20` 塗成 `patch`。
fn doc(e: &MemEngine, bg: f32, patch: f32) -> (DocId, LayerId) {
    let gray = |v| Rgba { r: v, g: v, b: v, a: 1.0 };
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 100, h: 40 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(gray(bg)),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 20, 40)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: gray(patch) }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    (doc, layer)
}

fn paint(e: &MemEngine, doc: DocId, layer: LayerId, map: SourceMap, heal: bool, xs: &[f32]) {
    paint_sized(e, doc, layer, map, heal, xs, 9.0);
}

fn paint_sized(e: &MemEngine, doc: DocId, layer: LayerId, map: SourceMap, heal: bool, xs: &[f32], size: f32) {
    let brush = BrushSettings {
        mirror: Default::default(),
        aspect_ratio: 0.0,
        angle: 0.0,
        brush: "round".into(),
        size,
        hardness: 1.0,
        spacing: 0.1,
        opacity: 1.0,
        incremental: false,
        hard: false,
        color: Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 },
        erase: false,
    };
    let source = CloneSource { layer, map, sample_merged: false, heal };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::CloneBegin { doc, layer, brush, source }).unwrap();
    for &x in xs {
        let s = StrokeSample { pos: (x, 20.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
        tx.execute(Command::StrokeSegment { doc, samples: vec![s] }).unwrap();
    }
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
}

fn red(e: &MemEngine, doc: DocId, x: usize) -> u8 {
    e.flatten(doc).unwrap().data[(20 * 100 + x) * 4]
}

#[test]
fn clone_copies_the_source_pixels_not_the_foreground() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 1.0, 0.0);
    // 目的地 (60, 20) 取 (10, 20):偏移 -50。
    paint(&e, d, l, SourceMap::Offset(-50, 0), false, &[60.0]);
    assert_eq!(red(&e, d, 60), 0);
    assert_eq!(red(&e, d, 80), 255, "outside the brush");
}

#[test]
fn clone_reads_the_pixels_from_before_the_stroke() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 1.0, 0.0);
    // 偏移 -10、從 x = 25 一路刷到 60:取到剛畫的像素的話,黑色會一路延伸;下筆前的內容只讓 x < 30 變黑。
    paint(&e, d, l, SourceMap::Offset(-10, 0), false, &[25.0, 60.0]);
    assert_eq!(red(&e, d, 25), 0);
    assert_eq!(red(&e, d, 45), 255);
}

#[test]
fn clone_paints_nothing_where_the_source_is_outside_the_layer() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 1.0, 0.0);
    paint(&e, d, l, SourceMap::Offset(-200, 0), false, &[60.0]);
    assert_eq!(red(&e, d, 60), 255);
}

#[test]
fn fixed_alignment_samples_the_same_point_for_every_dab() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 1.0, 0.0);
    paint(&e, d, l, SourceMap::Fixed(10, 20), false, &[40.0, 90.0]);
    assert_eq!((red(&e, d, 40), red(&e, d, 90)), (0, 0));
}

#[test]
fn heal_takes_the_tone_of_the_surroundings_where_clone_takes_the_source() {
    let e = MemEngine::new();
    // 來源是均勻的深灰,目的地是均勻的淺灰:修復只帶紋理(這裡沒有),結果維持目的地的明暗。
    let (d, l) = doc(&e, 0.8, 0.2);
    let before = red(&e, d, 60);
    paint(&e, d, l, SourceMap::Offset(-50, 0), true, &[60.0]);
    assert!(red(&e, d, 60).abs_diff(before) <= 1, "{} {before}", red(&e, d, 60));
    paint(&e, d, l, SourceMap::Offset(-50, 0), false, &[60.0]);
    assert!(red(&e, d, 60) < 60, "clone copies the dark source: {}", red(&e, d, 60));
}

#[test]
fn heal_with_a_brush_larger_than_the_blemish_removes_it() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 0.8, 0.2);
    let clean = red(&e, d, 60);
    // 污點:把深色區域仿製一小塊到 x = 60。
    paint(&e, d, l, SourceMap::Offset(-50, 0), false, &[60.0]);
    assert!(red(&e, d, 60) < 60);
    // 修復筆刷比污點大:邊界條件都取在乾淨的地方,污點整個消失。
    paint_sized(&e, d, l, SourceMap::Offset(25, 0), true, &[60.0], 25.0);
    for x in [52, 56, 60, 64, 68] {
        assert!(red(&e, d, x).abs_diff(clean) <= 2, "x = {x}: {} {clean}", red(&e, d, x));
    }
}
