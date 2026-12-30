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
        e.execute(Command::ConvertPrecision { doc, precision, linear, dither: 0, text_dither: 0 }).unwrap();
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

/// 兩個 8 位元階之間的灰,降到 8 位元:不抖色是單一值,抖色用相鄰兩階湊出原本的亮度。
#[test]
fn lowering_to_8_bit_dithers_only_when_asked() {
    let shades = |dither: u8| {
        let e = MemEngine::new();
        let gray = 100.5 / 255.0;
        let doc = e
            .execute(Command::NewDocument { size: Size { w: 300, h: 300 }, format: PixelFormat { precision: Precision::U16, ..PixelFormat::RGBA8 }, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(Rgba { r: gray, g: gray, b: gray, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
            .unwrap()
            .created_docs[0];
        e.execute(Command::ConvertPrecision { doc, precision: Precision::U8, linear: false, dither, text_dither: 0 }).unwrap();
        let layer = e.document(doc).unwrap().layers[0].id;
        let data = e.read_layer(doc, layer, gimp_engine::Rect::new(0, 0, 300, 300)).unwrap().0.data;
        let mean = data.chunks_exact(4).map(|p| p[0] as f64).sum::<f64>() / 90_000.0;
        let mut values: Vec<u8> = data.chunks_exact(4).map(|p| p[0]).collect();
        values.sort_unstable();
        values.dedup();
        (values, mean)
    };
    assert_eq!(shades(0).0.len(), 1, "no dithering gives a flat result");
    let (values, mean) = shades(1);
    assert_eq!(values, [100, 101], "Floyd-Steinberg mixes the two neighbouring levels");
    assert!((mean - 100.5).abs() < 0.05, "the average is kept: {mean}");
}
