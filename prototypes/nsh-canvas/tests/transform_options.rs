//! 變形工具的方向(Corrective)、影像預覽選項與 Readjust。

use std::time::Duration;

use app_core::tool::builtin::transform_tool::ROTATE;
use app_core::tool::ToolId;
use app_core::OptionValue;
use gimp_engine::Value;
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn corrective_direction_hides_the_preview_and_applies_the_inverse() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(2400.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let s = nsh_canvas::session();
    let model = || nsh_canvas::session().model();
    let option = |name: &str| model().tool_options.into_iter().find(|o| o.name == name).map(|o| o.value);

    s.set_tool(&ToolId::new(ROTATE));
    assert_eq!(option("show-preview"), Some(OptionValue::Bool(true)));
    assert!(option("preview-opacity").is_some() && option("composited-preview").is_some());
    s.set_tool_option("direction", Value::String("backward".into()));
    assert_eq!(option("show-preview"), Some(OptionValue::Bool(false)));
    assert_eq!(option("preview-opacity"), None);

    app.press("Select").unwrap();
    app.press("None >> nth=1").unwrap();
    app.wait_for_gone("Invert", Duration::from_secs(5)).unwrap();
    app.wait_for("Readjust").unwrap();
    app.press("Readjust").unwrap();
}
