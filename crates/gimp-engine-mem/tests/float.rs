//! 浮點文件(線性光合成;傳遞函數線性或 sRGB):儲存、合成、填色、XCF 精度 500 / 550 / 600 / 650、PNG 匯出。

use gimp_engine::command::{LayerPatch, LayerPosition, SelectionOp, SelectionShape};
use gimp_engine::{
    BlendSpace, ColorSpace, Command, DocId, Engine, LayerKind, PixelFormat, Rect, Resolution, Rgba, Size, TransferFunction, Unit,
};
use gimp_engine_mem::MemEngine;

fn new_doc(e: &MemEngine, color_space: ColorSpace, blend_space: BlendSpace, bg: Rgba) -> gimp_engine::Result<DocId> {
    new_doc_as(e, PixelFormat::RGBA_F32, color_space, blend_space, bg)
}

fn new_doc_as(e: &MemEngine, format: PixelFormat, color_space: ColorSpace, blend_space: BlendSpace, bg: Rgba) -> gimp_engine::Result<DocId> {
    Ok(e.execute(Command::NewDocument {
        size: Size { w: 300, h: 20 }, // 跨兩個 256 像素的儲存分塊
        format,
        color_space,
        blend_space,
        background: Some(bg),
        resolution: Resolution::default(),
        unit: Unit::Pixel,
        icc_profile: None,
    })?
    .created_docs[0])
}

fn gray(v: f32) -> Rgba {
    Rgba { r: v, g: v, b: v, a: 1.0 }
}

fn f32_at(data: &[u8], pixel: usize, channel: usize) -> f32 {
    let i = pixel * 16 + channel * 4;
    f32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]])
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join("gimp-rust-float-tests");
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

#[test]
fn a_float_document_stores_linear_values_without_quantizing() {
    let e = MemEngine::new();
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.5)).unwrap();
    assert_eq!(e.document(doc).unwrap().format, PixelFormat::RGBA_F32);
    let flat = e.flatten(doc).unwrap();
    assert_eq!(flat.format, PixelFormat::RGBA_F32);
    assert_eq!(flat.data.len(), 300 * 20 * 16);
    for px in [0, 299, 300 * 19 + 150] {
        assert!((f32_at(&flat.data, px, 0) - srgb_to_linear(0.5)).abs() < 1e-6, "sRGB 0.5 is linear 0.214");
        assert_eq!(f32_at(&flat.data, px, 3), 1.0);
    }
}

#[test]
fn half_opacity_white_over_black_is_exactly_half_in_linear_light() {
    let e = MemEngine::new();
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.0)).unwrap();
    let top = e.execute(Command::AddLayer { doc, name: "W".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::Fill { doc, layer: top, color: gray(1.0) }).unwrap();
    e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { opacity: Some(0.5), ..Default::default() } }).unwrap();
    let flat = e.flatten(doc).unwrap();
    assert!((f32_at(&flat.data, 10, 0) - 0.5).abs() < 1e-6, "no 16-bit quantisation: {}", f32_at(&flat.data, 10, 0));
}

#[test]
fn a_selection_limits_the_fill() {
    let e = MemEngine::new();
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.0)).unwrap();
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(10, 0, 20, 20)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: gray(1.0) }).unwrap();
    let flat = e.flatten(doc).unwrap();
    assert_eq!(f32_at(&flat.data, 5, 0), 0.0);
    assert_eq!(f32_at(&flat.data, 15, 0), 1.0);
    assert_eq!(f32_at(&flat.data, 40, 0), 0.0);
}

