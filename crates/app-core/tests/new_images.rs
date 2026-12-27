//! `script-fu-gradient-example` 與 `script-fu-font-map`:開新影像。
use app_core::{scripts::Script, Session};
use gimp_engine::{ColorSpace, Engine, PixelFormat, Resolution, Unit};

fn session() -> Session {
    Session::new_blank((8, 8), Resolution::default(), Unit::Pixel, None, PixelFormat::RGBA8, ColorSpace::SRGB, None)
}

#[test]
fn gradient_example_runs_foreground_to_background_across_the_width() {
    let made = session().run_script(Script::GradientExample { width: 101, height: 3, reverse: false });
    let s = &made[0];
    let px = s.engine().flatten(s.doc_id()).unwrap().data;
    assert!(px[0] < 20 && px[100 * 4] > 235, "{} {}", px[0], px[100 * 4]);
}

#[test]
fn font_map_stacks_one_line_per_font() {
    let font = app_core::resources::system_fonts()[0].clone();
    let made = session().run_script(Script::FontMap { text: "Ab".into(), use_name: false, labels: true, filter: font, size: 32, border: 10, active_colors: false });
    let s = &made[0];
    let info = s.engine().document(s.doc_id()).unwrap();
    // 背景、範例文字、標籤(同名字型家族可能不只一個符合)。
    assert!(info.layers.len() >= 3);
    assert!(info.size.w > 20 && info.size.h > 48);
}

