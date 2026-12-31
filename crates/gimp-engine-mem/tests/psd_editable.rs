//! PSD 匯出選項 `editable-filters`:寫成調整圖層、圖層樣式、智慧型濾鏡後,再開回的結果。
//! 這裡只驗證本專案讀得回來且畫面一致;Photoshop 的行為要另外驗證。

use gimp_engine::command::{LayerPosition, ProcedureCall};
use gimp_engine::*;
use gimp_engine_mem::MemEngine;

fn color(r: f32, g: f32, b: f32) -> Rgba {
    Rgba { r, g, b, a: 1.0 }
}

/// 32×32 的底色上放一塊 12×12 的色塊。
fn doc(e: &MemEngine) -> (DocId, LayerId) {
    let d = e
        .execute(Command::NewDocument { size: Size { w: 32, h: 32 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(color(0.8, 0.3, 0.1)), resolution: Default::default(), unit: Default::default(), icc_profile: None })
        .unwrap()
        .created_docs[0];
    let top = e.execute(Command::AddLayer { doc: d, name: "shape".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::ResizeLayer { doc: d, layer: top, size: Size { w: 12, h: 12 }, offset: Point { x: 0, y: 0 }, fill: None }).unwrap();
    e.execute(Command::Fill { doc: d, layer: top, color: color(0.2, 0.6, 0.9) }).unwrap();
    e.execute(Command::SetLayer { doc: d, layer: top, patch: gimp_engine::command::LayerPatch { offset: Some(Point { x: 8, y: 8 }), ..Default::default() } }).unwrap();
    (d, top)
}

fn add(e: &MemEngine, doc: DocId, layer: LayerId, name: &str, args: &[(&str, Value)]) {
    let args = args.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
    e.execute(Command::AddEffect { doc, layer, filter: ProcedureCall { name: name.into(), args }, at: None }).unwrap();
}

/// 匯出可編輯的 PSD 再開回,合成結果最多差 `tolerance`。回傳開回的文件與檔案內容。
fn round_trip(e: &MemEngine, d: DocId, name: &str, tolerance: u8) -> (DocumentInfo, Vec<u8>) {
    let path = std::env::temp_dir().join(format!("gimp-rust-psd-editable-{name}-{}.psd", std::process::id()));
    let options = vec![("editable-filters".to_owned(), Value::Bool(true))];
    e.execute(Command::ExportImage { doc: d, path: path.clone(), format: None, options }).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let opened = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    std::fs::remove_file(path).ok();
    let (a, b) = (e.flatten(d).unwrap(), e.flatten(opened).unwrap());
    assert_eq!(a.data.len(), b.data.len(), "{name}");
    let worst = a.data.iter().zip(&b.data).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
    assert!(worst <= tolerance, "{name}: differs by {worst}");
    ((*e.document(opened).unwrap()).clone(), bytes)
}

fn procedures(layer: &LayerInfo) -> Vec<&str> {
    layer.effects.iter().map(|f| f.procedure.as_str()).collect()
}

fn has(bytes: &[u8], key: &[u8]) -> bool {
    bytes.windows(key.len()).any(|w| w == key)
}

#[test]
fn filters_become_adjustment_layers() {
    let f = Value::Float;
    let cases: [(&str, Vec<(&str, Value)>, &str); 8] = [
        ("gimp:levels", vec![("low-output", f(255.0)), ("high-output", f(0.0))], "gimp:levels"),
        ("gimp:posterize", vec![("levels", Value::Int(4))], "gimp:posterize"),
        ("gimp:threshold", vec![("channel", Value::Int(5)), ("low", f(100.0))], "gimp:threshold"),
        ("gimp:levels", vec![("low-input", f(30.0)), ("high-input", f(220.0)), ("gamma", f(1.5))], "gimp:levels"),
        ("gimp:curves", vec![("value-n", Value::Int(3)), ("value-x0", f(0.0)), ("value-y0", f(0.0)), ("value-x1", f(0.4)), ("value-y1", f(0.6)), ("value-x2", f(1.0)), ("value-y2", f(1.0))], "gimp:curves"),
        ("gimp:hue-saturation", vec![("hue", f(40.0)), ("saturation", f(-20.0))], "gimp:hue-saturation"),
        ("gimp:colorize", vec![("hue", f(300.0)), ("saturation", f(40.0))], "gimp:colorize"),
        ("gimp:color-balance", vec![("cyan-red-midtones", f(40.0))], "gimp:color-balance"),
    ];
    let e = MemEngine::new();
    for (i, (name, args, reread)) in cases.iter().enumerate() {
        let (d, shape) = doc(&e);
        add(&e, d, shape, name, args);
        let (info, _) = round_trip(&e, d, &format!("adjust-{i}"), 1);
        let layer = info.layers.iter().find(|l| l.name == "shape").unwrap_or_else(|| panic!("{name}: {:?}", info.layers));
        assert_eq!(procedures(layer), [*reread], "{name}");
    }
}

#[test]
fn exposure_and_channel_mixer_become_adjustment_layers() {
    let e = MemEngine::new();
    for (i, (name, args, reread)) in [("gimp:exposure", ("exposure", Value::Float(0.5)), "gimp:psd-exposure"), ("gimp:psd-channel-mixer", ("rg-gain", Value::Float(0.5)), "gimp:psd-channel-mixer")].into_iter().enumerate() {
        let (d, shape) = doc(&e);
        add(&e, d, shape, name, &[args]);
        // GIMP 的曝光寫成 Photoshop 的曝光,讀回是後者;兩邊的轉換曲線略有不同。
        let (info, _) = round_trip(&e, d, &format!("sampled-{i}"), 2);
        assert_eq!(procedures(&info.layers[0]), [reread], "{name}");
    }
}

#[test]
fn filters_become_layer_styles_over_the_adjustments() {
    let e = MemEngine::new();
    let (d, shape) = doc(&e);
    add(&e, d, shape, "gimp:posterize", &[("levels", Value::Int(3))]);
    add(&e, d, shape, "gimp:color-overlay", &[("value", Value::Color(color(0.0, 1.0, 0.0)))]);
    let (info, bytes) = round_trip(&e, d, "overlay", 2);
    assert!(has(&bytes, b"lfx2") && has(&bytes, b"post"));
    assert_eq!(procedures(&info.layers[0]), ["gimp:posterize", "gimp:color-overlay"]);

    let (d, shape) = doc(&e);
    let args = [("x", Value::Float(4.0)), ("y", Value::Float(4.0)), ("radius", Value::Float(0.0))];
    add(&e, d, shape, "gimp:drop-shadow", &args);
    let (info, _) = round_trip(&e, d, "shadow", 2);
    assert_eq!(procedures(&info.layers[0]), ["gimp:drop-shadow"]);

    let (d, shape) = doc(&e);
    add(&e, d, shape, "gimp:gradient-overlay", &[("colors", Value::String("0 1 0 0 0.5;1 0 0 1 0.5".into()))]);
    let (info, _) = round_trip(&e, d, "gradient", 2);
    assert_eq!(procedures(&info.layers[0]), ["gimp:gradient-overlay"]);
}

#[test]
fn group_filters_are_written_inside_the_group() {
    let e = MemEngine::new();
    let (d, _) = doc(&e);
    let group = e.execute(Command::AddLayer { doc: d, name: "G".into(), kind: LayerKind::Group, at: LayerPosition::Top }).unwrap().created_layers[0];
    let inner = e.execute(Command::AddLayer { doc: d, name: "in".into(), kind: LayerKind::Raster, at: LayerPosition::IntoGroup(group) }).unwrap().created_layers[0];
    e.execute(Command::Fill { doc: d, layer: inner, color: color(0.0, 0.0, 1.0) }).unwrap();
    add(&e, d, group, "gimp:posterize", &[("levels", Value::Int(3))]);
    let (info, bytes) = round_trip(&e, d, "group", 1);
    assert!(has(&bytes, b"post"));
    assert_eq!(info.layers[0].name, "G");
    assert_eq!(info.layers.len(), 3);
}

/// 引擎的模糊寫成智慧型濾鏡:檔案帶內嵌的原始內容,圖層像素是套完的結果。
#[test]
fn blurs_become_smart_filters() {
    let e = MemEngine::new();
    let (d, shape) = doc(&e);
    add(&e, d, shape, "gimp:gaussian-blur", &[("radius", Value::Float(6.0))]);
    add(&e, d, shape, "gimp:unsharp-mask", &[]);
    // 讀回的智慧型濾鏡照 Photoshop:在感知空間運算、模糊可超出物件,畫面和原本(裁在圖層範圍)不同。
    let (info, bytes) = round_trip(&e, d, "smart", 255);
    for key in [&b"PlLd"[..], b"SoLd", b"lnk2", b"liFD", b"GsnB", b"UnsM"] {
        assert!(has(&bytes, key), "{}", String::from_utf8_lossy(key));
    }
    assert_eq!(procedures(&info.layers[0]), ["gimp:gaussian-blur-fir", "gimp:unsharp-mask"]);
    assert!(info.layers[0].link.as_ref().is_some_and(|k| k.embedded));
}

/// 有任何一個濾鏡對不上,整層烘入。
#[test]
fn a_layer_with_an_unsupported_filter_is_baked() {
    let e = MemEngine::new();
    let (d, shape) = doc(&e);
    add(&e, d, shape, "gimp:posterize", &[]);
    add(&e, d, shape, "gimp:brightness-contrast", &[("brightness", Value::Float(0.2))]);
    let (info, bytes) = round_trip(&e, d, "baked", 0);
    assert!(!has(&bytes, b"post"));
    assert!(info.layers[0].effects.is_empty());
    assert_eq!(info.layers.len(), 2);
}

/// 調整圖層(空的穿透群組加濾鏡)寫出、開回,圖層結構不變。
#[test]
fn an_adjustment_layer_keeps_its_structure() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/psd-tools-invert-adjustment.psd");
    let e = MemEngine::new();
    let d = e.execute(Command::OpenDocument { path: file.into() }).unwrap().created_docs[0];
    let shape = |info: &DocumentInfo| info.layers.iter().map(|l| (l.name.clone(), l.kind.clone(), l.blend, l.children.len(), l.effects.len())).collect::<Vec<_>>();
    let before = shape(&e.document(d).unwrap());
    assert_eq!(before.len(), 2, "no wrapper group: {before:?}");
    assert!(before.iter().any(|l| l.1 == LayerKind::Group && l.2 == BlendMode::PassThrough && l.3 == 0 && l.4 == 1), "{before:?}");
    let (again, _) = round_trip(&e, d, "adjustment-layer", 1);
    assert_eq!(shape(&again), before);
}

#[test]
fn black_and_white_and_the_new_brightness_contrast_become_adjustment_layers() {
    let cases: [(&str, Vec<(&str, Value)>, &[u8]); 2] = [
        ("gimp:psd-black-white", vec![("reds", Value::Float(120.0)), ("tint", Value::Bool(true))], b"blwh"),
        ("gimp:psd-brightness-contrast", vec![("brightness", Value::Float(60.0)), ("contrast", Value::Float(30.0)), ("legacy", Value::Bool(false))], b"CgEd"),
    ];
    for (i, (name, args, key)) in cases.into_iter().enumerate() {
        let e = MemEngine::new();
        let (d, layer) = doc(&e);
        add(&e, d, layer, name, &args);
        let (info, bytes) = round_trip(&e, d, &format!("new-adjust-{i}"), 1);
        assert!(has(&bytes, key), "{name}");
        let reread: Vec<&str> = info.layers.iter().flat_map(procedures).collect();
        assert_eq!(reread, [name]);
        let effect = info.layers.iter().flat_map(|l| &l.effects).next().unwrap();
        for (key, value) in &args {
            assert_eq!(effect.args.iter().find(|a| a.0 == *key).map(|a| &a.1), Some(value), "{name} {key}");
        }
    }
}

#[test]
fn hue_saturation_ranges_survive_a_round_trip() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e);
    let args = [("hue-1", Value::Float(60.0)), ("saturation-2", Value::Float(-50.0))];
    add(&e, d, layer, "gimp:hue-saturation", &args);
    let (info, _) = round_trip(&e, d, "hue-ranges", 1);
    let effect = info.layers.iter().flat_map(|l| &l.effects).next().unwrap();
    for (key, value) in &args {
        assert_eq!(effect.args.iter().find(|a| a.0 == *key).map(|a| &a.1), Some(value), "{key}");
    }
}
