//! PSD 的文字圖層與圖層樣式(測試檔的來源與授權見 `data/*-LICENSE.txt`)。

use gimp_engine::{Command, DocId, Engine, LayerInfo, LayerKind};
use gimp_engine_mem::MemEngine;

fn data(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)
}

fn open(e: &MemEngine, path: std::path::PathBuf) -> DocId {
    e.execute(Command::OpenDocument { path }).unwrap().created_docs[0]
}

fn styles(layers: &[LayerInfo]) -> Vec<(String, Vec<(String, Option<gimp_engine::BlendMode>)>)> {
    layers.iter().filter(|l| !l.effects.is_empty()).map(|l| (l.name.clone(), l.effects.iter().map(|f| (f.procedure.clone(), f.mode)).collect())).collect()
}

#[test]
fn a_text_layer_keeps_its_text_font_and_size() {
    let e = MemEngine::new();
    let doc = open(&e, data("ag-psd-text.psd"));
    let layers = e.document(doc).unwrap().layers.clone();
    let layer = layers.iter().find(|l| l.kind == LayerKind::Text).expect("a text layer");
    let text = layer.text.as_ref().unwrap();
    assert_eq!((text.text.as_str(), text.size), ("a", 48.0));
}

#[test]
fn layer_styles_become_filters_and_survive_xcf() {
    let e = MemEngine::new();
    let doc = open(&e, data("ag-psd-effects.psd"));
    let loaded = styles(&e.document(doc).unwrap().layers);
    let names: Vec<_> = loaded.iter().flat_map(|l| l.1.iter().map(|f| f.0.as_str())).collect();
    assert_eq!(names, ["gimp:color-overlay", "gimp:inner-glow", "gimp:drop-shadow", "gimp:inner-glow", "gimp:drop-shadow", "gimp:gradient-overlay"]);
    let path = std::env::temp_dir().join(format!("psd-styles-{}.xcf", std::process::id()));
    e.execute(Command::SaveCopy { doc, path: path.clone() }).unwrap();
    let again = open(&e, path.clone());
    let _ = std::fs::remove_file(path);
    assert_eq!(styles(&e.document(again).unwrap().layers), loaded);
}

/// 只有一個圖層、濾鏡帶混合模式的檔案:開檔算濾鏡時配的暫時 ID 不能和它撞號。
#[test]
fn a_filter_with_a_blend_mode_survives_reopening() {
    let e = MemEngine::new();
    let doc = open(&e, data("ag-psd-text.psd"));
    let layer = e.document(doc).unwrap().layers.iter().find(|l| l.name == "a").unwrap().id;
    let others: Vec<_> = e.document(doc).unwrap().layers.iter().map(|l| l.id).filter(|&id| id != layer).collect();
    for other in others {
        e.execute(Command::RemoveLayer { doc, layer: other }).unwrap();
    }
    let effect = gimp_engine::ProcedureCall { name: "gimp:color-overlay".into(), args: Default::default() };
    let id = e.execute(Command::AddEffect { doc, layer, filter: effect, at: None }).unwrap().created_effects[0];
    e.execute(Command::SetEffectBlend { doc, layer, effect: id, opacity: 1.0, mode: Some(gimp_engine::BlendMode::Multiply) }).unwrap();
    let path = std::env::temp_dir().join(format!("psd-mode-{}.xcf", std::process::id()));
    e.execute(Command::SaveCopy { doc, path: path.clone() }).unwrap();
    let again = open(&e, path.clone());
    let _ = std::fs::remove_file(path);
    assert_eq!(e.document(again).unwrap().layers[0].effects.len(), 1);
}

/// 群組紀錄的矩形是空的,遮罩要依自己的矩形讀(這個檔案的群組遮罩挖出 MASK 字樣)。
#[test]
fn a_group_mask_is_loaded() {
    let e = MemEngine::new();
    let doc = open(&e, data("psd-tools-group-mask.psd"));
    e.execute(Command::NewLayerFromVisible { doc }).unwrap();
    let top = e.document(doc).unwrap().layers[0].id;
    let (pixels, _) = e.read_layer(doc, top, gimp_engine::Rect::new(19, 20, 1, 1)).unwrap();
    assert_eq!(pixels.data, [255, 255, 255, 255], "the cutout shows the white background");
}

