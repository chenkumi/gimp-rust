//! Warp 的設定面板:行為、大小、硬度、強度、間距、內插與高品質預覽都顯示出來;切到 Warp 後可改行為。一個測試檔一個行程。

use app_core::tool::builtin::warp_tool::WARP;
use app_core::tool::ToolId;
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_warp_settings_show_every_option() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    nsh_canvas::session().set_tool(&ToolId::new(WARP));
    for label in ["Size", "Hardness", "Strength", "Spacing", "Cubic", "High quality preview"] {
        app.wait_for(label).unwrap();
    }
    assert!(!app.shows("Aspect ratio"), "the warp brush is not a paint brush");
    let names: Vec<_> = nsh_canvas::session().model().tool_options.iter().map(|o| o.name.clone()).collect();
    assert!(names.contains(&"behavior".to_string()), "{names:?}");
}
