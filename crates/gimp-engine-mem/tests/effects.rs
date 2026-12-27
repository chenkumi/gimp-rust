//! 非破壞性濾鏡堆疊(`gimpdrawablefilter.c`)。

use gimp_engine::command::{LayerPatch, ProcedureCall};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, PixelFormat, Resolution, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

fn doc(e: &MemEngine) -> (DocId, LayerId) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 8, h: 8 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    (doc, layer)
}

fn pixel(e: &MemEngine, doc: DocId) -> Vec<u8> {
    e.flatten(doc).unwrap().data[..4].to_vec()
}

#[test]
fn an_effect_changes_what_is_shown_but_not_the_pixels() {
    let e = MemEngine::new();
    let (doc, layer) = doc(&e);
    let filter = ProcedureCall { name: "gimp:invert".into(), args: vec![] };
    let effect = e.execute(Command::AddEffect { doc, layer, filter, at: None }).unwrap().created_effects[0];
    assert_eq!(pixel(&e, doc), [0, 255, 255, 255]);
    assert_eq!(e.layer_preview(doc, layer, 1, 1).unwrap(), [0, 255, 255, 255], "the thumbnail shows the filter");
    // Painting goes to the unfiltered pixels and is shown filtered.
    e.execute(Command::Fill { doc, layer, color: Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 } }).unwrap();
    assert_eq!(pixel(&e, doc), [255, 255, 0, 255]);
    e.execute(Command::SetEffect { doc, layer, effect, args: None, enabled: Some(false) }).unwrap();
    assert_eq!(pixel(&e, doc), [0, 0, 255, 255]);
    e.execute(Command::SetEffect { doc, layer, effect, args: None, enabled: Some(true) }).unwrap();
    e.execute(Command::MergeEffects { doc, layer, effect: None }).unwrap();
    assert!(e.document(doc).unwrap().layers[0].effects.is_empty());
    assert_eq!(pixel(&e, doc), [255, 255, 0, 255], "merging bakes the filter in once");
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().layers[0].effects.len(), 1);
    assert_eq!(pixel(&e, doc), [255, 255, 0, 255]);
    e.execute(Command::RemoveEffect { doc, layer, effect }).unwrap();
    assert_eq!(pixel(&e, doc), [0, 0, 255, 255]);
    e.execute(Command::SetLayer { doc, layer, patch: LayerPatch::default() }).unwrap();
}

