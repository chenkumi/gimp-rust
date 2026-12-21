//! Measure 的設定面板:有 Straighten 按鈕,沒有線時按下不做事。一個測試檔一個行程。

use app_core::tool::builtin::measure_tool::MEASURE;
use app_core::tool::ToolId;
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_measure_settings_have_orientation_and_a_straighten_button() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    nsh_canvas::session().set_tool(&ToolId::new(MEASURE));
    app.wait_for("Straighten").unwrap();
    app.press("Vertical").unwrap();
    app.press("Straighten").unwrap();
    let orientation = || nsh_canvas::session().model().tool_options.iter().find(|o| o.name == "orientation").map(|o| o.value.clone());
    assert!(matches!(orientation(), Some(app_core::OptionValue::Choice { current, .. }) if current == "vertical"));
}
