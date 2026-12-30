//! XCF 存檔 / 讀檔:存下去再開起來,版面資訊與像素都要一樣。

use gimp_engine::command::{LayerPatch, LayerPosition};
use gimp_engine::{
    BlendMode, BlendSpace, ColorSpace, Command, Engine, Grid, GridStyle, LayerKind, Orientation, PixelFormat, Point,
    Resolution, Rgba, Size, Unit,
};
use gimp_engine_mem::MemEngine;

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join("gimp-rust-xcf-tests");
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

fn doc_with_layers(e: &MemEngine, w: u32, h: u32) -> gimp_engine::DocId {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w, h },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }),
            resolution: Resolution { x: 72.0, y: 96.0 },
            unit: Unit::Millimeter,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let top = e
        .execute(Command::AddLayer { doc, name: "Blue 層".into(), kind: LayerKind::Raster, at: LayerPosition::Top })
        .unwrap()
        .created_layers[0];
    e.execute(Command::Fill { doc, layer: top, color: Rgba { r: 0.0, g: 0.0, b: 1.0, a: 0.5 } }).unwrap();
    e.execute(Command::SetLayer {
        doc,
        layer: top,
        patch: LayerPatch {
            opacity: Some(0.6),
            blend: Some(BlendMode::Multiply),
            visible: Some(false),
            offset: Some(Point { x: 3, y: -2 }),
            ..Default::default()
        },
    })
    .unwrap();
    doc
}

#[test]
fn save_then_open_keeps_layers_layout_guides_and_grid() {
    // 150 × 70:跨越多個 64 像素的分塊,邊緣分塊不是滿格。
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 150, 70);
    e.execute(Command::AddGuide { doc, orientation: Orientation::Vertical, position: 40 }).unwrap();
    e.execute(Command::AddGuide { doc, orientation: Orientation::Horizontal, position: 12 }).unwrap();
    let grid = Grid { style: GridStyle::Dots, xspacing: 12.5, yspacing: 8.0, xoffset: 1.0, yoffset: 2.0, color: [0, 128, 255], bgcolor: [255, 255, 255] };
    e.execute(Command::SetGrid { doc, grid }).unwrap();
    let path = tmp("roundtrip.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    assert!(!e.document(doc).unwrap().is_dirty(), "saving makes the document clean");

    let e2 = MemEngine::new();
    let doc2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let (a, b) = (e.document(doc).unwrap(), e2.document(doc2).unwrap());
    assert_eq!(b.size, a.size);
    assert_eq!(b.resolution, Resolution { x: 72.0, y: 96.0 });
    assert_eq!(b.unit, Unit::Millimeter);
    assert_eq!(b.grid, grid);
    let mut guides: Vec<_> = b.guides.iter().map(|g| (g.orientation == Orientation::Vertical, g.position)).collect();
    guides.sort();
    assert_eq!(guides, vec![(false, 12), (true, 40)]);
    assert_eq!(b.layers.len(), 2);
    for (x, y) in a.layers.iter().zip(&b.layers) {
        assert_eq!((&x.name, x.visible, x.blend, x.offset, x.size), (&y.name, y.visible, y.blend, y.offset, y.size));
        assert!((x.opacity - y.opacity).abs() < 1e-3);
    }
    assert_eq!(b.layers[0].name, "Blue 層");
    // 像素逐位元相同(攤平圖與每個圖層)。
    assert_eq!(e.flatten(doc).unwrap().data, e2.flatten(doc2).unwrap().data);
}

#[test]
fn centimeters_survive_as_a_user_unit() {
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 8, 8);
    e.execute(Command::SetResolution { doc, resolution: Resolution { x: 254.0, y: 254.0 }, unit: Unit::Centimeter }).unwrap();
    let path = tmp("cm.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let e2 = MemEngine::new();
    let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d2).unwrap().unit, Unit::Centimeter);
}

