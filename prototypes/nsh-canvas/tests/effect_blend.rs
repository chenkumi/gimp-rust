//! A non-destructive filter's row in the layers panel offers its mode and opacity.

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn filter_row_has_mode_and_opacity() {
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
    // 模式與不透明度在點了濾鏡列之後才展開。
    // 背景工作的進度也顯示濾鏡名稱,所以要等可按的圖層列出現。
    app.wait_for("role:button[Convolution Matrix]").unwrap();
    app.press("role:button[Convolution Matrix]").unwrap();
    app.wait_for("Merge filters").unwrap();
    app.wait_for("Replace").unwrap();
}
