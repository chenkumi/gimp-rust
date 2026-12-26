//! Edit > Customize Toolbox…:併組後工具列少一個按鈕,重設回到原狀。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn joining_two_tools_and_resetting_rebuilds_the_toolbox() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(900.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.press("Edit").unwrap();
    app.press("Customize Toolbox…").unwrap();
    app.wait_for("Reset to defaults").unwrap();
    // 第一列一定是組首,第二列原本和它同組。
    app.press("Separate >> nth=0").unwrap();
    app.wait_until("separated", Duration::from_secs(5), |_| app_core::prefs::get("toolbox").is_some_and(|t| t.starts_with("gimp:rect-select,"))).unwrap();
    app.press("Down >> nth=0").unwrap();
    app.wait_until("moved", Duration::from_secs(5), |_| app_core::prefs::get("toolbox").is_some_and(|t| !t.starts_with("gimp:rect-select"))).unwrap();
    app.press("Reset to defaults").unwrap();
    app.wait_until("reset", Duration::from_secs(5), |_| app_core::prefs::get("toolbox").is_none()).unwrap();
    app.press("Close").unwrap();
}