/// PSD 圖層是 union:非 Normal 模式的圖層在下面沒有像素的地方照樣畫出來,存成 XCF 再開也一樣。
#[test]
fn a_mode_layer_over_nothing_stays_visible() {
    let e = MemEngine::new();
    let doc = open(&e, data("ag-psd-text.psd"));
    let top_pixels = |doc: DocId| {
        let layers = e.document(doc).unwrap().layers.clone();
        for l in &layers[1..] {
            e.execute(Command::RemoveLayer { doc, layer: l.id }).unwrap();
        }
        e.execute(Command::NewLayerFromVisible { doc }).unwrap();
        let top = e.document(doc).unwrap().layers[0].id;
        e.read_layer(doc, top, gimp_engine::Rect::new(0, 0, 200, 200)).unwrap().0.data
    };
    let plain = top_pixels(doc);
    assert!(plain.chunks_exact(4).any(|p| p[3] != 0), "the top layer has something to show");
    let doc = open(&e, data("ag-psd-text.psd"));
    let layer = e.document(doc).unwrap().layers[0].id;
    let patch = gimp_engine::command::LayerPatch { blend: Some(gimp_engine::BlendMode::Multiply), ..Default::default() };
    e.execute(Command::SetLayer { doc, layer, patch }).unwrap();
    let path = std::env::temp_dir().join(format!("psd-union-{}.xcf", std::process::id()));
    e.execute(Command::SaveCopy { doc, path: path.clone() }).unwrap();
    let again = open(&e, path.clone());
    let _ = std::fs::remove_file(path);
    assert_eq!(top_pixels(doc), plain);
    assert_eq!(top_pixels(again), plain);
}

/// 遮罩決定形狀,陰影落在形狀外(這個檔案是遮罩挖出的紅色方塊,陰影往右下)。
#[test]
fn a_layer_mask_does_not_clip_the_shadow() {
    let e = MemEngine::new();
    let doc = open(&e, data("psd-tools-mask-shadow.psd"));
    e.execute(Command::NewLayerFromVisible { doc }).unwrap();
    let top = e.document(doc).unwrap().layers[0].id;
    let at = |x, y| e.read_layer(doc, top, gimp_engine::Rect::new(x, y, 1, 1)).unwrap().0.data;
    assert_eq!(at(310, 200), [0, 0, 0, 255], "the shadow to the right of the shape");
}

/// 沒有樣式的圖層,填色不透明度併入不透明度;這個 1×1 樣本和 Photoshop 的合成圖一致。
#[test]
fn fill_opacity_fades_a_layer_without_styles() {
    let e = MemEngine::new();
    let doc = open(&e, data("ag-psd-fill-opacity.psd"));
    e.execute(Command::NewLayerFromVisible { doc }).unwrap();
    let top = e.document(doc).unwrap().layers[0].id;
    let (pixels, _) = e.read_layer(doc, top, gimp_engine::Rect::new(0, 0, 1, 1)).unwrap();
    assert_eq!(pixels.data, [63, 78, 66, 206]);
}

/// Layers 面板的遮罩格:灰階的遮罩本身(挖出方塊的遮罩,中間白、角落黑)。
#[test]
fn the_mask_preview_shows_the_mask() {
    let e = MemEngine::new();
    let doc = open(&e, data("psd-tools-mask-shadow.psd"));
    let layers = e.document(doc).unwrap().layers.clone();
    // 有樣式的遮罩圖層不包群組,改用「遮罩先於效果」。
    let layer = layers.iter().find(|l| l.has_mask).unwrap();
    assert!(layer.flags.mask_before_effects && !layer.effects.is_empty() && layer.children.is_empty());
    let masked = layer.id;
    let pixels = e.mask_preview(doc, masked, 40, 30).unwrap();
    let at = |x: usize, y: usize| pixels[(y * 40 + x) * 4];
    assert_eq!((at(3, 3), at(20, 15)), (0, 255));
}


/// 覆蓋類樣式加填色不透明度:圖層淡化,覆蓋拆成上方同形狀的圖層,照原形狀畫。
#[test]
fn an_overlay_with_fill_opacity_becomes_its_own_layer() {
    let e = MemEngine::new();
    let doc = open(&e, data("psd-tools-overlay-fill.psd"));
    let layers = e.document(doc).unwrap().layers.clone();
    let at = layers.iter().position(|l| l.name.ends_with("(Gradient Overlay)")).expect("an overlay layer");
    let (over, base) = (&layers[at], &layers[at + 1]);
    assert_eq!(over.name, format!("{} (Gradient Overlay)", base.name));
    assert!(base.effects.is_empty() && (base.opacity - 128.0 / 255.0).abs() < 1e-3, "{}", base.opacity);
    assert_eq!((over.opacity, over.effects[0].procedure.as_str()), (1.0, "gimp:gradient-overlay"));
}

/// 圖樣覆蓋:`Patt` 區塊的圖樣平鋪成上方的圖層,帶覆蓋的混合模式。
#[test]
fn a_pattern_overlay_becomes_a_tiled_layer() {
    let e = MemEngine::new();
    let doc = open(&e, data("psd-tools-pattern-overlay.psd"));
    let layers = e.document(doc).unwrap().layers.clone();
    let over = layers.iter().find(|l| l.name.ends_with("(Pattern Overlay)")).expect("a pattern layer");
    // 檔名 `nrml-screen`:覆蓋是 Normal,底下的圖層是 Screen。
    let base = layers.iter().find(|l| over.name == format!("{} (Pattern Overlay)", l.name)).expect("the base layer");
    assert_eq!((over.blend, base.blend), (gimp_engine::BlendMode::Normal, gimp_engine::BlendMode::Screen));
    // 這個樣本的圖樣是單一灰色;原圖層是橘色,形狀外透明。
    let at = |x, y| e.read_layer(doc, over.id, gimp_engine::Rect::new(x, y, 1, 1)).unwrap().0.data;
    assert_eq!(at(over.size.w as i32 / 2, over.size.h as i32 / 2), [150, 150, 150, 255], "the pattern fills the shape");
    assert_eq!(at(0, 0)[3], 0, "nothing outside the shape");
}

