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
    app.press("Orientation").unwrap();
    app.press("Vertical").unwrap();
    // 下拉選單的關閉動畫期間會蓋住按鈕,等它按得到為止。
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while let Err(e) = app.press("Straighten") {
        assert!(std::time::Instant::now() < deadline, "{e}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let orientation = || nsh_canvas::session().model().tool_options.iter().find(|o| o.name == "orientation").map(|o| o.value.clone());
    assert!(matches!(orientation(), Some(app_core::OptionValue::Choice { current, .. }) if current == "vertical"));
    // A dragged line fills the info window (`Distance`, `Angle`, `Width`, `Height`).
    let s = nsh_canvas::session();
    assert!(s.model().tool_info.is_empty(), "the info window is off by default");
    s.set_tool_option("use-info-window", gimp_engine::Value::Bool(true));
    s.pointer_down(&app_core::tool::RawPointer::mouse(10.0, 10.0, 1_000_000), app_core::tool::Button::Primary);
    s.pointer_moved(&app_core::tool::RawPointer::mouse(40.0, 50.0, 1_020_000));
    s.pointer_up(&app_core::tool::RawPointer::mouse(40.0, 50.0, 1_040_000), app_core::tool::Button::Primary);
    assert!(s.model().tool_info.iter().any(|(k, v)| k == "Distance" && v == "50.0 pixels"), "{:?}", s.model().tool_info);
    app.press("Straighten").unwrap();
    assert!(s.model().tool_info.is_empty(), "Straighten halts the tool");
}
