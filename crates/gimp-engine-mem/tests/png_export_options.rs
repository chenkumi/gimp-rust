//! PNG 匯出選項(`file-png.c`):交錯、像素格式、透明像素的顏色、bKGD / tIME / pHYs、註解開關。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Rect, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

fn chunk<'a>(png: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at = 8;
    while at + 8 <= png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        if &png[at + 4..at + 8] == name {
            return Some(&png[at + 8..at + 8 + len]);
        }
        at += 12 + len;
    }
    None
}

#[test]
fn options_change_what_is_written() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 13, h: 9 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let dir = std::env::temp_dir().join(format!("gimp-rust-png-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let export = |name: &str, options: Vec<(&str, Value)>| {
        let path = dir.join(name);
        e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: options.into_iter().map(|(k, v)| (k.to_owned(), v)).collect() }).unwrap();
        std::fs::read(path).unwrap()
    };
    let plain = export("a.png", vec![]);
    let woven = export("b.png", vec![("interlaced", Value::Bool(true)), ("compression", Value::Int(1)), ("time", Value::Bool(false)), ("phys", Value::Bool(false)), ("bkgd", Value::Bool(false)), ("format", Value::String("graya16".into()))]);
    let header = |png: &[u8]| chunk(png, b"IHDR").unwrap()[8..].to_vec();
    assert_eq!((header(&plain)[4], header(&woven)), (0, vec![16, 4, 0, 0, 1]));
    for name in [b"tIME", b"pHYs", b"bKGD"] {
        assert!(chunk(&plain, name).is_some() && chunk(&woven, name).is_none(), "{name:?}");
    }
    // 兩種排列都讀得回同樣的尺寸與顏色(灰階版是紅色的亮度)。
    let read = |path: &str| {
        let d = e.execute(Command::OpenDocument { path: dir.join(path) }).unwrap().created_docs[0];
        e.flatten(d).unwrap()
    };
    let (a, b) = (read("a.png"), read("b.png"));
    assert_eq!((a.size, &a.data[..4]), (Size { w: 13, h: 9 }, &[255, 0, 0, 255][..]));
    assert_eq!(b.size, a.size);
    assert!(b.data.chunks_exact(b.data.len() / (13 * 9)).all(|p| p == &b.data[..b.data.len() / (13 * 9)]), "a flat colour survives interlacing");
    std::fs::remove_dir_all(&dir).unwrap();
}