#[test]
fn effects_survive_an_xcf_round_trip() {
    let e = MemEngine::new();
    let (doc, layer) = doc(&e);
    let filter = ProcedureCall { name: "gegl:sepia".into(), args: vec![("scale".into(), Value::Float(0.5)), ("srgb".into(), Value::Bool(false))] };
    e.execute(Command::AddEffect { doc, layer, filter, at: None }).unwrap();
    let path = std::env::temp_dir().join(format!("gimp-rust-effects-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let opened = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    std::fs::remove_file(path).ok();
    let info = e.document(opened).unwrap();
    let effects = &info.layers[0].effects;
    assert_eq!(effects.len(), 1);
    assert_eq!((effects[0].procedure.as_str(), effects[0].enabled), ("gegl:sepia", true));
    assert!(effects[0].args.contains(&("scale".into(), Value::Float(0.5))), "{:?}", effects[0].args);
    assert_eq!(pixel(&e, opened), pixel(&e, doc));
}

#[test]
fn opacity_mode_and_mask_apply_and_survive_an_xcf_round_trip() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e);
    // The selection at the time of adding becomes the filter's mask: only the left half is inverted.
    let rect = gimp_engine::Rect::new(0, 0, 4, 8);
    e.execute(Command::Select { doc: d, op: gimp_engine::command::SelectionOp::Replace, shape: gimp_engine::command::SelectionShape::Rect(rect) }).unwrap();
    let filter = ProcedureCall { name: "gimp:invert".into(), args: vec![] };
    let effect = e.execute(Command::AddEffect { doc: d, layer, filter, at: None }).unwrap().created_effects[0];
    e.execute(Command::Select { doc: d, op: gimp_engine::command::SelectionOp::Replace, shape: gimp_engine::command::SelectionShape::None }).unwrap();
    let at = |e: &MemEngine, d: DocId, x: usize| e.flatten(d).unwrap().data[x * 4..x * 4 + 3].to_vec();
    assert_eq!((at(&e, d, 0), at(&e, d, 7)), (vec![0, 255, 255], vec![255, 0, 0]));
    // Difference of the inverted red (cyan) with red is white; at half opacity it is halfway from red.
    e.execute(Command::SetEffectBlend { doc: d, layer, effect, opacity: 1.0, mode: Some(gimp_engine::BlendMode::Difference) }).unwrap();
    assert_eq!((at(&e, d, 0), at(&e, d, 7)), (vec![255, 255, 255], vec![255, 0, 0]));
    e.execute(Command::SetEffectBlend { doc: d, layer, effect, opacity: 0.5, mode: None }).unwrap();
    let half = at(&e, d, 0);
    assert!(half[0] > 100 && half[0] < 200 && half[1] > 100 && half[1] < 200, "{half:?}");
    let path = std::env::temp_dir().join(format!("gimp-rust-effect-blend-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
    let back = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(path);
    let got = e.document(back).unwrap().layers[0].effects[0].clone();
    assert_eq!((got.opacity, got.mode), (0.5, None));
    assert_eq!(e.flatten(back).unwrap().data, e.flatten(d).unwrap().data);
}

/// XCF 裡用的是 GIMP 的運算名稱、屬性型別與單位(見 `xcf_filters.rs`);自己重開要得到同樣的濾鏡與畫面。
#[test]
fn filters_gimp_stores_differently_survive_a_round_trip() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    let cases: [(&str, &[(&str, f64)]); 10] = [
        ("gimp:levels", &[("low-input", 51.0), ("gamma-1", 2.0)]),
        ("gimp:hue-saturation", &[("hue", 90.0), ("saturation-3", -50.0)]),
        ("gimp:color-balance", &[("cyan-red-midtones", 40.0)]),
        ("gimp:curves", &[("value-n", 3.0), ("value-x0", 0.0), ("value-y0", 0.0), ("value-x1", 0.5), ("value-y1", 0.75), ("value-x2", 1.0), ("value-y2", 1.0)]),
        ("gimp:gaussian-blur", &[("radius", 6.0)]),
        ("gimp:extract-component", &[("component", 10.0)]),
        ("gimp:color-to-alpha", &[("red", 255.0), ("green", 0.0), ("blue", 0.0)]),
        ("gimp:erode", &[]),
        ("gimp:kaleidoscope", &[("n-segs", 4.0)]),
        ("gimp:lens-distortion", &[("main", 20.0)]),
    ];
    for (name, args) in cases {
        let mut call = ProcedureCall::new(name);
        for &(k, v) in args {
            call = call.arg(k, v);
        }
        e.execute(Command::AddEffect { doc: d, layer: l, filter: call, at: None }).unwrap();
    }
    let path = std::env::temp_dir().join(format!("gimp-rust-filter-names-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
    let back = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(path);
    let (before, after) = (e.document(d).unwrap(), e.document(back).unwrap());
    let effects = |i: &gimp_engine::DocumentInfo| i.layers[0].effects.clone();
    for (a, b) in effects(&before).iter().zip(effects(&after).iter()) {
        assert_eq!(a.procedure, b.procedure);
    }
    assert_eq!(effects(&after).len(), cases.len());
    assert_eq!(e.flatten(back).unwrap().data, e.flatten(d).unwrap().data);
}

/// 經顯示管線(快取)看到的第一個像素(BGRA)。
fn shown(e: &MemEngine, doc: DocId) -> Vec<u8> {
    let request = gimp_engine::RenderRequest {
        doc,
        level: 0,
        region: gimp_engine::Rect::new(0, 0, 8, 8),
        format: gimp_engine::DisplayFormat::Bgra8,
        output: ColorSpace::SRGB,
        include_pending: false,
        prefer_gpu: false,
    };
    let batch = e.render_tiles(&request, &[]).unwrap();
    let gimp_engine::TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tiles") };
    data[..4].to_vec()
}

#[test]
fn undo_and_redo_of_a_filter_refresh_the_display() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e);
    let red = shown(&e, d);
    e.execute(Command::AddEffect { doc: d, layer, filter: ProcedureCall { name: "gimp:invert".into(), args: vec![] }, at: None }).unwrap();
    let inverted = shown(&e, d);
    assert_ne!(inverted, red);
    e.undo(d).unwrap();
    assert_eq!(shown(&e, d), red, "undo");
    e.redo(d).unwrap();
    assert_eq!(shown(&e, d), inverted, "redo");
}

#[test]
fn a_filter_can_follow_one_with_a_blend_mode() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e);
    let invert = || ProcedureCall { name: "gimp:invert".into(), args: vec![] };
    let first = e.execute(Command::AddEffect { doc: d, layer, filter: invert(), at: None }).unwrap().created_effects[0];
    // Red against its inversion (cyan): the difference is white, which the second filter turns black.
    e.execute(Command::SetEffectBlend { doc: d, layer, effect: first, opacity: 1.0, mode: Some(gimp_engine::BlendMode::Difference) }).unwrap();
    e.execute(Command::AddEffect { doc: d, layer, filter: invert(), at: None }).unwrap();
    assert_eq!(pixel(&e, d), [0, 0, 0, 255]);
}