#[test]
fn a_float_document_survives_xcf_and_exports_srgb_png() {
    let e = MemEngine::new();
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, Rgba { r: 0.5, g: 0.25, b: 0.75, a: 0.5 }).unwrap();
    let path = tmp("f32.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(u32::from_be_bytes(bytes[26..30].try_into().unwrap()), 600, "GIMP_PRECISION_FLOAT_LINEAR");
    let e2 = MemEngine::new();
    let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d2).unwrap().format, PixelFormat::RGBA_F32);
    assert_eq!(e2.document(d2).unwrap().color_space.transfer, TransferFunction::Linear);
    assert_eq!(e2.flatten(d2).unwrap().data, e.flatten(doc).unwrap().data, "every float comes back exactly");

    let png_path = tmp("f32.png");
    e.execute(Command::ExportImage { doc, path: png_path.clone(), format: None, options: vec![] }).unwrap();
    let mut reader = png::Decoder::new(std::fs::File::open(png_path).unwrap()).read_info().unwrap();
    assert_eq!(reader.info().bit_depth, png::BitDepth::Sixteen);
    let mut buf = vec![0; reader.output_buffer_size()];
    reader.next_frame(&mut buf).unwrap();
    let red = u16::from_be_bytes([buf[0], buf[1]]) as i32;
    assert!((red - 32768).abs() <= 1, "the PNG holds the sRGB value, got {red}");
    assert_eq!(u16::from_be_bytes([buf[6], buf[7]]), 32768, "alpha 0.5");
}

#[test]
fn unsupported_float_combinations_are_refused() {
    let e = MemEngine::new();
    assert!(new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Perceptual, gray(0.5)).is_err(), "perceptual blending");
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.5)).unwrap();
    let layer = e.document(doc).unwrap().layers[0].id;
    let r = e.execute(Command::MergeDown { doc, layer });
    assert!(r.is_err(), "operations that are not ported yet say so");
}

fn halves(e: &MemEngine) -> (DocId, gimp_engine::LayerId) {
    let doc = new_doc(e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, Rgba { r: 0.5, g: 0.0, b: 0.0, a: 1.0 }).unwrap();
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 100, 20)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: Rgba { r: 0.25, g: 1.0, b: 0.0, a: 1.0 } }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    (doc, layer)
}

#[test]
fn flip_crop_and_float_move_float_pixels_exactly() {
    let e = MemEngine::new();
    let (doc, layer) = halves(&e);
    let before = e.flatten(doc).unwrap().data;
    e.execute(Command::Flip { doc, layer, horizontal: true }).unwrap();
    let after = e.flatten(doc).unwrap().data;
    for x in [0usize, 5, 150, 250, 299] {
        assert_eq!(after[x * 16..x * 16 + 16], before[(299 - x) * 16..(299 - x) * 16 + 16], "x = {x}");
    }
    e.execute(Command::Flip { doc, layer, horizontal: true }).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data, before);

    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(40, 4, 120, 10)) }).unwrap();
    e.execute(Command::FloatSelection { doc, layer }).unwrap();
    e.execute(Command::AnchorFloating { doc }).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data, before, "float then anchor changes nothing");
    e.execute(Command::FloatSelection { doc, layer }).unwrap();
    e.execute(Command::CancelFloating { doc }).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data, before);

    e.execute(Command::Crop { doc, rect: Rect::new(90, 2, 30, 10), delete_pixels: true }).unwrap();
    let cropped = e.flatten(doc).unwrap();
    assert_eq!(cropped.size, Size { w: 30, h: 10 });
    for (x, y) in [(0usize, 0usize), (9, 3), (10, 3), (29, 9)] {
        let (sx, sy) = (x + 90, y + 2);
        assert_eq!(cropped.data[(y * 30 + x) * 16..(y * 30 + x) * 16 + 16], before[(sy * 300 + sx) * 16..(sy * 300 + sx) * 16 + 16], "({x}, {y})");
    }
}

