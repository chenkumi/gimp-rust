//! 灰階文件:像素一律 R = G = B(顏色的入口都先轉灰階),XCF 與 PNG 以灰階型別存讀。

use gimp_engine::command::{BrushSettings, StrokeSample};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };

fn new_doc(e: &MemEngine, format: PixelFormat, background: Option<Rgba>) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w: 100, h: 70 },
        format,
        color_space: ColorSpace::SRGB,
        blend_space: BlendSpace::Linear,
        background,
        resolution: Resolution::default(),
        unit: Unit::Pixel,
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0]
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join("gimp-rust-gray-tests");
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

/// 紅色轉灰階:線性光亮度 0.2127 編碼回 sRGB 是 127(`gray_of` 的算法)。
const RED_AS_GRAY: u8 = 127;

fn assert_gray(data: &[u8]) {
    assert!(data.chunks_exact(4).all(|p| p[0] == p[1] && p[1] == p[2]), "a gray document has R = G = B");
}

#[test]
fn colours_go_through_the_gray_conversion() {
    let e = MemEngine::new();
    // 新文件的背景填色。
    let doc = new_doc(&e, PixelFormat::GRAY_A8, Some(RED));
    assert_eq!(e.document(doc).unwrap().format, PixelFormat::GRAY_A8);
    let flat = e.flatten(doc).unwrap();
    assert_gray(&flat.data);
    assert_eq!(&flat.data[..4], &[RED_AS_GRAY, RED_AS_GRAY, RED_AS_GRAY, 255]);
    // 填色。
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Fill { doc, layer, color: Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 } }).unwrap();
    let flat = e.flatten(doc).unwrap();
    assert_gray(&flat.data);
    assert!(flat.data[0] > RED_AS_GRAY, "green is brighter than red");
    // 筆刷(實心、不透明,中心像素就是顏色)。
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
        mode: Default::default(),
        dynamics: Default::default(),
        mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
        aspect_ratio: 0.0,
        angle: 0.0,
        brush: "round".into(),
        size: 20.0,
        hardness: 1.0,
        spacing: 0.1,
        opacity: 1.0,
        incremental: false,
        hard: true,
        color: RED,
        erase: false,
    };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![StrokeSample { pos: (50.0, 35.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 }] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    let flat = e.flatten(doc).unwrap();
    assert_gray(&flat.data);
    let at = ((35 * 100 + 50) * 4) as usize;
    assert_eq!(&flat.data[at..at + 3], &[RED_AS_GRAY; 3]);
}

#[test]
fn an_rgb_document_keeps_its_colours() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA8, Some(RED));
    let flat = e.flatten(doc).unwrap();
    assert_eq!(&flat.data[..4], &[255, 0, 0, 255]);
}

#[test]
fn a_gray_document_survives_xcf_and_exports_a_gray_png() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::GRAY_A8, Some(RED));
    let path = tmp("gray.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    // 檔頭的基底型別是灰階(寬、高之後的 32 位元)。
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(u32::from_be_bytes(bytes[routine_offset()..routine_offset() + 4].try_into().unwrap()), 1);
    let e2 = MemEngine::new();
    let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d2).unwrap().format, PixelFormat::GRAY_A8);
    assert_eq!(e2.flatten(d2).unwrap().data, e.flatten(doc).unwrap().data);
    // PNG:圖層沒有 alpha,寫成純灰階。
    let png = tmp("gray.png");
    e.execute(Command::ExportImage { doc, path: png.clone(), format: None, options: vec![] }).unwrap();
    let decoder = png::Decoder::new(std::fs::File::open(&png).unwrap());
    let reader = decoder.read_info().unwrap();
    assert_eq!(reader.info().color_type, png::ColorType::Grayscale);
}

/// 檔頭:`gimp xcf v023\0`(14 位元組)之後是寬、高,再來是基底型別。
fn routine_offset() -> usize {
    14 + 4 + 4
}

#[test]
fn precisions_that_are_not_stored_are_refused() {
    // 目前每個精度都有儲存;還沒有的是浮點配感知混合(累加器是 8 位元的那一套),不能默默改用別的方式算。
    let e = MemEngine::new();
    let made = e.execute(Command::NewDocument {
        size: Size { w: 4, h: 4 },
        format: PixelFormat::RGBA_F32,
        color_space: ColorSpace::SRGB,
        blend_space: BlendSpace::Perceptual,
        background: None,
        resolution: Resolution::default(),
        unit: Unit::Pixel,
        icc_profile: None,
    });
    assert!(made.is_err(), "float with perceptual blending is not stored");
}