/// 調整圖層:沒有子圖層的穿透群組,調整是它的濾鏡,遮罩跟著濾鏡;存成 XCF 再開仍在。
#[test]
fn an_adjustment_layer_becomes_a_masked_filter_on_a_group() {
    let e = MemEngine::new();
    let doc = open(&e, data("psd-tools-invert-adjustment.psd"));
    let layers = e.document(doc).unwrap().layers.clone();
    let group = &layers[0];
    assert_eq!((group.kind == LayerKind::Group, group.effects.len()), (true, 1), "{}", group.name);
    assert_eq!(group.effects[0].procedure, "gimp:levels");
    assert!(group.effects[0].mask.is_some() && group.children.is_empty() && group.blend == gimp_engine::BlendMode::PassThrough);
    let path = std::env::temp_dir().join(format!("psd-adjust-{}.xcf", std::process::id()));
    e.execute(Command::SaveCopy { doc, path: path.clone() }).unwrap();
    let again = open(&e, path.clone());
    let _ = std::fs::remove_file(path);
    assert_eq!(styles(&e.document(again).unwrap().layers), styles(&layers));
}

/// 畫板的背景色變成畫板群組最下面的圖層。
#[test]
fn artboard_backgrounds_become_layers() {
    let e = MemEngine::new();
    let doc = open(&e, data("psd-tools-artboard.psd"));
    // 其中一個畫板的自訂背景色是 (18, 108, 200),它的內容沒有這個顏色。
    assert!(e.flatten(doc).unwrap().data.chunks_exact(4).any(|p| p == [18, 108, 200, 255]));
}

/// Linear Dodge 這類模式的填色不透明度是把來源色往黑色拉,圖層不透明度不變。
#[test]
fn fill_opacity_of_special_modes_scales_the_colour_not_the_alpha() {
    let e = MemEngine::new();
    let doc = open(&e, data("psd-tools-fill-mode.psd"));
    let info = e.document(doc).unwrap();
    let layers = &info.layers;
    assert!(layers.iter().any(|l| l.blend == gimp_engine::BlendMode::Dodge && l.opacity == 1.0), "{:?}", layers.iter().map(|l| (&l.name, l.blend, l.opacity)).collect::<Vec<_>>());
}

/// 路徑寫進影像資源再讀回來;剪裁路徑重存後仍在。
#[test]
fn psd_keeps_paths_and_the_clipping_path() {
    use gimp_engine::{Engine, PathNode, PathStroke};
    let e = gimp_engine_mem::MemEngine::new();
    let dir = std::env::temp_dir().join("gimp-rust-psd-paths");
    std::fs::create_dir_all(&dir).unwrap();
    let doc = e.execute(gimp_engine::command::Command::NewDocument {
        size: gimp_engine::Size { w: 64, h: 32 },
        format: gimp_engine::PixelFormat::RGBA8,
        color_space: gimp_engine::ColorSpace::SRGB,
        blend_space: gimp_engine::BlendSpace::Perceptual,
        background: Some(gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
        resolution: Default::default(),
        unit: Default::default(),
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0];
    let strokes = vec![PathStroke { nodes: vec![PathNode::corner((16.0, 8.0)), PathNode::corner((48.0, 8.0)), PathNode::corner((32.0, 24.0))], closed: true }];
    e.execute(gimp_engine::command::Command::AddPath { doc, name: "Outline".into(), strokes: strokes.clone() }).unwrap();
    let export = |doc, name: &str, options| {
        let path = dir.join(name);
        e.execute(gimp_engine::command::Command::ExportImage { doc, path: path.clone(), format: None, options }).unwrap();
        (std::fs::read(&path).unwrap(), e.execute(gimp_engine::command::Command::OpenDocument { path }).unwrap().created_docs[0])
    };
    let options = vec![("clipping-path".into(), gimp_engine::Value::String("Outline".into()))];
    let (first, back) = export(doc, "a.psd", options);
    let paths = &e.document(back).unwrap().paths;
    assert_eq!((paths[0].name.as_str(), &paths[0].strokes), ("Outline", &strokes));
    // 2999 資源:名稱、平坦度 0、填色規則。
    let resource: &[u8] = b"8BIM\x0b\xb7\x00\x00\x00\x00\x00\x0e\x07Outline\x00\x00\x00\x00\x00\x01";
    let has = |bytes: &[u8]| bytes.windows(resource.len()).any(|w| w == resource);
    assert!(has(&first));
    assert!(has(&export(back, "b.psd", Vec::new()).0));
}
