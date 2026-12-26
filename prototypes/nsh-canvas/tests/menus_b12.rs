//! View 的自訂縮放、Help > About、關閉分頁的「Save and close」。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn about_and_save_and_close() {
    let path = std::env::temp_dir().join(format!("gimp-rust-b12-{}.xcf", std::process::id()));
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.on_save_dialog(Some(path.clone())).unwrap();
    app.first_render().unwrap();
    app.press("Help").unwrap();
    app.press("About").unwrap();
    app.wait_for("License: GPL-3.0-or-later").unwrap();
    app.press("Close").unwrap();

    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    nsh_canvas::session().dispatch(app_core::Intent::AddLayer);
    app.wait_until("dirty", Duration::from_secs(5), |_| {
        nsh_canvas::session().pump();
        nsh_canvas::workspace().tabs().iter().any(|t| t.dirty)
    })
    .unwrap();
    app.press("File").unwrap();
    app.press("Close view").unwrap();
    app.press("Save and close").unwrap();
    app.wait_until("saved and closed", Duration::from_secs(10), |_| nsh_canvas::workspace().tabs().is_empty()).unwrap();
    assert!(path.exists());
    let _ = std::fs::remove_file(path);
}
