//! JPEG 2000 匯入(`data/red.jp2` 是 128×64 的無損紅色影像,由 ffmpeg 的 libopenjpeg 產生)。
use gimp_engine::{Command, Engine};
use gimp_engine_mem::MemEngine;

#[test]
fn a_jp2_file_opens() {
    let e = MemEngine::new();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/red.jp2");
    let doc = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let size = e.document(doc).unwrap().size;
    assert_eq!((size.w, size.h), (128, 64));
    let p = e.flatten(doc).unwrap().data;
    assert!(p[0] >= 250 && p[1] <= 5 && p[2] <= 5, "{:?}", &p[..4]);
}
