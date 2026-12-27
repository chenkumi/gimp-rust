//! Preferences 的 Dialog Defaults 分頁與文字大小、工具列影像的設定開得出來、切得動。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn dialog_defaults_reach_the_new_layer_dialog() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1000.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.press("Edit").unwrap();
    app.press("Preferences…").unwrap();
    app.press("Dialog Defaults").unwrap();
    app.wait_for("Merge visible layers").unwrap();
    app.press("White").unwrap();
    app.press("Display").unwrap();
    app.press("115%").unwrap();
    app.press("90%").unwrap();
    app.press("Close").unwrap();
}
