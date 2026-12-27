//! 資源面板的指令:合併與排序色盤、新增漸層、工具預設、具名緩衝區。
use app_core::resources::{self, SortChannel};
use app_core::{recent, tool_presets, Intent, Session};

fn run(s: &Session, intent: Intent) {
    s.dispatch(intent);
    s.pump();
}

#[test]
fn palettes_gradients_presets_and_buffers() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-resources-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    resources::set_user_palette_dir(dir.join("palettes"));
    resources::set_user_gradient_dir(dir.join("gradients"));
    tool_presets::set_presets_file(dir.join("presets.txt"));
    recent::set_recent_file(dir.join("recent.txt"));
    let s = Session::new(16, 16);

    // 色盤:合併後排序;LCh 色相由小到大。
    let base = s.model().palette.clone();
    let size = resources::palette(&base).unwrap().colors.len();
    run(&s, Intent::MergePalette(base.clone()));
    let merged = s.model().palette.clone();
    assert_eq!(resources::palette(&merged).unwrap().colors.len(), size * 2, "merged palette");
    resources::sort_palette(&merged, SortChannel::LightnessLab, true).unwrap();
    let colors = resources::palette(&merged).unwrap().colors.clone();
    let luma = |c: [u8; 3]| gimp_engine::color::rgb_to_lab(c.map(|v| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    }))[0];
    assert!(colors.windows(2).all(|w| luma(w[0].rgb) <= luma(w[1].rgb) + 0.01), "sorted by lightness");

    // 漸層:新增的是黑到白;POV 有 color_map 與三個點。
    run(&s, Intent::NewGradient);
    let g = resources::gradient(&s.model().gradient).unwrap();
    let pov = resources::gradient_to_pov(&g);
    assert!(pov.contains("[0 color rgbt <0, 0, 0, 0>]") && pov.contains("[1 color rgbt <1, 1, 1, 0>]"), "{pov}");

    // 工具預設:改名、複製、覆蓋。
    let name = s.save_tool_preset().unwrap();
    let renamed = tool_presets::rename(&name, "Mine").unwrap();
    let copy = tool_presets::duplicate(&renamed).unwrap();
    assert_eq!(copy, "Mine copy");
    s.overwrite_tool_preset(&copy);
    tool_presets::reload();
    // 使用者的在前,之後是內建的。
    assert_eq!(tool_presets::list().iter().take(3).map(|p| p.name.clone()).collect::<Vec<_>>(), ["Mine", "Mine copy", "16×10"]);

    // 最近開啟:移除不存在的。
    recent::add(&dir.join("missing.xcf"));
    recent::add(&dir.join("presets.txt"));
    recent::remove_missing();
    assert_eq!(recent::files().len(), 1);

    // 具名緩衝區:原位貼上與貼成新影像。
    run(&s, Intent::SelectAll);
    run(&s, Intent::CopyNamed { name: "clip".into(), cut: false, visible: false });
    let before = s.model().layers.len();
    run(&s, Intent::PasteNamedInPlace("clip".into()));
    assert_eq!(s.model().layers.len(), before + 1, "pasted in place");
    let image = Session::from_buffer("clip").unwrap();
    assert_eq!(image.model().layers.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}
