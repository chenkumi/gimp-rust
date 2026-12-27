//! 噴槍(`gimpairbrush.c`):每個印章的覆蓋率乘上流量,同一筆內累積。

use gimp_engine::command::{BrushSettings, StrokeSample};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

fn doc(e: &MemEngine) -> (DocId, LayerId) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 40, h: 40 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    (doc, layer)
}

/// 9 px 硬筆刷的黑色噴槍,原地蓋 `stamps` 次;回傳中心的紅色值。
fn dark(flow: f32, opacity: f32, stamps: usize) -> u8 {
    let e = MemEngine::new();
    let (d, layer) = doc(&e);
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
        mode: Default::default(),
        dynamics: Default::default(),
        mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
        aspect_ratio: 0.0,
        angle: 0.0,
        brush: "round".into(),
        size: 9.0,
        hardness: 1.0,
        spacing: 0.1,
        opacity,
        incremental: false,
        hard: false,
        color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
        erase: false,
    };
    let mut tx = e.transaction(d, "Airbrush").unwrap();
    tx.execute(Command::AirbrushBegin { doc: d, layer, brush, flow }).unwrap();
    let s = StrokeSample { pos: (20.0, 20.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
    tx.execute(Command::StrokeSegment { doc: d, samples: vec![s] }).unwrap();
    for _ in 1..stamps {
        tx.execute(Command::StrokeStamp { doc: d }).unwrap();
    }
    tx.execute(Command::StrokeEnd { doc: d }).unwrap();
    tx.commit().unwrap();
    e.flatten(d).unwrap().data[(20 * 40 + 20) * 4]
}

#[test]
fn flow_builds_up_with_every_stamp_and_opacity_caps_the_result() {
    // m += (1 − m) × flow:n 次後的覆蓋率是 1 − (1 − flow)ⁿ。
    for n in [1, 3, 10] {
        let want = 255.0 * 0.9f32.powi(n);
        assert!((dark(0.1, 1.0, n as usize) as f32 - want).abs() <= 1.0, "{n} stamps: {} != {want}", dark(0.1, 1.0, n as usize));
    }
    assert!((dark(0.5, 0.5, 20) as f32 - 127.5).abs() <= 1.0, "opacity: {}", dark(0.5, 0.5, 20));
}

/// `gimpoperationantierase.c`:`a + (1 − a) × 覆蓋率`,顏色不動。
#[test]
fn anti_erase_brings_back_what_the_eraser_took() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e);
    let brush = |erase, opacity| BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
        mode: Default::default(),
        dynamics: Default::default(),
        mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
        aspect_ratio: 0.0,
        angle: 0.0,
        brush: "round".into(),
        size: 9.0,
        hardness: 1.0,
        spacing: 0.1,
        opacity,
        incremental: false,
        hard: false,
        color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
        erase,
    };
    // A background layer has no alpha channel to erase.
    e.execute(Command::AddAlphaChannel { doc: d, layer }).unwrap();
    let stroke = |begin: Command| {
        let mut tx = e.transaction(d, "Erase").unwrap();
        tx.execute(begin).unwrap();
        let s = StrokeSample { pos: (20.0, 20.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
        tx.execute(Command::StrokeSegment { doc: d, samples: vec![s] }).unwrap();
        tx.execute(Command::StrokeEnd { doc: d }).unwrap();
        tx.commit().unwrap();
        let px = &e.flatten(d).unwrap().data[(20 * 40 + 20) * 4..][..4];
        [px[0], px[3]]
    };
    assert_eq!(stroke(Command::StrokeBegin { doc: d, layer, brush: brush(true, 1.0) })[1], 0);
    let half = stroke(Command::AntiEraseBegin { doc: d, layer, brush: brush(false, 0.5) });
    assert_eq!(half, [255, 128], "the white is still there");
    assert_eq!(stroke(Command::AntiEraseBegin { doc: d, layer, brush: brush(false, 1.0) }), [255, 255]);
}
