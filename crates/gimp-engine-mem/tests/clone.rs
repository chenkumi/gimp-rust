//! 仿製與修復(`gimpsourcecore.c`、`gimpclone.c`、`gimpheal.c`)。

use gimp_engine::command::{BrushSettings, CloneSource, LayerPosition, MaskInit, SelectionOp, SelectionShape, SourceMap, StrokeSample};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, LayerKind, PixelFormat, Rect, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

/// 100 × 40,底色 `bg`,左半邊 `x < 20` 塗成 `patch`。
fn doc(e: &MemEngine, bg: f32, patch: f32) -> (DocId, LayerId) {
    doc_as(e, PixelFormat::RGBA8, bg, patch)
}

fn doc_as(e: &MemEngine, format: PixelFormat, bg: f32, patch: f32) -> (DocId, LayerId) {
    let gray = |v| Rgba { r: v, g: v, b: v, a: 1.0 };
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 100, h: 40 },
            format,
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
    stroke(e, doc, layer, brush(size), CloneSource { layer, map, sample_merged: false, heal }, xs);
}

fn brush(size: f32) -> BrushSettings {
    BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
        mode: Default::default(),
        dynamics: Default::default(),
        mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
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
    }
}

fn stroke(e: &MemEngine, doc: DocId, layer: LayerId, brush: BrushSettings, source: CloneSource, xs: &[f32]) {
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::CloneBegin { doc, layer, brush, source, external: None }).unwrap();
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

#[test]
fn sample_merged_takes_the_composite_onto_an_empty_layer() {
    let e = MemEngine::new();
    let (d, below) = doc(&e, 1.0, 0.0);
    let top = e.execute(Command::AddLayer { doc: d, name: "Top".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    let source = |sample_merged| CloneSource { layer: top, map: SourceMap::Offset(-50, 0), sample_merged, heal: false };
    // 只取目前圖層:空的圖層,什麼都沒有複製到。
    stroke(&e, d, top, brush(9.0), source(false), &[60.0]);
    assert_eq!(red(&e, d, 60), 255);
    // 合併取樣:取到下面圖層的黑色,畫在上面圖層(下面圖層不動)。
    stroke(&e, d, top, brush(9.0), source(true), &[60.0]);
    assert_eq!(red(&e, d, 60), 0);
    e.execute(Command::RemoveLayer { doc: d, layer: top }).unwrap();
    assert_eq!(red(&e, d, 60), 255);
    let _ = below;
}

#[test]
fn clone_and_heal_work_in_16_bit_and_float_documents() {
    for format in [PixelFormat::RGBA16, PixelFormat::RGBA_F32] {
        let e = MemEngine::new();
        let (d, l) = doc_as(&e, format, 0.8, 0.2);
        // 匯出的每通道位元組數:16 位元 2、浮點 4。
        let value = |x: usize| {
            let flat = e.flatten(d).unwrap();
            let bpp = flat.data.len() / (100 * 40);
            let i = (20 * 100 + x) * bpp;
            if bpp == 8 {
                u16::from_le_bytes([flat.data[i], flat.data[i + 1]]) as f32 / 65535.0
            } else {
                f32::from_le_bytes([flat.data[i], flat.data[i + 1], flat.data[i + 2], flat.data[i + 3]])
            }
        };
        let (dark, light) = (value(10), value(60));
        paint(&e, d, l, SourceMap::Offset(-50, 0), true, &[60.0]);
        assert!((value(60) - light).abs() < 0.005, "{format:?} heal keeps the tone: {} {light}", value(60));
        paint(&e, d, l, SourceMap::Offset(-50, 0), false, &[60.0]);
        assert!((value(60) - dark).abs() < 0.005, "{format:?} clone copies the source: {} {dark}", value(60));
    }
}

/// `gimp_clone_motion` 的圖樣分支:圖樣中心對在偏移後的來源點,往外重複。
#[test]
fn a_pattern_source_tiles_around_its_centre() {
    let e = MemEngine::new();
    let (doc, layer) = doc(&e, 1.0, 1.0);
    // 4 × 1:左半紅、右半藍。
    let rgba = [[255, 0, 0, 255], [255, 0, 0, 255], [0, 0, 255, 255], [0, 0, 255, 255]].concat();
    let pattern = std::sync::Arc::new(gimp_engine::Pattern { name: "p".into(), w: 4, h: 1, rgba });
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    let source = CloneSource { layer, map: SourceMap::Offset(-20, -20), sample_merged: false, heal: false };
    let external = Some(gimp_engine::command::ExternalSource::Pattern(pattern));
    tx.execute(Command::CloneBegin { doc, layer, brush: brush(9.0), source, external }).unwrap();
    let s = StrokeSample { pos: (20.0, 20.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
    tx.execute(Command::StrokeSegment { doc, samples: vec![s] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    let image = e.flatten(doc).unwrap();
    let at = |x: usize| image.data[(20 * image.size.w as usize + x) * 4..][..3].to_vec();
    // 來源點 (0, 0) 在圖樣的中心(x = 2):20 起是藍、18 起是紅,每 4 px 重複。
    assert_eq!([at(18), at(20), at(22)], [vec![255, 0, 0], vec![0, 0, 255], vec![255, 0, 0]]);
}

#[test]
fn a_mirrored_copy_paints_the_same_source_mirrored() {
    // 來源是白色色塊的右緣(x = 20 右側是黑):原筆照抄,垂直軸的複本取同一塊來源並左右鏡射。
    let e = MemEngine::new();
    let (doc, layer) = doc(&e, 0.0, 1.0);
    let mut brush = brush(9.0);
    brush.mirror.vertical = true;
    brush.mirror.x = 50.0;
    let source = CloneSource { layer, map: SourceMap::Offset(-20, 0), sample_merged: false, heal: false };
    stroke(&e, doc, layer, brush, source, &[40.5]);
    let row = |x| red(&e, doc, x);
    assert_eq!((row(37), row(42)), (row(17), row(22)), "the stroke itself copies");
    // 複本中心在 x = 59.5:它的右側對應原筆的左側。
    assert_eq!((row(62), row(57)), (row(17), row(22)), "the copy is mirrored");
    assert_ne!(row(17), row(22));
}

#[test]
fn clone_onto_a_layer_mask_paints_gray_values() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 1.0, 0.0);
    // 白遮罩(全部可見),新增後即為編輯目標;把左半邊 `x < 20` 塗黑。
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::White), invert: false }).unwrap();
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 20, 40)) }).unwrap();
    e.execute(Command::Fill { doc: d, layer: l, color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 } }).unwrap();
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    let alpha = |x: usize| e.flatten(d).unwrap().data[(20 * 100 + x) * 4 + 3];
    assert_eq!((alpha(10), alpha(60)), (0, 255));
    // 來源是目前圖層 = 正在編輯的遮罩:黑的部分被仿製過去。
    paint(&e, d, l, SourceMap::Offset(-50, 0), false, &[60.0]);
    assert_eq!(alpha(60), 0);
}
