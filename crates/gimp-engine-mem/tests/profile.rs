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
        icc_profile: None,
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
    e.execute(Command::SetSimulation { doc, profile: Some(cmyk.clone()), intent: RenderingIntent::RelativeColorimetric, black_point_compensation: false }).unwrap();
    let proof = |gamut_check| DisplayColor { soft_proof: Some(SoftProof { gamut_check, ..Default::default() }), ..Default::default() };
    e.execute(Command::SetDisplayColor { doc, display: proof(false) }).unwrap();
    let proofed = shown(&e, doc);
    assert_ne!(proofed, plain, "pure sRGB green is outside the CMYK gamut and is clipped in the simulation");
    e.execute(Command::SetDisplayColor { doc, display: proof(true) }).unwrap();
    let marked = shown(&e, doc);
    assert_eq!(marked[..4], [255, 0, 255, 255], "out-of-gamut colours get the magenta alarm colour (BGRA): {marked:?}");
    assert_ne!(marked, proofed);
    // 自訂警告色(sRGB (10, 200, 30))。
    let custom = DisplayColor { soft_proof: Some(SoftProof { gamut_check: true, alarm: [10, 200, 30] }), ..Default::default() };
    e.execute(Command::SetDisplayColor { doc, display: custom }).unwrap();
    assert_eq!(shown(&e, doc)[..4], [30, 200, 10, 255]);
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
        icc_profile: None,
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

// ---- LUT 型的 RGB 描述檔(沒有原色標籤) ----

/// 手工組一個 v2 的 lut16 RGB 顯示描述檔,內容等於 sRGB(A2B0 / B2A0 各是 33 格的 CLUT)。
/// 它沒有 `rXYZ` / `gXYZ` / `bXYZ`,所以取不出原色,線性版本做不出來。
fn lut_srgb_profile() -> Vec<u8> {
    const M: [[f64; 3]; 3] = [[0.4360747, 0.3850649, 0.1430804], [0.2225045, 0.7168786, 0.0606169], [0.0139322, 0.0971045, 0.7141733]];
    const INV: [[f64; 3]; 3] = [[3.1338561, -1.6168667, -0.4906146], [-0.9787684, 1.9161415, 0.0334540], [0.0719453, -0.2289914, 1.4052427]];
    let decode = |v: f64| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let encode = |v: f64| { let v = v.clamp(0.0, 1.0); if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 } };
    const G: usize = 33;
    let u16s = |v: f64| ((v * 65535.0).round().clamp(0.0, 65535.0) as u16).to_be_bytes();
    let fixed = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let lut = |clut: Vec<u8>| {
        let mut t = b"mft2".to_vec();
        t.extend([0; 4]);
        t.extend([3, 3, G as u8, 0]);
        for r in 0..3 { for c in 0..3 { t.extend(fixed(if r == c { 1.0 } else { 0.0 })); } }
        t.extend(2u16.to_be_bytes());
        t.extend(2u16.to_be_bytes());
        for _ in 0..3 { t.extend([0, 0, 0xFF, 0xFF]); }
        t.extend(clut);
        for _ in 0..3 { t.extend([0, 0, 0xFF, 0xFF]); }
        t
    };
    // PCS 的 XYZ 以 1.0 = 0x8000 編碼:CLUT 的 u16 = XYZ * 32768。
    let (mut a2b, mut b2a) = (vec![], vec![]);
    for i in 0..G { for j in 0..G { for k in 0..G {
        let rgb = [i, j, k].map(|n| n as f64 / (G - 1) as f64);
        let lin = rgb.map(decode);
        for row in M { a2b.extend(((row.iter().zip(lin).map(|(m, l)| m * l).sum::<f64>() * 32768.0).round().clamp(0.0, 65535.0) as u16).to_be_bytes()); }
        let xyz = rgb.map(|v| v * 65535.0 / 32768.0);
        for row in INV { b2a.extend(u16s(encode(row.iter().zip(xyz).map(|(m, x)| m * x).sum::<f64>()))); }
    } } }
    let xyz_tag = |x: f64, y: f64, z: f64| { let mut t = b"XYZ ".to_vec(); t.extend([0; 4]); for v in [x, y, z] { t.extend(fixed(v)); } t };
    let tags = [(*b"A2B0", lut(a2b)), (*b"B2A0", lut(b2a)), (*b"wtpt", xyz_tag(0.9642, 1.0, 0.8249))];
    let mut body = vec![];
    let mut table = (tags.len() as u32).to_be_bytes().to_vec();
    let base = 128 + 4 + 12 * tags.len();
    for (sig, data) in &tags {
        table.extend(sig);
        table.extend(((base + body.len()) as u32).to_be_bytes());
        table.extend((data.len() as u32).to_be_bytes());
        body.extend(data);
        while body.len() % 4 != 0 { body.push(0); }
    }
    let mut h = vec![0u8; 128];
    h[8..12].copy_from_slice(&0x0240_0000u32.to_be_bytes());
    h[12..16].copy_from_slice(b"mntr");
    h[16..20].copy_from_slice(b"RGB ");
    h[20..24].copy_from_slice(b"XYZ ");
    h[36..40].copy_from_slice(b"acsp");
    for (n, v) in [0.9642, 1.0, 0.8249].into_iter().enumerate() { h[68 + n * 4..72 + n * 4].copy_from_slice(&fixed(v)); }
    let mut out = h;
    out.extend(table);
    out.extend(body);
    let len = out.len() as u32;
    out[0..4].copy_from_slice(&len.to_be_bytes());
    out
}

