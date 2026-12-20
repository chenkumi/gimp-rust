//! 色彩描述檔的指派與轉換(Little CMS):指派不動像素,轉換改像素與描述檔,都可以 Undo;不支援的文件明確拒絕。

use gimp_engine::{
    BlendSpace, ColorSpace, Command, DocId, Engine, PixelFormat, RenderingIntent, Resolution, Rgba, Size, Unit,
};
use gimp_engine_mem::MemEngine;
use lcms2::{CIExyY, CIExyYTRIPLE, Profile, ToneCurve};

/// 一個比 sRGB 大得多的 RGB 描述檔(ProPhoto 類原色,sRGB 曲線):轉進去的顏色在數值上會變。
fn wide_profile() -> Vec<u8> {
    // 描述檔內有建立時間(秒):每次重建會差一個位元組,所以只建一次。
    static BYTES: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    BYTES.get_or_init(build_wide_profile).clone()
}

fn build_wide_profile() -> Vec<u8> {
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

const RGBA_F16: PixelFormat = PixelFormat::new(gimp_engine::ColorModel::Rgb, gimp_engine::Precision::F16, gimp_engine::AlphaMode::Straight);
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
    assert!(e.execute(convert(gray_doc, Some(wide_profile()))).is_err(), "an RGB profile for a gray image");
    assert!(e.execute(Command::AssignProfile { doc: gray_doc, profile: Some(wide_profile()) }).is_err());

    let float = new_doc(&e, PixelFormat::RGBA_F32, ColorSpace::LINEAR_SRGB, TEAL);
    assert!(e.execute(Command::ConvertProfile { doc: float, profile: Some(vec![1, 2, 3]), intent: RenderingIntent::default(), black_point_compensation: true }).is_err());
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

fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}

#[test]
fn float_documents_convert_in_linear_light_and_round_trip() {
    for format in [PixelFormat::RGBA_F32, RGBA_F16] {
        let e = MemEngine::new();
        let doc = new_doc(&e, format, ColorSpace::LINEAR_SRGB, TEAL);
        let before = floats(&e.flatten(doc).unwrap().data);
        e.execute(convert(doc, Some(wide_profile()))).unwrap();
        let wide = floats(&e.flatten(doc).unwrap().data);
        assert_ne!(wide[..3], before[..3]);
        assert_eq!(wide[3], before[3], "alpha is copied");
        e.execute(convert(doc, None)).unwrap();
        let back = floats(&e.flatten(doc).unwrap().data);
        let tolerance = if format == RGBA_F16 { 2e-3 } else { 1e-4 };
        for c in 0..3 {
            assert!((back[c] - before[c]).abs() < tolerance, "{format:?} channel {c}: {} vs {}", back[c], before[c]);
        }
        e.undo(doc).unwrap();
        e.undo(doc).unwrap();
        assert_eq!(floats(&e.flatten(doc).unwrap().data), before);
    }
}

#[test]
fn a_linear_8_bit_document_converts_like_the_perceptual_one() {
    // 同一個顏色:線性儲存的文件與感知(sRGB 編碼)儲存的文件轉換後,看到的顏色要一樣。
    let e = MemEngine::new();
    let a = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, OPAQUE);
    let b = new_doc(&e, PixelFormat::RGBA16, ColorSpace::LINEAR_SRGB, OPAQUE);
    e.execute(convert(a, Some(wide_profile()))).unwrap();
    e.execute(convert(b, Some(wide_profile()))).unwrap();
    let (fa, fb) = (e.flatten(a).unwrap().data, e.flatten(b).unwrap().data);
    let b16: Vec<i32> = (0..3).map(|c| u16::from_le_bytes([fb[c * 2], fb[c * 2 + 1]]) as i32).collect();
    for c in 0..3 {
        // flatten 的線性文件輸出是 sRGB 編碼的 16 位元;與 8 位元的結果差在量化內。
        assert!((fa[c] as i32 - (b16[c] + 128) / 257).abs() <= 2, "channel {c}: {} vs {}", fa[c], b16[c]);
    }
}

fn big_doc(e: &MemEngine, size: u32, format: PixelFormat, color_space: ColorSpace) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w: size, h: size },
        format,
        color_space,
        blend_space: BlendSpace::Linear,
        background: Some(TEAL),
        resolution: Resolution::default(),
        unit: Unit::Pixel,
    })
    .unwrap()
    .created_docs[0]
}