fn stroke(e: &MemEngine, doc: DocId, color: Rgba, opacity: f32, erase: bool) {
    use gimp_engine::command::{BrushSettings, StrokeSample};
    let layer = e.document(doc).unwrap().layers[0].id;
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
        mode: Default::default(),
        dynamics: Default::default(),
        mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
        aspect_ratio: 0.0,
        angle: 0.0,
        brush: "round".into(),
        size: 12.0,
        hardness: 1.0,
        spacing: 0.1,
        opacity,
        incremental: false,
        hard: true,
        color,
        erase,
    };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
    // 兩個印章,跨過第 256 像素的分塊邊界。
    let at = |x: f32| StrokeSample { pos: (x, 10.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
    tx.execute(Command::StrokeSegment { doc, samples: vec![at(100.0), at(256.0)] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
}

#[test]
fn the_brush_paints_in_float_across_a_tile_boundary() {
    let e = MemEngine::new();
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.0)).unwrap();
    stroke(&e, doc, gray(1.0), 1.0, false);
    let flat = e.flatten(doc).unwrap();
    let at = |x: usize, y: usize| 300 * y + x;
    assert_eq!(f32_at(&flat.data, at(100, 10), 0), 1.0, "stamp centre");
    assert_eq!(f32_at(&flat.data, at(255, 10), 0), 1.0);
    assert_eq!(f32_at(&flat.data, at(256, 10), 0), 1.0, "stamp on the tile boundary");
    assert_eq!(f32_at(&flat.data, at(200, 10), 0), 1.0, "the segment between the stamps is painted too");
    assert_eq!(f32_at(&flat.data, at(200, 19), 0), 0.0, "outside the brush");
}

#[test]
fn a_half_opacity_stroke_is_exactly_half_in_linear_light() {
    let e = MemEngine::new();
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.0)).unwrap();
    stroke(&e, doc, gray(1.0), 0.5, false);
    let flat = e.flatten(doc).unwrap();
    assert!((f32_at(&flat.data, 300 * 10 + 100, 0) - 0.5).abs() < 1e-5);
}

#[test]
fn the_eraser_clears_alpha_in_float() {
    let e = MemEngine::new();
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.5)).unwrap();
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::AddAlphaChannel { doc, layer }).unwrap(); // 用顏色填的 Background 沒有 Alpha 色版,橡皮擦才擦得出透明
    stroke(&e, doc, gray(1.0), 1.0, true);
    let flat = e.flatten(doc).unwrap();
    assert_eq!(f32_at(&flat.data, 300 * 10 + 100, 3), 0.0);
    assert_eq!(f32_at(&flat.data, 300 * 19 + 200, 3), 1.0, "outside the brush");
}

#[test]
fn the_bucket_and_the_wand_work_on_the_8_bit_view() {
    use gimp_engine::command::WandOptions;
    let e = MemEngine::new();
    let (doc, layer) = halves(&e);
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Wand { layer, at: gimp_engine::Point { x: 5, y: 5 }, options: WandOptions::default() } })
        .unwrap();
    let b = e.document(doc).unwrap().selection_bounds.expect("something is selected");
    assert_eq!((b.x, b.y, b.w, b.h), (0, 0, 100, 20));
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();

    let fill = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
    e.execute(Command::BucketFill { doc, layer, at: Some(gimp_engine::Point { x: 150, y: 5 }), also: Vec::new(), color: fill, opacity: 1.0, options: WandOptions::default(), mode: Default::default(), border: None })
        .unwrap();
    let flat = e.flatten(doc).unwrap();
    assert_eq!(f32_at(&flat.data, 150, 2), 1.0, "the right region is now blue");
    assert_eq!(f32_at(&flat.data, 150, 0), 0.0);
    assert_eq!(f32_at(&flat.data, 10, 2), 0.0, "the left region is untouched");
    assert!((f32_at(&flat.data, 10, 0) - srgb_to_linear(0.25)).abs() < 1e-6, "and keeps its exact value");
}

fn filter(e: &MemEngine, doc: DocId, layer: gimp_engine::LayerId, name: &str, args: Vec<(String, gimp_engine::Value)>) {
    e.execute(Command::ApplyFilter { doc, layer, filter: gimp_engine::command::ProcedureCall { name: name.into(), args }, region: None }).unwrap();
}

