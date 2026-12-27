//! 圖層遮罩:新增(四種初始內容)、合成、停用 / 顯示、填滿、套用、刪除、轉成選取、Undo。

use gimp_engine::command::{MaskInit, SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, PixelFormat, Rect, Rgba, Size};
use gimp_engine_mem::MemEngine;

fn doc(e: &MemEngine) -> (DocId, LayerId) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 8, h: 4 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }),
            resolution: Default::default(),
            unit: Default::default(),
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    (doc, e.document(doc).unwrap().layers[0].id)
}

fn px(e: &MemEngine, doc: DocId, x: u32, y: u32) -> [u8; 4] {
    let flat = e.flatten(doc).unwrap();
    let i = ((y * flat.size.w + x) * 4) as usize;
    flat.data[i..i + 4].try_into().unwrap()
}

fn select(e: &MemEngine, d: DocId, shape: SelectionShape) {
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape }).unwrap();
}

const RED: [u8; 4] = [255, 0, 0, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];

#[test]
fn a_mask_hides_shows_applies_and_converts_to_a_selection() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    let has_mask = || e.document(d).unwrap().layers[0].has_mask;
    assert!(e.execute(Command::FillMask { doc: d, layer: l, value: 255 }).is_err(), "no mask yet");

    // 黑色遮罩:整層看不見;填入選取範圍(左半邊)的白色後,左半邊出現。
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::Black), invert: false }).unwrap();
    assert!(has_mask());
    assert!(e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::White), invert: false }).is_err(), "only one mask");
    assert_eq!(px(&e, d, 0, 0), CLEAR);
    select(&e, d, SelectionShape::Rect(Rect::new(0, 0, 4, 4)));
    e.execute(Command::FillMask { doc: d, layer: l, value: 255 }).unwrap();
    select(&e, d, SelectionShape::None);
    assert_eq!(px(&e, d, 3, 1), RED);
    assert_eq!(px(&e, d, 4, 1), CLEAR);

    // 顯示遮罩:灰階;停用:圖層完全可見。
    e.execute(Command::SetMaskState { doc: d, layer: l, show: Some(true), edit: None, apply: None }).unwrap();
    assert_eq!(px(&e, d, 0, 0), [255, 255, 255, 255]);
    assert_eq!(px(&e, d, 7, 0), [0, 0, 0, 255]);
    e.execute(Command::SetMaskState { doc: d, layer: l, show: Some(false), edit: None, apply: Some(false) }).unwrap();
    assert_eq!(px(&e, d, 7, 0), RED);
    e.execute(Command::SetMaskState { doc: d, layer: l, show: None, edit: None, apply: Some(true) }).unwrap();

    // 遮罩轉成選取:左半邊;選取內填色只影響那裡。
    select(&e, d, SelectionShape::FromLayerMask(l));
    // 編輯目標是遮罩時填色畫在遮罩上(GIMP 的 `gimp_drawable_edit_fill` 對編輯目標);這裡要填圖層的像素。
    e.execute(Command::SetMaskState { doc: d, layer: l, show: None, edit: Some(false), apply: None }).unwrap();
    e.execute(Command::Fill { doc: d, layer: l, color: Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 } }).unwrap();
    select(&e, d, SelectionShape::None);
    assert_eq!(px(&e, d, 0, 0), [0, 0, 255, 255]);
    assert_eq!(px(&e, d, 7, 0), CLEAR);

    // 翻轉:遮罩跟著圖層一起翻(左半邊的藍色換到右半邊)。
    e.execute(Command::Flip { doc: d, layer: l, horizontal: true }).unwrap();
    assert_eq!(px(&e, d, 7, 0), [0, 0, 255, 255]);
    assert_eq!(px(&e, d, 0, 0), CLEAR);
    e.execute(Command::Flip { doc: d, layer: l, horizontal: true }).unwrap();
    assert_eq!(px(&e, d, 0, 0), [0, 0, 255, 255]);

    // 套用:遮罩乘進 Alpha 後移除,外觀不變、圖層有了 Alpha 色版。
    e.execute(Command::ApplyLayerMask { doc: d, layer: l }).unwrap();
    assert!(!has_mask());
    assert!(e.document(d).unwrap().layers[0].has_alpha);
    assert_eq!(px(&e, d, 0, 0), [0, 0, 255, 255]);
    assert_eq!(px(&e, d, 7, 0), CLEAR);
    // Undo 一步:遮罩回來,外觀不變。
    e.undo(d).unwrap();
    assert!(has_mask());
    assert_eq!(px(&e, d, 7, 0), CLEAR);

    // 刪除:圖層完整顯示(右半邊從未被填色,仍是紅色像素,只是之前被遮罩藏住)。
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: None, invert: false }).unwrap();
    assert!(!has_mask());
    assert_eq!(px(&e, d, 7, 0), RED);
}

