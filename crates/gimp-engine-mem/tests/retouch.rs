//! 塗抹、模糊 / 銳利化、加深 / 加亮(`gimpsmudge.c`、`gimpconvolve.c`、`gimpdodgeburn.c`)。

use gimp_engine::command::{BrushSettings, DodgeBurnRange, RetouchEffect, SelectionOp, SelectionShape, StrokeSample};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, PixelFormat, Rect, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

fn gray(v: f32) -> Rgba {
    Rgba { r: v, g: v, b: v, a: 1.0 }
}

/// 100 × 40 的文件:左半(x < 50)灰階 `left`,右半灰階 `right`。
fn doc(e: &MemEngine, left: f32, right: f32) -> (DocId, LayerId) {
    doc_as(e, PixelFormat::RGBA8, left, right)
}

fn doc_as(e: &MemEngine, format: PixelFormat, left: f32, right: f32) -> (DocId, LayerId) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 100, h: 40 },
            format,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(gray(right)),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 50, 40)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: gray(left) }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    (doc, layer)
}

/// 9 px 的硬筆刷,沿 y = 20 依序蓋在 `xs`。
fn stroke(e: &MemEngine, doc: DocId, layer: LayerId, effect: RetouchEffect, incremental: bool, xs: &[f32]) {
    let brush = BrushSettings { mode: Default::default(), color: Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }, incremental, ..brush(9.0) };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::RetouchBegin { doc, layer, brush, effect }).unwrap();
    for &x in xs {
        let s = StrokeSample { pos: (x, 20.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
        tx.execute(Command::StrokeSegment { doc, samples: vec![s] }).unwrap();
    }
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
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

fn px(e: &MemEngine, doc: DocId, x: usize) -> [u8; 4] {
    let flat = e.flatten(doc).unwrap();
    let i = (20 * 100 + x) * 4;
    flat.data[i..i + 4].try_into().unwrap()
}

#[test]
fn smudge_drags_colour_and_rate_controls_how_far() {
    let reach = |rate| {
        let e = MemEngine::new();
        let (d, l) = doc(&e, 0.0, 1.0);
        stroke(&e, d, l, RetouchEffect::Smudge { rate, flow: 0.0, no_erasing: false, sample_merged: false }, false, &[40.0, 70.0]);
        px(&e, d, 60)[0]
    };
    assert_eq!(reach(0.0), 255, "rate 0 keeps only the pixels under the brush");
    assert_eq!(reach(100.0), 0, "rate 100 keeps the first pickup");
    let half = reach(70.0);
    assert!(half > 0 && half < 255, "in between: {half}");
}

#[test]
fn smudge_flow_mixes_in_the_foreground() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 1.0, 1.0);
    stroke(&e, d, l, RetouchEffect::Smudge { rate: 50.0, flow: 100.0, no_erasing: false, sample_merged: false }, false, &[20.0]);
    assert_eq!(px(&e, d, 20), [255, 0, 0, 255]);
}

/// 彩色筆刷(RGBA `.gbr`)的 flow 混入像素圖的顏色,不是前景色(`gimp_smudge_motion`)。
#[test]
fn smudge_flow_mixes_in_the_pixmap_of_a_colored_brush() {
    let e = MemEngine::new();
    let mut gbr = Vec::new();
    for x in [28 + 2, 2, 9, 9, 4, u32::from_be_bytes(*b"GIMP"), 10] {
        gbr.extend_from_slice(&u32::to_be_bytes(x));
    }
    gbr.extend_from_slice(b"G\0");
    gbr.extend([0, 255, 0, 255].repeat(81));
    e.register_brush(&gbr).unwrap();
    let (d, l) = doc(&e, 1.0, 1.0);
    let brush = BrushSettings { brush: "G".into(), ..brush(9.0) };
    let effect = RetouchEffect::Smudge { rate: 50.0, flow: 100.0, no_erasing: false, sample_merged: false };
    let mut tx = e.transaction(d, "Stroke").unwrap();
    tx.execute(Command::RetouchBegin { doc: d, layer: l, brush, effect }).unwrap();
    let s = StrokeSample { pos: (20.5, 20.5), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
    tx.execute(Command::StrokeSegment { doc: d, samples: vec![s] }).unwrap();
    tx.execute(Command::StrokeEnd { doc: d }).unwrap();
    tx.commit().unwrap();
    assert_eq!(px(&e, d, 20), [0, 255, 0, 255]);
}

#[test]
fn blur_softens_an_edge_and_sharpen_raises_its_contrast() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 0.25, 0.75);
    let before = (px(&e, d, 49)[0], px(&e, d, 50)[0]);
    stroke(&e, d, l, RetouchEffect::Blur { rate: 100.0 }, false, &[50.0]);
    let after = (px(&e, d, 49)[0], px(&e, d, 50)[0]);
    assert!(after.0 > before.0 && after.1 < before.1, "blur: {before:?} -> {after:?}");
    assert_eq!(px(&e, d, 30)[0], before.0, "outside the brush");

    let e = MemEngine::new();
    let (d, l) = doc(&e, 0.25, 0.75);
    stroke(&e, d, l, RetouchEffect::Sharpen { rate: 50.0 }, false, &[50.0]);
    let after = (px(&e, d, 49)[0], px(&e, d, 50)[0]);
    assert!(after.0 < before.0 && after.1 > before.1, "sharpen: {before:?} -> {after:?}");
}

