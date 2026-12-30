//! 降到 8 位元時的抖色表單:兩個下拉選單,確定後轉換。
use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn lowering_the_precision_asks_how_to_dither() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1000.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let precision = || nsh_canvas::session().model().precision;
    app.press("Image").unwrap();
    app.press("Precision").unwrap();
    app.press("16-bit integer").unwrap();
    app.wait_until("16 bits", Duration::from_secs(10), move |_| precision() == Some(gimp_engine::Precision::U16)).unwrap();
    app.press("Image").unwrap();
    app.press("Precision").unwrap();
    app.press("8-bit integer").unwrap();
    app.wait_for("Layer dithering").unwrap();
    app.wait_for("Text layer dithering").unwrap();
    app.press("OK").unwrap();
    app.wait_until("8 bits", Duration::from_secs(10), move |_| precision() == Some(gimp_engine::Precision::U8)).unwrap();
}
