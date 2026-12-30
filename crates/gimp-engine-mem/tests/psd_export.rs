//! PSD 匯出:濾鏡烘進像素、線性精度轉成 sRGB 編碼值。比的是匯出再開回的合成結果與原文件一致。

use gimp_engine::command::{LayerPatch, LayerPosition, ProcedureCall};
use gimp_engine::*;
use gimp_engine_mem::MemEngine;

const RED: Rgba = Rgba { r: 0.8, g: 0.3, b: 0.1, a: 1.0 };

fn doc(e: &MemEngine, blend_space: BlendSpace) -> (DocId, LayerId) {
    let d = e
        .execute(Command::NewDocument { size: Size { w: 16, h: 16 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space, background: Some(RED), resolution: Default::default(), unit: Default::default(), icc_profile: None })
        .unwrap()
        .created_docs[0];
    (d, e.document(d).unwrap().layers[0].id)
}

fn invert(e: &MemEngine, doc: DocId, layer: LayerId) {
    e.execute(Command::AddEffect { doc, layer, filter: ProcedureCall::new("gimp:invert"), at: None }).unwrap();
}

/// 匯出 PSD 再開回,合成結果每個位元組最多差 `tolerance`。回傳開回的文件。
fn round_trip(e: &MemEngine, d: DocId, name: &str, tolerance: u8) -> DocId {
    let path = std::env::temp_dir().join(format!("gimp-rust-psd-export-{name}-{}.psd", std::process::id()));
    e.execute(Command::ExportImage { doc: d, path: path.clone(), format: None, options: vec![] }).unwrap();
    let opened = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    std::fs::remove_file(path).ok();
    let (a, b) = (e.flatten(d).unwrap(), e.flatten(opened).unwrap());
    assert_eq!(a.data.len(), b.data.len(), "{name}");
    let worst = a.data.iter().zip(&b.data).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
    assert!(worst <= tolerance, "{name}: differs by {worst}");
    opened
}

#[test]
fn layer_filters_are_baked_into_the_exported_pixels() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e, BlendSpace::Perceptual);
    invert(&e, d, layer);
    let opened = round_trip(&e, d, "layer", 0);
    assert!(e.document(opened).unwrap().layers[0].effects.is_empty());
    assert_eq!(e.document(d).unwrap().layers[0].effects.len(), 1, "the open document keeps its filter");
}

#[test]
fn a_filtered_group_is_written_as_one_layer() {
    let e = MemEngine::new();
    let (d, _) = doc(&e, BlendSpace::Perceptual);
    let group = e.execute(Command::AddLayer { doc: d, name: "G".into(), kind: LayerKind::Group, at: LayerPosition::Top }).unwrap().created_layers[0];
    let inner = e.execute(Command::AddLayer { doc: d, name: "in".into(), kind: LayerKind::Raster, at: LayerPosition::IntoGroup(group) }).unwrap().created_layers[0];
    e.execute(Command::Fill { doc: d, layer: inner, color: Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 } }).unwrap();
    invert(&e, d, group);
    let info = e.document(round_trip(&e, d, "group", 0)).unwrap();
    let layers = &info.layers;
    assert_eq!((layers.len(), layers[0].name.as_str(), layers[0].kind.clone()), (2, "G", LayerKind::Raster));
}

/// 穿透群組上的調整改得到下方圖層:只能連下面的一起寫成一層。
#[test]
fn a_pass_through_adjustment_takes_the_layers_below_with_it() {
    let e = MemEngine::new();
    let (d, _) = doc(&e, BlendSpace::Perceptual);
    let group = e.execute(Command::AddLayer { doc: d, name: "G".into(), kind: LayerKind::Group, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::SetLayer { doc: d, layer: group, patch: LayerPatch { blend: Some(BlendMode::PassThrough), ..Default::default() } }).unwrap();
    invert(&e, d, group);
    let above = e.execute(Command::AddLayer { doc: d, name: "above".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    let info = e.document(round_trip(&e, d, "pass", 0)).unwrap();
    let layers = &info.layers;
    assert_eq!(layers.len(), 2);
    assert_eq!(layers[0].name, e.document(d).unwrap().layers.iter().find(|l| l.id == above).unwrap().name);
}

/// 讀進來的調整圖層(轉成群組濾鏡)再匯出,畫面不變。
#[test]
fn an_imported_adjustment_layer_survives_re_export() {
    let e = MemEngine::new();
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/psd-tools-invert-adjustment.psd");
    let d = e.execute(Command::OpenDocument { path: file.into() }).unwrap().created_docs[0];
    round_trip(&e, d, "adjustment", 2);
}

/// 不裁切的陰影讓圖層長大:匯出的圖層跟著長大。
#[test]
fn an_unclipped_filter_grows_the_exported_layer() {
    let e = MemEngine::new();
    let (d, _) = doc(&e, BlendSpace::Perceptual);
    let top = e.execute(Command::AddLayer { doc: d, name: "dot".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::ResizeLayer { doc: d, layer: top, size: Size { w: 4, h: 4 }, offset: Point { x: 0, y: 0 }, fill: None }).unwrap();
    e.execute(Command::Fill { doc: d, layer: top, color: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } }).unwrap();
    let args = vec![("x".into(), Value::Float(5.0)), ("y".into(), Value::Float(5.0)), ("radius".into(), Value::Float(0.0))];
    e.execute(Command::AddEffect { doc: d, layer: top, filter: ProcedureCall { name: "gimp:drop-shadow".into(), args }, at: None }).unwrap();
    let opened = round_trip(&e, d, "grow", 1);
    assert!(e.document(opened).unwrap().layers[0].size.w > 4);
}

#[test]
fn linear_precision_layers_are_written_encoded() {
    let e = MemEngine::new();
    for (precision, name) in [(Precision::U8, "linear-8"), (Precision::U16, "linear-16")] {
        let (d, _) = doc(&e, BlendSpace::Linear);
        e.execute(Command::ConvertPrecision { doc: d, precision, linear: true, dither: 0, text_dither: 0 }).unwrap();
        let path = std::env::temp_dir().join(format!("gimp-rust-psd-export-{name}-{}.psd", std::process::id()));
        e.execute(Command::ExportImage { doc: d, path: path.clone(), format: None, options: vec![] }).unwrap();
        let opened = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
        std::fs::remove_file(path).ok();
        // 匯出前顯示的顏色(編碼值)和開回的圖層一致;8 位元線性值在暗部較粗,容許差 1 階。
        let (a, b) = (e.flatten(d).unwrap().data, e.flatten(opened).unwrap().data);
        assert_eq!(a.len(), b.len(), "{name}");
        let step = if precision == Precision::U16 { 2 } else { 1 };
        for (x, y) in a.chunks_exact(step).zip(b.chunks_exact(step)) {
            let top = |v: &[u8]| v[step - 1];
            assert!(top(x).abs_diff(top(y)) <= 1, "{name}: {x:?} {y:?}");
        }
    }
}
