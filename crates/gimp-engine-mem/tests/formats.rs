//! JPEG 與 WebP 的匯出 / 開啟往返。

use gimp_engine::command::{Command, LayerPatch, LayerPosition};
use gimp_engine::{BlendSpace, ColorSpace, DocId, Engine, LayerKind, PixelFormat, Point, Resolution, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

fn new_doc(e: &MemEngine, background: Option<Rgba>) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w: 16, h: 8 },
        format: PixelFormat::RGBA8,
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

fn round_trip(e: &MemEngine, doc: DocId, name: &str, options: Vec<(String, Value)>) -> (DocId, Vec<u8>) {
    let path = std::env::temp_dir().join(format!("gimp-rust-formats-{}-{name}", std::process::id()));
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options }).unwrap();
    let opened = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(path);
    (opened, e.flatten(opened).unwrap().data)
}

fn close(a: &[u8], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(&x, y)| x.abs_diff(y) <= 3)
}

#[test]
fn jpeg_flattens_transparency_onto_the_background() {
    let e = MemEngine::new();
    let d = new_doc(&e, None);
    let red = ["background-r", "background-g", "background-b"].into_iter().zip([1.0, 0.0, 0.0]).map(|(k, v)| (k.to_string(), Value::Float(v))).collect();
    let (opened, data) = round_trip(&e, d, "a.jpg", red);
    assert!(close(&data[..4], [255, 0, 0, 255]), "{:?}", &data[..4]);
    let info = e.document(opened).unwrap();
    assert!(!info.layers[0].has_alpha);
    assert_eq!(info.resolution.x, e.document(d).unwrap().resolution.x);
}

#[test]
fn jpeg_export_options_change_the_file() {
    let e = MemEngine::new();
    let d = new_doc(&e, Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }));
    let export = |options: Vec<(&str, Value)>| {
        let path = std::env::temp_dir().join(format!("gimp-rust-formats-{}-o.jpg", std::process::id()));
        let options = options.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        e.execute(Command::ExportImage { doc: d, path: path.clone(), format: None, options }).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(path);
        bytes
    };
    // SOF 標記:漸進式是 FFC2,基準式是 FFC0;其後第 8 位元組是第一個分量的取樣係數。
    let frame = |bytes: &[u8]| bytes.windows(2).position(|w| w == [0xff, 0xc2] || w == [0xff, 0xc0]).map(|i| (bytes[i + 1], bytes[i + 11])).unwrap();
    assert_eq!(frame(&export(vec![])), (0xc2, 0x11));
    assert_eq!(frame(&export(vec![("progressive", Value::Bool(false)), ("sub-sampling", Value::String("sub-sampling-2x2".into()))])), (0xc0, 0x22));
}

#[test]
fn webp_keeps_alpha_and_lossless_is_exact() {
    let e = MemEngine::new();
    let d = new_doc(&e, None);
    let (_, data) = round_trip(&e, d, "b.webp", vec![]);
    assert_eq!(data[3], 0);
    let d = new_doc(&e, Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
    let (_, data) = round_trip(&e, d, "c.webp", vec![("lossless".into(), Value::Bool(true))]);
    assert_eq!(data[..4], [255, 255, 255, 255]);
}

#[test]
fn a_clipped_layer_only_paints_on_the_backdrop_and_survives_xcf_and_psd() {
    let e = MemEngine::new();
    let d = new_doc(&e, Some(Rgba { r: 0.0, g: 0.0, b: 1.0, a: 0.5 }));
    let layer = e
        .execute(Command::AddLayer { doc: d, name: "clip".into(), kind: LayerKind::Raster, at: LayerPosition::Top })
        .unwrap()
        .created_layers[0];
    e.execute(Command::Fill { doc: d, layer, color: Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 } }).unwrap();
    assert_eq!(e.flatten(d).unwrap().data[3], 255);
    let patch = LayerPatch { clip_to_backdrop: Some(true), ..Default::default() };
    e.execute(Command::SetLayer { doc: d, layer, patch }).unwrap();
    let before = e.flatten(d).unwrap().data;
    assert!(close(&before[..4], [255, 0, 0, 128]), "clipped pixel: {:?}", &before[..4]);
    for name in ["d.xcf", "d.psd"] {
        let (opened, data) = round_trip(&e, d, name, vec![]);
        assert!(close(&data[..4], [255, 0, 0, 128]), "{name}: {:?}", &data[..4]);
        let info = e.document(opened).unwrap();
        // PSD 把剪裁圖層和底層包成一個群組(同 GIMP)。
        let layers = if name.ends_with("psd") { &info.layers[0].children } else { &info.layers };
        assert_eq!((layers.len(), layers[0].flags.clip_to_backdrop, layers[1].flags.clip_to_backdrop), (2, true, false), "{name}");
    }
}

