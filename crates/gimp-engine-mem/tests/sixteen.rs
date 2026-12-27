//! 16 位元整數文件:儲存、合成、填色、PNG 往返;還沒支援的運算要明確拒絕。

use gimp_engine::command::{LayerPatch, LayerPosition, SelectionOp, SelectionShape};
use gimp_engine::{
    BlendSpace, ColorSpace, Command, DocId, Engine, LayerKind, PixelFormat, Rect, Resolution, Rgba, Size, Unit,
};
use gimp_engine_mem::MemEngine;

fn new_doc(e: &MemEngine, format: PixelFormat, blend_space: BlendSpace, background: Option<Rgba>) -> gimp_engine::Result<DocId> {
    Ok(e.execute(Command::NewDocument {
        size: Size { w: 300, h: 20 }, // 跨兩個 256 像素的儲存分塊
        format,
        color_space: ColorSpace::SRGB,
        blend_space,
        background,
        resolution: Resolution::default(),
        unit: Unit::Pixel,
        icc_profile: None,
    })?
    .created_docs[0])
}

fn u16_at(data: &[u8], pixel: usize, channel: usize) -> u16 {
    let i = pixel * 8 + channel * 2;
    u16::from_le_bytes([data[i], data[i + 1]])
}

fn gray(v: f32) -> Rgba {
    Rgba { r: v, g: v, b: v, a: 1.0 }
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join("gimp-rust-sixteen-tests");
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

#[test]
fn a_16_bit_document_keeps_more_than_8_bits() {
    let e = MemEngine::new();
    // 0.5001 × 65535 = 32771.5 → 32772;8 位元只能是 128(= 32896/257),差很多。
    let doc = new_doc(&e, PixelFormat::RGBA16, BlendSpace::Linear, Some(Rgba { r: 0.5001, g: 0.0, b: 1.0, a: 1.0 })).unwrap();
    assert_eq!(e.document(doc).unwrap().format, PixelFormat::RGBA16);
    let flat = e.flatten(doc).unwrap();
    assert_eq!(flat.format, PixelFormat::RGBA16);
    assert_eq!(flat.data.len(), 300 * 20 * 8);
    let want = (0.5001f32 * 65535.0 + 0.5) as u16;
    for px in [0, 299, 300 * 19 + 150] {
        assert_eq!(u16_at(&flat.data, px, 0), want, "opaque pixels survive the linear round trip");
        assert_eq!(u16_at(&flat.data, px, 1), 0);
        assert_eq!(u16_at(&flat.data, px, 2), 65535);
        assert_eq!(u16_at(&flat.data, px, 3), 65535);
    }
}

#[test]
fn a_half_transparent_layer_blends_in_linear_light() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA16, BlendSpace::Linear, Some(gray(0.0))).unwrap();
    let top = e
        .execute(Command::AddLayer { doc, name: "White".into(), kind: LayerKind::Raster, at: LayerPosition::Top })
        .unwrap()
        .created_layers[0];
    e.execute(Command::Fill { doc, layer: top, color: gray(1.0) }).unwrap();
    e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { opacity: Some(0.5), ..Default::default() } }).unwrap();
    let flat = e.flatten(doc).unwrap();
    // 線性 0.5 編碼回 sRGB:1.055 × 0.5^(1/2.4) − 0.055 = 0.7354 → 48193。
    let want = ((1.055f64 * 0.5f64.powf(1.0 / 2.4) - 0.055) * 65535.0 + 0.5) as i32;
    let got = u16_at(&flat.data, 10, 0) as i32;
    assert!((got - want).abs() <= 2, "got {got}, want about {want}");
    assert_eq!(u16_at(&flat.data, 10, 3), 65535);
}

