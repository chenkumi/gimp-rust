//! 嵌入的 ICC 描述檔:只保留、不轉換;XCF(`icc-profile` parasite)與 PNG(iCCP)開檔再存檔不丟失。

use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;
use std::sync::Arc;

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join("gimp-rust-icc-tests");
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

/// 引擎不解析描述檔,所以測試用任意位元組(含 0 與高位元組)當作「未知描述檔」。
fn profile() -> Vec<u8> {
    (0..600u32).map(|i| (i * 7 % 256) as u8).collect()
}

#[test]
fn an_embedded_profile_survives_png_and_xcf() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 4, h: 4 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    assert!(e.document(doc).unwrap().icc_profile.is_none(), "a new document uses the built-in profile");

    // PNG:先寫一個帶描述檔的檔(用 png 直接寫),開啟、存成 XCF、再開、再匯出 PNG。
    let src = tmp("in.png");
    let mut head = png::Info::with_size(2, 2);
    head.icc_profile = Some(std::borrow::Cow::Owned(profile()));
    let mut enc = png::Encoder::with_info(std::fs::File::create(&src).unwrap(), head).unwrap();
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&[255; 16]).unwrap();

    let d1 = e.execute(Command::OpenDocument { path: src }).unwrap().created_docs[0];
    assert_eq!(e.document(d1).unwrap().icc_profile, Some(Arc::new(profile())));

    let xcf = tmp("icc.xcf");
    e.execute(Command::SaveDocument { doc: d1, path: xcf.clone() }).unwrap();
    let d2 = e.execute(Command::OpenDocument { path: xcf }).unwrap().created_docs[0];
    assert_eq!(e.document(d2).unwrap().icc_profile, Some(Arc::new(profile())), "XCF keeps the icc-profile parasite");

    let out = tmp("out.png");
    e.execute(Command::ExportImage { doc: d2, path: out.clone(), format: None, options: vec![] }).unwrap();
    let reader = png::Decoder::new(std::fs::File::open(out).unwrap()).read_info().unwrap();
    assert_eq!(reader.info().icc_profile.as_ref().map(|p| p.to_vec()), Some(profile()), "PNG keeps the iCCP chunk");
}
