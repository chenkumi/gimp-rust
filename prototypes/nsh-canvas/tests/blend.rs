//! 圖層面板的混合模式下拉(NSH 的 `select`):選 Multiply,觸發鈕的字跟著變。
//! 一個測試檔一個行程(App 的全域狀態)。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_layer_blend_mode_is_a_select() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.press("Normal").unwrap();
    app.press("Multiply").unwrap();
    app.wait_for("Multiply").unwrap();
}
