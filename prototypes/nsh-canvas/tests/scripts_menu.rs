//! Filters > Decor、Image > Guides 的腳本選單與 Edit > Paste as New Brush。
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn script_menus_run_and_paste_as_brush_adds_a_brush() {
    nsh_canvas::disable_system_clipboard();
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Layers").unwrap();

    app.press("Filters").unwrap();
    app.press("Decor").unwrap();
    app.press("Add Border…").unwrap();
    app.press("Add").unwrap();
    app.wait_for("Layers").unwrap();
    assert_eq!(nsh_canvas::session().model().layers.len(), 2);

    // 新筆刷寫到暫存目錄,不寫進專案的 brushes/。
    let brushes = std::env::temp_dir().join(format!("gimp-rust-brushes-{}", std::process::id()));
    nsh_canvas::session().load_brush_dir(&brushes);
    app.press("Select").unwrap();
    app.press("All").unwrap();
    app.press("Edit").unwrap();
    app.press("Copy").unwrap();
    app.press("Edit").unwrap();
    app.press("Paste as").unwrap();
    app.press("Paste as New Brush…").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Layers").unwrap();
    app.wait_for("Layers").unwrap();
    let model = nsh_canvas::session().model();
    assert!(model.brush_names.iter().any(|n| n == "My Brush"), "{:?} {:?}", model.brush_names, model.message);
    std::fs::remove_dir_all(brushes).ok();
}
