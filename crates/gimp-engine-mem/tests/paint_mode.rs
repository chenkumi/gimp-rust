//! 繪圖模式:union 合成與各模式的混合空間(`gimp-layer-modes.c`、`gimpoperationbehind.c`)。

use gimp_engine::BlendMode;
use gimp_engine::command::{BrushSettings, Dynamics, PaintMode, StrokeSample, WandOptions};
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

/// 在灰底(或透明底)上以 `mode` 畫一筆純色,回傳筆心的像素。
fn painted(background: Option<f32>, mode: PaintMode, ink: f32) -> [u8; 4] {
    let e = MemEngine::new();
    let gray = |v| Rgba { r: v, g: v, b: v, a: 1.0 };
    let created = e
        .execute(Command::NewDocument {
            size: Size { w: 40, h: 40 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: background.map(gray),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap();
    let (doc, layer) = (created.created_docs[0], e.document(created.created_docs[0]).unwrap().layers[0].id);
    let brush = BrushSettings {
        mode,
        dynamics: Default::default(),
        mirror: Default::default(),
        aspect_ratio: 0.0,
        angle: 0.0,
        brush: "round".into(),
        size: 20.0,
        hardness: 1.0,
        spacing: 0.1,
        color: gray(ink),
        erase: false,
        opacity: 1.0,
        incremental: false,
        hard: true,
    };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
    let s = StrokeSample { pos: (20.0, 20.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
    tx.execute(Command::StrokeSegment { doc, samples: vec![s] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    let flat = e.flatten(doc).unwrap();
    let i = (20 * 40 + 20) * 4;
    flat.data[i..i + 4].try_into().unwrap()
}

#[test]
fn multiply_is_linear_and_screen_is_perceptual() {
    // 編碼值 128 的線性值是 0.2158:相乘 0.0466 → 編碼 61。
    assert_eq!(painted(Some(128.0 / 255.0), PaintMode::Blend(BlendMode::Multiply), 128.0 / 255.0)[0], 61);
    // Screen 在編碼值上算:1 - (1 - 0.502)² = 0.752 → 192。
    assert_eq!(painted(Some(128.0 / 255.0), PaintMode::Blend(BlendMode::Screen), 128.0 / 255.0)[0], 192);
}

#[test]
fn behind_only_fills_what_is_transparent_and_union_keeps_the_ink() {
    assert_eq!(painted(Some(1.0), PaintMode::Behind, 0.0), [255, 255, 255, 255]);
    assert_eq!(painted(None, PaintMode::Behind, 0.0), [0, 0, 0, 255]);
    assert_eq!(painted(None, PaintMode::Blend(BlendMode::Multiply), 1.0), [255, 255, 255, 255], "no backdrop: the source colour");
}

#[test]
fn bucket_fill_takes_the_mode() {
    let e = MemEngine::new();
    let gray = Rgba { r: 128.0 / 255.0, g: 128.0 / 255.0, b: 128.0 / 255.0, a: 1.0 };
    let created = e
        .execute(Command::NewDocument {
            size: Size { w: 8, h: 8 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(gray),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap();
    let doc = created.created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::BucketFill { doc, layer, at: None, color: gray, opacity: 1.0, options: WandOptions::default(), mode: PaintMode::Blend(BlendMode::Multiply) }).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data[0], 61);
}

#[test]
fn opacity_dynamics_cap_the_whole_stroke() {
    let e = MemEngine::new();
    let created = e
        .execute(Command::NewDocument {
            size: Size { w: 60, h: 40 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: None,
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap();
    let doc = created.created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    let brush = BrushSettings {
        mode: PaintMode::Normal,
        dynamics: Dynamics::PressureOpacity,
        mirror: Default::default(),
        aspect_ratio: 0.0,
        angle: 0.0,
        brush: "round".into(),
        size: 20.0,
        hardness: 1.0,
        spacing: 0.1,
        color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
        erase: false,
        opacity: 1.0,
        incremental: false,
        hard: true,
    };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
    for x in [20.0, 40.0] {
        // 曲線的控制點:壓力 0.277533 → 不透明度 0.14359。
        let s = StrokeSample { pos: (x, 20.0), pressure: 0.277533, tilt: (0.0, 0.0), time_ms: 0 };
        tx.execute(Command::StrokeSegment { doc, samples: vec![s] }).unwrap();
    }
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    // 印章大量重疊,仍停在上限。
    assert_eq!(e.flatten(doc).unwrap().data[(20 * 60 + 30) * 4 + 3], 37);
}