#[test]
fn a_selection_limits_the_fill_in_16_bit() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA16, BlendSpace::Linear, Some(gray(0.0))).unwrap();
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(10, 0, 20, 20)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: gray(1.0) }).unwrap();
    let flat = e.flatten(doc).unwrap();
    assert_eq!(u16_at(&flat.data, 5, 0), 0, "outside the selection");
    assert_eq!(u16_at(&flat.data, 20, 0), 65535, "inside the selection");
    assert_eq!(u16_at(&flat.data, 40, 0), 0);
}

#[test]
fn a_16_bit_png_round_trips() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA16, BlendSpace::Linear, Some(Rgba { r: 0.5001, g: 0.25, b: 0.75, a: 1.0 })).unwrap();
    let path = tmp("deep.png");
    e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] }).unwrap();
    let mut reader = png::Decoder::new(std::fs::File::open(&path).unwrap()).read_info().unwrap();
    assert_eq!(reader.info().bit_depth, png::BitDepth::Sixteen);
    let mut buf = vec![0; reader.output_buffer_size()];
    reader.next_frame(&mut buf).unwrap();
    assert_eq!(u16::from_be_bytes([buf[0], buf[1]]), (0.5001f32 * 65535.0 + 0.5) as u16, "PNG samples are big-endian");
    // 開回來還是 16 位元,而且像素相同。
    let e2 = MemEngine::new();
    let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d2).unwrap().format, PixelFormat::RGBA16);
    assert_eq!(e2.flatten(d2).unwrap().data, e.flatten(doc).unwrap().data);
}

#[test]
fn what_is_not_ready_is_refused_not_misread() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA16, BlendSpace::Linear, Some(gray(0.5))).unwrap();
    // 16 位元與浮點都只在線性光合成。
    assert!(new_doc(&e, PixelFormat::RGBA16, BlendSpace::Perceptual, None).is_err());
    assert!(new_doc(&e, PixelFormat::RGBA_F32, BlendSpace::Perceptual, None).is_err());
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
fn the_brush_paints_in_16_bit_across_a_tile_boundary() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA16, BlendSpace::Linear, Some(gray(0.0))).unwrap();
    stroke(&e, doc, gray(1.0), 1.0, false);
    let flat = e.flatten(doc).unwrap();
    let at = |x: usize, y: usize| 300 * y + x;
    assert_eq!(u16_at(&flat.data, at(100, 10), 0), 65535, "stamp centre");
    assert_eq!(u16_at(&flat.data, at(256, 10), 0), 65535, "stamp on the tile boundary");
    assert_eq!(u16_at(&flat.data, at(255, 10), 0), 65535);
    assert_eq!(u16_at(&flat.data, at(200, 10), 0), 65535, "the segment between the two stamps is painted too");
    assert_eq!(u16_at(&flat.data, at(200, 19), 0), 0, "outside the brush");
}

#[test]
fn a_half_opacity_stroke_blends_in_linear_light_in_16_bit() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA16, BlendSpace::Linear, Some(gray(0.0))).unwrap();
    stroke(&e, doc, gray(1.0), 0.5, false);
    let flat = e.flatten(doc).unwrap();
    let want = ((1.055f64 * 0.5f64.powf(1.0 / 2.4) - 0.055) * 65535.0 + 0.5) as i32;
    let got = u16_at(&flat.data, 300 * 10 + 100, 0) as i32;
    assert!((got - want).abs() <= 2, "got {got}, want about {want}");
}

#[test]
fn the_eraser_clears_alpha_in_16_bit() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA16, BlendSpace::Linear, Some(gray(0.5))).unwrap();
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::AddAlphaChannel { doc, layer }).unwrap(); // 用顏色填的 Background 沒有 Alpha 色版,橡皮擦才擦得出透明
    stroke(&e, doc, gray(1.0), 1.0, true);
    let flat = e.flatten(doc).unwrap();
    assert_eq!(u16_at(&flat.data, 300 * 10 + 100, 3), 0);
    assert_eq!(u16_at(&flat.data, 300 * 10 + 200, 3), 0, "the segment between the stamps is erased too");
    assert_eq!(u16_at(&flat.data, 300 * 19 + 200, 3), 65535, "outside the brush");
}

