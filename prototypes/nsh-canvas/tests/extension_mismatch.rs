//! File > Export As 選了 .xcf 時提示副檔名不符,不寫檔。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn exporting_to_an_xcf_name_is_refused() {
    let path = std::env::temp_dir().join("nsh-canvas-mismatch-test.xcf");
    let _ = std::fs::remove_file(&path);

    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.on_save_dialog(Some(path.clone())).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.press("File").unwrap();
    app.press("Export As…").unwrap();
    app.wait_for("The given filename cannot be used for exporting").unwrap();
    assert!(!path.exists());
}