#[test]
fn a_background_conversion_reports_progress_and_can_be_cancelled() {
    use gimp_engine::{EngineError, EngineEvent, SubscribeOptions, TaskState};
    let e = MemEngine::new();
    let rx = e.subscribe(SubscribeOptions { capacity: 4096 });
    let doc = big_doc(&e, 2048, PixelFormat::RGBA8, ColorSpace::SRGB);
    e.submit(convert(doc, Some(wide_profile()))).unwrap().wait().unwrap();
    let fractions: Vec<f32> = rx.try_iter().filter_map(|ev| match ev {
        EngineEvent::TaskChanged { state: TaskState::Running, fraction, .. } => Some(fraction),
        _ => None,
    }).collect();
    assert!(fractions.len() >= 2 && fractions.iter().any(|&f| f >= 1.0), "progress reaches 100%: {fractions:?}");

    let doc = big_doc(&e, 4096, PixelFormat::RGBA_F32, ColorSpace::LINEAR_SRGB);
    let rev = e.document(doc).unwrap().revision;
    let task = e.submit(convert(doc, Some(wide_profile()))).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    task.cancel();
    assert!(matches!(task.wait(), Err(EngineError::Cancelled)));
    assert_eq!(e.document(doc).unwrap().revision, rev);
    assert!(e.document(doc).unwrap().icc_profile.is_none());
}

fn gray_profile(gamma: f64) -> Vec<u8> {
    if gamma != 2.2 {
        return Profile::new_gray(&CIExyY { x: 0.3127, y: 0.3290, Y: 1.0 }, &ToneCurve::new_parametric(1, &[gamma]).unwrap()).unwrap().icc().unwrap();
    }
    static BYTES: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    BYTES.get_or_init(|| Profile::new_gray(&CIExyY { x: 0.3127, y: 0.3290, Y: 1.0 }, &ToneCurve::new_parametric(1, &[gamma]).unwrap()).unwrap().icc().unwrap()).clone()
}

#[test]
fn gray_documents_take_gray_profiles() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::GRAY_A8, ColorSpace::SRGB, OPAQUE);
    let before = e.flatten(doc).unwrap().data;
    e.execute(convert(doc, Some(gray_profile(2.2)))).unwrap();
    assert_eq!(e.document(doc).unwrap().icc_profile.as_deref(), Some(&gray_profile(2.2)));
    let after = e.flatten(doc).unwrap().data;
    assert_eq!(after[0], after[1], "still gray");
    assert_eq!(after[3], before[3]);
    // 內建灰階是 sRGB 曲線,與 gamma 2.2 只差一點:值變了,但差距小。
    assert!(after[0] != before[0] && (after[0] as i32 - before[0] as i32).abs() < 12, "{} vs {}", after[0], before[0]);
    e.execute(convert(doc, None)).unwrap();
    assert!((e.flatten(doc).unwrap().data[0] as i32 - before[0] as i32).abs() <= 1);
    // 指派不動像素;灰階描述檔也能存進 XCF。
    e.execute(Command::AssignProfile { doc, profile: Some(gray_profile(2.2)) }).unwrap();
    let path = std::env::temp_dir().join("gimp-rust-gray-profile-tests.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let d2 = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e.document(d2).unwrap().icc_profile.as_deref(), Some(&gray_profile(2.2)));
}

#[test]
fn gray_16_bit_and_float_documents_convert() {
    let e = MemEngine::new();
    let g16 = new_doc(&e, PixelFormat::GRAY_A16, ColorSpace::SRGB, OPAQUE);
    e.execute(convert(g16, Some(gray_profile(2.2)))).unwrap();
    e.execute(convert(g16, None)).unwrap();
    // 線性文件:亮度不變,只換描述檔。
    let gf = new_doc(&e, PixelFormat::new(gimp_engine::ColorModel::Gray, gimp_engine::Precision::F32, gimp_engine::AlphaMode::Straight), ColorSpace::LINEAR_SRGB, OPAQUE);
    let before = e.flatten(gf).unwrap().data;
    e.execute(convert(gf, Some(gray_profile(2.2)))).unwrap();
    assert_eq!(e.flatten(gf).unwrap().data, before);
    assert!(e.document(gf).unwrap().icc_profile.is_some());
}

#[test]
fn a_gray_document_displays_through_its_profile() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::GRAY_A8, ColorSpace::SRGB, OPAQUE);
    let plain = shown(&e, doc);
    e.execute(Command::AssignProfile { doc, profile: Some(gray_profile(1.0)) }).unwrap();
    let dark = shown(&e, doc);
    // 同一個數字當作線性亮度(gamma 1.0)比當作 sRGB 編碼值亮得多。
    assert!(dark[0] > plain[0] + 20 && dark[0] == dark[1] && dark[1] == dark[2], "{} -> {}", plain[0], dark[0]);
    assert_eq!(dark[3], plain[3]);
}
