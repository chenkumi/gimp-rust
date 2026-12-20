//! 線性精度(`ColorSpace::LINEAR_SRGB`):像素真的以線性值儲存,顯示、匯出與檢色仍是 sRGB 編碼。

use gimp_engine::command::{LayerPatch, LayerPosition};
use gimp_engine::{
    BlendSpace, ColorSpace, Command, DocId, Engine, LayerKind, PixelFormat, Resolution, Rgba, Size, TransferFunction, Unit,
};
use gimp_engine_mem::MemEngine;

fn new_doc(e: &MemEngine, format: PixelFormat, color_space: ColorSpace, blend_space: BlendSpace, bg: Rgba) -> gimp_engine::Result<DocId> {
    Ok(e.execute(Command::NewDocument {
        size: Size { w: 20, h: 20 },
        format,
        color_space,
        blend_space,
        background: Some(bg),
        resolution: Resolution::default(),
        unit: Unit::Pixel,
        icc_profile: None,
    })?
    .created_docs[0])
}

fn gray(v: f32) -> Rgba {
    Rgba { r: v, g: v, b: v, a: 1.0 }
}

fn u16_at(data: &[u8], channel: usize) -> i32 {
    u16::from_le_bytes([data[channel * 2], data[channel * 2 + 1]]) as i32
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join("gimp-rust-linear-tests");
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

/// 兩種儲存方式的同一個操作,顯示出來的結果要一樣(只差線性值的量化)。
fn half_white_over_black(e: &MemEngine, format: PixelFormat, space: ColorSpace) -> Vec<u8> {
    let doc = new_doc(e, format, space, BlendSpace::Linear, gray(0.0)).unwrap();
    let top = e.execute(Command::AddLayer { doc, name: "W".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::Fill { doc, layer: top, color: gray(1.0) }).unwrap();
    e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { opacity: Some(0.5), ..Default::default() } }).unwrap();
    e.flatten(doc).unwrap().data
}

#[test]
fn linear_and_encoded_storage_show_the_same_16_bit_result() {
    let e = MemEngine::new();
    let a = half_white_over_black(&e, PixelFormat::RGBA16, ColorSpace::SRGB);
    let b = half_white_over_black(&e, PixelFormat::RGBA16, ColorSpace::LINEAR_SRGB);
    for c in 0..3 {
        assert!((u16_at(&a, c) - u16_at(&b, c)).abs() <= 8, "channel {c}: {} vs {}", u16_at(&a, c), u16_at(&b, c));
    }
}

#[test]
fn linear_and_encoded_storage_show_the_same_8_bit_result() {
    let e = MemEngine::new();
    let a = half_white_over_black(&e, PixelFormat::RGBA8, ColorSpace::SRGB);
    let b = half_white_over_black(&e, PixelFormat::RGBA8, ColorSpace::LINEAR_SRGB);
    for c in 0..3 {
        assert!((a[c] as i32 - b[c] as i32).abs() <= 1, "channel {c}: {} vs {}", a[c], b[c]);
    }
}

#[test]
fn a_linear_16_bit_document_shows_srgb_and_round_trips_xcf() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA16, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.5)).unwrap();
    let layer = e.document(doc).unwrap().layers[0].id;
    // 檢色視圖仍是 sRGB:0.5 → 128。
    let (seen, _) = e.read_layer(doc, layer, gimp_engine::Rect::new(0, 0, 4, 4)).unwrap();
    assert!((seen.data[0] as i32 - 128).abs() <= 1, "picker sees {}", seen.data[0]);
    // 儲存值是線性,XCF 用精度 200 原樣寫出、讀回。
    let path = tmp("lin16.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(u32::from_be_bytes(bytes[26..30].try_into().unwrap()), 200, "GIMP_PRECISION_U16_LINEAR");
    let e2 = MemEngine::new();
    let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d2).unwrap().color_space.transfer, TransferFunction::Linear);
    assert_eq!(e2.flatten(d2).unwrap().data, e.flatten(doc).unwrap().data);
}

#[test]
fn an_8_bit_linear_document_writes_precision_100_and_reads_back() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA8, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.5)).unwrap();
    let path = tmp("lin8.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(u32::from_be_bytes(bytes[26..30].try_into().unwrap()), 100, "GIMP_PRECISION_U8_LINEAR");
    let e2 = MemEngine::new();
    let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d2).unwrap().color_space.transfer, TransferFunction::Linear);
    assert_eq!(e2.flatten(d2).unwrap().data, e.flatten(doc).unwrap().data);
}

#[test]
fn a_png_export_is_srgb_encoded() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA16, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.5)).unwrap();
    let path = tmp("lin.png");
    e.execute(Command::ExportImage { doc, path, format: None, options: vec![] }).unwrap().created_docs.len();
    let mut reader = png::Decoder::new(std::fs::File::open(tmp("lin.png")).unwrap()).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    reader.next_frame(&mut buf).unwrap();
    let v = u16::from_be_bytes([buf[0], buf[1]]) as i32;
    assert!((v - 32768).abs() <= 8, "PNG holds the sRGB value, got {v}");
}

#[test]
fn linear_storage_needs_linear_blending() {
    let e = MemEngine::new();
    let r = new_doc(&e, PixelFormat::RGBA8, ColorSpace::LINEAR_SRGB, BlendSpace::Perceptual, gray(0.5));
    assert!(r.is_err());
}
