//! Edit > Copy / Paste:選取範圍複製、貼成浮動選取與新圖層、貼成新影像、取消貼上。

use gimp_engine::command::{LayerPatch, SelectionOp, SelectionShape};
use gimp_engine::{BlendMode, BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, PixelFormat, Rect, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

fn doc(e: &MemEngine) -> (DocId, LayerId) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 10, h: 10 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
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

const RED: [u8; 4] = [255, 0, 0, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];

// 剪貼簿是整個行程共用的,所以全部放在同一個測試裡,不會與別的測試互相干擾。
#[test]
fn copy_and_paste_variants() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    assert!(e.execute(Command::Paste { doc: d, floating: false, in_place: false }).is_err(), "empty clipboard");
    assert!(e.execute(Command::PasteAsNewImage).is_err());
    let select = |rect| e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(rect) }).unwrap();
    // 紅色 4×2 方塊在 (1,1),複製它。
    select(Rect::new(1, 1, 4, 2));
    e.execute(Command::Fill { doc: d, layer: l, color: Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 } }).unwrap();
    e.execute(Command::Copy { doc: d, layer: l }).unwrap();
    assert_eq!(e.document(d).unwrap().layers.len(), 1, "copy changes nothing");
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();

    // 貼成新圖層,置中(10-4)/2 = 3、(10-2)/2 = 4;Undo 一步回復。
    let out = e.execute(Command::Paste { doc: d, floating: false, in_place: false }).unwrap();
    assert_eq!(out.created_layers.len(), 1);
    assert_eq!(e.document(d).unwrap().layers.len(), 2);
    assert_eq!(px(&e, d, 3, 4), RED);
    assert_eq!(px(&e, d, 6, 5), RED);
    assert_eq!(px(&e, d, 7, 4), WHITE);
    e.undo(d).unwrap();
    assert_eq!(e.document(d).unwrap().layers.len(), 1);

    // 貼成浮動選取(原位):取消 = 整個丟掉,圖層回到只剩一層。
    e.execute(Command::Paste { doc: d, floating: true, in_place: true }).unwrap();
    assert_eq!(e.document(d).unwrap().layers.len(), 2);
    let err = e.execute(Command::Paste { doc: d, floating: true, in_place: true }).unwrap_err();
    assert!(err.to_string().contains("floating selection already exists"), "{err}");
    e.execute(Command::CancelFloating { doc: d }).unwrap();
    assert_eq!(e.document(d).unwrap().layers.len(), 1);
    // 再貼一次並錨定:紅色疊回原圖層的 (1,1)。先把原處清成白色確認是貼上造成的。
    select(Rect::new(1, 1, 4, 2));
    e.execute(Command::Fill { doc: d, layer: l, color: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } }).unwrap();
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    assert_eq!(px(&e, d, 1, 1), WHITE);
    e.execute(Command::Paste { doc: d, floating: true, in_place: true }).unwrap();
    e.execute(Command::AnchorFloating { doc: d }).unwrap();
    assert_eq!(px(&e, d, 1, 1), RED);
    assert_eq!(px(&e, d, 5, 1), WHITE);

    // 貼成新影像:大小 = 複製的範圍。
    let n = e.execute(Command::PasteAsNewImage).unwrap().created_docs[0];
    let info = e.document(n).unwrap();
    assert_eq!((info.size.w, info.size.h), (4, 2));
    assert_eq!(px(&e, n, 0, 0), RED);
    assert_eq!(px(&e, n, 3, 1), RED);
    copy_without_selection_takes_the_whole_layer(&e);
}

/// 沒有選取時複製整層。
fn copy_without_selection_takes_the_whole_layer(e: &MemEngine) {
    let (d, l) = doc(e);
    e.execute(Command::Copy { doc: d, layer: l }).unwrap();
    let n = e.execute(Command::PasteAsNewImage).unwrap().created_docs[0];
    assert_eq!((e.document(n).unwrap().size.w, e.document(n).unwrap().size.h), (10, 10));
}

#[test]
fn a_floating_layer_keeps_the_focus_and_anchors_with_its_mode() {
    let e = MemEngine::new();
    let gray = Rgba { r: 128.0 / 255.0, g: 128.0 / 255.0, b: 128.0 / 255.0, a: 1.0 };
    let d = e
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
        .unwrap()
        .created_docs[0];
    let bottom = e.document(d).unwrap().layers[0].id;
    e.execute(Command::Copy { doc: d, layer: bottom }).unwrap();
    e.execute(Command::Paste { doc: d, floating: true, in_place: true }).unwrap();
    let float = e.document(d).unwrap().active_layer.unwrap();
    e.execute(Command::SetActiveLayer { doc: d, layer: bottom }).unwrap();
    assert_eq!(e.document(d).unwrap().active_layer, Some(float), "the floating selection stays active");
    e.execute(Command::SetLayer { doc: d, layer: float, patch: LayerPatch { blend: Some(BlendMode::Multiply), ..Default::default() } }).unwrap();
    e.execute(Command::AnchorFloating { doc: d }).unwrap();
    // 線性光相乘:0.2158² → 編碼 61。
    assert_eq!(e.flatten(d).unwrap().data[..4], [61, 61, 61, 255]);
}
