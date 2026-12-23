//! JPEG 與 WebP 的匯出 / 開啟往返。

use gimp_engine::command::Command;
use gimp_engine::{BlendSpace, ColorSpace, DocId, Engine, PixelFormat, Resolution, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

fn new_doc(e: &MemEngine, background: Option<Rgba>) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w: 16, h: 8 },
        format: PixelFormat::RGBA8,
        color_space: ColorSpace::SRGB,
        blend_space: BlendSpace::Linear,
        background,
        resolution: Resolution::default(),
        unit: Unit::Pixel,
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0]
}

fn round_trip(e: &MemEngine, doc: DocId, name: &str, options: Vec<(String, Value)>) -> (DocId, Vec<u8>) {
    let path = std::env::temp_dir().join(format!("gimp-rust-formats-{}-{name}", std::process::id()));
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options }).unwrap();
    let opened = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(path);
    (opened, e.flatten(opened).unwrap().data)
}

fn close(a: &[u8], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(&x, y)| x.abs_diff(y) <= 3)
}

#[test]
fn jpeg_flattens_transparency_onto_the_background() {
    let e = MemEngine::new();
    let d = new_doc(&e, None);
    let red = ["background-r", "background-g", "background-b"].into_iter().zip([1.0, 0.0, 0.0]).map(|(k, v)| (k.to_string(), Value::Float(v))).collect();
    let (opened, data) = round_trip(&e, d, "a.jpg", red);
    assert!(close(&data[..4], [255, 0, 0, 255]), "{:?}", &data[..4]);
    let info = e.document(opened).unwrap();
    assert!(!info.layers[0].has_alpha);
    assert_eq!(info.resolution.x, e.document(d).unwrap().resolution.x);
}

#[test]
fn webp_keeps_alpha_and_lossless_is_exact() {
    let e = MemEngine::new();
    let d = new_doc(&e, None);
    let (_, data) = round_trip(&e, d, "b.webp", vec![]);
    assert_eq!(data[3], 0);
    let d = new_doc(&e, Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
    let (_, data) = round_trip(&e, d, "c.webp", vec![("lossless".into(), Value::Bool(true))]);
    assert_eq!(data[..4], [255, 255, 255, 255]);
}
