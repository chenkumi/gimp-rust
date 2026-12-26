//! Edit > Preferences:新增的分頁都能切換並顯示各自的控制項。
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn every_new_page_shows_its_controls() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.press("Edit").unwrap();
    app.press("Preferences…").unwrap();
    for (tab, control) in [("Folders", "Read when the program starts."), ("Color Management", "Black point compensation"), ("Toolbox", "Use tool groups"), ("Snapping", "Snapping distance (px)"), ("Input", "Switch to Move tool"), ("Import & Export", "Export XMP data by default")] {
        app.press(tab).unwrap();
        app.wait_for(control).unwrap();
    }
}
