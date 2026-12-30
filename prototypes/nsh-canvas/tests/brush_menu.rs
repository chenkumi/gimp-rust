//! 筆刷面板的「更多」選單有資源指令。
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_brushes_dock_offers_the_resource_commands() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1600.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("Window").unwrap();
    app.press("Brushes").unwrap();
    app.wait_for("label:More actions").unwrap();
    app.press("label:More actions").unwrap();
    for entry in ["Copy location", "Show in File Manager", "Open as image"] {
        app.wait_for(entry).unwrap();
    }
}
