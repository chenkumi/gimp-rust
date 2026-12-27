//! Help 的提示、歡迎畫面與偏好分頁開得出來。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn tips_welcome_and_help_preferences_open() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1000.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("Help").unwrap();
    app.press("Tip of the Day…").unwrap();
    app.press("Next tip").unwrap();
    app.wait_for("Help > Search and run a command finds any menu item by name.").unwrap();
    app.press("Close").unwrap();
    app.press("Help").unwrap();
    app.press("Welcome…").unwrap();
    app.wait_for("Welcome to gimp-rust").unwrap();
    app.press("Close").unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.press("Edit").unwrap();
    app.press("Preferences…").unwrap();
    app.press("Help >> nth=0").unwrap();
    app.wait_for("Manual address").unwrap();
    app.press("Show help buttons in dialogs").unwrap();
    app.wait_for("?").unwrap();
}
