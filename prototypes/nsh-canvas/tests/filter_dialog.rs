//! 濾鏡對話框:Presets(儲存、套用)、Split view、Blending options、New seed。
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn filter_dialog_saves_presets_and_applies_with_blending() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1600.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Layers").unwrap();

    app.press("Filters").unwrap();
    app.press("Render").unwrap();
    app.press("Maze…").unwrap();
    app.press("New seed").unwrap();
    app.press("Split view").unwrap();
    app.press("Bottom").unwrap();
    app.press("Save…").unwrap();
    app.press("Save").unwrap();
    app.wait_for("Delete").unwrap();
    let saved = app_core::filter_presets::list("gimp:maze");
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert!(saved[0].args.iter().any(|(k, v)| k == "seed" && *v > 0.0), "{saved:?}");
    assert!(saved[0].args.iter().all(|(k, _)| !k.starts_with("split")), "{saved:?}");
    app.press(&saved[0].name).unwrap();
    app.press("Apply").unwrap();
    app.wait_for("Layers").unwrap();
    // 沒有勾 Merge filter:效果留在圖層上。
    let model = nsh_canvas::session().model();
    assert_eq!(model.layers.iter().map(|l| l.effects.len()).sum::<usize>(), 1, "{:?}", model.message);
}
