//! File > Open:檔案對話框的結果要在選單關閉之後還能送回來(背景工作不能跟著選單一起結束)。
//! 一個測試檔一個行程:App 的 `WORKSPACE`、`DISPLAY` 是行程內的全域狀態。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// 1×1 的 PNG。
const PNG: &[u8] = include_bytes!("data/1x1.png");

#[test]
fn opening_a_file_from_the_menu_adds_a_tab() {
    let path = std::env::temp_dir().join("nsh-canvas-open-test.png");
    std::fs::write(&path, PNG).unwrap();

    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.on_open_dialog(vec![path.clone()]).unwrap();
    app.first_render().unwrap();
    assert_eq!(nsh_canvas::workspace().len(), 0, "the app starts without a document");

    app.press("File").unwrap();
    app.press("Open…").unwrap();
    app.wait_for("nsh-canvas-open-test").unwrap();
    assert_eq!(nsh_canvas::workspace().len(), 1, "the dialog's answer opened a tab");
}
