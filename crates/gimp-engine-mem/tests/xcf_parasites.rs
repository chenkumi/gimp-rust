//! 不認得的影像 parasite 開檔後原樣寫回。

use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Resolution, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn unknown_image_parasites_survive_a_round_trip() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-parasite-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (first, second) = (dir.join("a.xcf"), dir.join("b.xcf"));
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 4, h: 4 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: None, resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    e.execute(Command::SetImageComment { doc, comment: "kept".into() }).unwrap();
    e.execute(Command::SaveDocument { doc, path: first.clone() }).unwrap();
    // 把註解 parasite 改成等長的陌生名稱。
    let mut bytes = std::fs::read(&first).unwrap();
    let at = bytes.windows(12).position(|w| w == b"gimp-comment").unwrap();
    bytes[at..at + 12].copy_from_slice(b"some-unknown");
    std::fs::write(&first, &bytes).unwrap();

    let opened = e.execute(Command::OpenDocument { path: first }).unwrap().created_docs[0];
    assert_eq!(e.document(opened).unwrap().comment, "");
    e.execute(Command::SaveDocument { doc: opened, path: second.clone() }).unwrap();
    let saved = std::fs::read(&second).unwrap();
    // 名稱(含 NUL)、旗標、大小、資料整段照舊。
    let len = 13 + 4 + 4 + 5;
    let record = &bytes[at..at + len];
    assert!(saved.windows(len).any(|w| w == record));
    let _ = std::fs::remove_dir_all(dir);
}
