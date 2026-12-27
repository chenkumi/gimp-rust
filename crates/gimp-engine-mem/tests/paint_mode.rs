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
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
        mode,
        dynamics: Default::default(),
        mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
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
    e.execute(Command::BucketFill { doc, layer, at: None, also: Vec::new(), color: gray, opacity: 1.0, options: WandOptions::default(), mode: PaintMode::Blend(BlendMode::Multiply), border: None }).unwrap();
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
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
        mode: PaintMode::Normal,
        dynamics: Dynamics::PressureOpacity,
        mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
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

/// 油漆桶拖曳:各起點的區域取聯集後只填一次,落在已填區域裡的起點不重複上色。
#[test]
fn bucket_fill_with_more_seeds_fills_their_union_once() {
    let e = MemEngine::new();
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    let created = e
        .execute(Command::NewDocument {
            size: Size { w: 9, h: 3 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(white),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap();
    let doc = created.created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    // 中間一條黑線把畫面分成左右兩區。
    e.execute(Command::Select { doc, shape: gimp_engine::command::SelectionShape::Rect(gimp_engine::Rect::new(4, 0, 1, 3)), op: gimp_engine::command::SelectionOp::Replace }).unwrap();
    e.execute(Command::BucketFill { doc, layer, at: None, also: Vec::new(), color: black, opacity: 1.0, options: WandOptions::default(), mode: Default::default(), border: None }).unwrap();
    e.execute(Command::Select { doc, shape: gimp_engine::command::SelectionShape::None, op: gimp_engine::command::SelectionOp::Replace }).unwrap();
    let at = gimp_engine::Point { x: 0, y: 0 };
    let also = vec![gimp_engine::Point { x: 1, y: 0 }, gimp_engine::Point { x: 8, y: 0 }];
    e.execute(Command::BucketFill { doc, layer, at: Some(at), also, color: black, opacity: 0.5, options: WandOptions::default(), mode: Default::default(), border: None }).unwrap();
    let data = e.flatten(doc).unwrap().data;
    assert_eq!(data[0], data[8 * 4], "both areas are filled");
    assert!(data[0] > 100 && data[0] < 255, "filled once, at half opacity: {}", data[0]);
}

/// 在透明的 80×80 上用軟邊圓筆畫一條水平線,回傳整張攤平圖。
fn line(change: impl FnOnce(&mut BrushSettings)) -> Vec<u8> {
    let e = MemEngine::new();
    let created = e
        .execute(Command::NewDocument {
            size: Size { w: 80, h: 80 },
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
    let mut brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
        mode: PaintMode::Normal,
        dynamics: Dynamics::Off,
        mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
        aspect_ratio: 0.0,
        angle: 0.0,
        brush: "round".into(),
        size: 10.0,
        hardness: 0.2,
        spacing: 0.1,
        color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
        erase: false,
        opacity: 1.0,
        incremental: false,
        hard: false,
    };
    change(&mut brush);
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
    let samples = [20.0, 60.0].map(|x| StrokeSample { pos: (x, 40.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 });
    tx.execute(Command::StrokeSegment { doc, samples: samples.to_vec() }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    e.flatten(doc).unwrap().data.to_vec()
}

#[test]
fn force_colour_output_and_jitter_change_the_dabs() {
    use gimp_engine::command::CustomDynamics;
    let at = |d: &[u8], x: usize, y: usize| -> [u8; 4] { d[(y * 80 + x) * 4..][..4].try_into().unwrap() };
    let plain = line(|_| {});
    let forced = line(|b| b.force = 1.0);
    assert!(at(&forced, 40, 44)[3] > at(&plain, 40, 44)[3], "force 1 doubles the mask");
    assert!(line(|b| b.force = 0.0).iter().all(|&v| v == 0));

    // 壓力 1 → 漸層的最後一色。
    let mut c = CustomDynamics::default();
    c.inputs[CustomDynamics::COLOR] = CustomDynamics::PRESSURE;
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let blue = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
    let colored = line(|b| (b.dynamics, b.ramp) = (Dynamics::Custom(c), Some([red, blue].into())));
    assert_eq!(at(&colored, 40, 40)[..3], [0, 0, 255]);

    // 抖動讓印章離開直線;沒有抖動時線外是透明的。
    let painted = |d: &[u8], y: usize| (0..80).any(|x| at(d, x, y)[3] > 0);
    assert!(!painted(&plain, 25));
    assert!((0..34).any(|y| painted(&line(|b| b.jitter = 4.0), y)));
}
