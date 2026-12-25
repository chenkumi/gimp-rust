//! 貼到不同格式的文件時轉換;剪貼簿與系統剪貼簿用 PNG 交換。
//! 剪貼簿是行程內共用的,所以只有一個測試。

use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn pasting_converts_and_png_round_trips() {
    let e = MemEngine::new();
    let new = |format, bg| {
        e.execute(Command::NewDocument { size: Size { w: 8, h: 8 }, format, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(bg), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
            .unwrap()
            .created_docs[0]
    };
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let source = new(PixelFormat::RGBA8, red);
    let layer = e.document(source).unwrap().layers[0].id;
    e.execute(Command::Copy { doc: source, layer }).unwrap();

    let png = gimp_engine_mem::clipboard_png().unwrap();
    assert_eq!(&png[1..4], b"PNG");

    for format in [PixelFormat::RGBA16, PixelFormat::RGBA_F32, PixelFormat::GRAY_A8] {
        let doc = new(format, white);
        e.execute(Command::Paste { doc, floating: false, in_place: false }).unwrap();
        let flat = e.flatten(doc).unwrap().data;
        match format {
            PixelFormat::RGBA16 => assert_eq!(&flat[..4], &[255, 255, 0, 0]),
            PixelFormat::GRAY_A8 => assert_eq!(&flat[..4], &[127, 127, 127, 255]),
            _ => assert_eq!(f32::from_le_bytes(flat[..4].try_into().unwrap()), 1.0),
        }
    }

    gimp_engine_mem::set_clipboard_image_file(&png, "png").unwrap();
    assert_eq!(gimp_engine_mem::clipboard_size(), Some((8, 8)));
}