#[test]
fn dodge_and_burn_follow_the_three_range_curves() {
    // `gimp_gegl_dodgeburn` 在感知空間算;曝光 50%,中間灰 128/255。
    let v = 128.0f32 / 255.0;
    let third = 0.333333f32;
    let cases = [
        (RetouchEffect::Dodge { range: DodgeBurnRange::Midtones, exposure: 50.0 }, v.powf(1.0 / 1.5)),
        (RetouchEffect::Burn { range: DodgeBurnRange::Midtones, exposure: 50.0 }, v.powf(1.0 + 0.5 * third)),
        (RetouchEffect::Dodge { range: DodgeBurnRange::Highlights, exposure: 50.0 }, v * (1.0 + 0.5 * third)),
        (RetouchEffect::Burn { range: DodgeBurnRange::Highlights, exposure: 50.0 }, v * (1.0 - 0.5 * third)),
        (RetouchEffect::Dodge { range: DodgeBurnRange::Shadows, exposure: 50.0 }, 0.5 * third + v - 0.5 * third * v),
        (RetouchEffect::Burn { range: DodgeBurnRange::Shadows, exposure: 50.0 }, (v - 0.5 * third) / (1.0 - 0.5 * third)),
    ];
    for (effect, want) in cases {
        let e = MemEngine::new();
        let (d, l) = doc(&e, v, v);
        stroke(&e, d, l, effect, false, &[20.0]);
        let got = px(&e, d, 20);
        assert!((got[0] as f32 - want * 255.0).abs() <= 1.0, "{effect:?}: {} != {}", got[0], want * 255.0);
        assert_eq!(got[3], 255);
    }
}

#[test]
fn dodge_applies_once_per_stroke_unless_incremental() {
    let value = |incremental| {
        let e = MemEngine::new();
        let (d, l) = doc(&e, 0.5, 0.5);
        stroke(&e, d, l, RetouchEffect::Dodge { range: DodgeBurnRange::Midtones, exposure: 50.0 }, incremental, &[20.0, 30.0, 20.0, 30.0]);
        px(&e, d, 25)[0]
    };
    let once = (128.0f32 / 255.0).powf(1.0 / 1.5) * 255.0;
    assert!((value(false) as f32 - once).abs() <= 1.0, "constant: {}", value(false));
    assert!(value(true) as f32 > once + 20.0, "incremental builds up: {}", value(true));
}

#[test]
fn smudge_with_sample_merged_drags_the_composite_onto_an_empty_layer() {
    use gimp_engine::command::LayerPosition;
    for format in [PixelFormat::RGBA8, PixelFormat::RGBA16, PixelFormat::RGBA_F32] {
        let value = |sample_merged| {
            let e = MemEngine::new();
            let (d, _) = doc_as(&e, format, 0.0, 1.0);
            let add = Command::AddLayer { doc: d, name: "Top".into(), kind: gimp_engine::LayerKind::Raster, at: LayerPosition::Top };
            let top = e.execute(add).unwrap().created_layers[0];
            stroke(&e, d, top, RetouchEffect::Smudge { rate: 90.0, flow: 0.0, no_erasing: false, sample_merged }, false, &[40.0, 60.0]);
            let flat = e.flatten(d).unwrap();
            let bpp = flat.data.len() / (100 * 40);
            flat.data[(20 * 100 + 52) * bpp..][..bpp].to_vec()
        };
        let white = value(false);
        assert_ne!(value(true), white, "{format:?}: the black half below is dragged onto the empty layer");
    }
}

