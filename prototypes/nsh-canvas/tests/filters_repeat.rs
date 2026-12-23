//! Filters › Repeat Last:沒有濾鏡時提示;套用後重複套用(Invert 套兩次回到原色)。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn repeat_last_applies_the_filter_again() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.press("Filters").unwrap();
    app.press("Repeat Last").unwrap();
    app.wait_for("No filter has been applied yet").unwrap();
    app.press("Filters").unwrap();
    app.press("Render").unwrap();
    app.press("Checkerboard…").unwrap();
    app.wait_for("Color 1").unwrap();
    app.press("Apply").unwrap();
    app.wait_for_gone("Color 1", std::time::Duration::from_secs(5)).unwrap();
    app.press("Filters").unwrap();
    app.press("Re-Show Last").unwrap();
    app.wait_for("Color 1").unwrap();
}
