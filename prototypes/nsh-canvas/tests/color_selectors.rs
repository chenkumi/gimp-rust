//! 顏色面板的色輪與水彩分頁切得過去。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_color_tab_offers_a_wheel_and_watercolors() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(900.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.press("Wheel").unwrap();
    app.press("Watercolor").unwrap();
    app.wait_for("Pressure").unwrap();
    app.press("Area").unwrap();
}
