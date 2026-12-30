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

/// GIMP 逐個濾鏡裁切:裁切的鄰域濾鏡清掉圖層外、但看得到前面長出去的像素;它之後不裁切的濾鏡照樣往外長。
#[test]
fn each_filter_of_a_stack_clips_on_its_own() {
    let outer = || call("gimp:bevel-emboss", &[("style", Value::Float(1.0)), ("filter-clip", Value::Float(0.0))]);
    let blur = |clip: f64| call("gimp:gaussian-blur", &[("radius", Value::Float(6.0)), ("filter-clip", Value::Float(clip))]);
    let stack = |filters: Vec<ProcedureCall>| {
        let (e, doc, layer) = square();
        for f in filters {
            add(&e, doc, layer, f);
        }
        let px = shown(&e, doc);
        (e, doc, layer, px)
    };
    let below = |px: &[u8]| at(px, 160, 163)[3];
    assert!(below(&stack(vec![outer()]).3) > 0);
    // 裁切的模糊在陰影之後:結果裁在圖層內,但下緣吃到了陰影。
    let (e, doc, layer, mixed) = stack(vec![outer(), blur(1.0)]);
    assert_eq!(below(&mixed), 0);
    assert_ne!(at(&mixed, 160, 158), at(&stack(vec![blur(1.0)]).3, 160, 158), "the blur reads the shadow outside the layer");
    e.execute(Command::MergeEffects { doc, layer, effect: None }).unwrap();
    assert_eq!(shown(&e, doc), mixed);
    assert_eq!(e.document(doc).unwrap().layers[0].size.h, 100);
    // 裁切的模糊在陰影之前:不再讓整串裁在圖層內。
    let (e, doc, layer, px) = stack(vec![blur(1.0), outer()]);
    assert!(below(&px) > 0, "the later filter still grows past the layer");
    e.execute(Command::MergeEffects { doc, layer, effect: None }).unwrap();
    assert_eq!(shown(&e, doc), px);
}

/// 分塊重算和整層重算的結果相同:裁切與不裁切混用時改一筆像素。
#[test]
fn repainting_under_a_mixed_stack_matches_a_full_recompute() {
    let (e, doc, layer) = square();
    add(&e, doc, layer, call("gimp:bevel-emboss", &[("style", Value::Float(1.0)), ("filter-clip", Value::Float(0.0))]));
    add(&e, doc, layer, call("gimp:gaussian-blur", &[("radius", Value::Float(6.0)), ("filter-clip", Value::Float(1.0))]));
    e.execute(Command::Select { doc, op: gimp_engine::command::SelectionOp::Replace, shape: gimp_engine::command::SelectionShape::Rect(Rect::new(90, 70, 8, 8)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: gimp_engine::Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 } }).unwrap();
    let painted = shown(&e, doc);
    assert_eq!(at(&painted, 160, 163)[3], 0);
    assert_ne!(at(&painted, 93, 73), at(&painted, 160, 110), "the new pixels went through the stack");
    // 和整層重算(關掉再打開最後一個濾鏡)相同。
    let last = e.document(doc).unwrap().layers[0].effects[1].id;
    for enabled in [false, true] {
        e.execute(Command::SetEffect { doc, layer, effect: last, args: None, enabled: Some(enabled) }).unwrap();
    }
    assert_eq!(shown(&e, doc), painted);
}

