//! Image > Mode、Precision 與 Use sRGB Profile。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Precision, Rgba, Size, TransferFunction, Unit};
use gimp_engine_mem::MemEngine;

fn red() -> (MemEngine, gimp_engine::DocId) {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 4, h: 4 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    (e, doc)
}

fn pixel(e: &MemEngine, doc: gimp_engine::DocId) -> Vec<u8> {
    let layer = e.document(doc).unwrap().layers[0].id;
    e.read_layer(doc, layer, gimp_engine::Rect::new(0, 0, 1, 1)).unwrap().0.data
}

#[test]
fn grayscale_takes_the_luminance_in_linear_light() {
    let (e, doc) = red();
    e.execute(Command::ConvertToGrayscale { doc }).unwrap();
    assert!(e.document(doc).unwrap().format.is_gray());
    // 線性亮度 0.2225045 編碼成 sRGB。
    assert_eq!(pixel(&e, doc), [130, 130, 130, 255]);
    e.execute(Command::ConvertToRgb { doc }).unwrap();
    assert!(!e.document(doc).unwrap().format.is_gray());
}

#[test]
fn precision_and_encoding_keep_the_picture() {
    let (e, doc) = red();
    for (precision, linear) in [(Precision::U16, false), (Precision::F32, true), (Precision::F16, false), (Precision::U32, false), (Precision::F64, true), (Precision::U8, true), (Precision::U8, false)] {
        e.execute(Command::ConvertPrecision { doc, precision, linear }).unwrap();
        let info = e.document(doc).unwrap();
        assert_eq!(info.format.precision, precision, "precision");
        assert_eq!(info.color_space.transfer == TransferFunction::Linear, linear, "encoding");
        assert_eq!(pixel(&e, doc), [255, 0, 0, 255], "{precision:?} linear={linear}");
    }
}

#[test]
fn use_srgb_profile_sets_the_profile_aside() {
    let (e, doc) = red();
    let profile = gimp_engine_mem::builtin_profile(false, false);
    e.execute(Command::AssignProfile { doc, profile: Some(profile.clone()) }).unwrap();
    e.execute(Command::SetUseSrgbProfile { doc, on: true }).unwrap();
    let info = e.document(doc).unwrap();
    assert!(info.icc_profile.is_none() && info.has_hidden_profile);
    e.execute(Command::SetUseSrgbProfile { doc, on: false }).unwrap();
    assert_eq!(e.document(doc).unwrap().icc_profile.as_deref(), Some(&profile));
}
