//! 合併與整平在各種精度與儲存編碼的文件上:結果寫回圖層後,攤平的畫面不變。

use gimp_engine::command::{LayerPosition, MergeType, SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerKind, PixelFormat, Precision, Rect, Resolution, Rgba, Size, TransferFunction, Unit};
use gimp_engine_mem::MemEngine;

fn cases() -> Vec<(&'static str, PixelFormat, ColorSpace)> {
    let linear = ColorSpace { transfer: TransferFunction::Linear, ..ColorSpace::SRGB };
    let of = |precision| PixelFormat { precision, ..PixelFormat::RGBA8 };
    vec![
        ("8-bit linear storage", PixelFormat::RGBA8, linear),
        ("16-bit", of(Precision::U16), ColorSpace::SRGB),
        ("16-bit linear storage", of(Precision::U16), linear),
        ("float", of(Precision::F32), linear),
    ]
}

/// 白底上一塊半透明的紅。
fn document(e: &MemEngine, format: PixelFormat, color_space: ColorSpace) -> DocId {
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 64, h: 64 }, format, color_space, blend_space: BlendSpace::Linear, background: Some(white), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let top = e.execute(Command::AddLayer { doc, name: "Top".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(8, 8, 32, 32)) }).unwrap();
    e.execute(Command::Fill { doc, layer: top, color: Rgba { r: 0.8, g: 0.1, b: 0.3, a: 0.5 } }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    doc
}

fn assert_same(before: &[u8], after: &[u8], format: PixelFormat, what: &str) {
    assert_eq!(before.len(), after.len(), "{what}");
    let values = |d: &[u8]| -> Vec<f32> {
        match d.len() / (64 * 64) {
            16 => d.chunks_exact(4).map(|v| f32::from_le_bytes(v.try_into().unwrap())).collect(),
            8 => d.chunks_exact(2).map(|v| u16::from_le_bytes([v[0], v[1]]) as f32 / 65535.0).collect(),
            _ => d.iter().map(|&v| v as f32 / 255.0).collect(),
        }
    };
    // 8 位元線性儲存在暗部較粗,容許 2/255。
    let limit = if format.precision == Precision::U8 { 2.0 / 255.0 } else { 3.0 / 65535.0 };
    let worst = values(before).iter().zip(values(after)).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(worst <= limit, "{what}: differs by {worst}");
}

#[test]
fn merging_keeps_the_picture_at_every_precision() {
    for (name, format, space) in cases() {
        let e = MemEngine::new();
        let doc = document(&e, format, space);
        let before = e.flatten(doc).unwrap().data;
        let top = e.document(doc).unwrap().layers[0].id;
        for (what, command) in [
            ("merge down", Command::MergeDown { doc, layer: top }),
            ("merge visible", Command::MergeVisibleLayers { doc, merge: MergeType::ExpandAsNecessary, discard_invisible: false, active_group_only: false }),
            ("flatten", Command::FlattenImage { doc, background: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } }),
        ] {
            e.execute(command).unwrap_or_else(|err| panic!("{name}, {what}: {err:?}"));
            assert_eq!(e.document(doc).unwrap().layers.len(), 1, "{name}, {what}");
            assert_same(&before, &e.flatten(doc).unwrap().data, format, &format!("{name}, {what}"));
            e.undo(doc).unwrap();
        }
    }
}