/// GEGL Graph:線性串接依序套用;解析不了的整串不套。
#[test]
fn a_gegl_graph_runs_its_steps_in_order() {
    let e = MemEngine::new();
    let (doc, layer) = doc(&e);
    let graph = |text: &str| ProcedureCall { name: "gimp:gegl-graph".into(), args: vec![("string".into(), Value::String(text.into()))] };
    assert!(e.execute(Command::ApplyFilter { doc, layer, filter: graph("invert-gamma nonsense"), region: None }).is_err());
    assert!(e.execute(Command::ApplyFilter { doc, layer, filter: graph("over aux=[ load ]"), region: None }).is_err());
    assert_eq!(pixel(&e, doc), [255, 0, 0, 255], "nothing was applied");
    e.execute(Command::ApplyFilter { doc, layer, filter: graph("invert-gamma # cyan\n"), region: None }).unwrap();
    assert_eq!(pixel(&e, doc), [0, 255, 255, 255]);
    e.execute(Command::AddEffect { doc, layer, filter: graph("gegl:invert-gamma gegl:invert-gamma invert-gamma"), at: None }).unwrap();
    assert_eq!(pixel(&e, doc), [255, 0, 0, 255], "three inversions as a filter");
}

/// 先掃描再處理的濾鏡只看圖層內的像素:分塊邊緣以外的透明黑不能把最小值拉到 0。
#[test]
fn a_filter_that_scans_the_layer_ignores_the_tile_padding() {
    let path = std::env::temp_dir().join(format!("gimp-rust-scan-{}.png", std::process::id()));
    let mut enc = png::Encoder::new(std::fs::File::create(&path).unwrap(), 2, 1);
    enc.set_color(png::ColorType::Rgba);
    enc.write_header().unwrap().write_image_data(&[50, 50, 50, 255, 200, 200, 200, 255]).unwrap();
    let e = MemEngine::new();
    let doc = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(path);
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::ApplyFilter { doc, layer, filter: ProcedureCall::new("gegl:stretch-contrast-hsv"), region: None }).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data[..8], [0, 0, 0, 255, 255, 255, 255, 255]);
}

/// `color-to-alpha` 的 `needs-alpha`(`gimp_drawable_filter_set_add_alpha`):沒有 alpha 色版的圖層套用後有 alpha。
#[test]
fn color_to_alpha_adds_an_alpha_channel_to_an_opaque_layer() {
    let filter = || ProcedureCall { name: "gimp:color-to-alpha".into(), args: vec![("red".into(), Value::Float(255.0)), ("green".into(), Value::Float(0.0)), ("blue".into(), Value::Float(0.0))] };
    let has_alpha = |e: &MemEngine, doc: DocId| e.document(doc).unwrap().layers[0].has_alpha;
    for merged in [true, false] {
        let e = MemEngine::new();
        let (doc, layer) = doc(&e);
        assert!(!has_alpha(&e, doc));
        if merged {
            e.execute(Command::ApplyFilter { doc, layer, filter: filter(), region: None }).unwrap();
            assert!(has_alpha(&e, doc));
        } else {
            e.execute(Command::AddEffect { doc, layer, filter: filter(), at: None }).unwrap();
        }
        assert_eq!(pixel(&e, doc)[3], 0, "merged={merged}");
    }
}

/// `clip = FALSE` 的濾鏡(GIMP 存的檔)往圖層外長;寫出的 XCF 帶 `PROP_FILTER_CLIP`。
#[test]
fn an_unclipped_filter_from_xcf_spills_outside_the_layer() {
    let e = MemEngine::new();
    let (doc, _) = doc(&e);
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let layer = e
        .execute(Command::NewLayer { doc, name: "dot".into(), at: gimp_engine::command::LayerPosition::Top, size: Size { w: 2, h: 2 }, offset: gimp_engine::Point { x: 3, y: 3 }, opacity: 1.0, blend: gimp_engine::BlendMode::Normal, fill: Some(white) })
        .unwrap()
        .created_layers[0];
    let filter = ProcedureCall { name: "gimp:gaussian-blur".into(), args: vec![("radius".into(), Value::Float(2.0))] };
    e.execute(Command::AddEffect { doc, layer, filter, at: None }).unwrap();
    let path = std::env::temp_dir().join(format!("gimp-rust-unclipped-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    // PROP_FILTER_CLIP(46)、長度 4、值 1 → 0。
    let clip = [0, 0, 0, 46, 0, 0, 0, 4, 0, 0, 0, 1];
    let at = bytes.windows(12).position(|w| w == clip).expect("the clip property is written");
    bytes[at + 11] = 0;
    let outside = |path: &std::path::Path| {
        let opened = e.execute(Command::OpenDocument { path: path.to_owned() }).unwrap().created_docs[0];
        e.flatten(opened).unwrap().data[(3 * 8 + 2) * 4 + 1]
    };
    let clipped = outside(&path);
    std::fs::write(&path, bytes).unwrap();
    let spilled = outside(&path);
    std::fs::remove_file(path).ok();
    assert_eq!(clipped, 0, "a clipped filter leaves the pixel next to the layer red");
    assert!(spilled > 0, "an unclipped one blurs white into it");
}
