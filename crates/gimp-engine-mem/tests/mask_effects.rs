//! `LayerFlags::mask_before_effects`:圖層樣式依遮罩後的形狀算。

use gimp_engine::command::{LayerPatch, LayerPosition, ProcedureCall, SelectionShape};
use gimp_engine::*;
use gimp_engine_mem::MemEngine;

/// 64×64 白底,上面一層 32×32 的黑色方塊(位置 8,8),遮罩只留左半(x < 24);陰影往右下 12。
fn doc(e: &MemEngine) -> (DocId, LayerId) {
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let d = e
        .execute(Command::NewDocument { size: Size { w: 64, h: 64 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(white), resolution: Default::default(), unit: Default::default(), icc_profile: None })
        .unwrap()
        .created_docs[0];
    let top = e.execute(Command::AddLayer { doc: d, name: "box".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::ResizeLayer { doc: d, layer: top, size: Size { w: 32, h: 32 }, offset: Point { x: 0, y: 0 }, fill: None }).unwrap();
    e.execute(Command::Fill { doc: d, layer: top, color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 } }).unwrap();
    e.execute(Command::SetLayer { doc: d, layer: top, patch: LayerPatch { offset: Some(Point { x: 8, y: 8 }), ..Default::default() } }).unwrap();
    e.execute(Command::Select { doc: d, shape: SelectionShape::Rect(Rect::new(8, 8, 16, 32)), op: gimp_engine::command::SelectionOp::Replace }).unwrap();
    e.execute(Command::SetLayerMask { doc: d, layer: top, mask: Some(gimp_engine::command::MaskInit::FromSelection), invert: false }).unwrap();
    e.execute(Command::Select { doc: d, shape: SelectionShape::None, op: gimp_engine::command::SelectionOp::Replace }).unwrap();
    let shadow = [("x", 12.0), ("y", 12.0), ("radius", 0.0), ("opacity", 1.0)].into_iter().fold(ProcedureCall::new("gimp:drop-shadow"), |f, (k, v)| f.arg(k, Value::Float(v)));
    e.execute(Command::AddEffect { doc: d, layer: top, filter: shadow, at: None }).unwrap();
    (d, top)
}

fn set(e: &MemEngine, d: DocId, layer: LayerId, on: bool) {
    e.execute(Command::SetLayer { doc: d, layer, patch: LayerPatch { mask_before_effects: Some(on), ..Default::default() } }).unwrap();
}

fn at(e: &MemEngine, d: DocId, x: usize, y: usize) -> u8 {
    e.flatten(d).unwrap().data[(y * 64 + x) * 4]
}

#[test]
fn the_shadow_follows_the_masked_shape_and_leaves_the_mask() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e);
    let off = e.flatten(d).unwrap().data;
    // 預設:陰影由整個方塊算,再被遮罩裁掉:遮罩外沒有東西。
    assert_eq!((at(&e, d, 30, 45), at(&e, d, 46, 45)), (255, 255));
    set(&e, d, layer, true);
    // 陰影落到遮罩(也是圖層)外面,右緣跟著遮罩的邊:x = 24 + 12 = 36。
    assert_eq!((at(&e, d, 30, 45), at(&e, d, 40, 45), at(&e, d, 30, 20), at(&e, d, 16, 16)), (0, 255, 0, 0));
    // 改遮罩,陰影跟著重算;停用遮罩就是整個方塊的陰影。
    e.execute(Command::SetMaskState { doc: d, layer, show: None, edit: None, apply: Some(false) }).unwrap();
    assert_eq!(at(&e, d, 46, 45), 0);
    e.execute(Command::SetMaskState { doc: d, layer, show: None, edit: None, apply: Some(true) }).unwrap();
    assert_eq!(at(&e, d, 46, 45), 255);
    set(&e, d, layer, false);
    assert_eq!(e.flatten(d).unwrap().data, off);
}

#[test]
fn the_flag_survives_xcf_psd_and_merging() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e);
    for on in [true, false] {
        set(&e, d, layer, on);
        let want = e.flatten(d).unwrap().data;
        for ext in ["xcf", "psd"] {
            let path = std::env::temp_dir().join(format!("gimp-rust-mask-first-{on}-{}.{ext}", std::process::id()));
            if ext == "xcf" {
                e.execute(Command::SaveCopy { doc: d, path: path.clone() }).unwrap();
            } else {
                let options = vec![("editable-filters".to_owned(), Value::Bool(true))];
                e.execute(Command::ExportImage { doc: d, path: path.clone(), format: None, options }).unwrap();
            }
            let again = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
            std::fs::remove_file(path).ok();
            let top = e.document(again).unwrap().layers[0].clone();
            assert_eq!(top.effects.len(), 1, "{ext} {on}");
            assert_eq!(top.flags.mask_before_effects, on, "{ext}");
            let got = e.flatten(again).unwrap().data;
            assert!(got.iter().zip(&want).all(|(a, b)| a.abs_diff(*b) <= 2), "{ext} {on}");
        }
    }
    set(&e, d, layer, true);
    // 直接套用濾鏡(帶混合選項)不可以把遮罩併進像素。
    let invert = ProcedureCall::new("gimp:invert").arg("filter-opacity", Value::Float(100.0));
    e.execute(Command::ApplyFilter { doc: d, layer, filter: invert, region: None }).unwrap();
    let info = e.document(d).unwrap().layers[0].clone();
    assert!(info.has_mask && info.flags.mask_before_effects && info.effects.len() == 1);
    // 併入效果:畫面不變,遮罩併進像素。
    let want = e.flatten(d).unwrap().data;
    e.execute(Command::MergeEffects { doc: d, layer, effect: None }).unwrap();
    assert_eq!(e.flatten(d).unwrap().data, want);
    assert!(!e.document(d).unwrap().layers[0].has_mask);
}
