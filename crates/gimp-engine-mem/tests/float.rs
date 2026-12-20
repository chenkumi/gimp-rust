//! 32 位元浮點文件(線性、線性光合成):儲存、合成、填色、XCF 精度 600、PNG 匯出。

use gimp_engine::command::{LayerPatch, LayerPosition, SelectionOp, SelectionShape};
use gimp_engine::{
    BlendSpace, ColorSpace, Command, DocId, Engine, LayerKind, PixelFormat, Rect, Resolution, Rgba, Size, TransferFunction, Unit,
};
use gimp_engine_mem::MemEngine;

fn new_doc(e: &MemEngine, color_space: ColorSpace, blend_space: BlendSpace, bg: Rgba) -> gimp_engine::Result<DocId> {
    Ok(e.execute(Command::NewDocument {
        size: Size { w: 300, h: 20 }, // 跨兩個 256 像素的儲存分塊
        format: PixelFormat::RGBA_F32,
        color_space,
        blend_space,
        background: Some(bg),
        resolution: Resolution::default(),
        unit: Unit::Pixel,
    })?
    .created_docs[0])
}

fn gray(v: f32) -> Rgba {
    Rgba { r: v, g: v, b: v, a: 1.0 }
}

fn f32_at(data: &[u8], pixel: usize, channel: usize) -> f32 {
    let i = pixel * 16 + channel * 4;
    f32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]])
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join("gimp-rust-float-tests");
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

#[test]
fn a_float_document_stores_linear_values_without_quantizing() {
    let e = MemEngine::new();
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.5)).unwrap();
    assert_eq!(e.document(doc).unwrap().format, PixelFormat::RGBA_F32);
    let flat = e.flatten(doc).unwrap();
    assert_eq!(flat.format, PixelFormat::RGBA_F32);
    assert_eq!(flat.data.len(), 300 * 20 * 16);
    for px in [0, 299, 300 * 19 + 150] {
        assert!((f32_at(&flat.data, px, 0) - srgb_to_linear(0.5)).abs() < 1e-6, "sRGB 0.5 is linear 0.214");
        assert_eq!(f32_at(&flat.data, px, 3), 1.0);
    }
}

#[test]
fn half_opacity_white_over_black_is_exactly_half_in_linear_light() {
    let e = MemEngine::new();
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.0)).unwrap();
    let top = e.execute(Command::AddLayer { doc, name: "W".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::Fill { doc, layer: top, color: gray(1.0) }).unwrap();
    e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { opacity: Some(0.5), ..Default::default() } }).unwrap();
    let flat = e.flatten(doc).unwrap();
    assert!((f32_at(&flat.data, 10, 0) - 0.5).abs() < 1e-6, "no 16-bit quantisation: {}", f32_at(&flat.data, 10, 0));
}

#[test]
fn a_selection_limits_the_fill() {
    let e = MemEngine::new();
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.0)).unwrap();
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(10, 0, 20, 20)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: gray(1.0) }).unwrap();
    let flat = e.flatten(doc).unwrap();
    assert_eq!(f32_at(&flat.data, 5, 0), 0.0);
    assert_eq!(f32_at(&flat.data, 15, 0), 1.0);
    assert_eq!(f32_at(&flat.data, 40, 0), 0.0);
}

#[test]
fn a_float_document_survives_xcf_and_exports_srgb_png() {
    let e = MemEngine::new();
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, Rgba { r: 0.5, g: 0.25, b: 0.75, a: 0.5 }).unwrap();
    let path = tmp("f32.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(u32::from_be_bytes(bytes[26..30].try_into().unwrap()), 600, "GIMP_PRECISION_FLOAT_LINEAR");
    let e2 = MemEngine::new();
    let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d2).unwrap().format, PixelFormat::RGBA_F32);
    assert_eq!(e2.document(d2).unwrap().color_space.transfer, TransferFunction::Linear);
    assert_eq!(e2.flatten(d2).unwrap().data, e.flatten(doc).unwrap().data, "every float comes back exactly");

    let png_path = tmp("f32.png");
    e.execute(Command::ExportImage { doc, path: png_path.clone(), format: None, options: vec![] }).unwrap();
    let mut reader = png::Decoder::new(std::fs::File::open(png_path).unwrap()).read_info().unwrap();
    assert_eq!(reader.info().bit_depth, png::BitDepth::Sixteen);
    let mut buf = vec![0; reader.output_buffer_size()];
    reader.next_frame(&mut buf).unwrap();
    let red = u16::from_be_bytes([buf[0], buf[1]]) as i32;
    assert!((red - 32768).abs() <= 1, "the PNG holds the sRGB value, got {red}");
    assert_eq!(u16::from_be_bytes([buf[6], buf[7]]), 32768, "alpha 0.5");
}

#[test]
fn unsupported_float_combinations_are_refused() {
    let e = MemEngine::new();
    assert!(new_doc(&e, ColorSpace::SRGB, BlendSpace::Linear, gray(0.5)).is_err(), "non-linear float");
    assert!(new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Perceptual, gray(0.5)).is_err(), "perceptual blending");
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.5)).unwrap();
    let layer = e.document(doc).unwrap().layers[0].id;
    let r = e.execute(Command::Flip { doc, layer, horizontal: true });
    assert!(r.is_err(), "operations that are not ported yet say so");
}