#[test]
fn every_unit_survives_a_save() {
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 8, 8);
    for unit in Unit::ALL {
        e.execute(Command::SetResolution { doc, resolution: Resolution { x: 254.0, y: 254.0 }, unit }).unwrap();
        let path = tmp(&format!("unit-{}.xcf", unit.abbreviation()));
        e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
        let e2 = MemEngine::new();
        let d2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
        assert_eq!(e2.document(d2).unwrap().unit, unit, "{unit:?}");
    }
}

#[test]
fn the_unitrc_units_convert_like_gimp() {
    // 一英吋 = 0.0254 m = 1/12 ft = 1/36 yd = 72.27 tpt = 6.0225 tpc(`etc/unitrc` 的因數)。
    assert!((Unit::Meter.from_pixels(300.0, 300.0) - 0.0254).abs() < 1e-9);
    assert!((Unit::Foot.from_pixels(300.0, 300.0) - 1.0 / 12.0).abs() < 1e-9);
    assert!((Unit::Yard.from_pixels(300.0, 300.0) - 1.0 / 36.0).abs() < 1e-9);
    assert!((Unit::TypographicPoint.from_pixels(300.0, 300.0) - 72.27).abs() < 1e-9);
    assert!((Unit::TypographicPica.to_pixels(6.0225, 300.0) - 300.0).abs() < 1e-9);
    assert_eq!([Unit::Meter, Unit::TypographicPoint, Unit::TypographicPica].map(Unit::digits), [4, 0, 1]);
}

#[test]
fn set_resolution_is_undoable_and_validated() {
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 8, 8);
    let before = e.document(doc).unwrap().resolution;
    e.execute(Command::SetResolution { doc, resolution: Resolution { x: 600.0, y: 600.0 }, unit: Unit::Inch }).unwrap();
    assert_eq!(e.document(doc).unwrap().resolution, Resolution { x: 600.0, y: 600.0 });
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().resolution, before);
    assert!(e.execute(Command::SetResolution { doc, resolution: Resolution { x: 0.0, y: 72.0 }, unit: Unit::Inch }).is_err());
}

#[test]
fn unit_conversion_follows_the_resolution() {
    assert_eq!(Unit::Inch.from_pixels(300.0, 300.0), 1.0);
    assert!((Unit::Centimeter.from_pixels(300.0, 300.0) - 2.54).abs() < 1e-9);
    assert!((Unit::Millimeter.to_pixels(25.4, 300.0) - 300.0).abs() < 1e-9);
    assert_eq!(Unit::Pixel.to_pixels(7.0, 300.0), 7.0);
    assert!((Unit::Point.to_pixels(72.0, 144.0) - 144.0).abs() < 1e-9);
}

#[test]
fn a_foreign_or_broken_file_is_an_error_not_a_panic() {
    let e = MemEngine::new();
    let path = tmp("broken.xcf");
    std::fs::write(&path, b"gimp xcf v023\0\0\0\0\x10\0\0\0\x10").unwrap();
    assert!(e.execute(Command::OpenDocument { path }).is_err());
}

fn open_err(e: &MemEngine, bytes: &[u8], name: &str) -> bool {
    let path = tmp(name);
    std::fs::write(&path, bytes).unwrap();
    e.execute(Command::OpenDocument { path }).is_err()
}

fn replace_all(bytes: &mut [u8], from: &[u8], to: &[u8]) -> usize {
    let mut n = 0;
    let mut i = 0;
    while i + from.len() <= bytes.len() {
        if &bytes[i..i + from.len()] == from {
            bytes[i..i + from.len()].copy_from_slice(to);
            n += 1;
            i += from.len();
        } else {
            i += 1;
        }
    }
    n
}