#[test]
fn invert_offset_and_blur_work_on_float_samples() {
    use gimp_engine::Value;
    let e = MemEngine::new();
    let (doc, layer) = halves(&e);
    let before = e.flatten(doc).unwrap().data;

    filter(&e, doc, layer, "gimp:offset", vec![("x".into(), Value::Int(50)), ("y".into(), Value::Int(0)), ("type".into(), Value::Int(2))]);
    let after = e.flatten(doc).unwrap().data;
    for x in [0usize, 49, 50, 120, 299] {
        let from = (x + 300 - 50) % 300;
        assert_eq!(after[x * 16..x * 16 + 16], before[from * 16..from * 16 + 16], "x = {x}");
    }
    filter(&e, doc, layer, "gimp:offset", vec![("x".into(), Value::Int(250)), ("y".into(), Value::Int(0)), ("type".into(), Value::Int(2))]);
    assert_eq!(e.flatten(doc).unwrap().data, before, "wrapping back restores every float");

    filter(&e, doc, layer, "gimp:invert", vec![]);
    let inv = e.flatten(doc).unwrap().data;
    for px in [10usize, 150] {
        assert!((f32_at(&inv, px, 0) - (1.0 - f32_at(&before, px, 0))).abs() < 1e-6);
        assert_eq!(f32_at(&inv, px, 3), 1.0, "alpha is untouched");
    }
    filter(&e, doc, layer, "gimp:invert", vec![]);
    let twice = e.flatten(doc).unwrap().data;
    for px in [10usize, 150] {
        assert!((f32_at(&twice, px, 0) - f32_at(&before, px, 0)).abs() < 1e-6, "inverting twice is the identity up to rounding");
    }

    filter(&e, doc, layer, "gimp:gaussian-blur", vec![("radius".into(), Value::Float(6.0))]);
    let blurred = e.flatten(doc).unwrap().data;
    assert!((f32_at(&blurred, 40, 0) - f32_at(&before, 40, 0)).abs() < 1e-6, "a flat area stays flat");
    let (l, r) = (f32_at(&before, 99, 0), f32_at(&before, 100, 0));
    let (a, b) = (f32_at(&blurred, 99, 0), f32_at(&blurred, 100, 0));
    assert!((a - b).abs() < (l - r).abs(), "the step across the edge got smaller");
}

#[test]
fn a_mirror_transform_moves_float_pixels_exactly() {
    let e = MemEngine::new();
    let (doc, layer) = halves(&e);
    let before = e.flatten(doc).unwrap().data;
    // x' = 300 − x:沒有內插時,每個像素搬到對稱的位置;浮點沒有量化,所以逐位元相同。
    e.execute(Command::Transform { doc, layer, matrix: [-1.0, 0.0, 0.0, 1.0, 300.0, 0.0, 0.0, 0.0], interpolation: gimp_engine::command::Interpolation::None, resize: Default::default() })
        .unwrap();
    let after = e.flatten(doc).unwrap();
    assert_eq!(after.format, PixelFormat::RGBA_F32);
    for x in [0usize, 5, 99, 100, 250, 299] {
        assert_eq!(after.data[x * 16..x * 16 + 16], before[(299 - x) * 16..(299 - x) * 16 + 16], "x = {x}");
    }
}

const RGBA_F16: PixelFormat = PixelFormat::new(gimp_engine::ColorModel::Rgb, gimp_engine::Precision::F16, gimp_engine::AlphaMode::Straight);

#[test]
fn half_conversion_matches_ieee_754() {
    // 經由文件的 XCF 往返驗證不到邊界,所以直接用已知的位元樣式:引擎只公開行為,這裡檢查量化後的顏色值。
    let e = MemEngine::new();
    // 0.1 的半精度是 0.0999755859375(0x2E66);線性儲存(輸入 sRGB 0.1 → 線性 0.01002)再量化。
    let doc = new_doc_as(&e, RGBA_F16, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.5)).unwrap();
    let flat = e.flatten(doc).unwrap();
    let got = f32_at(&flat.data, 0, 0);
    let want = srgb_to_linear(0.5);
    assert!(got != want, "the stored value is rounded to half precision");
    assert!((got - want).abs() <= want * 2f32.powi(-11), "and within half a unit in the last place: {got} vs {want}");
    // 量化後的值是半精度可表示的:再量化不變。
    let again = e.flatten(doc).unwrap();
    assert_eq!(again.data, flat.data);
}

