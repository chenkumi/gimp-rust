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
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::Black) }).unwrap();
    assert!(has_mask());
    assert!(e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::White) }).is_err(), "only one mask");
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
    e.execute(Command::Fill { doc: d, layer: l, color: Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 } }).unwrap();
    select(&e, d, SelectionShape::None);
    assert_eq!(px(&e, d, 0, 0), [0, 0, 255, 255]);
    assert_eq!(px(&e, d, 7, 0), CLEAR);

    // 變形類運算會重建分塊,還不會處理遮罩:拒絕,而不是默默丟掉。
    assert!(e.execute(Command::Flip { doc: d, layer: l, horizontal: true }).is_err());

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
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: None }).unwrap();
    assert!(!has_mask());
    assert_eq!(px(&e, d, 7, 0), RED);
}

#[test]
fn masks_start_from_white_selection_or_alpha() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::White) }).unwrap();
    assert_eq!(px(&e, d, 5, 2), RED);
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: None }).unwrap();
    // 從選取:選取外看不見;沒有選取時是黑的(GIMP 同)。
    select(&e, d, SelectionShape::Rect(Rect::new(2, 0, 3, 4)));
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::FromSelection) }).unwrap();
    assert_eq!(px(&e, d, 1, 0), CLEAR);
    assert_eq!(px(&e, d, 2, 0), RED);
    assert_eq!(px(&e, d, 5, 0), CLEAR);
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: None }).unwrap();
    select(&e, d, SelectionShape::None);
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::FromSelection) }).unwrap();
    assert_eq!(px(&e, d, 2, 0), CLEAR, "an empty selection makes an empty mask");
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: None }).unwrap();
    // 從 Alpha:沒有 Alpha 色版的圖層整層不透明 = 白。
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::FromLayerAlpha) }).unwrap();
    assert_eq!(px(&e, d, 7, 3), RED);
}

#[test]
fn masks_survive_an_xcf_round_trip() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::Black) }).unwrap();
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
fn masks_work_in_16_bit_images_but_are_not_saved_there_yet() {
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
    e.execute(Command::SetLayerMask { doc: d, layer: l, mask: Some(MaskInit::Black) }).unwrap();
    assert_eq!(alpha(0), 0);
    select(&e, d, SelectionShape::Rect(Rect::new(0, 0, 2, 4)));
    e.execute(Command::FillMask { doc: d, layer: l, value: 128 }).unwrap();
    assert!((alpha(0) as i32 - 128 * 257).abs() <= 257, "{}", alpha(0));
    assert_eq!(alpha(3), 0);
    let path = std::env::temp_dir().join(format!("gimp-rust-mask16-{}.xcf", std::process::id()));
    assert!(e.execute(Command::SaveDocument { doc: d, path: path.clone() }).is_err());
    std::fs::remove_file(&path).ok();
}
