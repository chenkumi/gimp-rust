//! FITS:列由下到上、色版分平面;匯出再匯入像素一致。

use gimp_engine::{Command, Engine, Size};
use gimp_engine_mem::MemEngine;

#[test]
fn planes_are_read_bottom_up_and_round_trip() {
    let e = MemEngine::new();
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/planes.fits");
    let doc = e.execute(Command::OpenDocument { path: source.into() }).unwrap().created_docs[0];
    assert_eq!(e.document(doc).unwrap().size, Size { w: 2, h: 2 });
    let pixels = e.flatten_srgb8(doc).unwrap();
    // 檔案第一列是影像最下面一列。
    // 上列:紅、綠;下列:黑、藍。
    assert_eq!(pixels, [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 0, 255], [0, 0, 255, 255]].concat());

    let out = std::env::temp_dir().join(format!("gimp-rust-{}-out.fits", std::process::id()));
    e.execute(Command::ExportImage { doc, path: out.clone(), format: None, options: vec![] }).unwrap();
    let again = e.execute(Command::OpenDocument { path: out.clone() }).unwrap().created_docs[0];
    assert_eq!(e.flatten_srgb8(again).unwrap(), pixels);
    std::fs::remove_file(out).ok();
}
