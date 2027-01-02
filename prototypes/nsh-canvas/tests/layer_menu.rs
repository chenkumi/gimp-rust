//! 圖層面板的列按右鍵開出 Layer 選單。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn a_secondary_click_on_a_layer_row_opens_the_layer_menu() {
    let mut config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    // 右鍵只有桌面平台有。
    config.environment.os = nsh_core::platform::Os::Windows;
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.right_click("role:button[Background]").unwrap();
    app.press("Duplicate layer").unwrap();
    app.wait_for("Background copy").unwrap();
}