#[test]
fn a_lut_rgb_profile_converts_integer_documents_but_not_linear_or_float_ones() {
    let lut = lut_srgb_profile();
    // 先確定這個手工描述檔是 Little CMS 讀得懂的 RGB LUT 描述檔。
    let p = Profile::new_icc(&lut).expect("a valid ICC profile");
    assert!(!p.has_tag(lcms2::TagSignature::RedColorantTag) && p.has_tag(lcms2::TagSignature::AToB0Tag));

    let e = MemEngine::new();
    // 8 位元感知文件:直接用描述檔本身轉,不需要原色;內容等於 sRGB,所以顏色幾乎不變(33 格的 CLUT 在暗部內插,差幾個碼)。
    let doc = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, TEAL);
    let before = e.flatten(doc).unwrap().data;
    e.execute(convert(doc, Some(lut.clone()))).unwrap();
    let after = e.flatten(doc).unwrap().data;
    for c in 0..3 {
        assert!((after[c] as i32 - before[c] as i32).abs() <= 6, "channel {c}: {} vs {}", after[c], before[c]);
    }
    assert_eq!(after[3], before[3]);

    // 線性與浮點文件要原色:明確拒絕,文件不變。
    for (format, space) in [(PixelFormat::RGBA_F32, ColorSpace::LINEAR_SRGB), (PixelFormat::RGBA16, ColorSpace::LINEAR_SRGB)] {
        let doc = new_doc(&e, format, space, TEAL);
        let history = e.document(doc).unwrap().history;
        let err = e.execute(convert(doc, Some(lut.clone()))).unwrap_err().to_string();
        assert!(err.contains("LUT based"), "{err}");
        assert_eq!(e.document(doc).unwrap().history, history);
        assert!(e.document(doc).unwrap().icc_profile.is_none());
        // 指派不需要原色。
        e.execute(Command::AssignProfile { doc, profile: Some(lut.clone()) }).unwrap();
    }
}

#[test]
fn a_new_document_can_start_with_a_profile() {
    let e = MemEngine::new();
    let make = |format, profile| {
        e.execute(Command::NewDocument {
            size: Size { w: 8, h: 8 },
            format,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(TEAL),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: profile,
        })
    };
    let doc = make(PixelFormat::RGBA8, Some(wide_profile())).unwrap().created_docs[0];
    let info = e.document(doc).unwrap();
    assert_eq!(info.icc_profile.as_deref(), Some(&wide_profile()));
    assert!(!info.is_dirty(), "a new document with a profile has no unsaved changes");
    assert!(make(PixelFormat::RGBA8, Some(gray_profile(2.2))).is_err(), "a gray profile for an RGB image");
    assert!(make(PixelFormat::GRAY_A8, Some(wide_profile())).is_err(), "an RGB profile for a gray image");
    assert!(make(PixelFormat::GRAY_A8, Some(gray_profile(2.2))).is_ok());
}

#[test]
fn the_simulation_belongs_to_the_image_and_is_saved_with_it() {
    let Ok(cmyk) = std::fs::read(r"C:\Windows\System32\spool\drivers\color\RSWOP.icm") else { return };
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, OPAQUE);
    assert_eq!(e.document(doc).unwrap().simulation, gimp_engine::Simulation::default(), "relative colorimetric, no compensation, no profile");
    let history = e.document(doc).unwrap().history;
    e.execute(Command::SetSimulation { doc, profile: Some(cmyk.clone()), intent: RenderingIntent::Saturation, black_point_compensation: true }).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!(info.history, history, "not an undo step");
    assert_eq!((info.simulation.profile.as_deref(), info.simulation.intent, info.simulation.black_point_compensation), (Some(&cmyk), RenderingIntent::Saturation, true));
    assert!(e.execute(Command::SetSimulation { doc, profile: Some(vec![1, 2, 3]), intent: RenderingIntent::default(), black_point_compensation: false }).is_err());
    let path = std::env::temp_dir().join("gimp-rust-simulation-tests.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let d2 = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e.document(d2).unwrap().simulation, e.document(doc).unwrap().simulation);
}

