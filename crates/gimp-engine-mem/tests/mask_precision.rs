//! 圖層遮罩依文件精度儲存:漸層不被量化成 256 階,XCF 往返不失真。

use std::collections::HashSet;
use std::sync::Arc;

use gimp_engine::command::{GradientOptions, MaskInit};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, Gradient, LayerId, PixelFormat, Precision, Rect, Resolution, Rgba, Size, TransferFunction, Unit};
use gimp_engine_mem::MemEngine;

const W: u32 = 1024;

/// 套用遮罩後匯出 16 位元 PNG,回傳第一列的 alpha。
fn alpha_after_apply(e: &MemEngine, doc: DocId, layer: LayerId, tag: &str) -> Vec<u16> {
    e.execute(Command::ApplyLayerMask { doc, layer }).unwrap();
    let path = std::env::temp_dir().join(format!("mask-precision-{}-{tag}.png", std::process::id()));
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }).unwrap();
    let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap())).read_info().unwrap();
    let mut data = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut data).unwrap();
    std::fs::remove_file(path).ok();
    assert_eq!((info.color_type, info.bit_depth), (png::ColorType::Rgba, png::BitDepth::Sixteen));
    data[..W as usize * 8].chunks_exact(8).map(|p| u16::from_be_bytes([p[6], p[7]])).collect()
}

#[test]
fn a_gradient_on_a_mask_keeps_the_document_precision_through_xcf() {
    for precision in [Precision::U16, Precision::F32] {
        let e = MemEngine::new();
        let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
        let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
        let space = ColorSpace { transfer: if precision == Precision::F32 { TransferFunction::Linear } else { TransferFunction::Srgb }, ..ColorSpace::SRGB };
        let doc = e
            .execute(Command::NewDocument { size: Size { w: W, h: 4 }, format: PixelFormat { precision, ..PixelFormat::RGBA8 }, color_space: space, blend_space: BlendSpace::Linear, background: Some(white), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
            .unwrap()
            .created_docs[0];
        let layer = e.document(doc).unwrap().layers[0].id;
        e.execute(Command::SetLayerMask { doc, layer, mask: Some(MaskInit::White), invert: false }).unwrap();
        e.execute(Command::Gradient { doc, layer, gradient: Arc::new(Gradient::fg_to_bg()), start: (0.0, 0.0), end: (W as f64, 0.0), options: GradientOptions::default(), fg: black, bg: white, opacity: 1.0, mode: Default::default() }).unwrap();

        let path = std::env::temp_dir().join(format!("mask-precision-{}-{precision:?}.xcf", std::process::id()));
        e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
        let opened = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
        std::fs::remove_file(path).ok();

        let original = alpha_after_apply(&e, doc, layer, "original");
        let levels: HashSet<u16> = original.iter().copied().collect();
        assert!(levels.len() > 512, "{precision:?}: only {} alpha levels", levels.len());
        let loaded = e.document(opened).unwrap().layers[0].id;
        assert!(alpha_after_apply(&e, opened, loaded, "loaded") == original, "{precision:?}: the mask changed in the XCF round trip");
    }
}
