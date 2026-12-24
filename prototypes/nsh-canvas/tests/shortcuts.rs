//! Edit > Keyboard Shortcuts rebinds a key; Edit > Preferences opens. Settings stay in memory (no file).

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn a_rebound_key_drives_the_action() {
    let mut config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    // 無視窗引擎只在模擬 Linux 時把原始按鍵(on_key_down)送給 view。
    config.environment.os = nsh_core::platform::Os::Linux;
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    // 對話框的輸入欄位取得焦點後隨對話框消失:快捷鍵要恢復作用。
    app.press("Filters").unwrap();
    app.press("Generic").unwrap();
    app.press("GEGL Graph…").unwrap();
    app.type_text("label:Name", "invert-gamma").unwrap();
    app.press("role:button[Cancel]").unwrap();
    let before = nsh_canvas::session().model().foreground;
    app.press_key("Tab").unwrap();
    app.press_key("x").unwrap();
    assert_ne!(nsh_canvas::session().model().foreground, before, "shortcuts work after the dialog closed");
    app.press("Edit").unwrap();
    app.press("Keyboard Shortcuts…").unwrap();
    app.wait_for("Reset all").unwrap();
    // "D" is the only key of Default colors: give it to Swap colors' button instead.
    app.press("X").unwrap();
    app.wait_for("Press a key…").unwrap();
    app.press_key("ctrl+j").unwrap();
    app.wait_for("Ctrl+J").unwrap();
    app.press("Close").unwrap();
    // 對話框關掉後沒有焦點,按一次 Tab 讓按鍵有去處。
    app.press_key("Tab").unwrap();
    let before = nsh_canvas::session().model().foreground;
    app.press_key("ctrl+j").unwrap();
    assert_ne!(nsh_canvas::session().model().foreground, before, "the new key swaps the colours");
    app.press("Edit").unwrap();
    app.press("Preferences…").unwrap();
    app.wait_for("Check size").unwrap();
}
