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

// ---- 顯示的色彩管理 ----

use gimp_engine::{DisplayColor, DisplayFormat, Rect, RenderRequest, SoftProof, TilePixels};

fn shown(e: &MemEngine, doc: DocId) -> Vec<u8> {
    let request = RenderRequest { doc, level: 0, region: Rect::new(0, 0, 8, 8), format: DisplayFormat::Bgra8, output: ColorSpace::SRGB, include_pending: false, prefer_gpu: false };
    let batch = e.render_tiles(&request, &[]).unwrap();
    let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tiles") };
    data.to_vec()
}

const OPAQUE: Rgba = Rgba { r: 0.2, g: 0.6, b: 0.5, a: 1.0 };

#[test]
fn display_is_untouched_without_profiles_and_follows_the_document_profile() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, OPAQUE);
    let plain = shown(&e, doc);
    // 指派寬色域描述檔(像素不動):螢幕仍是 sRGB,同樣的數字代表更飽和的顏色,畫面要變。
    e.execute(Command::AssignProfile { doc, profile: Some(wide_profile()) }).unwrap();
    let assigned = shown(&e, doc);
    assert_ne!(assigned, plain);
    // 轉換到寬色域:數字變了、顏色沒變,顯示回到(約)原樣。
    e.undo(doc).unwrap();
    assert_eq!(shown(&e, doc), plain, "undo of the assignment shows the old colours again");
    e.execute(convert(doc, Some(wide_profile()))).unwrap();
    let converted = shown(&e, doc);
    for c in 0..3 {
        assert!((converted[c] as i32 - plain[c] as i32).abs() <= 2, "channel {c}: {} vs {}", converted[c], plain[c]);
    }
}

#[test]
fn a_monitor_profile_changes_the_display_but_not_the_pixels_or_history() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, OPAQUE);
    let (plain, flat, history) = (shown(&e, doc), e.flatten(doc).unwrap().data, e.document(doc).unwrap().history);
    e.execute(Command::SetDisplayColor { doc, display: DisplayColor { monitor_profile: Some(wide_profile()), ..Default::default() } }).unwrap();
    assert_ne!(shown(&e, doc), plain);
    assert_eq!(e.flatten(doc).unwrap().data, flat);
    assert_eq!(e.document(doc).unwrap().history, history);
    e.execute(Command::SetDisplayColor { doc, display: DisplayColor::default() }).unwrap();
    assert_eq!(shown(&e, doc), plain);
    assert!(e.execute(Command::SetDisplayColor { doc, display: DisplayColor { monitor_profile: Some(vec![9; 9]), ..Default::default() } }).is_err());
}

#[test]
fn display_keeps_alpha_and_premultiplication() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, TEAL);
    let plain = shown(&e, doc);
    e.execute(Command::SetDisplayColor { doc, display: DisplayColor { monitor_profile: Some(wide_profile()), ..Default::default() } }).unwrap();
    let wide = shown(&e, doc);
    assert_eq!(wide[3], plain[3]);
    assert!(wide[0] <= wide[3] && wide[1] <= wide[3] && wide[2] <= wide[3], "premultiplied values never exceed alpha");
}

#[test]
fn soft_proofing_with_a_cmyk_profile_changes_the_display() {
    let Ok(cmyk) = std::fs::read(r"C:\Windows\System32\spool\drivers\color\RSWOP.icm") else { return };
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 });
    let plain = shown(&e, doc);
    let proof = |gamut_check| DisplayColor { soft_proof: Some(SoftProof { profile: cmyk.clone(), intent: RenderingIntent::RelativeColorimetric, gamut_check }), ..Default::default() };
    e.execute(Command::SetDisplayColor { doc, display: proof(false) }).unwrap();
    let proofed = shown(&e, doc);
    assert_ne!(proofed, plain, "pure sRGB green is outside the CMYK gamut and is clipped in the simulation");
    e.execute(Command::SetDisplayColor { doc, display: proof(true) }).unwrap();
    let marked = shown(&e, doc);
    assert!(marked[..3].iter().all(|&c| c == marked[0]), "out-of-gamut colours get the gray alarm colour: {marked:?}");
    assert_ne!(marked, proofed);
}
