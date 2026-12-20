//! 文件分頁(NSH 的 `tabs`/`tab`):按分頁切換、按分頁上的關閉鈕關掉。
//! 一個測試檔一個行程(App 的全域狀態)。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn new_image(app: &mut Headless) {
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
}

#[test]
fn pressing_a_tab_switches_to_it() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    new_image(&mut app);
    app.wait_for("role:tab").unwrap();
    new_image(&mut app);
    app.wait_for("role:tab >> nth=1").unwrap();
    assert_eq!(nsh_canvas::workspace().active_index(), 1, "the new image is current");
    app.press("role:tab >> nth=0").unwrap();
    assert_eq!(nsh_canvas::workspace().active_index(), 0, "pressing the first tab made it current");
}
