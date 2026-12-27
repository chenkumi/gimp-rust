//! DICOM:讀 GIMP 3.2 匯出的檔案,匯出再匯入像素一致。

use gimp_engine::{Command, Engine, Size};
use gimp_engine_mem::MemEngine;

#[test]
fn a_gimp_dicom_file_opens_and_round_trips() {
    let e = MemEngine::new();
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/gradient.dcm");
    let doc = e.execute(Command::OpenDocument { path: source.into() }).unwrap().created_docs[0];
    assert_eq!(e.document(doc).unwrap().size, Size { w: 8, h: 6 });
    let pixels = e.flatten_srgb8(doc).unwrap();
    let want: Vec<u8> = (0..6).flat_map(|y| (0..8).flat_map(move |x| [x * 30, y * 40, 200, 255])).collect();
    assert_eq!(pixels, want);

    let out = std::env::temp_dir().join(format!("gimp-rust-{}-out.dcm", std::process::id()));
    e.execute(Command::ExportImage { doc, path: out.clone(), format: None, options: vec![] }).unwrap();
    let again = e.execute(Command::OpenDocument { path: out.clone() }).unwrap().created_docs[0];
    assert_eq!(e.flatten_srgb8(again).unwrap(), pixels);
    std::fs::remove_file(out).ok();
}
