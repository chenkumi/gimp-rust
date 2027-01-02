//! macOS 原生「編輯」選單佔用的 Cmd 鍵(Undo / Redo 等)要仍然作用在文件上。一個測試檔一個行程。
#![cfg(target_os = "macos")]

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn command_z_undoes_and_shift_command_z_redoes() {
    let mut config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    config.environment.os = nsh_core::platform::Os::MacOs;
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let layers = || nsh_canvas::session().model().layers.len();
    nsh_canvas::session().dispatch(app_core::Intent::AddLayer);
    app.wait_until("a second layer", Duration::from_secs(5), |_| layers() == 2).unwrap();
    // 對話框關掉後沒有焦點,按一次 Tab 讓按鍵有去處。
    app.press_key("Tab").unwrap();
    // 對話框開著時,Cmd 鍵不能改到背後的文件。
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press_key("cmd+z").unwrap();
    assert_eq!(layers(), 2, "Cmd+Z acted behind a dialog");
    app.press("Close").unwrap();
    app.press_key("Tab").unwrap();
    app.press_key("cmd+z").unwrap();
    app.wait_until("Cmd+Z undoes", Duration::from_secs(5), |_| layers() == 1).unwrap();
    app.press_key("shift+cmd+z").unwrap();
    app.wait_until("Shift+Cmd+Z redoes", Duration::from_secs(5), |_| layers() == 2).unwrap();
}
