//! OpenEXR 匯入:線性浮點值原樣進文件。
use gimp_engine::{Command, Engine, Precision};
use gimp_engine_mem::MemEngine;

#[test]
fn a_float_exr_opens_as_a_linear_document() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-exr-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.exr");
    exr::prelude::write_rgba_file(&path, 4, 2, |_, _| (1.0f32, 0.0f32, 0.0f32, 1.0f32)).unwrap();
    let e = MemEngine::new();
    let doc = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let info = e.document(doc).unwrap();
    assert_eq!((info.size.w, info.size.h, info.format.precision), (4, 2, Precision::F32));
    assert_eq!(info.layers[0].name, "Background");
    assert_eq!(&e.flatten(doc).unwrap().data[..8], [1.0f32.to_le_bytes(), 0.0f32.to_le_bytes()].concat());
    std::fs::remove_dir_all(&dir).unwrap();
}
