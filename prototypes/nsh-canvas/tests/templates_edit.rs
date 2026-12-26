//! Templates 面板:複製與編輯使用者範本。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn a_template_can_be_duplicated_and_edited() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(900.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.press("File").unwrap();
    app.press("Create Template…").unwrap();
    app.wait_for("Create New Template").unwrap();
    app.press("Create").unwrap();

    app.press("Window").unwrap();
    app.press("Templates").unwrap();
    app.wait_for("Duplicate").unwrap();
    app.press("Duplicate").unwrap();
    let names = || app_core::templates::list().into_iter().map(|t| t.name).collect::<Vec<_>>();
    app.wait_until("a copy", Duration::from_secs(5), |_| names().len() == 2).unwrap();
    assert!(names()[1].ends_with("#1"), "{:?}", names());

    app.press("Edit >> nth=1").unwrap();
    app.wait_for("Save Template").unwrap();
    app.press("Save Template").unwrap();
    app.wait_until("saved in place", Duration::from_secs(5), |_| names().len() == 2).unwrap();
}
