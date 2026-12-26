//! 各輸入裝置各自的工具:換裝置點畫布時,換回那個裝置上次的工具。無視窗框架只送得出觸控,手寫筆與橡皮擦端走同一段程式。
//! 一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, TouchAction, TouchPointer};

#[test]
fn a_tap_from_another_device_brings_back_that_devices_tool() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let tool = || nsh_canvas::session().model().tool_id.clone().map(|t| t.0).unwrap_or_default();
    let mouse_tool = tool();
    assert_ne!(mouse_tool, "gimp:eraser");
    // 觸控裝置上次用橡皮擦(沒有設定偏好檔,只在記憶體)。
    app_core::prefs::set("device.Touch.tool", Some("s:gimp:eraser"));
    app.touch(&[TouchPointer::new(1, vec![TouchAction::Down { target: "id:image-canvas".into(), position: None }, TouchAction::Up])]).unwrap();
    app.wait_until("the touch device's tool", Duration::from_secs(5), |_| tool() == "gimp:eraser").unwrap();
}
