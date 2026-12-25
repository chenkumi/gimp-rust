//! EXIF / XMP / IPTC 經過 JPEG → XCF → PNG → JPEG 仍在;EXIF 方向改回 1。

use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Resolution, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

fn has(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|w| w == part)
}

#[test]
fn metadata_survives_format_changes() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-metadata-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 8, h: 4 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: None, resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let export = |doc, name: &str| {
        let path = dir.join(name);
        e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }).unwrap();
        path
    };
    let first = export(doc, "a.jpg");
    // 在 SOI 之後塞入 EXIF(只有方向 = 6)、XMP、IPTC 三個區段。
    let exif = |turn: u8| [&b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0"[..], &[turn, 0, 0, 0, 0, 0, 0, 0]].concat();
    let segment = |marker: u8, body: Vec<u8>| [&[0xFF, marker][..], &(body.len() as u16 + 2).to_be_bytes(), &body].concat();
    let mut jpeg = std::fs::read(&first).unwrap();
    let added = [
        segment(0xE1, [&b"Exif\0\0"[..], &exif(6)].concat()),
        segment(0xE1, b"http://ns.adobe.com/xap/1.0/\0<xmp/>".to_vec()),
        segment(0xED, b"Photoshop 3.0\x008BIM-iptc".to_vec()),
    ]
    .concat();
    jpeg.splice(2..2, added);
    std::fs::write(&first, jpeg).unwrap();

    let open = |path| e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let doc = open(first);
    assert_eq!(e.document(doc).unwrap().size, Size { w: 4, h: 8 });
    let xcf = dir.join("b.xcf");
    e.execute(Command::SaveDocument { doc, path: xcf.clone() }).unwrap();
    let png = export(open(xcf), "c.png");
    let bytes = std::fs::read(&png).unwrap();
    assert!(has(&bytes, &exif(1)) && has(&bytes, b"<xmp/>"));
    let last = std::fs::read(export(open(png), "d.jpg")).unwrap();
    assert!(has(&last, &exif(1)) && has(&last, b"<xmp/>"));
    // WebP 帶 EXIF 與 XMP;TIFF 只帶 XMP。
    let webp = export(open(dir.join("b.xcf")), "f.webp");
    let back = std::fs::read(export(open(webp), "g.jpg")).unwrap();
    assert!(has(&back, &exif(1)) && has(&back, b"<xmp/>"));
    let tiff = export(open(dir.join("b.xcf")), "h.tif");
    let back = std::fs::read(export(open(tiff), "i.jpg")).unwrap();
    // 只有方向的 EXIF 在 TIFF 沒有要帶的欄位。
    assert!(!has(&back, &exif(1)) && has(&back, b"<xmp/>"));
    // IPTC 只有 JPEG、TIFF 寫得出來,經 XCF 保留。
    let again = std::fs::read(export(open(dir.join("b.xcf")), "e.jpg")).unwrap();
    assert!(has(&again, b"8BIM-iptc"));
    // `include-*` 關掉的那幾種不寫進匯出檔。
    let doc = open(dir.join("b.xcf"));
    let path = dir.join("j.jpg");
    let options = ["include-exif", "include-xmp", "include-iptc"].map(|k| (k.to_owned(), Value::Bool(false))).into();
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options }).unwrap();
    let bare = std::fs::read(path).unwrap();
    assert!(!has(&bare, &exif(1)) && !has(&bare, b"<xmp/>") && !has(&bare, b"8BIM-iptc"));
    let _ = std::fs::remove_dir_all(dir);
}

/// 大端的 EXIF(Make 與 Exif 子目錄的曝光時間)和 IPTC 經 TIFF 往返。
#[test]
fn tiff_carries_exif_and_iptc() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-tiff-exif-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 8, h: 4 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: None, resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let export = |doc, name: &str| {
        let path = dir.join(name);
        e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }).unwrap();
        path
    };
    let open = |path| e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let exif = [
        &b"MM\0*\0\0\0\x08"[..],
        // IFD0(位置 8):Make(資料在 38)、Exif 子目錄(44)。
        b"\0\x02\x01\x0F\0\x02\0\0\0\x06\0\0\0\x26\x87\x69\0\x04\0\0\0\x01\0\0\0\x2C\0\0\0\0",
        b"Canon\0",
        // 子目錄:ExposureTime = 1/125(資料在 62)。
        b"\0\x01\x82\x9A\0\x05\0\0\0\x01\0\0\0\x3E\0\0\0\0\0\0\0\x01\0\0\0\x7D",
    ]
    .concat();
    let iptc = b"Photoshop 3.0\x008BIM\x04\x04\0\0\0\0\0\x08\x1C\x02\x05\0\x03abc";
    let segment = |marker: u8, body: Vec<u8>| [&[0xFF, marker][..], &(body.len() as u16 + 2).to_be_bytes(), &body].concat();
    let first = export(doc, "a.jpg");
    let mut jpeg = std::fs::read(&first).unwrap();
    jpeg.splice(2..2, [segment(0xE1, [&b"Exif\0\0"[..], &exif].concat()), segment(0xED, iptc.to_vec())].concat());
    std::fs::write(&first, jpeg).unwrap();

    let tiff = export(open(first), "b.tif");
    let written = std::fs::read(&tiff).unwrap();
    let rational = [1, 0, 0, 0, 125, 0, 0, 0];
    assert!(has(&written, b"Canon\0") && has(&written, &rational) && has(&written, b"\x1C\x02\x05\0\x03abc"));
    let back = std::fs::read(export(open(tiff), "c.jpg")).unwrap();
    assert!(has(&back, b"Exif\0\0II*\0") && has(&back, b"Canon\0") && has(&back, &rational) && has(&back, iptc));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn gif_keeps_ascii_comments() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 2, h: 2 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: None, resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let path = std::env::temp_dir().join(format!("gimp-rust-comment-{}.gif", std::process::id()));
    // 超過一個子區塊(255 位元組)的註解。
    for (comment, kept) in [("a".repeat(300), 300), ("中文".into(), 0)] {
        e.execute(Command::SetImageComment { doc, comment }).unwrap();
        e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }).unwrap();
        let opened = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
        assert_eq!(e.document(opened).unwrap().comment.len(), kept);
    }
    let _ = std::fs::remove_file(path);
}
