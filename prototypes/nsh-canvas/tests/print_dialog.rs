//! File > Print… 先開版面對話框;Cancel 關閉(不開系統對話框)。一個測試檔一個行程。

#![cfg(all(windows, target_pointer_width = "64"))]

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn print_shows_the_layout_first() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.press("File").unwrap();
    app.press("Print…").unwrap();
    app.wait_for("Draw crop marks").unwrap();
    app.press("Draw crop marks").unwrap();
    app.press("Cancel").unwrap();
    app.wait_for_gone("Draw crop marks", Duration::from_secs(5)).unwrap();
}