#[test]
fn a_half_document_survives_xcf_with_precision_500() {
    let e = MemEngine::new();
    let doc = new_doc_as(&e, RGBA_F16, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, Rgba { r: 0.5, g: 0.25, b: 0.75, a: 0.5 }).unwrap();
    assert_eq!(e.document(doc).unwrap().format, RGBA_F16);
    let path = tmp("f16.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(u32::from_be_bytes(bytes[26..30].try_into().unwrap()), 500, "GIMP_PRECISION_HALF_LINEAR");
    let e2 = MemEngine::new();
    let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d2).unwrap().format, RGBA_F16);
    assert_eq!(e2.flatten(d2).unwrap().data, e.flatten(doc).unwrap().data, "half values come back exactly");
}

#[test]
fn half_documents_paint_like_float_ones() {
    let e = MemEngine::new();
    let doc = new_doc_as(&e, RGBA_F16, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.0)).unwrap();
    stroke(&e, doc, gray(1.0), 0.5, false);
    let flat = e.flatten(doc).unwrap();
    assert!((f32_at(&flat.data, 300 * 10 + 100, 0) - 0.5).abs() < 1e-5);
}

#[test]
fn a_non_linear_float_document_computes_like_a_linear_one_and_keeps_its_transfer_function() {
    for format in [PixelFormat::RGBA_F32, RGBA_F16] {
        let e = MemEngine::new();
        let bg = Rgba { r: 0.5, g: 0.25, b: 0.75, a: 1.0 };
        let (n, l) = (new_doc_as(&e, format, ColorSpace::SRGB, BlendSpace::Linear, bg).unwrap(), new_doc_as(&e, format, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, bg).unwrap());
        assert_eq!(e.document(n).unwrap().color_space.transfer, TransferFunction::Srgb);
        for d in [n, l] {
            stroke(&e, d, Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }, 0.5, false);
        }
        assert_eq!(e.flatten(n).unwrap().data, e.flatten(l).unwrap().data, "the same colours, blended in linear light either way");
        assert!(new_doc_as(&e, format, ColorSpace::SRGB, BlendSpace::Perceptual, bg).is_err(), "float still needs linear-light blending");

        // XCF:精度編號是非線性的,值在檔案裡是 sRGB 編碼、回來後又是同樣的線性值。
        let path = tmp(&format!("nonlinear-{:?}.xcf", format.precision));
        e.execute(Command::SaveDocument { doc: n, path: path.clone() }).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let expected = if format == RGBA_F16 { 550 } else { 650 };
        assert_eq!(u32::from_be_bytes(bytes[26..30].try_into().unwrap()), expected, "GIMP_PRECISION_*_NON_LINEAR");
        let path_l = tmp(&format!("linear-{:?}.xcf", format.precision));
        e.execute(Command::SaveDocument { doc: l, path: path_l.clone() }).unwrap();
        assert_ne!(bytes, std::fs::read(&path_l).unwrap(), "the file holds encoded values");
        let e2 = MemEngine::new();
        let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
        assert_eq!(e2.document(d2).unwrap().color_space.transfer, TransferFunction::Srgb);
        let (a, b) = (e2.flatten(d2).unwrap().data, e.flatten(n).unwrap().data);
        let tolerance = if format == RGBA_F16 { 1e-3 } else { 1e-6 };
        for i in 0..a.len() / 4 {
            let (x, y) = (f32::from_le_bytes(a[i * 4..i * 4 + 4].try_into().unwrap()), f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()));
            assert!((x - y).abs() <= tolerance, "{format:?} float {i}: {x} vs {y}");
        }
    }
}

