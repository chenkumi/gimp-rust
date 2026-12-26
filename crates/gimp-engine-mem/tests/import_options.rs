//! 匯入詢問的項目與對應的開檔選項。

use gimp_engine::command::{Command, LayerPosition};
use gimp_engine::{Engine, LayerKind, Size, Value};
use gimp_engine_mem::{inspect_import, MemEngine};

fn dir() -> std::path::PathBuf {
    let d = std::env::temp_dir().join("gimp-rust-import-options");
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn new_image(e: &MemEngine) -> gimp_engine::DocId {
    e.execute(Command::NewDocument { size: Size { w: 4, h: 2 }, format: gimp_engine::PixelFormat::RGBA8, color_space: gimp_engine::ColorSpace::SRGB, blend_space: gimp_engine::BlendSpace::Perceptual, background: Some(gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }), resolution: Default::default(), unit: Default::default(), icc_profile: None }).unwrap().created_docs[0]
}

fn export(e: &MemEngine, doc: gimp_engine::DocId, name: &str) -> std::path::PathBuf {
    let path = dir().join(name);
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: Vec::new() }).unwrap();
    path
}

fn open(e: &MemEngine, path: &std::path::Path, options: Vec<(String, Value)>) -> std::sync::Arc<gimp_engine::DocumentInfo> {
    let doc = e.execute(Command::OpenDocumentWith { path: path.into(), options }).unwrap().created_docs[0];
    e.document(doc).unwrap()
}

#[test]
fn a_rotated_jpeg_can_keep_its_orientation() {
    let e = MemEngine::new();
    let doc = new_image(&e);
    let path = export(&e, doc, "turned.jpg");
    // APP1:EXIF 只有一個方向標籤(6 = 順時針 90°)。
    let tiff: &[u8] = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    let mut bytes = std::fs::read(&path).unwrap();
    let mut app1 = vec![0xFF, 0xE1];
    app1.extend_from_slice(&(tiff.len() as u16 + 2).to_be_bytes());
    app1.extend_from_slice(tiff);
    bytes.splice(2..2, app1);
    std::fs::write(&path, bytes).unwrap();
    assert!(inspect_import(&path).rotated);
    assert_eq!(open(&e, &path, Vec::new()).size, Size { w: 2, h: 4 });
    assert_eq!(open(&e, &path, vec![("rotate".into(), Value::Bool(false))]).size, Size { w: 4, h: 2 });
}

#[test]
fn a_png_offset_is_applied_only_when_asked() {
    let e = MemEngine::new();
    let doc = new_image(&e);
    let path = export(&e, doc, "offset.png");
    let mut chunk = b"oFFs".to_vec();
    chunk.extend_from_slice(&3i32.to_be_bytes());
    chunk.extend_from_slice(&(-1i32).to_be_bytes());
    chunk.push(0);
    let crc = !chunk.iter().fold(!0u32, |c, &b| (0..8).fold(c ^ u32::from(b), |c, _| (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())));
    let mut full = 9u32.to_be_bytes().to_vec();
    full.extend_from_slice(&chunk);
    full.extend_from_slice(&crc.to_be_bytes());
    let mut bytes = std::fs::read(&path).unwrap();
    // IHDR 之後(8 位元組簽章 + 25 位元組區塊)。
    bytes.splice(33..33, full);
    std::fs::write(&path, bytes).unwrap();
    assert_eq!(inspect_import(&path).offset, Some((3, -1)));
    assert_eq!(open(&e, &path, Vec::new()).layers[0].offset, gimp_engine::Point { x: 0, y: 0 });
    assert_eq!(open(&e, &path, vec![("apply-offset".into(), Value::Bool(true))]).layers[0].offset, gimp_engine::Point { x: 3, y: -1 });
}

#[test]
fn tiff_pages_can_be_chosen() {
    let e = MemEngine::new();
    let doc = new_image(&e);
    e.execute(Command::AddLayer { doc, name: "top".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap();
    let path = export(&e, doc, "pages.tif");
    assert_eq!(inspect_import(&path).pages.len(), 2);
    assert_eq!(open(&e, &path, Vec::new()).layers.len(), 2);
    let one = open(&e, &path, vec![("pages".into(), Value::String("1".into()))]);
    assert_eq!((one.layers.len(), one.layers[0].name.as_str()), (1, "top"));
}