#[test]
fn a_16_bit_document_survives_xcf() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA16, BlendSpace::Linear, Some(Rgba { r: 0.5001, g: 0.25, b: 0.75, a: 1.0 })).unwrap();
    stroke(&e, doc, gray(1.0), 0.5, false);
    let path = tmp("deep.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    // 檔頭:版本標記 14 位元組、寬、高、基底型別(RGB = 0)、精度(U16_NON_LINEAR = 250)。
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(u32::from_be_bytes(bytes[22..26].try_into().unwrap()), 0);
    assert_eq!(u32::from_be_bytes(bytes[26..30].try_into().unwrap()), 250);
    let e2 = MemEngine::new();
    let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d2).unwrap().format, PixelFormat::RGBA16);
    assert_eq!(e2.flatten(d2).unwrap().data, e.flatten(doc).unwrap().data, "every 16-bit sample comes back");
}

#[test]
fn a_gray_16_bit_document_survives_xcf_and_png() {
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::GRAY_A16, BlendSpace::Linear, Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 })).unwrap();
    let flat = e.flatten(doc).unwrap();
    assert_eq!(u16_at(&flat.data, 0, 0), u16_at(&flat.data, 0, 1));
    assert_eq!(u16_at(&flat.data, 0, 1), u16_at(&flat.data, 0, 2), "R = G = B in a gray document");
    let path = tmp("deep_gray.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(u32::from_be_bytes(bytes[22..26].try_into().unwrap()), 1, "GIMP_GRAY");
    let e2 = MemEngine::new();
    let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d2).unwrap().format, PixelFormat::GRAY_A16);
    assert_eq!(e2.flatten(d2).unwrap().data, flat.data);
    let png = tmp("deep_gray.png");
    e.execute(Command::ExportImage { doc, path: png.clone(), format: None, options: vec![] }).unwrap();
    let reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
    assert_eq!((reader.info().color_type, reader.info().bit_depth), (png::ColorType::Grayscale, png::BitDepth::Sixteen));
}

/// 左半邊白、右半邊黑的 16 位元圖,數值不能用 8 位元表示。
fn halves(e: &MemEngine) -> (DocId, gimp_engine::LayerId) {
    let doc = new_doc(e, PixelFormat::RGBA16, BlendSpace::Linear, Some(Rgba { r: 0.5001, g: 0.0, b: 0.0, a: 1.0 })).unwrap();
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 100, 20)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: Rgba { r: 0.2501, g: 1.0, b: 0.0, a: 1.0 } }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    (doc, layer)
}

#[test]
fn flip_moves_16_bit_pixels_without_touching_their_values() {
    let e = MemEngine::new();
    let (doc, layer) = halves(&e);
    let before = e.flatten(doc).unwrap().data;
    e.execute(Command::Flip { doc, layer, horizontal: true }).unwrap();
    let after = e.flatten(doc).unwrap().data;
    // 第 0 列:翻轉後第 x 個像素是原本的第 299 − x 個(整個 8 位元組)。
    for x in [0usize, 5, 150, 250, 299] {
        assert_eq!(after[x * 8..x * 8 + 8], before[(299 - x) * 8..(299 - x) * 8 + 8], "x = {x}");
    }
    e.execute(Command::Flip { doc, layer, horizontal: true }).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data, before, "flipping twice is the identity");
}

#[test]
fn crop_keeps_16_bit_samples() {
    let e = MemEngine::new();
    let (doc, _) = halves(&e);
    let before = e.flatten(doc).unwrap().data;
    e.execute(Command::Crop { doc, rect: Rect::new(90, 2, 30, 10), delete_pixels: true }).unwrap();
    let after = e.flatten(doc).unwrap();
    assert_eq!(after.size, Size { w: 30, h: 10 });
    for (x, y) in [(0usize, 0usize), (9, 3), (10, 3), (29, 9)] {
        let (sx, sy) = (x + 90, y + 2);
        assert_eq!(after.data[(y * 30 + x) * 8..(y * 30 + x) * 8 + 8], before[(sy * 300 + sx) * 8..(sy * 300 + sx) * 8 + 8], "({x}, {y})");
    }
}

