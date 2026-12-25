//! 不認得的影像與圖層 parasite 開檔後原樣寫回。

use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Point, Resolution, Rgba, Size, TextParams, Unit};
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

#[test]
fn unknown_layer_parasites_survive_a_round_trip() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-layer-parasite-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (first, second) = (dir.join("a.xcf"), dir.join("b.xcf"));
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 64, h: 64 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: None, resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let text = TextParams { text: "A".into(), color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, ..Default::default() };
    e.execute(Command::AddTextLayer { doc, text, at: Point { x: 4, y: 4 } }).expect("a system font is needed");
    e.execute(Command::SaveDocument { doc, path: first.clone() }).unwrap();
    // 把文字圖層的 parasite 改成等長的陌生名稱。
    let mut bytes = std::fs::read(&first).unwrap();
    let at = bytes.windows(15).position(|w| w == b"gimp-text-layer").unwrap();
    bytes[at..at + 15].copy_from_slice(b"some-other-data");
    std::fs::write(&first, &bytes).unwrap();

    let opened = e.execute(Command::OpenDocument { path: first }).unwrap().created_docs[0];
    e.execute(Command::SaveDocument { doc: opened, path: second.clone() }).unwrap();
    let saved = std::fs::read(&second).unwrap();
    let size = u32::from_be_bytes(bytes[at + 20..at + 24].try_into().unwrap()) as usize;
    let record = &bytes[at..at + 24 + size];
    assert!(saved.windows(record.len()).any(|w| w == record));
    let _ = std::fs::remove_dir_all(dir);
}

/// `data/gimp_items.xcf` 由 GIMP 3.2.8 產生:圖層、通道、路徑各附一個 parasite,tattoo 是 2、3、4。
#[test]
fn item_tattoos_and_parasites_from_gimp_survive() {
    let out = std::env::temp_dir().join(format!("gimp-rust-items-{}.xcf", std::process::id()));
    // 要和 GIMP 互讀時,用這個環境變數留下輸出。
    let out = std::env::var_os("XCF_ITEMS_OUT").map_or(out, Into::into);
    let e = MemEngine::new();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/gimp_items.xcf");
    let doc = e.execute(Command::OpenDocument { path: source }).unwrap().created_docs[0];
    e.execute(Command::SaveDocument { doc, path: out.clone() }).unwrap();
    let saved = std::fs::read(&out).unwrap();
    let has = |needle: &[u8]| saved.windows(needle.len()).any(|w| w == needle);
    // 這個檔案是版本 11,路徑用 GIMP 的相容格式存(GIMP 自己在這個格式丟掉路徑的 parasite)。
    let paths = e.document(doc).unwrap().paths.clone();
    assert_eq!((paths.len(), paths[0].name.as_str(), paths[0].visible), (1, "path", false));
    assert_eq!(paths[0].strokes[0].nodes.len(), 2);
    assert_eq!((paths[0].strokes[0].nodes[0].pos, paths[0].strokes[0].nodes[1].pos), ((1.0, 1.0), (5.0, 5.0)));
    for name in ["test-layer", "test-channel"] {
        assert!(has(format!("{name}\0").as_bytes()), "{name}");
    }
    // PROP_TATTOO(20),長度 4;圖層與通道保留原值。
    for tattoo in [2u32, 3] {
        assert!(has(&[20u32, 4, tattoo].map(u32::to_be_bytes).concat()), "tattoo {tattoo}");
    }
    if std::env::var_os("XCF_ITEMS_OUT").is_none() {
        let _ = std::fs::remove_file(out);
    }
}

/// 顯示中的路徑 GIMP 在版本 11 用 `PROP_VECTORS` 存,含 parasite。
#[test]
fn old_vector_paths_keep_their_parasites() {
    let out = std::env::temp_dir().join(format!("gimp-rust-vectors-{}.xcf", std::process::id()));
    let e = MemEngine::new();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/gimp_vectors.xcf");
    let doc = e.execute(Command::OpenDocument { path: source }).unwrap().created_docs[0];
    let paths = e.document(doc).unwrap().paths.clone();
    assert_eq!((paths.len(), paths[0].visible, paths[0].strokes[0].nodes.len()), (1, true, 2));
    e.execute(Command::SaveDocument { doc, path: out.clone() }).unwrap();
    assert!(std::fs::read(&out).unwrap().windows(10).any(|w| w == b"test-path\0"));
    let _ = std::fs::remove_file(out);
}
