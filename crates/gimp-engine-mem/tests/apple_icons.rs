//! ICNS:讀 GIMP 3.2 匯出的檔案,以及本引擎的匯出再匯入。

use gimp_engine::{Command, Engine, Size};
use gimp_engine_mem::MemEngine;

fn temp(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("gimp-rust-{}-{name}", std::process::id()))
}

#[test]
fn a_gimp_icon_file_opens_and_round_trips() {
    let e = MemEngine::new();
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/gimp.icns");
    let doc = e.execute(Command::OpenDocument { path: source.into() }).unwrap().created_docs[0];
    let info = e.document(doc).unwrap();
    assert_eq!((info.size, info.layers.len(), info.layers[0].name.as_str()), (Size { w: 128, h: 128 }, 1, "ic07"));
    let pixels = e.flatten_srgb8(doc).unwrap();

    let out = temp("out.icns");
    e.execute(Command::ExportImage { doc, path: out.clone(), format: None, options: vec![] }).unwrap();
    let again = e.execute(Command::OpenDocument { path: out.clone() }).unwrap().created_docs[0];
    assert_eq!(e.flatten_srgb8(again).unwrap(), pixels);
    std::fs::remove_file(out).ok();
}
