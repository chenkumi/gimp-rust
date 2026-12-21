//! Window > Images:開啟的文件列表,按一列切換,按關閉鈕關掉那份文件。一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn new_document(app: &mut Headless) {
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for_gone("Advanced Options", Duration::from_secs(5)).unwrap();
}

#[test]
fn the_images_panel_switches_and_closes_documents() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    new_document(&mut app);
    new_document(&mut app);
    let ws = nsh_canvas::workspace();
    assert_eq!((ws.len(), ws.active_index()), (2, 1));

    app.press("Window").unwrap();
    app.press("Images").unwrap();
    app.wait_for("label:Close image").unwrap();
    // 第一列是第一份文件。
    app.press("label:Image >> nth=0").unwrap();
    app.wait_until("first document active", Duration::from_secs(5), |_| nsh_canvas::workspace().active_index() == 0).unwrap();
    app.press("label:Close image >> nth=0").unwrap();
    app.wait_until("one document left", Duration::from_secs(5), |_| nsh_canvas::workspace().len() == 1).unwrap();
}