#[test]
fn a_floating_selection_anchors_back_exactly_in_16_bit() {
    let e = MemEngine::new();
    let (doc, layer) = halves(&e);
    let before = e.flatten(doc).unwrap().data;
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(40, 4, 120, 10)) }).unwrap();
    e.execute(Command::FloatSelection { doc, layer }).unwrap();
    e.execute(Command::AnchorFloating { doc }).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data, before, "float then anchor changes nothing");
    // 取消浮動也要回到原狀。
    e.execute(Command::FloatSelection { doc, layer }).unwrap();
    e.execute(Command::CancelFloating { doc }).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data, before);
}

#[test]
fn the_bucket_fills_a_region_found_on_the_8_bit_view() {
    use gimp_engine::command::WandOptions;
    let e = MemEngine::new();
    let (doc, layer) = halves(&e); // 左 100 像素與右邊是兩種顏色
    let fill = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
    e.execute(Command::BucketFill { doc, layer, at: Some(gimp_engine::Point { x: 150, y: 5 }), also: Vec::new(), color: fill, opacity: 1.0, options: WandOptions::default(), mode: Default::default(), border: None })
        .unwrap();
    let flat = e.flatten(doc).unwrap();
    assert_eq!(u16_at(&flat.data, 150, 2), 65535, "the right region is now blue");
    assert_eq!(u16_at(&flat.data, 150, 0), 0);
    assert_eq!(u16_at(&flat.data, 10, 2), 0, "the left region is untouched");
    // 合成經過 16 位元的線性累加器,暗部的編碼值往返最多差 6 碼(見 `linear.rs` 的測試),但仍遠比 8 位元精細(257 碼)。
    let want = (0.2501f32 * 65535.0 + 0.5) as i32;
    assert!((u16_at(&flat.data, 10, 0) as i32 - want).abs() <= 6, "and keeps its 16-bit value");
}

#[test]
fn the_wand_selects_in_a_16_bit_document() {
    use gimp_engine::command::WandOptions;
    let e = MemEngine::new();
    let (doc, layer) = halves(&e);
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Wand { layer, at: gimp_engine::Point { x: 5, y: 5 }, options: WandOptions::default() } })
        .unwrap();
    let b = e.document(doc).unwrap().selection_bounds.expect("something is selected");
    assert_eq!((b.x, b.y, b.w, b.h), (0, 0, 100, 20));
}

fn filter(e: &MemEngine, doc: DocId, layer: gimp_engine::LayerId, name: &str, args: Vec<(String, gimp_engine::Value)>) {
    e.execute(Command::ApplyFilter { doc, layer, filter: gimp_engine::command::ProcedureCall { name: name.into(), args }, region: None }).unwrap();
}

#[test]
fn invert_works_on_16_bit_samples() {
    let e = MemEngine::new();
    let (doc, layer) = halves(&e);
    let before = e.flatten(doc).unwrap().data;
    filter(&e, doc, layer, "gimp:invert", vec![]);
    let after = e.flatten(doc).unwrap().data;
    for px in [10usize, 150, 299] {
        for c in 0..3 {
            let (b, a) = (u16_at(&before, px, c) as i32, u16_at(&after, px, c) as i32);
            assert!((65535 - b - a).abs() <= 6, "pixel {px} channel {c}: {b} -> {a}");
        }
        assert_eq!(u16_at(&after, px, 3), 65535);
    }
}

