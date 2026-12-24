//! The ruler of a new document is in the document's unit right away.

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// 新文件的尺規一開始就用文件的單位(像素)。
#[test]
fn ruler() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    assert_eq!(nsh_canvas::session().model().unit, gimp_engine::Unit::Pixel);
    app.wait_for("200").unwrap();
}
