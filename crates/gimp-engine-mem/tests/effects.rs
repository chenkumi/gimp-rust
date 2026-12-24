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

/// XCF 裡用的是 GIMP 的運算名稱、屬性型別與單位(見 `xcf_filters.rs`);自己重開要得到同樣的濾鏡與畫面。
#[test]
fn filters_gimp_stores_differently_survive_a_round_trip() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    let cases: [(&str, &[(&str, f64)]); 8] = [
        ("gimp:levels", &[("low-input", 51.0), ("gamma-1", 2.0)]),
        ("gimp:hue-saturation", &[("hue", 90.0), ("saturation-3", -50.0)]),
        ("gimp:color-balance", &[("cyan-red-midtones", 40.0)]),
        ("gimp:curves", &[("value-n", 3.0), ("value-x0", 0.0), ("value-y0", 0.0), ("value-x1", 0.5), ("value-y1", 0.75), ("value-x2", 1.0), ("value-y2", 1.0)]),
        ("gimp:gaussian-blur", &[("radius", 6.0)]),
        ("gimp:extract-component", &[("component", 10.0)]),
        ("gimp:color-to-alpha", &[("red", 255.0), ("green", 0.0), ("blue", 0.0)]),
        ("gimp:erode", &[]),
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
