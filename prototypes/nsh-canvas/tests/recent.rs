//! File › Open Recent… 與 Edit › Keyboard Shortcuts…:清單顯示最近的檔案,點一下開啟。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn a_recent_file_opens_from_the_list() {
    let path = std::env::temp_dir().join(format!("gimp-rust-recent-{}.png", std::process::id()));
    std::fs::write(&path, include_bytes!("data/1x1.png")).unwrap();
    app_core::recent::add(&path);
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("Open Recent…").unwrap();
    // Unix 的絕對路徑以 `/` 開頭,整段當選取器會被解讀成正規表示式,所以用檔名比對。
    app.press(&format!("text:/gimp-rust-recent-{}\\.png$/", std::process::id())).unwrap();
    app.wait_for(&format!("Opened {}", std::path::absolute(&path).unwrap().display())).unwrap();
    app.press("Edit").unwrap();
    app.press("Keyboard Shortcuts…").unwrap();
    app.wait_for("Toggle Quick Mask").unwrap();
    std::fs::remove_file(path).ok();
}