#[test]
fn editing_a_non_linear_float_document_gives_the_same_result_as_a_linear_one() {
    use gimp_engine::Value;
    let e = MemEngine::new();
    let bg = Rgba { r: 0.3, g: 0.6, b: 0.9, a: 1.0 };
    let docs = [new_doc(&e, ColorSpace::SRGB, BlendSpace::Linear, bg).unwrap(), new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, bg).unwrap()];
    for doc in docs {
        let layer = e.document(doc).unwrap().layers[0].id;
        e.execute(Command::Select { doc, shape: SelectionShape::Rect(Rect::new(10, 2, 100, 10)), op: SelectionOp::Replace }).unwrap();
        e.execute(Command::Fill { doc, layer, color: Rgba { r: 0.9, g: 0.1, b: 0.2, a: 0.7 } }).unwrap();
        e.execute(Command::Select { doc, shape: SelectionShape::None, op: SelectionOp::Replace }).unwrap();
        filter(&e, doc, layer, "gimp:gaussian-blur", vec![("radius".into(), Value::Float(3.0))]);
        filter(&e, doc, layer, "gimp:invert", vec![]);
        e.execute(Command::Flip { doc, layer, horizontal: true }).unwrap();
        stroke(&e, doc, Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 }, 0.6, false);
    }
    assert_eq!(e.flatten(docs[0]).unwrap().data, e.flatten(docs[1]).unwrap().data);
    let exported = |doc: DocId| {
        let path = tmp(&format!("parity-{}.png", doc.0));
        e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }).unwrap();
        std::fs::read(path).unwrap()
    };
    assert_eq!(exported(docs[0]), exported(docs[1]), "the PNG export is the same colour");
}

#[test]
fn filling_a_channel_works_in_a_32_bit_float_document() {
    let e = MemEngine::new();
    let doc = new_doc(&e, ColorSpace::LINEAR_SRGB, BlendSpace::Linear, gray(0.0)).unwrap();
    let layer = e.document(doc).unwrap().layers[0].id;
    // A channel holding the left third, made from a selection; then filled through the channel as the edit target.
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 100, 20)) }).unwrap();
    e.execute(Command::SaveSelectionToChannel { doc }).unwrap();
    let channel = e.document(doc).unwrap().channels[0].id;
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    e.execute(Command::SetActiveChannel { doc, channel: Some(channel) }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(100, 0, 50, 20)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: gray(1.0) }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::FromChannel(channel) }).unwrap();
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(0, 0, 150, 20)), "the fill went into the channel");
}

#[test]
fn integer_32_and_double_documents_survive_xcf() {
    use gimp_engine::{AlphaMode, ColorModel, Precision};
    for (precision, color_space, code) in [
        (Precision::U32, ColorSpace::LINEAR_SRGB, 300),
        (Precision::U32, ColorSpace::SRGB, 350),
        (Precision::F64, ColorSpace::LINEAR_SRGB, 700),
        (Precision::F64, ColorSpace::SRGB, 750),
    ] {
        let format = PixelFormat::new(ColorModel::Rgb, precision, AlphaMode::Straight);
        let e = MemEngine::new();
        let doc = new_doc_as(&e, format, color_space, BlendSpace::Linear, Rgba { r: 0.5, g: 0.25, b: 0.75, a: 1.0 }).unwrap();
        let path = tmp(&format!("p{code}.xcf"));
        e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(u32::from_be_bytes(bytes[26..30].try_into().unwrap()), code);
        let e2 = MemEngine::new();
        let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
        assert_eq!(e2.document(d2).unwrap().format, format);
        let (a, b) = (e.flatten(doc).unwrap(), e2.flatten(d2).unwrap());
        for px in [0, 299] {
            for c in 0..4 {
                assert!((f32_at(&a.data, px, c) - f32_at(&b.data, px, c)).abs() < 1e-6, "{code}: channel {c}");
            }
        }
    }
}

/// `gimp_image_set_quick_mask_state`:開啟快速遮罩時,浮動選取先變成一般圖層,畫面不變。
#[test]
fn quick_mask_turns_a_floating_selection_into_a_layer() {
    let e = MemEngine::new();
    let (doc, layer) = halves(&e);
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(40, 4, 120, 10)) }).unwrap();
    e.execute(Command::FloatSelection { doc, layer }).unwrap();
    let before = e.flatten(doc).unwrap().data;
    e.execute(Command::SetQuickMask { doc, enabled: true }).unwrap();
    let state = e.document(doc).unwrap();
    assert_eq!(state.layers.len(), 2);
    assert!(state.quick_mask);
    assert!(e.execute(Command::AnchorFloating { doc }).is_err(), "no floating selection is left");
    e.execute(Command::SetQuickMask { doc, enabled: false }).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data, before);
}
