//! Window 選單:Hide Docks 與各面板的顯示開關(走真的選單)。一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn window_menu_hides_and_shows_the_docks() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    let gone = Duration::from_secs(5);

    // 「Settings」分頁屬於工具選項面板。
    app.wait_for("Settings").unwrap();
    app.press("Window").unwrap();
    app.press("Tool Options").unwrap();
    app.wait_for_gone("Tool Options", gone).unwrap();
    app.wait_for_gone("Settings", gone).unwrap();
    app.press("Window").unwrap();
    app.press("Tool Options").unwrap();
    app.wait_for_gone("Tool Options", gone).unwrap();
    app.wait_for("Settings").unwrap();

    // Hide Docks 一次收起全部,再按一次回來。
    app.press("Window").unwrap();
    app.press("Hide Docks").unwrap();
    app.wait_for_gone("Hide Docks", gone).unwrap();
    app.wait_for_gone("Settings", gone).unwrap();
    app.press("Window").unwrap();
    app.press("Hide Docks").unwrap();
    app.wait_for_gone("Hide Docks", gone).unwrap();
    app.wait_for("Settings").unwrap();
}