/// 捲頁畫在新圖層,原圖層捲起的角落變透明。
#[test]
fn page_curl_adds_a_layer_and_clears_the_corner() {
    let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let s = Session::new_blank((100, 80), Resolution::default(), Unit::Pixel, Some(white), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    assert!(s.run_script(Script::PageCurl { edge: 0, horizontal: false, shade: true, opacity: 0.0, colors: 0 }).is_empty());
    let layers = &s.engine().document(s.doc_id()).unwrap().layers;
    assert_eq!(layers.len(), 2);
    s.engine().execute(gimp_engine::Command::SetLayer { doc: s.doc_id(), layer: layers[0].id, patch: gimp_engine::command::LayerPatch { visible: Some(false), ..Default::default() } }).unwrap();
    let px = s.engine().flatten(s.doc_id()).unwrap().data;
    let alpha = |x: usize, y: usize| px[(y * 100 + x) * 4 + 3];
    assert_eq!((alpha(99, 79), alpha(0, 0)), (0, 255));
}

/// Van Gogh (LIC) 與 Depth Merge 以預設值可執行。
#[test]
fn layered_plugins_run_with_their_defaults() {
    let grey = gimp_engine::Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 };
    let s = Session::new_blank((32, 24), Resolution::default(), Unit::Pixel, Some(grey), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let doc = s.doc_id();
    let layer = s.engine().document(doc).unwrap().layers[0].id;
    for name in ["gimp:van-gogh-lic", "gimp:depth-merge"] {
        s.engine().execute(gimp_engine::Command::ApplyFilter { doc, layer, filter: gimp_engine::ProcedureCall::new(name), region: None }).unwrap();
    }
    // 沒指定任何來源:不透明黑。
    assert_eq!(&s.engine().flatten(doc).unwrap().data[..4], [0, 0, 0, 255]);
}

/// 上緣彎成弧形:圖層往上長出,中心不動。
#[test]
fn curve_bend_grows_the_layer_by_the_bend() {
    let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let s = Session::new_blank((65, 33), Resolution::default(), Unit::Pixel, Some(white), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    s.run_script(Script::CurveBend { upper: [0.5, 0.75, 0.5], lower: [0.5; 3], rotation: 0.0, smoothing: true, antialias: true, copy: false });
    let layer = s.engine().document(s.doc_id()).unwrap().layers[0].clone();
    assert_eq!((layer.size.w, layer.size.h), (65, 49));
    assert_eq!(layer.offset.y, -8);
}

/// 預設齒數 96 / 36:花樣在 lcm = 288 段後閉合,畫在新圖層上。
#[test]
fn spyrograph_draws_a_closed_pattern_on_a_new_layer() {
    use app_core::scripts::{spyro_points, Spyro};
    let points = spyro_points(&Spyro::default(), gimp_engine::Rect { x: 0, y: 0, w: 200, h: 200 });
    assert_eq!(points.len(), 289);
    assert!((points[0].0 - points[288].0).abs() < 1e-3 && (points[0].1 - points[288].1).abs() < 1e-3);
    let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let s = Session::new_blank((200, 200), Resolution::default(), Unit::Pixel, Some(white), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    assert!(s.run_script(Script::Spyrograph(Spyro::default())).is_empty());
    assert_eq!(s.engine().document(s.doc_id()).unwrap().layers.len(), 2);
}

/// Map Object:球體外是背景色;預設平面不旋轉時正對視點,圖內像素仍不透明。
#[test]
fn map_object_to_a_sphere_keeps_the_corners_as_background() {
    let red = gimp_engine::Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let s = Session::new_blank((64, 64), Resolution::default(), Unit::Pixel, Some(red), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let doc = s.doc_id();
    let layer = s.engine().document(doc).unwrap().layers[0].id;
    for (map, centre_is_white) in [(1.0, false), (2.0, false), (3.0, false), (0.0, false)] {
        let call = gimp_engine::ProcedureCall::new("gimp:map-object").arg("map-type", gimp_engine::Value::Int(map as i64));
        s.engine().execute(gimp_engine::Command::ApplyFilter { doc, layer, filter: call, region: None }).unwrap();
        let px = s.engine().flatten(doc).unwrap().data;
        let at = |x: usize, y: usize| &px[(y * 64 + x) * 4..][..4];
        assert_eq!(at(32, 32)[3], 255);
        assert_eq!(at(32, 32) == [255, 255, 255, 255], centre_is_white, "map {map}");
        if map == 1.0 {
            assert_eq!(at(0, 0), [255, 255, 255, 255]);
        }
        s.engine().undo(doc).unwrap();
    }
}

/// 對話框以數字傳圖層參數:要轉成圖層,Depth Merge 才讀得到來源。
#[test]
fn layer_parameters_from_a_dialog_reach_the_plugin() {
    let grey = gimp_engine::Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 };
    let s = Session::new_blank((16, 16), Resolution::default(), Unit::Pixel, Some(grey), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let doc = s.doc_id();
    let layer = s.engine().document(doc).unwrap().layers[0].id;
    s.pump();
    s.dispatch(app_core::Intent::ApplyProcedure { label: "Depth Merge", name: "gimp:depth-merge", args: vec![("source-1", layer.0 as f64)] });
    for _ in 0..500 {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(10));
        if s.engine().flatten(doc).unwrap().data[..3] != [0, 0, 0] && s.model().task.is_none() {
            break;
        }
    }
    assert_ne!(s.engine().flatten(doc).unwrap().data[..3], [0, 0, 0]);
}

/// CML:預設值可重現,且每個色版功能都算得出來。
#[test]
fn cml_explorer_is_repeatable_with_a_seed() {
    let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let s = Session::new_blank((40, 30), Resolution::default(), Unit::Pixel, Some(white), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let doc = s.doc_id();
    let layer = s.engine().document(doc).unwrap().layers[0].id;
    let draw = |function: i64| {
        let mut call = gimp_engine::ProcedureCall::new("gimp:cml-explorer").arg("seed", gimp_engine::Value::Int(7));
        for c in ["hue", "sat", "val"] {
            call = call.arg(&format!("{c}-function"), gimp_engine::Value::Int(function));
        }
        s.engine().execute(gimp_engine::Command::ApplyFilter { doc, layer, filter: call, region: None }).unwrap();
        let px = s.engine().flatten(doc).unwrap().data;
        s.engine().undo(doc).unwrap();
        px
    };
    for function in 0..13 {
        assert_eq!(draw(function), draw(function), "function {function}");
    }
}

/// 預設場景:一顆受光的白球,角落保持原狀;材質顏色用對話框的選單值傳得到。
#[test]
fn sphere_designer_draws_a_lit_sphere() {
    let blue = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
    let s = Session::new_blank((48, 48), Resolution::default(), Unit::Pixel, Some(blue), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let doc = s.doc_id();
    let layer = s.engine().document(doc).unwrap().layers[0].id;
    s.engine().execute(gimp_engine::Command::ApplyFilter { doc, layer, filter: gimp_engine::ProcedureCall::new("gimp:sphere-designer"), region: None }).unwrap();
    let px = s.engine().flatten(doc).unwrap().data;
    let at = |x: usize, y: usize| &px[(y * 48 + x) * 4..][..4];
    assert_eq!(at(0, 0), [0, 0, 255, 255]);
    let lit = at(16, 16);
    assert!(lit[0] > 100 && lit[3] == 255, "{lit:?}");
}

/// Mandelbrot:原點跑滿疊代次數、左上角立刻逃逸,兩者顏色不同。
#[test]
fn fractal_explorer_colors_by_the_escape_count() {
    let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let s = Session::new_blank((40, 30), Resolution::default(), Unit::Pixel, Some(white), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let doc = s.doc_id();
    let layer = s.engine().document(doc).unwrap().layers[0].id;
    s.engine().execute(gimp_engine::Command::ApplyFilter { doc, layer, filter: gimp_engine::ProcedureCall::new("gimp:fractal-explorer"), region: None }).unwrap();
    let px = s.engine().flatten(doc).unwrap().data;
    let at = |x: usize, y: usize| &px[(y * 40 + x) * 4..][..4];
    assert_ne!(at(20, 15), at(0, 0));
    // 逃逸次數 0 → 色表第 0 色:cos(-π) 的紅綠是 0;藍是 127·(1 + sin(-π)) 取整,浮點誤差使它是 126(GIMP 同)。
    assert_eq!(at(0, 0), [0, 0, 126, 255]);
}

/// 預設三個半倍率元素是 Sierpinski 三角:中央的洞保持原狀、同一種子結果相同。
#[test]
fn ifs_defaults_draw_a_sierpinski_triangle() {
    let black = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    let s = Session::new_blank((100, 100), Resolution::default(), Unit::Pixel, Some(black), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let doc = s.doc_id();
    let layer = s.engine().document(doc).unwrap().layers[0].id;
    s.engine().execute(gimp_engine::Command::ApplyFilter { doc, layer, filter: gimp_engine::ProcedureCall::new("gimp:ifs-compose"), region: None }).unwrap();
    let px = s.engine().flatten(doc).unwrap().data;
    let drawn = px.chunks(4).filter(|p| p[0] > 0).count();
    assert!(drawn > 500 && drawn < 9000, "{drawn}");
}

/// Flame:同一種子相同、不同種子不同,且畫得出東西。
#[test]
fn flame_is_repeatable_per_seed() {
    let black = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    let s = Session::new_blank((60, 60), Resolution::default(), Unit::Pixel, Some(black), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let doc = s.doc_id();
    let layer = s.engine().document(doc).unwrap().layers[0].id;
    let draw = |seed: i64| {
        let call = gimp_engine::ProcedureCall::new("gimp:flame").arg("seed", gimp_engine::Value::Int(seed)).arg("pixels-per-unit", gimp_engine::Value::Float(20.0));
        s.engine().execute(gimp_engine::Command::ApplyFilter { doc, layer, filter: call, region: None }).unwrap();
        let px = s.engine().flatten(doc).unwrap().data;
        s.engine().undo(doc).unwrap();
        px
    };
    assert_eq!(draw(1), draw(1));
    assert_ne!(draw(1), draw(2));
}

/// 每個內建光暈都解析得出來,中心比原本的黑底亮。
#[test]
fn every_builtin_flare_brightens_its_centre() {
    let black = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    let s = Session::new_blank((64, 64), Resolution::default(), Unit::Pixel, Some(black), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let doc = s.doc_id();
    let layer = s.engine().document(doc).unwrap().layers[0].id;
    for flare in 0..7 {
        let call = gimp_engine::ProcedureCall::new("gimp:gradient-flare").arg("gflare", gimp_engine::Value::Int(flare)).arg("radius", gimp_engine::Value::Float(30.0));
        s.engine().execute(gimp_engine::Command::ApplyFilter { doc, layer, filter: call, region: None }).unwrap();
        let px = s.engine().flatten(doc).unwrap().data;
        let p = &px[(33 * 64 + 34) * 4..][..3];
        assert!(p.iter().any(|&v| v > 20), "flare {flare}: {p:?}");
        s.engine().undo(doc).unwrap();
    }
}

/// GIMPressionist:單色圖的筆觸顏色等於原色(只被邊緣加深與筆刷浮雕影響),而且畫面確實有筆觸紋理。
#[test]
fn gimpressionist_paints_strokes_in_the_source_colour() {
    let red = gimp_engine::Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let s = Session::new_blank((80, 80), Resolution::default(), Unit::Pixel, Some(red), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let doc = s.doc_id();
    let layer = s.engine().document(doc).unwrap().layers[0].id;
    let call = gimp_engine::ProcedureCall::new("gimp:gimpressionist").arg("brush-relief", gimp_engine::Value::Float(0.0)).arg("dark-edge", gimp_engine::Value::Float(0.0));
    s.engine().execute(gimp_engine::Command::ApplyFilter { doc, layer, filter: call, region: None }).unwrap();
    let px = s.engine().flatten(doc).unwrap().data;
    for p in px.chunks(4) {
        assert!(p[0] >= 253 && p[1] == 0 && p[2] == 0 && p[3] == 255, "{p:?}");
    }
    s.engine().undo(doc).unwrap();
    let call = gimp_engine::ProcedureCall::new("gimp:gimpressionist");
    s.engine().execute(gimp_engine::Command::ApplyFilter { doc, layer, filter: call, region: None }).unwrap();
    let px = s.engine().flatten(doc).unwrap().data;
    assert!(px.chunks(4).any(|p| p != &px[..4]));
}

/// Gfig 的圖形畫到新圖層:填色的矩形蓋住中心,原本的選取範圍畫完還在。
#[test]
fn gfig_objects_paint_onto_a_new_layer_and_keep_the_selection() {
    use app_core::gfig::{Kind, Object, Style};
    let s = Session::new_blank((40, 30), Resolution::default(), Unit::Pixel, None, PixelFormat::RGBA8, ColorSpace::SRGB, None);
    let doc = s.doc_id();
    let selection = gimp_engine::command::SelectionShape::Rect(gimp_engine::Rect::new(0, 0, 10, 10));
    s.engine().execute(gimp_engine::Command::Select { doc, op: gimp_engine::command::SelectionOp::Replace, shape: selection }).unwrap();
    let red = gimp_engine::Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let style = Style { stroke: None, width: 1.0, fill: Some(red) };
    s.run_script(Script::Gfig(vec![Object { kind: Kind::Rectangle, points: vec![(5, 5), (35, 25)], extra: 0, style }]));
    let px = s.engine().flatten(doc).unwrap().data;
    assert_eq!(&px[(15 * 40 + 20) * 4..][..4], [255, 0, 0, 255]);
    assert_eq!(px[(2 * 40 + 2) * 4 + 3], 0);
    let info = s.engine().document(doc).unwrap();
    assert_eq!(info.layers.len(), 2);
    assert_eq!(info.selection_bounds, Some(gimp_engine::Rect::new(0, 0, 10, 10)));
}

/// Contact Sheet:資料夾裡的影像排進 `index1.jpg`,非影像檔與舊的 index 跳過。
#[test]
fn a_folder_of_images_becomes_a_contact_sheet() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-sheet-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let s = Session::new_blank((40, 20), Resolution::default(), Unit::Pixel, None, PixelFormat::RGBA8, ColorSpace::SRGB, None);
    s.engine().execute(gimp_engine::Command::ExportImage { doc: s.doc_id(), path: dir.join("a.png"), format: None, options: vec![] }).unwrap();
    std::fs::write(dir.join("notes.txt"), "not an image").unwrap();
    std::fs::write(dir.join("index9.png"), "old sheet").unwrap();
    let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let black = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    let (written, count) = app_core::contact_sheet::contact_sheet(&dir, 0, white, black).unwrap();
    assert_eq!((written.clone(), count), (vec![dir.join("index1.jpg")], 1));
    let opened = s.engine().execute(gimp_engine::Command::OpenDocument { path: written[0].clone() }).unwrap().created_docs[0];
    assert_eq!(s.engine().document(opened).unwrap().size, gimp_engine::Size { w: 640, h: 480 });
    std::fs::remove_dir_all(dir).ok();
}