#[test]
fn sizes_the_file_claims_are_checked_before_anything_is_allocated() {
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 150, 70);
    let path = tmp("sizes.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let good = std::fs::read(&path).unwrap();
    // An image size of 0 is an error, not a silent 1x1 canvas that a later Save would write back over the file.
    let mut zero = good.clone();
    zero[14..18].copy_from_slice(&0u32.to_be_bytes());
    assert!(open_err(&e, &zero, "zero-width.xcf"));
    // Layers that claim 524287 x 524287 pixels (image header, layer, hierarchy and level all agree) have no tile table
    // the file could hold.
    let mut huge = good.clone();
    let size = |w: u32, h: u32| [w.to_be_bytes(), h.to_be_bytes()].concat();
    assert!(replace_all(&mut huge, &size(150, 70), &size(0x7_FFFF, 0x7_FFFF)) >= 3);
    assert!(open_err(&e, &huge, "huge-layer.xcf"));
}

#[test]
fn the_active_layer_and_a_legacy_blend_mode_survive_a_file() {
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 20, 20);
    let bottom = e.document(doc).unwrap().layers.last().unwrap().id;
    e.execute(Command::SetActiveLayer { doc, layer: bottom }).unwrap();
    let path = tmp("active.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let open = |path: std::path::PathBuf| {
        let e2 = MemEngine::new();
        let d = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
        e2.document(d).unwrap()
    };
    let info = open(path.clone());
    let active = info.layers.iter().find(|l| Some(l.id) == info.active_layer).unwrap();
    assert_eq!(active.name, "Background");
    // `GIMP_LAYER_MODE_MULTIPLY_LEGACY` (3) in a file of the current version is the legacy mode, not Multiply.
    let mut bytes = std::fs::read(&path).unwrap();
    let multiply = [7u32, 4, 30].map(u32::to_be_bytes).concat();
    let legacy = [7u32, 4, 3].map(u32::to_be_bytes).concat();
    assert_eq!(replace_all(&mut bytes, &multiply, &legacy), 1);
    let patched = tmp("legacy-mode.xcf");
    std::fs::write(&patched, bytes).unwrap();
    let info = open(patched);
    assert_eq!(info.layers.iter().find(|l| l.name == "Blue 層").unwrap().blend, BlendMode::LegacyMultiply);
}

#[test]
fn a_document_too_large_to_flatten_is_refused_by_save_and_export() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 40_000, h: 40_000 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: None,
            resolution: Resolution { x: 72.0, y: 72.0 },
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    assert!(e.execute(Command::SaveDocument { doc, path: tmp("too-large.xcf") }).is_err());
    assert!(e.execute(Command::ExportImage { doc, path: tmp("too-large.png"), format: None, options: vec![] }).is_err());
}