#[test]
fn masks_start_from_white_selection_or_alpha() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::White), invert: false }).unwrap();
    assert_eq!(px(&e, d, 5, 2), RED);
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: None, invert: false }).unwrap();
    // 從選取:選取外看不見;沒有選取時是黑的(GIMP 同)。
    select(&e, d, SelectionShape::Rect(Rect::new(2, 0, 3, 4)));
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::FromSelection), invert: false }).unwrap();
    assert_eq!(px(&e, d, 1, 0), CLEAR);
    assert_eq!(px(&e, d, 2, 0), RED);
    assert_eq!(px(&e, d, 5, 0), CLEAR);
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: None, invert: false }).unwrap();
    select(&e, d, SelectionShape::None);
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::FromSelection), invert: false }).unwrap();
    assert_eq!(px(&e, d, 2, 0), CLEAR, "an empty selection makes an empty mask");
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: None, invert: false }).unwrap();
    // 從 Alpha:沒有 Alpha 色版的圖層整層不透明 = 白。
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::FromLayerAlpha), invert: false }).unwrap();
    assert_eq!(px(&e, d, 7, 3), RED);
}

#[test]
fn masks_survive_an_xcf_round_trip() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::Black), invert: false }).unwrap();
    select(&e, d, SelectionShape::Rect(Rect::new(1, 1, 3, 2)));
    e.execute(Command::FillMask { doc: d, layer: l, value: 255 }).unwrap();
    select(&e, d, SelectionShape::None);
    e.execute(Command::SetMaskState { doc: d, layer: l, show: None, edit: Some(false), apply: None }).unwrap();
    let path = std::env::temp_dir().join(format!("gimp-rust-mask-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
    let n = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    std::fs::remove_file(&path).ok();
    let info = e.document(n).unwrap();
    let layer = &info.layers[0];
    assert!(layer.has_mask && layer.mask_apply && !layer.mask_edit && !layer.mask_show);
    assert_eq!(px(&e, n, 0, 0), CLEAR);
    assert_eq!(px(&e, n, 1, 1), RED);
    assert_eq!(px(&e, n, 3, 2), RED);
    assert_eq!(px(&e, n, 4, 2), CLEAR);
}

#[test]
fn masks_work_and_round_trip_in_16_bit_images() {
    let e = MemEngine::new();
    let d = e
        .execute(Command::NewDocument {
            size: Size { w: 4, h: 4 },
            format: PixelFormat::RGBA16,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 }),
            resolution: Default::default(),
            unit: Default::default(),
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let l = e.document(d).unwrap().layers[0].id;
    let alpha = |x: usize| {
        let f = e.flatten(d).unwrap();
        u16::from_le_bytes([f.data[x * 8 + 6], f.data[x * 8 + 7]])
    };
    assert_eq!(alpha(0), 65535);
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::Black), invert: false }).unwrap();
    assert_eq!(alpha(0), 0);
    select(&e, d, SelectionShape::Rect(Rect::new(0, 0, 2, 4)));
    e.execute(Command::FillMask { doc: d, layer: l, value: 128 }).unwrap();
    assert!((alpha(0) as i32 - 128 * 257).abs() <= 257, "{}", alpha(0));
    assert_eq!(alpha(3), 0);
    let path = std::env::temp_dir().join(format!("gimp-rust-mask16-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
    let n = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    std::fs::remove_file(&path).ok();
    assert!(e.document(n).unwrap().layers[0].has_mask);
    let f = e.flatten(n).unwrap();
    let a = |x: usize| u16::from_le_bytes([f.data[x * 8 + 6], f.data[x * 8 + 7]]);
    assert!((a(0) as i32 - 128 * 257).abs() <= 257 && a(3) == 0, "{} {}", a(0), a(3));
}

#[test]
fn geometry_and_merges_carry_the_mask() {
    let e = MemEngine::new();
    let (d, l) = doc(&e); // 8×4
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::Black), invert: false }).unwrap();
    select(&e, d, SelectionShape::Rect(Rect::new(0, 0, 4, 4)));
    e.execute(Command::FillMask { doc: d, layer: l, value: 255 }).unwrap();
    select(&e, d, SelectionShape::None);
    // 旋轉圖層 180°:可見的一半換到右邊。
    e.execute(Command::RotateLayer { doc: d, layer: l, rotation: gimp_engine::Rotation::Half }).unwrap();
    assert_eq!(px(&e, d, 7, 3), RED);
    assert_eq!(px(&e, d, 0, 0), CLEAR);
    // 旋轉整張影像 90°(8×4 → 4×8):遮罩跟著轉,可見區仍是原本那一半。
    e.execute(Command::RotateImage { doc: d, rotation: gimp_engine::Rotation::Cw90 }).unwrap();
    let visible = (0..8).filter(|&y| px(&e, d, 0, y) == RED).count();
    assert_eq!(visible, 4);
    assert_eq!(px(&e, d, 0, 0), CLEAR);
    // 縮放圖層的畫布(右下加 2 欄):遮罩範圍跟著延伸,新增部分是透明。
    e.execute(Command::ResizeLayer { doc: d, layer: l, size: Size { w: 6, h: 8 }, offset: gimp_engine::Point { x: 0, y: 0 }, fill: None }).unwrap();
    assert_eq!(e.document(d).unwrap().layers[0].size, Size { w: 6, h: 8 });
    assert_eq!((0..8).filter(|&y| px(&e, d, 0, y) == RED).count(), 4, "the old mask still lines up");
    // 與下層合併:結果沒有遮罩,外觀不變。
    e.execute(Command::AddLayer { doc: d, name: "bg".into(), kind: gimp_engine::LayerKind::Raster, at: gimp_engine::command::LayerPosition::Top }).unwrap();
    let top = e.document(d).unwrap().layers[0].id;
    e.execute(Command::MoveLayer { doc: d, layer: top, to: gimp_engine::command::LayerPosition::Below(l) }).unwrap();
    let before: Vec<[u8; 4]> = (0..8).map(|y| px(&e, d, 0, y)).collect();
    e.execute(Command::MergeDown { doc: d, layer: l }).unwrap();
    assert!(e.document(d).unwrap().layers.iter().all(|x| !x.has_mask));
    let after: Vec<[u8; 4]> = (0..8).map(|y| px(&e, d, 0, y)).collect();
    assert_eq!(before, after);
}