#[test]
fn offset_wraps_16_bit_pixels() {
    use gimp_engine::Value;
    let e = MemEngine::new();
    let (doc, layer) = halves(&e);
    let before = e.flatten(doc).unwrap().data;
    filter(&e, doc, layer, "gimp:offset", vec![("x".into(), Value::Int(50)), ("y".into(), Value::Int(0)), ("type".into(), Value::Int(2))]);
    let after = e.flatten(doc).unwrap().data;
    for x in [0usize, 49, 50, 120, 299] {
        let from = (x + 300 - 50) % 300;
        assert_eq!(after[x * 8..x * 8 + 8], before[from * 8..from * 8 + 8], "x = {x}");
    }
}

#[test]
fn blur_keeps_a_flat_16_bit_area_flat_and_softens_an_edge() {
    use gimp_engine::Value;
    let e = MemEngine::new();
    let (doc, layer) = halves(&e);
    let before = e.flatten(doc).unwrap().data;
    filter(&e, doc, layer, "gimp:gaussian-blur", vec![("radius".into(), Value::Float(6.0))]);
    let after = e.flatten(doc).unwrap().data;
    let far = |px: usize| (u16_at(&after, px, 0) as i32 - u16_at(&before, px, 0) as i32).abs();
    assert!(far(40) <= 6, "far from the edge the colour is unchanged");
    assert!(far(250) <= 6);
    let (l, r) = (u16_at(&before, 99, 0) as i32, u16_at(&before, 100, 0) as i32);
    let (a, b) = (u16_at(&after, 99, 0) as i32, u16_at(&after, 100, 0) as i32);
    assert!((a - b).abs() < (l - r).abs(), "the step across the edge got smaller: {l},{r} -> {a},{b}");
}

#[test]
fn a_mirror_transform_moves_16_bit_pixels() {
    let e = MemEngine::new();
    let (doc, layer) = halves(&e);
    let before = e.flatten(doc).unwrap().data;
    // x' = 300 − x:沒有內插時,每個像素搬到對稱的位置。
    e.execute(Command::Transform { doc, layer, matrix: [-1.0, 0.0, 0.0, 1.0, 300.0, 0.0, 0.0, 0.0], interpolation: gimp_engine::command::Interpolation::None, resize: Default::default() })
        .unwrap();
    let after = e.flatten(doc).unwrap();
    assert_eq!(after.format, PixelFormat::RGBA16);
    // 取樣經過線性光解碼再編碼,16 位元的值最多差 6 碼(`linear.rs` 的測試)。
    for x in [0usize, 5, 99, 100, 250, 299] {
        for c in 0..4 {
            let (a, b) = (u16_at(&after.data, x, c) as i32, u16_at(&before, 299 - x, c) as i32);
            assert!((a - b).abs() <= 6, "x = {x} channel {c}: {a} vs {b}");
        }
    }
}

#[test]
fn painting_on_a_layer_mask_works_in_a_16_bit_document() {
    use gimp_engine::command::MaskInit;
    let e = MemEngine::new();
    let doc = new_doc(&e, PixelFormat::RGBA16, BlendSpace::Linear, Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 })).unwrap();
    let l = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::SetLayerMask { doc: doc, layer: l, mask: Some(MaskInit::Black), invert: false }).unwrap();
    let alpha = |x: usize| u16_at(&e.flatten(doc).unwrap().data, x, 3);
    assert_eq!((alpha(0), alpha(299)), (0, 0), "a black mask hides the layer");

    // Fill the left part of the mask white (the mask is the edit target), then the whole mask with mid-grey.
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 150, 20)) }).unwrap();
    e.execute(Command::Fill { doc, layer: l, color: gray(1.0) }).unwrap();
    assert_eq!((alpha(0), alpha(149), alpha(150)), (65535, 65535, 0));
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    e.execute(Command::Fill { doc, layer: l, color: gray(0.5) }).unwrap();
    // The mask has the document precision: 0.5 → 32768, not 128 · 257.
    assert_eq!((alpha(0), alpha(299)), (32768, 32768));
    e.undo(doc).unwrap();
    assert_eq!((alpha(0), alpha(299)), (65535, 0));
}
