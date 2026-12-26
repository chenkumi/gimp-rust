//! 偏好設定分頁、命令列檔案參數以外的工作狀態保存:結束時寫入,下次的第一份文件讀回。
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn tool_panels_and_preferences_survive_a_restart() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-state-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("preferences");
    std::fs::write(&file, "new-width=64\nnew-height=48\nstate.tool=s:gimp:eraser\nlayout.chrome=101111000000000000000000000000\nundo-levels=7\n").unwrap();
    app_core::prefs::set_prefs_file(file.clone());

    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("64 × 48 pixels · 300 ppi · 12.0 KiB").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Eraser").unwrap();



    app.press("Edit").unwrap();
    app.press("Preferences…").unwrap();
    app.press("Image Grid").unwrap();
    app.wait_for("Spacing X").unwrap();
    app.press("Resources").unwrap();
    app.wait_for("Minimum undo levels").unwrap();
    app.press("Close").unwrap();

    app.press("File").unwrap();
    app.press("Quit").unwrap();
    app.wait_for("Eraser").ok();
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains("state.tool=s:gimp:eraser") && saved.contains("state.fg=c:") && saved.contains("layout.view="), "the tool, colours and view are saved:\n{saved}");
    assert!(saved.contains("layout.chrome=101111"), "the panel switches are saved:\n{saved}");
    let _ = std::fs::remove_dir_all(dir);
}
