//! 右側欄:下方面板開得多時,圖層清單仍保有高度(下方面板改為捲動)。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn layer_list_keeps_its_height_under_many_panels() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    for panel in ["Histogram", "Undo History", "Navigation", "Pointer"] {
        app.press("Window").unwrap();
        app.press(panel).unwrap();
    }
    // 選單有收合動畫:等它消失,否則面板標題和選單項目同名。
    app.wait_for_gone("Error Console", std::time::Duration::from_secs(5)).unwrap();
    let top = |app: &Headless, s: &str| app.screen().layout(s).unwrap().unwrap().bounds.origin.y.0;
    let layers = top(&app, "text:Navigation") - top(&app, "text:Layers");
    assert!(layers >= 280.0, "the layers section keeps room for three rows, got {layers}");
}
