//! 工具列是 NSH 的 `toolbar`(一個 Tab 停靠點,方向鍵在工具間移動);View > Theme 在執行中換布景,
//! 視窗內容重建後文件與面板都還在。一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_tool_rail_is_a_toolbar_and_the_theme_switches_while_running() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1600.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    assert_eq!(app.screen().count("label:Tools").unwrap(), 1, "the tool rail is one toolbar");

    app.press("View").unwrap();
    app.press("Theme").unwrap();
    app.press("Dark").unwrap();
    app.wait_for_gone("Follow system", Duration::from_secs(5)).unwrap();
    // The content was rebuilt: the document, the layers and the rail are all there.
    app.wait_for("Background").unwrap();
    assert_eq!(app.screen().count("label:Tools").unwrap(), 1);
    assert_eq!(nsh_canvas::workspace().sessions().len(), 1);
}