#[test]
fn a_non_linear_float_document_converts_like_an_8_bit_one() {
    // 非線性浮點:轉換在編碼值上做(同非線性整數文件),結果以 sRGB 編碼看應與 8 位元文件一致。
    let e = MemEngine::new();
    let (a, b) = (new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, OPAQUE), new_doc(&e, PixelFormat::RGBA_F32, ColorSpace::SRGB, OPAQUE));
    for d in [a, b] {
        e.execute(convert(d, Some(wide_profile()))).unwrap();
    }
    let u8px = e.flatten(a).unwrap().data;
    let f = floats(&e.flatten(b).unwrap().data);
    for c in 0..3 {
        let encoded = if f[c] <= 0.003_130_8 { f[c] * 12.92 } else { 1.055 * f[c].powf(1.0 / 2.4) - 0.055 };
        assert!((encoded * 255.0 - u8px[c] as f32).abs() <= 1.5, "channel {c}: {} vs {}", encoded * 255.0, u8px[c]);
    }
    e.execute(convert(b, None)).unwrap();
    let back = floats(&e.flatten(b).unwrap().data);
    let srgb = |v: f32| if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    for (c, v) in [OPAQUE.r, OPAQUE.g, OPAQUE.b].into_iter().enumerate() {
        assert!((back[c] - srgb(v)).abs() < 1e-4, "round trip channel {c}");
    }
}

#[test]
fn non_linear_float_gray_documents_re_encode_their_values() {
    use gimp_engine::{AlphaMode, ColorModel, Precision};
    let e = MemEngine::new();
    let format = PixelFormat::new(ColorModel::Gray, Precision::F32, AlphaMode::Straight);
    let doc = new_doc(&e, format, ColorSpace::SRGB, OPAQUE);
    let before = floats(&e.flatten(doc).unwrap().data);
    e.execute(convert(doc, Some(gray_profile(1.0)))).unwrap();
    let after = floats(&e.flatten(doc).unwrap().data);
    // 目的曲線是直線:編碼值變成原本的亮度,記憶體裡的值(再經 sRGB 解碼)因此變小。
    assert!(after[0] < before[0], "{} vs {}", after[0], before[0]);
    assert_eq!(after[3], before[3]);
}

/// File > Open as Layers:來源沒有描述檔(sRGB)、影像是廣色域時,像素值要轉到影像的描述檔。
#[test]
fn opening_as_layers_converts_to_the_image_profile() {
    let e = MemEngine::new();
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let source = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, red);
    let path = std::env::temp_dir().join("gimp-rust-import-profile.png");
    e.execute(Command::ExportImage { doc: source, path: path.clone(), format: None, options: vec![] }).unwrap();
    let doc = new_doc(&e, PixelFormat::RGBA8, ColorSpace::SRGB, red);
    e.execute(convert(doc, Some(wide_profile()))).unwrap();
    let converted = e.flatten(doc).unwrap().data;
    e.execute(Command::ImportLayers { doc, path: path.clone(), at: gimp_engine::command::LayerPosition::Top }).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data, converted, "the imported red matches the image's converted red");
    let _ = std::fs::remove_file(path);
}

/// 剪裁警告:浮點圖層上超過 1.0 的像素在顯示分塊改成紅色系,範圍內(這裡是透明)的不動;關掉就還原。
#[test]
fn clip_warning_marks_out_of_range_float_pixels() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA_F32, ColorSpace::SRGB, Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
    // Fill 會夾在 0–1,用曝光把線性值推過 1.0。
    let layer = e.document(doc).unwrap().active_layer.unwrap();
    let args = vec![("exposure".to_owned(), gimp_engine::Value::Float(2.0))];
    e.execute(Command::ApplyFilter { doc, layer, filter: gimp_engine::command::ProcedureCall { name: "gimp:exposure".into(), args }, region: None }).unwrap();
    let plain = shown(&e, doc);
    e.execute(Command::SetDisplayColor { doc, display: DisplayColor { clip_warning: true, ..Default::default() } }).unwrap();
    assert_eq!(shown(&e, doc)[..4], [64, 64, 255, 255]);
    e.execute(Command::SetDisplayColor { doc, display: DisplayColor::default() }).unwrap();
    assert_eq!(shown(&e, doc), plain);
}

/// 濾鏡堆疊(非破壞)推出範圍的像素一樣要標。
#[test]
fn clip_warning_sees_the_effect_stack() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA_F32, ColorSpace::SRGB, Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
    let layer = e.document(doc).unwrap().active_layer.unwrap();
    let args = vec![("exposure".to_owned(), gimp_engine::Value::Float(2.0))];
    e.execute(Command::AddEffect { doc, layer, filter: gimp_engine::command::ProcedureCall { name: "gimp:exposure".into(), args }, at: None }).unwrap();
    e.execute(Command::SetDisplayColor { doc, display: DisplayColor { clip_warning: true, ..Default::default() } }).unwrap();
    assert_eq!(shown(&e, doc)[..4], [64, 64, 255, 255]);
}