fn paint(e: &MemEngine, d: DocId, l: LayerId, color: Rgba, erase: bool, x: f32) {
    use gimp_engine::command::{BrushSettings, StrokeSample};
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
        mode: Default::default(),
        dynamics: Default::default(),
        mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
        aspect_ratio: 0.0,
        angle: 0.0,
        brush: "round".into(),
        size: 3.0,
        hardness: 1.0,
        spacing: 0.1,
        opacity: 1.0,
        incremental: false,
        hard: true,
        color,
        erase,
    };
    let mut tx = e.transaction(d, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc: d, layer: l, brush }).unwrap();
    let at = |x: f32| StrokeSample { pos: (x, 2.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
    tx.execute(Command::StrokeSegment { doc: d, samples: vec![at(x)] }).unwrap();
    tx.execute(Command::StrokeEnd { doc: d }).unwrap();
    tx.commit().unwrap();
}

#[test]
fn the_brush_paints_the_mask_when_it_is_the_edit_target() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::Black), invert: false }).unwrap();
    // 白色畫在遮罩上:圖層在那裡出現,圖層本身的像素沒被畫。
    paint(&e, d, l, Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, false, 4.0);
    assert_eq!(px(&e, d, 4, 2), RED);
    assert_eq!(px(&e, d, 0, 2), CLEAR);
    // 橡皮擦在遮罩上 = 畫黑:圖層又被藏起來。
    paint(&e, d, l, Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, true, 4.0);
    assert_eq!(px(&e, d, 4, 2), CLEAR);
    // 編輯目標改回圖層:筆刷畫在圖層上(遮罩不動,所以仍看不到)。
    e.execute(Command::SetMaskState { doc: d, layer: l, show: None, edit: Some(false), apply: None }).unwrap();
    paint(&e, d, l, Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 }, false, 4.0);
    assert_eq!(px(&e, d, 4, 2), CLEAR);
    e.execute(Command::SetMaskState { doc: d, layer: l, show: None, edit: None, apply: Some(false) }).unwrap();
    assert_eq!(px(&e, d, 4, 2), [0, 255, 0, 255]);
}

#[test]
fn masks_round_trip_in_float_images() {
    for (format, name) in [(PixelFormat::RGBA_F32, "f32"), (PixelFormat::new(gimp_engine::ColorModel::Rgb, gimp_engine::Precision::F16, gimp_engine::AlphaMode::Straight), "f16")] {
        let e = MemEngine::new();
        let d = e
            .execute(Command::NewDocument {
                size: Size { w: 4, h: 4 },
                format,
                color_space: ColorSpace::LINEAR_SRGB,
                blend_space: BlendSpace::Linear,
                background: Some(Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 }),
                resolution: Default::default(),
                unit: Default::default(),
                icc_profile: None,
            })
            .unwrap()
            .created_docs[0];
        let l = e.document(d).unwrap().layers[0].id;
        e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::Black), invert: false }).unwrap();
        select(&e, d, SelectionShape::Rect(Rect::new(0, 0, 2, 4)));
        e.execute(Command::FillMask { doc: d, layer: l, value: 255 }).unwrap();
        let path = std::env::temp_dir().join(format!("gimp-rust-mask-{name}-{}.xcf", std::process::id()));
        e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
        let n = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
        std::fs::remove_file(&path).ok();
        assert!(e.document(n).unwrap().layers[0].has_mask, "{name}");
        let alpha = |doc: DocId, x: usize| {
            let f = e.flatten(doc).unwrap();
            f32::from_le_bytes(f.data[x * 16 + 12..x * 16 + 16].try_into().unwrap())
        };
        assert!(alpha(n, 0) > 0.99 && alpha(n, 3) < 0.01, "{name}: {} {}", alpha(n, 0), alpha(n, 3));
    }
}