/// Open as Link Layer:記住來源檔;XCF 存取保留連結;Reload 讀新內容;改過像素的記為 modified;Rasterize 解除。
#[test]
fn a_link_layer_keeps_its_file_across_xcf_and_reload() {
    use gimp_engine::command::LayerPosition;
    let dir = std::env::temp_dir().join(format!("gimp-rust-link-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (png, xcf) = (dir.join("source.png"), dir.join("doc.xcf"));
    let e = MemEngine::new();
    let make = |w: u32, color: Rgba| {
        let d = e.execute(Command::NewDocument { size: Size { w, h: 4 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: gimp_engine::BlendSpace::Perceptual, background: Some(color), resolution: Default::default(), unit: Default::default(), icc_profile: None }).unwrap().created_docs[0];
        e.execute(Command::ExportImage { doc: d, path: png.clone(), format: None, options: vec![] }).unwrap();
        d
    };
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let doc = make(4, red);
    let layer = e.execute(Command::ImportLinkLayer { doc, path: png.clone(), at: LayerPosition::Top }).unwrap().created_layers[0];
    let info = |d| e.document(d).unwrap().layers[0].clone();
    let link = info(doc).link.expect("linked");
    assert_eq!((info(doc).name.as_str(), link.path.as_path(), link.modified), ("source.png", png.as_path(), false));

    e.execute(Command::SaveDocument { doc, path: xcf.clone() }).unwrap();
    let opened = e.execute(Command::OpenDocument { path: xcf.clone() }).unwrap().created_docs[0];
    assert_eq!(info(opened).link, Some(link.clone()));

    make(6, Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
    e.execute(Command::ReloadLink { doc, layer }).unwrap();
    assert_eq!((info(doc).size.w, info(doc).link.unwrap().modified), (6, false));
    e.execute(Command::Fill { doc, layer, color: red }).unwrap();
    assert!(info(doc).link.unwrap().modified);
    e.execute(Command::Rasterize { doc, layer }).unwrap();
    assert_eq!(info(doc).link, None);
    std::fs::remove_dir_all(dir).ok();
}

/// 連結圖層的旋轉、縮放記成矩陣(`gimplinklayer.c`):重新載入時對來源重做,XCF 存取後仍然有效。
#[test]
fn a_transformed_link_layer_keeps_its_transform_on_reload() {
    use gimp_engine::command::LayerPosition;
    let dir = std::env::temp_dir().join(format!("gimp-rust-link-transform-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (png, xcf) = (dir.join("source.png"), dir.join("doc.xcf"));
    let e = MemEngine::new();
    let make = |w: u32, color: Rgba| {
        let d = e.execute(Command::NewDocument { size: Size { w, h: 4 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: gimp_engine::BlendSpace::Perceptual, background: Some(color), resolution: Default::default(), unit: Default::default(), icc_profile: None }).unwrap().created_docs[0];
        e.execute(Command::ExportImage { doc: d, path: png.clone(), format: None, options: vec![] }).unwrap();
        d
    };
    let doc = make(8, Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
    let layer = e.execute(Command::ImportLinkLayer { doc, path: png.clone(), at: LayerPosition::Top }).unwrap().created_layers[0];
    let info = |d| e.document(d).unwrap().layers[0].clone();
    e.execute(Command::RotateLayer { doc, layer, rotation: gimp_engine::Rotation::Cw90 }).unwrap();
    e.execute(Command::ScaleLayer { doc, layer, size: Size { w: 8, h: 16 }, interpolation: gimp_engine::Interpolation::None }).unwrap();
    assert!(!info(doc).link.unwrap().modified, "transforms keep it linked");
    let offset = info(doc).offset;

    e.execute(Command::SaveDocument { doc, path: xcf.clone() }).unwrap();
    let opened = e.execute(Command::OpenDocument { path: xcf.clone() }).unwrap().created_docs[0];
    // 來源加寬成 12:旋轉 90 度、放大兩倍之後是 8 × 24。
    make(12, Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
    for d in [doc, opened] {
        let layer = info(d).id;
        e.execute(Command::ReloadLink { doc: d, layer }).unwrap();
        assert_eq!((info(d).size, info(d).offset, info(d).link.unwrap().modified), (Size { w: 8, h: 24 }, offset, false));
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn the_alpha_changing_layer_modes_survive_a_save() {
    let e = MemEngine::new();
    for mode in [BlendMode::Dissolve, BlendMode::ColorErase, BlendMode::Erase, BlendMode::Merge, BlendMode::Split] {
        let doc = doc_with_layers(&e, 20, 20);
        let top = e.document(doc).unwrap().layers[0].id;
        e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { blend: Some(mode), ..Default::default() } }).unwrap();
        let path = tmp("modes.xcf");
        e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
        let doc2 = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
        assert_eq!(e.document(doc2).unwrap().layers[0].blend, mode);
    }
}

#[test]
fn channel_and_path_colour_tags_survive_a_file() {
    use gimp_engine::command::TaggedItem;
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 32, 16);
    e.execute(Command::NewChannel { doc }).unwrap();
    e.execute(Command::AddPath { doc, name: "P".into(), strokes: vec![] }).unwrap();
    let info = e.document(doc).unwrap();
    e.execute(Command::SetItemColorTag { doc, item: TaggedItem::Channel(info.channels[0].id), tag: 6 }).unwrap();
    e.execute(Command::SetItemColorTag { doc, item: TaggedItem::Path(info.paths[0].id), tag: 200 }).unwrap();
    let path = tmp("tags.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let e2 = MemEngine::new();
    let doc2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let got = e2.document(doc2).unwrap();
    assert_eq!((got.channels[0].color_tag, got.paths[0].color_tag), (6, 8), "tags above 8 are clamped");
}

#[test]
fn the_image_comment_is_saved_and_undoable() {
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 16, 16);
    e.execute(Command::SetImageComment { doc, comment: "手寫 note".into() }).unwrap();
    let path = tmp("comment.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let e2 = MemEngine::new();
    let doc2 = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(doc2).unwrap().comment, "手寫 note");
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().comment, "");
}

/// `PROP_FLOATING_SELECTION`:浮動選取存成浮動選取,讀回來仍可定到原本的圖層。
#[test]
fn a_floating_selection_survives_a_file() {
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 20, 20);
    let bottom = e.document(doc).unwrap().layers.last().unwrap().id;
    e.execute(Command::Select { doc, op: gimp_engine::command::SelectionOp::Replace, shape: gimp_engine::command::SelectionShape::Rect(gimp_engine::Rect::new(2, 2, 6, 6)) }).unwrap();
    e.execute(Command::FloatSelection { doc, layer: bottom }).unwrap();
    let before = e.flatten(doc).unwrap().data;
    let path = tmp("floating.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let e2 = MemEngine::new();
    let d = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let info = e2.document(d).unwrap();
    assert_eq!(info.layers.iter().map(|l| l.floating).collect::<Vec<_>>(), [false, true, false]);
    assert_eq!(e2.flatten(d).unwrap().data, before);
    e2.execute(Command::AnchorFloating { doc: d }).unwrap();
    assert_eq!(e2.document(d).unwrap().layers.len(), 2);
    assert_eq!(e2.flatten(d).unwrap().data, before);
}

/// 混合範圍隨 XCF 存回(自家的 parasite)。
#[test]
fn blend_ranges_survive_a_file() {
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 8, 8);
    let top = e.document(doc).unwrap().layers[0].id;
    let ranges = [[10, 20, 200, 210, 0, 0, 255, 255]; 4];
    let patch = LayerPatch { blend_if: Some(Some(ranges)), ..Default::default() };
    e.execute(Command::SetLayer { doc, layer: top, patch }).unwrap();
    let path = tmp("blend-if.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let e2 = MemEngine::new();
    let d = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d).unwrap().layers[0].flags.blend_if, Some(ranges));
}

/// 本圖層與下方影像的範圍各自讓像素消失;下限與上限之間漸變。
#[test]
fn blend_ranges_hide_pixels_by_value() {
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 8, 8);
    let top = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { visible: Some(true), opacity: Some(1.0), blend: Some(BlendMode::Normal), offset: Some(Point { x: 0, y: 0 }), ..Default::default() } }).unwrap();
    e.execute(Command::Fill { doc, layer: top, color: Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 } }).unwrap();
    let shown = |ranges| {
        e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { blend_if: Some(Some(ranges)), ..Default::default() } }).unwrap();
        e.flatten(doc).unwrap().data[..4].to_vec()
    };
    let open = [0, 0, 255, 255, 0, 0, 255, 255];
    // 本圖層的綠色版是 255:白色上限 200 時整層不見。
    assert_eq!(shown([open, open, [0, 0, 200, 200, 0, 0, 255, 255], open]), [255, 0, 0, 255]);
    // 下方是紅色(R = 255):下方範圍排除時露出下方。
    assert_eq!(shown([open, [0, 0, 255, 255, 0, 0, 100, 100], open, open]), [255, 0, 0, 255]);
    assert_eq!(shown([open; 4]), [0, 255, 0, 255]);
}