#[test]
fn cmyk_export_round_trips_the_colours() {
    let e = MemEngine::new();
    let d = new_doc(&e, Some(Rgba { r: 0.8, g: 0.4, b: 0.2, a: 1.0 }));
    let before = e.flatten(d).unwrap().data;
    for name in ["cmyk.psd", "cmyk.tif"] {
        let (_, after) = round_trip(&e, d, name, vec![("cmyk".into(), Value::Bool(true))]);
        assert!(after[..4].iter().zip(&before[..4]).all(|(a, b)| a.abs_diff(*b) <= 2), "{name}: {:?} vs {:?}", &after[..4], &before[..4]);
    }
}

/// 沒有 alpha 的圖層沒蓋滿畫布時,空白處要匯出成透明,不是黑色。
#[test]
fn an_opaque_layer_smaller_than_the_canvas_exports_transparency() {
    let e = MemEngine::new();
    let doc = new_doc(&e, Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
    e.execute(Command::ResizeCanvas { doc, size: Size { w: 20, h: 8 }, offset: Point { x: 0, y: 0 } }).unwrap();
    for name in ["gap.png", "gap.bmp", "gap.tif"] {
        let (again, _) = round_trip(&e, doc, name, vec![]);
        let top = e.document(again).unwrap().layers[0].id;
        let (pixels, _) = e.read_layer(again, top, gimp_engine::Rect::new(18, 4, 1, 1)).unwrap();
        assert_eq!(pixels.data[3], 0, "{name}");
    }
}


/// APNG:每一格是一個圖層,不合成;名稱帶延遲,偏移照 `fcTL`。
#[test]
fn apng_frames_open_as_layers() {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 4, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_animated(2, 0).unwrap();
        encoder.set_frame_delay(1, 10).unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[255u8; 32]).unwrap();
        writer.set_frame_dimension(2, 1).unwrap();
        writer.set_frame_position(1, 1).unwrap();
        writer.write_image_data(&[9u8; 8]).unwrap();
        writer.finish().unwrap();
    }
    let path = std::env::temp_dir().join("gimp-rust-apng.apng");
    std::fs::write(&path, bytes).unwrap();
    let e = MemEngine::new();
    let doc = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let layers = e.document(doc).unwrap().layers.clone();
    let names: Vec<_> = layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Frame 2 (100ms)", "Background"]);
    assert_eq!((layers[0].offset, layers[0].size), (Point { x: 1, y: 1 }, Size { w: 2, h: 1 }));
}

/// XCF 的 RLE 壓縮讀回來像素相同。
#[test]
fn xcf_saves_with_rle_compression() {
    let e = MemEngine::new();
    let doc = e.execute(Command::NewDocument {
        size: Size { w: 300, h: 70 },
        format: PixelFormat::RGBA8,
        color_space: ColorSpace::SRGB,
        blend_space: BlendSpace::Perceptual,
        background: Some(Rgba { r: 1.0, g: 0.5, b: 0.0, a: 1.0 }),
        resolution: Default::default(),
        unit: Default::default(),
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0];
    let path = std::env::temp_dir().join("gimp-rust-rle.xcf");
    let before = e.flatten(doc).unwrap().data;
    e.execute(Command::SaveDocumentWith { doc, path: path.clone(), options: vec![("compression".into(), Value::String("rle".into()))] }).unwrap();
    // 純色每個平面只要幾個位元組。
    assert!(std::fs::metadata(&path).unwrap().len() < 2000);
    let back = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e.flatten(back).unwrap().data, before);
}
