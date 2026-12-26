//! 從檔案總管拖檔案進視窗,以及把色票拖到畫布上。一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, geometry::Point, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn dropped_files_open_or_become_layers_and_a_dragged_swatch_fills() {
    let mut config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    // 檔案拖放只有桌面平台有。
    config.environment.os = nsh_core::platform::Os::Linux;
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    // 檔名含空白:網址裡是 %20。
    let dir = std::env::temp_dir().join("gimp-rust drop test");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("one.png");
    std::fs::write(&file, include_bytes!("data/1x1.png")).unwrap();
    let uri = format!("file:///{}", file.to_string_lossy().replace('\\', "/").trim_start_matches('/').replace(' ', "%20"));
    let model = || nsh_canvas::session().model();
    // 沒有文件(畫布還不在):拖到視窗任何地方都開成新影像。
    app.drop_files("Export", vec![uri.clone()]).unwrap();
    app.wait_until("opened", Duration::from_secs(10), |_| !nsh_canvas::workspace().is_empty() && model().layers.len() == 1).unwrap();
    // 有文件,拖到畫布:加成圖層。
    app.drop_files("Canvas", vec![uri]).unwrap();
    app.wait_until("added as a layer", Duration::from_secs(10), |_| model().layers.len() == 2).unwrap();
    assert_eq!(nsh_canvas::workspace().len(), 1);
    // 色票在右側面板:往左拖到畫布上。
    app.drag("#ed1c24", Point::new(px(-600.0), px(0.0)), Default::default()).unwrap();
    app.wait_until("filled", Duration::from_secs(5), |_| nsh_canvas::session().color_at((0, 0)).is_some_and(|c| c.r > 0.9 && c.g < 0.2)).unwrap();
}
