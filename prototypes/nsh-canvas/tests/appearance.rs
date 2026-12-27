//! 外觀選項:灰色配色、圖示大小、游標旁圖示、吉祥物可以在偏好設定裡開啟。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn appearance_preferences_apply() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1000.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.press("Edit").unwrap();
    app.press("Preferences…").unwrap();
    app.press("Display >> nth=0").unwrap();
    app.wait_for("Icon size").unwrap();
    app.press("Huge").unwrap();
    app.press("Show the tool icon next to the pointer").unwrap();
    app.press("Toolbox >> nth=0").unwrap();
    app.press("Show mascot").unwrap();
    app.press("Interface >> nth=0").unwrap();
    app.press("Gray").unwrap();
}
