//! Add Layer Mask 的灰階副本、通道、Alpha 轉移與反相(`gimp_layer_create_mask`)。

use gimp_engine::command::{MaskInit, SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Rect, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn the_new_mask_kinds_and_invert() {
    let e = MemEngine::new();
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 0.5 };
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 64, h: 64 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(red), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    // 遮罩的值:顯示遮罩後攤平的第一個分量。
    let value = |init: MaskInit, invert: bool, x: usize| {
        e.execute(Command::SetLayerMask { doc, layer, mask: Some(init), invert }).unwrap();
        e.execute(Command::SetMaskState { doc, layer, show: Some(true), edit: None, apply: None }).unwrap();
        let v = e.flatten(doc).unwrap().data[(10 * 64 + x) * 4];
        e.undo(doc).unwrap();
        e.undo(doc).unwrap();
        v
    };
    // 紅色的灰階值是 127(線性亮度 0.2127 的編碼值);背景的 alpha 是 128,在線性光下乘上去是 92。
    assert_eq!(value(MaskInit::GrayCopy, false, 10), 92);
    assert_eq!(value(MaskInit::GrayCopy, true, 10), 163);

    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 32, 64)) }).unwrap();
    e.execute(Command::SaveSelectionToChannel { doc }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    let channel = e.document(doc).unwrap().channels[0].id;
    assert_eq!((value(MaskInit::Channel(channel), false, 10), value(MaskInit::Channel(channel), false, 40)), (255, 0));

    let alpha = |e: &MemEngine| e.flatten(doc).unwrap().data[3];
    assert_eq!(alpha(&e), 128);
    e.execute(Command::SetLayerMask { doc, layer, mask: Some(MaskInit::AlphaTransfer), invert: false }).unwrap();
    assert_eq!(alpha(&e), 128, "the mask now carries the transparency");
    e.execute(Command::SetMaskState { doc, layer, show: None, edit: None, apply: Some(false) }).unwrap();
    assert_eq!(alpha(&e), 255, "the layer itself is opaque");
}
