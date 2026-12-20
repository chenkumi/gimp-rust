//! 探針:無視窗啟動 App,點 File 選單,確認項目出現(確認 headless 測試框架能接上這個 App,含 `gpu_view`)。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_file_menu_opens_without_a_window() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.wait_for("New…").unwrap();
}
