//! 通用濾鏡表單的顏色參數:Filters › Render › Checkerboard… 開得出對話框,兩個顏色是四選一。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_checkerboard_dialog_offers_its_two_colors() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.press("Filters").unwrap();
    app.press("Render").unwrap();
    app.press("Checkerboard…").unwrap();
    app.wait_for("Color 1").unwrap();
    app.wait_for("Color 2").unwrap();
}
