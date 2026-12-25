//! 每個圖層都指定感知式混合與合成的高位元 XCF:開得起來,指定保留,畫面相同。

use gimp_engine::command::{LayerPatch, LayerPosition, SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, LayerKind, PixelFormat, Precision, Rect, Resolution, Rgba, Size, TransferFunction, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn high_precision_files_with_perceptual_layers_open() {
    for (precision, transfer) in [(Precision::U16, TransferFunction::Srgb), (Precision::F32, TransferFunction::Linear), (Precision::U8, TransferFunction::Linear)] {
        let what = format!("{precision:?} {transfer:?}");
        let e = MemEngine::new();
        let gray = Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 };
        let doc = e
            .execute(Command::NewDocument { size: Size { w: 64, h: 64 }, format: PixelFormat { precision, ..PixelFormat::RGBA8 }, color_space: ColorSpace { transfer, ..ColorSpace::SRGB }, blend_space: BlendSpace::Linear, background: Some(gray), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
            .unwrap()
            .created_docs[0];
        let top = e.execute(Command::AddLayer { doc, name: "Top".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
        e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(8, 8, 32, 32)) }).unwrap();
        e.execute(Command::Fill { doc, layer: top, color: Rgba { r: 1.0, g: 0.0, b: 0.0, a: 0.5 } }).unwrap();
        for l in e.document(doc).unwrap().layers.iter() {
            let patch = LayerPatch { blend_space: Some(Some(BlendSpace::Perceptual)), composite_space: Some(Some(BlendSpace::Perceptual)), ..Default::default() };
            e.execute(Command::SetLayer { doc, layer: l.id, patch }).unwrap();
        }
        let before = e.flatten(doc).unwrap().data;
        let path = std::env::temp_dir().join(format!("gimp-rust-perceptual-{precision:?}-{transfer:?}.xcf"));
        e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
        let opened = e.execute(Command::OpenDocument { path: path.clone() }).unwrap_or_else(|err| panic!("{what}: {err:?}")).created_docs[0];
        assert!(e.document(opened).unwrap().layers.iter().all(|l| l.flags.composite_space == Some(BlendSpace::Perceptual)), "{what}");
        assert_eq!(e.flatten(opened).unwrap().data, before, "{what}");
        let _ = std::fs::remove_file(path);
    }
}
