//! 儀表板的記錄:選檔後立刻寫標題與第一列,按停止後不再寫。
use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_dashboard_records_its_numbers_to_a_file() {
    let path = std::env::temp_dir().join(format!("gimp-rust-dashboard-{}.csv", std::process::id()));
    std::fs::remove_file(&path).ok();
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1600.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.on_save_dialog(Some(path.clone())).unwrap();
    app.first_render().unwrap();
    app.press("Window").unwrap();
    app.press("Dashboard").unwrap();
    app.wait_for("Record…").unwrap();
    app.press("Record…").unwrap();
    app.wait_for("Stop recording").unwrap();
    let written = path.clone();
    app.wait_until("the first row", Duration::from_secs(5), move |_| std::fs::read_to_string(&written).is_ok_and(|t| t.lines().count() >= 2)).unwrap();
    app.press("Stop recording").unwrap();
    app.wait_for("Record…").unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines = text.lines();
    let columns = lines.next().unwrap().split(',').count();
    assert_eq!(columns, 9);
    assert!(lines.all(|row| row.split(',').count() == columns), "every row has every column: {text}");
    std::fs::remove_file(path).ok();
}
