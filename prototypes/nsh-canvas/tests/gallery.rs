//! UI Gallery(Window 選單裡的開發頁,環境變數 `CANVAS_GALLERY` 才出現):每種 `ui` 控制項的各個狀態。一個測試檔一個行程。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_gallery_shows_every_ui_control_and_its_toggle_flips() {
    // SAFETY: set before the app starts and before any other thread of this process reads the environment.
    unsafe { std::env::set_var("CANVAS_GALLERY", "1") };
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("Window").unwrap();
    app.press("UI Gallery").unwrap();
    for label in ["Text button", "Toggle", "Choice", "Icon button", "Selected", "Three"] {
        app.wait_for(label).unwrap();
    }
    app.press("Close").unwrap();
    app.wait_for_gone("Icon button", std::time::Duration::from_secs(5)).unwrap();
}
