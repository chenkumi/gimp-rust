//! Filters > Generic > Convolution Matrix: the 5 × 5 grid and the scrolling dialog with its buttons still on screen.

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn convolution_matrix_dialog_opens_and_applies() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1600.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.press("Filters").unwrap();
    app.press("Generic").unwrap();
    app.press("Convolution Matrix…").unwrap();
    app.wait_for("Divisor").unwrap();
    app.press("Apply").unwrap();
}
