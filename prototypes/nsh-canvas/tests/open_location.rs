//! File > Open Location:非網址的輸入當本機路徑開啟(不連網)。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn open_location_opens_a_file_url() {
    let path = std::env::temp_dir().join("gimp-rust-open-location.png");
    std::fs::write(&path, include_bytes!("data/1x1.png")).unwrap();

    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1600.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("Open Location…").unwrap();
    app.type_text("label:Name", &format!("file:///{}", path.display().to_string().trim_start_matches('/'))).unwrap();
    app.press("role:button[Open]").unwrap();
    app.wait_for("gimp-rust-open-location").unwrap();
    // 開檔提示不能蓋住之後的引擎錯誤訊息。
    app.press("Filters").unwrap();
    app.press("Generic").unwrap();
    app.press("GEGL Graph…").unwrap();
    app.type_text("label:Name", "nonsense").unwrap();
    app.press("role:button[Apply]").unwrap();
    app.wait_for("text:GEGL graph: unknown operation gegl:nonsense").unwrap();
}
