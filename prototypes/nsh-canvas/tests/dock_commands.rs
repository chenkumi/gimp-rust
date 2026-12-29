//! 資源面板新增的按鈕:漸層 New、色盤 Add background、錯誤主控台 Errors only。
use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_dock_buttons_work() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1600.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let model = || nsh_canvas::session().model();
    for panel in ["Gradients", "Error Console"] {
        app.press("Window").unwrap();
        app.press(panel).unwrap();
    }
    // 常用指令是底部的圖示按鈕,其餘在「更多」選單。
    app.wait_for("label:More actions").unwrap();
    app.press("label:New").unwrap();
    app.wait_until("a new gradient", Duration::from_secs(5), |_| model().gradient.starts_with("Untitled")).unwrap();
    app.press("label:More actions").unwrap();
    app.press("Copy location").unwrap();
    app.wait_for("Errors only").unwrap();
    app.press("Errors only").unwrap();
}