/// 淺挖空:圖層形狀內露回 Background,中間的圖層被挖掉;自己以填色不透明度畫上去;隨 XCF 存回。
#[test]
fn a_knockout_layer_punches_through_and_survives_a_file() {
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 8, 8);
    let top = e.document(doc).unwrap().layers[0].id;
    let show = LayerPatch { visible: Some(true), opacity: Some(1.0), blend: Some(BlendMode::Normal), offset: Some(Point { x: 0, y: 0 }), ..Default::default() };
    e.execute(Command::SetLayer { doc, layer: top, patch: show }).unwrap();
    e.execute(Command::Fill { doc, layer: top, color: Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 } }).unwrap();
    let knocker = e.execute(Command::AddLayer { doc, name: "knocker".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::Fill { doc, layer: knocker, color: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } }).unwrap();
    e.execute(Command::SetLayer { doc, layer: knocker, patch: LayerPatch { knockout: Some(Some(0)), ..Default::default() } }).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data[..4], [255, 0, 0, 255], "the green layer is punched out down to the red background");
    let path = tmp("knockout.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let e2 = MemEngine::new();
    let d = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d).unwrap().layers[0].flags.knockout, Some(0));
}

/// 剪裁底層的填色不透明度:底層自己淡掉,剪裁上來的圖層照原覆蓋率;隨 XCF 存回。
#[test]
fn a_faded_clipping_base_keeps_its_coverage_for_the_layers_above() {
    let e = MemEngine::new();
    let doc = doc_with_layers(&e, 8, 8);
    let ids: Vec<_> = e.document(doc).unwrap().layers.iter().map(|l| l.id).collect();
    let (top, bottom) = (ids[0], ids[1]);
    let show = LayerPatch { visible: Some(true), opacity: Some(1.0), blend: Some(BlendMode::Normal), offset: Some(Point { x: 4, y: 0 }), clip_to_backdrop: Some(true), ..Default::default() };
    e.execute(Command::SetLayer { doc, layer: top, patch: show }).unwrap();
    e.execute(Command::Fill { doc, layer: top, color: Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 } }).unwrap();
    e.execute(Command::SetLayer { doc, layer: bottom, patch: LayerPatch { clip_fill: Some(Some(0)), ..Default::default() } }).unwrap();
    let data = e.flatten(doc).unwrap().data;
    assert_eq!(data[3], 0, "the base alone is faded out");
    assert_eq!(data[4 * 4..4 * 4 + 4], [0, 255, 0, 255], "the clipped layer still shows");
    let path = tmp("clip-fill.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let e2 = MemEngine::new();
    let d = e2.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    assert_eq!(e2.document(d).unwrap().layers[1].flags.clip_fill, Some(0));
}

