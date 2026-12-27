//! 濾鏡補上的 GEGL 參數。

use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, PixelFormat, ProcedureCall, Rect, Resolution, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

/// 16×16 的直條漸層:紅通道 = x·16。
fn doc(e: &MemEngine) -> (DocId, LayerId) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 16, h: 16 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    for x in 0..16 {
        e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(x, 0, 1, 16)) }).unwrap();
        e.execute(Command::Fill { doc, layer, color: Rgba { r: (x * 16) as f32 / 255.0, g: 0.0, b: 0.0, a: 1.0 } }).unwrap();
    }
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    (doc, layer)
}

fn run(e: &MemEngine, doc: DocId, layer: LayerId, name: &str, args: &[(&str, Value)]) -> Vec<u8> {
    let filter = ProcedureCall { name: name.into(), args: args.iter().map(|(k, v)| (k.to_string(), v.clone())).collect() };
    e.execute(Command::ApplyFilter { doc, layer, filter, region: None }).unwrap();
    let out = e.flatten(doc).unwrap().data;
    e.undo(doc).unwrap();
    out
}

#[test]
fn the_added_properties_change_the_result() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    let at = |v: &[u8], x: usize, y: usize| v[(y * 16 + x) * 4..][..4].to_vec();
    let green = Value::Color(Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 });
    let f = Value::Float;
    let i = Value::Int;

    // Apply Lens:鏡片外(四角)是背景色。
    let out = run(&e, d, l, "gimp:apply-lens", &[("background-color", green.clone())]);
    assert_eq!(at(&out, 0, 0), [0, 255, 0, 255], "apply lens background");

    // Perlin:`zoff` 不小於 0 走三維雜訊。
    let flat = run(&e, d, l, "gimp:perlin-noise", &[]);
    assert_ne!(flat, run(&e, d, l, "gimp:perlin-noise", &[("zoff", f(0.5))]), "3-D perlin noise");

    // 自訂寬高等於圖層大小時和預設相同,不同大小時結果不同。
    for name in ["gimp:sinus", "gimp:spiral", "gimp:diffraction-patterns", "gimp:noise-solid"] {
        let plain = run(&e, d, l, name, &[]);
        assert_eq!(plain, run(&e, d, l, name, &[("width", i(16)), ("height", i(16))]), "{name} at the layer size");
        assert_ne!(plain, run(&e, d, l, name, &[("width", i(64)), ("height", i(48))]), "{name} at a custom size");
    }

    // Recursive Transform:第二個變形與 fade color 都會進結果。
    let one = run(&e, d, l, "gimp:recursive-transform", &[("zoom", f(50.0))]);
    let two = run(&e, d, l, "gimp:recursive-transform", &[("zoom", f(50.0)), ("transforms", i(2)), ("x2", f(4.0))]);
    assert_ne!(one, two, "a second transform");
    assert_ne!(one, run(&e, d, l, "gimp:recursive-transform", &[("zoom", f(50.0)), ("fade-color", green)]), "fade color");

    // Median Blur:高精度在 8 位元圖上和量化版本相同。
    let median = run(&e, d, l, "gimp:median-blur", &[]);
    assert_eq!(median, run(&e, d, l, "gimp:median-blur", &[("high-precision", Value::Bool(true))]), "median precision");
}

#[test]
fn equalize_takes_its_histogram_from_the_selection() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    // 只選左邊兩欄(紅 0 與 16):直方圖只有這兩個值,16 是累積 100% → 255。
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 2, 16)) }).unwrap();
    e.execute(Command::ApplyFilter { doc: d, layer: l, filter: ProcedureCall::new("gimp:equalize"), region: None }).unwrap();
    let out = e.flatten(d).unwrap().data;
    assert_eq!([out[0], out[4], out[8]], [128, 255, 32], "selected pixels stretched, the rest untouched");
}
