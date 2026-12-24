//! 對話框(NSH 的 `dialog`):File > New… 開得出來,按 Create 新增分頁。
//! 一個測試檔一個行程(App 的全域狀態)。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_new_dialog_opens_and_creates_an_image() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    // 寬高欄位有自己的名稱(旁邊的文字標籤不會替欄位命名)。
    app.wait_for("label:Width").unwrap();
    app.wait_for("label:Height").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Untitled").unwrap();
}