/// GIMP 3 存的檔:160×100 的圖層(位移 80,60)加不裁切的下方陰影。上面再疊一個色彩濾鏡:預設不裁切,陰影仍在圖層外;
/// 明確指定裁切就和 GIMP 一樣清掉。
#[test]
fn point_filter_on_top_keeps_an_unclipped_drop_shadow() {
    let e = MemEngine::new();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/gimp_dropshadow.xcf");
    let doc = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let layer = e.document(doc).unwrap().active_layer.unwrap();
    let alpha = || {
        let request = gimp_engine::RenderRequest { doc, level: 0, region: gimp_engine::Rect::new(0, 0, 400, 300), format: gimp_engine::DisplayFormat::Bgra8, output: gimp_engine::ColorSpace::SRGB, include_pending: false, prefer_gpu: false };
        let batch = e.render_tiles(&request, &[]).unwrap();
        let gimp_engine::TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tiles") };
        data[(180 * 400 + 260) * 4 + 3]
    };
    let before = alpha();
    assert!(before > 100, "shadow outside the layer: {before}");
    let args = vec![("exposure".to_owned(), gimp_engine::Value::Float(2.0))];
    let exposure = gimp_engine::command::ProcedureCall { name: "gimp:exposure".into(), args };
    e.execute(Command::AddEffect { doc, layer, filter: exposure.clone(), at: None }).unwrap();
    assert_eq!(alpha(), before);
    let mut clipped = exposure;
    clipped.args.push(("filter-clip".to_owned(), gimp_engine::Value::Float(1.0)));
    e.execute(Command::AddEffect { doc, layer, filter: clipped, at: None }).unwrap();
    assert_eq!(alpha(), 0);
}