/// XCF 照 GIMP 的慣例:最上層的濾鏡先寫、濾鏡遮罩是影像大小。順序與遮罩位置讀回來不變。
#[test]
fn filter_order_and_masks_survive_xcf() {
    let (e, doc, layer) = square();
    let select = |shape| e.execute(Command::Select { doc, op: gimp_engine::command::SelectionOp::Replace, shape }).unwrap();
    select(gimp_engine::command::SelectionShape::Rect(Rect::new(80, 60, 40, 100)));
    add(&e, doc, layer, call("gimp:invert", &[]));
    select(gimp_engine::command::SelectionShape::None);
    add(&e, doc, layer, call("gimp:drop-shadow", &[("filter-clip", Value::Float(0.0))]));
    let before = shown(&e, doc);
    let path = std::env::temp_dir().join("gimp-rust-filter-order.xcf");
    e.execute(Command::SaveDocument { doc, path: path.clone() }).unwrap();
    let again = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    std::fs::remove_file(path).ok();
    let effects = e.document(again).unwrap().layers[0].effects.clone();
    let names: Vec<_> = effects.iter().map(|f| (f.procedure.as_str(), f.mask.is_some())).collect();
    assert_eq!(names, [("gimp:invert", true), ("gimp:drop-shadow", false)]);
    assert_eq!(shown(&e, again), before);
}

/// 有遮罩的濾鏡只限制自己的作用範圍:下方陰影仍超出圖層(GIMP 量到同一點 alpha 127)。
#[test]
fn a_masked_filter_leaves_the_shadow_outside_the_layer() {
    let (e, doc, layer) = square();
    add(&e, doc, layer, call("gimp:drop-shadow", &[("filter-clip", Value::Float(0.0))]));
    let shadow = shown(&e, doc);
    let select = |shape| e.execute(Command::Select { doc, op: gimp_engine::command::SelectionOp::Replace, shape }).unwrap();
    select(gimp_engine::command::SelectionShape::Rect(Rect::new(80, 60, 40, 100)));
    for (filter, mode) in [("gimp:invert", None), ("gimp:gaussian-blur", Some(1.0))] {
        add(&e, doc, layer, call(filter, &mode.map(|m| ("filter-mode", Value::Float(m))).into_iter().collect::<Vec<_>>()));
    }
    select(gimp_engine::command::SelectionShape::None);
    let px = shown(&e, doc);
    let below = at(&shadow, 160, 163);
    assert!(below[3] > 0);
    assert_eq!(at(&px, 160, 163), below, "outside the mask and the layer");
    assert_ne!(at(&px, 90, 110), at(&shadow, 90, 110), "inside the mask");
    assert_eq!(at(&px, 200, 110), at(&shadow, 200, 110), "outside the mask");
    e.execute(Command::MergeEffects { doc, layer, effect: None }).unwrap();
    assert_eq!(shown(&e, doc), px);
}

/// GIMP 存的「下方陰影 → 高斯模糊(邊緣延伸)」:模糊不再往外長,陰影沒蓋到的左、上緣維持不透明
/// (GIMP 3.2 量到 (84,70) 的 alpha 是 255,陰影右下範圍到 (295,215))。
#[test]
fn a_clamping_blur_stops_at_the_extent_of_the_shadow() {
    let (e, doc, layer) = square();
    add(&e, doc, layer, call("gimp:drop-shadow", &[("x", Value::Float(40.0)), ("y", Value::Float(40.0)), ("radius", Value::Float(5.0))]));
    let args = [("std-dev-x", Value::Float(6.0)), ("std-dev-y", Value::Float(6.0)), ("filter-clip", Value::Float(0.0))];
    add(&e, doc, layer, call("gimp:gaussian-blur-fir", &args));
    let px = shown(&e, doc);
    assert_eq!(at(&px, 84, 70)[3], 255);
    assert_eq!(at(&px, 76, 110)[3], 0, "nothing left of the layer");
    assert_eq!(at(&px, 160, 56)[3], 0, "nothing above the layer");
    assert!(at(&px, 270, 190)[3] > 0, "the shadow");
    e.execute(Command::MergeEffects { doc, layer, effect: None }).unwrap();
    assert_eq!(shown(&e, doc), px);
    let l = e.document(doc).unwrap().layers[0].clone();
    assert_eq!((l.offset.x, l.offset.y, l.size.w, l.size.h), (80, 60, 220, 160));
}
