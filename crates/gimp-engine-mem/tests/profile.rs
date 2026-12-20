//! 色彩描述檔的指派與轉換(Little CMS):指派不動像素,轉換改像素與描述檔,都可以 Undo;不支援的文件明確拒絕。

use gimp_engine::{
    BlendSpace, ColorSpace, Command, DocId, Engine, PixelFormat, RenderingIntent, Resolution, Rgba, Size, Unit,
};
use gimp_engine_mem::MemEngine;
use lcms2::{CIExyY, CIExyYTRIPLE, Profile, ToneCurve};

/// 一個比 sRGB 大得多的 RGB 描述檔(ProPhoto 類原色,sRGB 曲線):轉進去的顏色在數值上會變。
fn wide_profile() -> Vec<u8> {
    let g = ToneCurve::new_parametric(4, &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045]).unwrap();
    let d65 = CIExyY { x: 0.3127, y: 0.3290, Y: 1.0 };
    let primaries = CIExyYTRIPLE {
        Red: CIExyY { x: 0.7347, y: 0.2653, Y: 1.0 },
        Green: CIExyY { x: 0.1596, y: 0.8404, Y: 1.0 },
        Blue: CIExyY { x: 0.0366, y: 0.0001, Y: 1.0 },
    };
    Profile::new_rgb(&d65, &primaries, &[&g, &g, &g]).unwrap().icc().unwrap()
}

fn new_doc(e: &MemEngine, format: PixelFormat, color_space: ColorSpace, bg: Rgba) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w: 8, h: 8 },
        format,
        color_space,
        blend_space: BlendSpace::Linear,
        background: Some(bg),
        resolution: Resolution::default(),
        unit: Unit::Pixel,
    })
    .unwrap()
    .created_docs[0]
}

const TEAL: Rgba = Rgba { r: 0.2, g: 0.6, b: 0.5, a: 0.8 };

fn convert(doc: DocId, profile: Option<Vec<u8>>) -> Command {
    Command::ConvertProfile { doc, profile, intent: RenderingIntent::default(), black_point_compensation: true }
}

#[test]
fn assigning_a_profile_does_not_touch_the_pixels_and_can_be_undone() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, TEAL);
    let before = e.flatten(doc).unwrap().data;
    e.execute(Command::AssignProfile { doc, profile: Some(wide_profile()) }).unwrap();
    assert_eq!(e.document(doc).unwrap().icc_profile.as_deref(), Some(&wide_profile()));
    assert_eq!(e.flatten(doc).unwrap().data, before);
    e.undo(doc).unwrap();
    assert!(e.document(doc).unwrap().icc_profile.is_none());
}

#[test]
fn converting_changes_the_numbers_keeps_alpha_and_round_trips() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, TEAL);
    let before = e.flatten(doc).unwrap().data;
    e.execute(convert(doc, Some(wide_profile()))).unwrap();
    assert_eq!(e.document(doc).unwrap().icc_profile.as_deref(), Some(&wide_profile()));
    let wide = e.flatten(doc).unwrap().data;
    assert_ne!(wide[..3], before[..3], "the same colour has other numbers in the wide space");
    assert_eq!(wide[3], before[3], "alpha is copied");
    e.execute(convert(doc, None)).unwrap();
    assert!(e.document(doc).unwrap().icc_profile.is_none());
    let back = e.flatten(doc).unwrap().data;
    for c in 0..3 {
        assert!((back[c] as i32 - before[c] as i32).abs() <= 2, "channel {c}: {} vs {}", back[c], before[c]);
    }
    assert_eq!(back[3], before[3]);
    // Undo 回到轉換前的位元組。
    e.undo(doc).unwrap();
    e.undo(doc).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data, before);
    assert!(e.document(doc).unwrap().icc_profile.is_none());
}

#[test]
fn converting_to_the_current_profile_does_nothing() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, TEAL);
    let history = e.document(doc).unwrap().history;
    e.execute(convert(doc, None)).unwrap();
    assert_eq!(e.document(doc).unwrap().history, history, "no undo step for a no-op");
    e.execute(Command::AssignProfile { doc, profile: Some(wide_profile()) }).unwrap();
    let history = e.document(doc).unwrap().history;
    e.execute(convert(doc, Some(wide_profile()))).unwrap();
    assert_eq!(e.document(doc).unwrap().history, history);
}

#[test]
fn a_16_bit_document_converts_with_16_bit_precision() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA16, ColorSpace::SRGB, TEAL);
    let before = e.flatten(doc).unwrap().data;
    e.execute(convert(doc, Some(wide_profile()))).unwrap();
    e.execute(convert(doc, None)).unwrap();
    let back = e.flatten(doc).unwrap().data;
    for c in 0..3 {
        let (a, b) = (u16::from_le_bytes([back[c * 2], back[c * 2 + 1]]) as i32, u16::from_le_bytes([before[c * 2], before[c * 2 + 1]]) as i32);
        assert!((a - b).abs() <= 40, "channel {c}: {a} vs {b}"); // 16 位元的往返遠比 8 位元精確(257 碼一階)
    }
}

#[test]
fn the_profile_survives_a_save_after_conversion() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, TEAL);
    e.execute(convert(doc, Some(wide_profile()))).unwrap();
    let path = std::env::temp_dir().join("gimp-rust-profile-tests.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let d2 = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e.document(d2).unwrap().icc_profile.as_deref(), Some(&wide_profile()));
    assert_eq!(e.flatten(d2).unwrap().data, e.flatten(doc).unwrap().data);
}

#[test]
fn unsupported_documents_and_bad_profiles_are_refused() {
    let e = MemEngine::new();
    let rgb = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, TEAL);
    assert!(e.execute(Command::AssignProfile { doc: rgb, profile: Some(vec![1, 2, 3]) }).is_err(), "not an ICC profile");
    let gray = Profile::new_gray(&CIExyY { x: 0.3127, y: 0.3290, Y: 1.0 }, &ToneCurve::new_parametric(1, &[2.2]).unwrap()).unwrap().icc().unwrap();
    assert!(e.execute(convert(rgb, Some(gray))).is_err(), "a gray profile for an RGB image");

    let gray_doc = new_doc(&e, PixelFormat::GRAY_A8, ColorSpace::SRGB, TEAL);
    assert!(e.execute(convert(gray_doc, None)).is_err());
    assert!(e.execute(Command::AssignProfile { doc: gray_doc, profile: Some(wide_profile()) }).is_err());

    let linear = new_doc(&e, PixelFormat::RGBA8, ColorSpace::LINEAR_SRGB, TEAL);
    assert!(e.execute(convert(linear, Some(wide_profile()))).is_err(), "linear storage is not converted yet");
    let float = new_doc(&e, PixelFormat::RGBA_F32, ColorSpace::LINEAR_SRGB, TEAL);
    assert!(e.execute(convert(float, Some(wide_profile()))).is_err());
    assert!(e.execute(Command::AssignProfile { doc: float, profile: Some(wide_profile()) }).is_ok(), "assigning needs no pixel work");
}