/// 鏡射對稱:中心對稱的軸兩側結果相同。
#[test]
fn a_mirrored_dodge_stroke_changes_both_sides() {
    use gimp_engine::command::{DodgeBurnRange, Mirror};
    use gimp_engine::Engine;
    let e = gimp_engine_mem::MemEngine::new();
    let doc = e
        .execute(Command::NewDocument {
            size: gimp_engine::Size { w: 64, h: 32 },
            format: gimp_engine::PixelFormat::RGBA8,
            color_space: gimp_engine::ColorSpace::SRGB,
            blend_space: gimp_engine::BlendSpace::Linear,
            background: Some(gimp_engine::Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 }),
            resolution: gimp_engine::Resolution::default(),
            unit: gimp_engine::Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    let before = e.flatten(doc).unwrap().data;
    let brush = gimp_engine::command::BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
        mode: Default::default(),
        dynamics: gimp_engine::command::Dynamics::Off,
        mirror: Mirror { vertical: true, x: 32.0, ..Default::default() }, reflect: false, jitter: 0.0, force: 0.5, ramp: None,
        aspect_ratio: 0.0,
        angle: 0.0,
        brush: "round".into(),
        size: 8.0,
        hardness: 1.0,
        spacing: 0.1,
        opacity: 1.0,
        incremental: false,
        hard: false,
        color: gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
        erase: false,
    };
    let mut tx = e.transaction(doc, "Dodge").unwrap();
    tx.execute(Command::RetouchBegin { doc, layer, brush, effect: RetouchEffect::Dodge { range: DodgeBurnRange::Midtones, exposure: 50.0 } }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![gimp_engine::command::StrokeSample { pos: (10.0, 16.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 }] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    let after = e.flatten(doc).unwrap().data;
    let at = |data: &[u8], x: usize| data[(16 * 64 + x) * 4];
    assert!(at(&after, 10) > at(&before, 10));
    assert_eq!(at(&after, 10), at(&after, 53), "the copy lands on the other side of x = 32");
}

/// `brush-force` 是遮罩值的倍數(0.5 = 原遮罩),修飾工具的印章也要跟著。
#[test]
fn force_scales_the_retouch_mask() {
    let dodged = |force| {
        let e = MemEngine::new();
        let (d, l) = doc(&e, 0.5, 0.5);
        let brush = BrushSettings { hardness: 0.0, force, ..brush(21.0) };
        let mut tx = e.transaction(d, "Stroke").unwrap();
        tx.execute(Command::RetouchBegin { doc: d, layer: l, brush, effect: RetouchEffect::Dodge { range: DodgeBurnRange::Midtones, exposure: 100.0 } }).unwrap();
        let s = StrokeSample { pos: (50.0, 20.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
        tx.execute(Command::StrokeSegment { doc: d, samples: vec![s] }).unwrap();
        tx.execute(Command::StrokeEnd { doc: d }).unwrap();
        tx.commit().unwrap();
        px(&e, d, 56)[0]
    };
    let (weak, normal, strong) = (dodged(0.1), dodged(0.5), dodged(1.0));
    assert!(weak < normal && normal < strong, "halfway out of a soft brush: {weak} {normal} {strong}");
}

#[test]
fn symmetry_copies_the_retouch_stamps() {
    let e = MemEngine::new();
    let (doc, layer) = doc(&e, 0.5, 0.5);
    let mirror = gimp_engine::command::Mirror { vertical: true, x: 50.0, y: 20.0, ..Default::default() };
    let brush = BrushSettings { mirror, ..brush(9.0) };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::RetouchBegin { doc, layer, brush, effect: RetouchEffect::Dodge { range: DodgeBurnRange::Midtones, exposure: 50.0 } }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![StrokeSample { pos: (20.0, 20.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 }] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    assert!(px(&e, doc, 20)[0] > px(&e, doc, 50)[0], "the original stamp");
    assert_eq!(px(&e, doc, 80), px(&e, doc, 20), "the mirrored stamp");
}
