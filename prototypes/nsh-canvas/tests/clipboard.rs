//! Edit > Copy / Paste:走真的選單。一個測試檔一個行程(剪貼簿是行程共用的)。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn edit_menu_copies_and_pastes() {
    nsh_canvas::disable_system_clipboard();
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let layers = || nsh_canvas::session().model().layers.len();
    assert_eq!(layers(), 1);

    app.press("Edit").unwrap();
    app.press("Copy").unwrap();
    app.press("Edit").unwrap();
    app.press("Paste as").unwrap();
    app.press("Paste as New Layer").unwrap();
    app.wait_until("pasted layer", Duration::from_secs(5), |_| layers() == 2).unwrap();

    app.press("Edit").unwrap();
    app.press("Paste as").unwrap();
    app.press("Paste as New Image").unwrap();
    app.wait_until("new tab", Duration::from_secs(5), |_| nsh_canvas::workspace().active_index() == 1).unwrap();
}
