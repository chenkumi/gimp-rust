//! File > Save As…:存檔對話框的結果要在選單關閉之後還能送回,並真的寫出 XCF。
//! 一個測試檔一個行程(App 的全域狀態)。

use std::time::{Duration, Instant};

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

const PNG: &[u8] = include_bytes!("data/1x1.png");

#[test]
fn save_as_writes_the_xcf_the_dialog_chose() {
    let dir = std::env::temp_dir().join("nsh-canvas-save-test");
    std::fs::create_dir_all(&dir).unwrap();
    let (png, xcf) = (dir.join("source.png"), dir.join("saved.xcf"));
    std::fs::write(&png, PNG).unwrap();
    let _ = std::fs::remove_file(&xcf);

    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.on_open_dialog(vec![png]).unwrap();
    app.on_save_dialog(Some(xcf.clone())).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("Open…").unwrap();
    app.wait_for("source").unwrap();

    app.press("File").unwrap();
    app.press("Save As…").unwrap();
    // 存檔在背景工作裡寫。
    let deadline = Instant::now() + Duration::from_secs(5);
    while !xcf.exists() && Instant::now() < deadline {
        app.wait(Duration::from_millis(50)).unwrap();
    }
    assert!(xcf.exists(), "the file the dialog chose was written");
    let bytes = std::fs::read(&xcf).unwrap();
    assert!(bytes.starts_with(b"gimp xcf v"), "it is an XCF file");
}
