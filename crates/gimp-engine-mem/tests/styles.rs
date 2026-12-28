//! 圖層樣式類濾鏡(Bevel and Emboss、Satin、Pattern Stroke)與濾鏡的 Clip to layer。
//! 測試資料:400×300 畫布上一個位於 (80,60)、160×100 的橘色方塊圖層(先移除它原有的下方陰影)。

use gimp_engine::command::ProcedureCall;
use gimp_engine::pattern::Pattern;
use gimp_engine::{ColorSpace, Command, DisplayFormat, DocId, Engine, LayerId, Rect, RenderRequest, TilePixels, Value};
use gimp_engine_mem::MemEngine;

fn square() -> (MemEngine, DocId, LayerId) {
    let e = MemEngine::new();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/gimp_dropshadow.xcf");
    let doc = e.execute(Command::OpenDocument { path }).unwrap().created_docs[0];
    let layer = e.document(doc).unwrap().active_layer.unwrap();
    let effect = e.document(doc).unwrap().layers[0].effects[0].id;
    e.execute(Command::RemoveEffect { doc, layer, effect }).unwrap();
    (e, doc, layer)
}

/// 整張畫布的 BGRA。
fn shown(e: &MemEngine, doc: DocId) -> Vec<u8> {
    let request = RenderRequest { doc, level: 0, region: Rect::new(0, 0, 400, 300), format: DisplayFormat::Bgra8, output: ColorSpace::SRGB, include_pending: false, prefer_gpu: false };
    let batch = e.render_tiles(&request, &[]).unwrap();
    let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tiles") };
    data.to_vec()
}

fn at(px: &[u8], x: usize, y: usize) -> [u8; 4] {
    px[(y * 400 + x) * 4..][..4].try_into().unwrap()
}

fn call(name: &str, args: &[(&str, Value)]) -> ProcedureCall {
    ProcedureCall { name: name.into(), args: args.iter().map(|(k, v)| ((*k).into(), v.clone())).collect() }
}

fn add(e: &MemEngine, doc: DocId, layer: LayerId, filter: ProcedureCall) {
    e.execute(Command::AddEffect { doc, layer, filter, at: None }).unwrap();
}

#[test]
fn inner_bevel_lights_one_side_and_keeps_the_shape() {
    let (e, doc, layer) = square();
    let plain = shown(&e, doc);
    add(&e, doc, layer, call("gimp:bevel-emboss", &[]));
    let px = shown(&e, doc);
    let sum = |p: [u8; 4]| p[0] as u32 + p[1] as u32 + p[2] as u32;
    // 光從左上 135 度:上緣變亮、下緣變暗,中央不變;左緣和上緣一樣亮。
    assert!(sum(at(&px, 160, 63)) > sum(at(&plain, 160, 63)), "top edge is lit");
    assert!(sum(at(&px, 160, 156)) < sum(at(&plain, 160, 156)), "bottom edge is shaded");
    let gain = |x, y| sum(at(&px, x, y)) as i32 - sum(at(&plain, x, y)) as i32;
    assert!((gain(83, 110) - gain(160, 63)).abs() <= 3, "left {} top {}", gain(83, 110), gain(160, 63));
    assert_eq!(at(&px, 160, 110), at(&plain, 160, 110));
    assert_eq!(at(&px, 160, 163)[3], 0, "inner bevel stays inside");
}

#[test]
fn outer_bevel_can_leave_the_layer_and_merging_grows_it() {
    let (e, doc, layer) = square();
    let args = [("style", Value::Float(1.0)), ("filter-clip", Value::Float(0.0))];
    add(&e, doc, layer, call("gimp:bevel-emboss", &args));
    let live = shown(&e, doc);
    assert!(at(&live, 160, 163)[3] > 0, "shadow below the layer");
    e.execute(Command::MergeEffects { doc, layer, effect: None }).unwrap();
    assert_eq!(shown(&e, doc), live);
    assert!(e.document(doc).unwrap().layers[0].size.h > 100);
}

#[test]
fn satin_shades_only_where_the_layer_is() {
    let (e, doc, layer) = square();
    let plain = shown(&e, doc);
    add(&e, doc, layer, call("gimp:satin", &[]));
    let px = shown(&e, doc);
    assert_ne!(at(&px, 84, 110), at(&plain, 84, 110), "a sheen near the edge");
    assert_eq!(at(&px, 84, 110)[3], 255);
    assert_eq!(at(&px, 160, 163)[3], 0);
}

#[test]
fn pattern_stroke_tiles_the_pattern_around_the_shape() {
    // 2×1 的紅綠相間圖樣。
    gimp_engine_mem::set_pattern_source(|| vec![std::sync::Arc::new(Pattern { name: "Stripes".into(), w: 2, h: 1, rgba: vec![255, 0, 0, 255, 0, 255, 0, 255] })]);
    let (e, doc, layer) = square();
    let plain = shown(&e, doc);
    let args = [("pattern", Value::String("Stripes".into())), ("filter-clip", Value::Float(0.0))];
    add(&e, doc, layer, call("gimp:pattern-stroke", &args));
    let px = shown(&e, doc);
    let (a, b) = (at(&px, 160, 163), at(&px, 161, 163));
    assert_eq!((a[3], b[3]), (255, 255));
    assert_ne!(a, b, "the pattern alternates");
    assert!([a, b].contains(&[0, 0, 255, 255]) && [a, b].contains(&[0, 255, 0, 255]), "{a:?} {b:?}");
    assert_eq!(at(&px, 160, 110), at(&plain, 160, 110), "outside stroke leaves the inside alone");
    assert_eq!(at(&px, 160, 170)[3], 0, "6 px wide");
}

#[test]
fn clip_and_pattern_survive_xcf() {
    let (e, doc, layer) = square();
    let args = [("pattern", Value::String("Stripes".into())), ("filter-clip", Value::Float(0.0))];
    add(&e, doc, layer, call("gimp:pattern-stroke", &args));
    let path = std::env::temp_dir().join("gimp-rust-styles.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let again = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let effect = e.document(again).unwrap().layers[0].effects[0].clone();
    std::fs::remove_file(path).ok();
    assert_eq!((effect.procedure.as_str(), effect.clip), ("gimp:pattern-stroke", false));
    assert!(effect.args.contains(&("pattern".into(), Value::String("Stripes".into()))), "{:?}", effect.args);
}
