//! Select > To Path、Paths 面板、Edit > Fill Path / Stroke Path(走真的選單)。一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn wait(app: &mut Headless, what: &str, done: impl Fn() -> bool) {
    app.wait_until(what, Duration::from_secs(5), |_| done()).unwrap();
}

#[test]
fn a_selection_becomes_a_path_listed_in_the_panel_and_is_filled_and_stroked() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let gone = Duration::from_secs(5);
    let model = || nsh_canvas::session().model();

    // 全選 → To Path:面板出現一列。
    app.press("Select").unwrap();
    app.press("All").unwrap();
    app.wait_for_gone("All", gone).unwrap();
    app.press("Select").unwrap();
    app.press("To Path").unwrap();
    app.wait_for_gone("To Path", gone).unwrap();
    wait(&mut app, "path listed", || model().paths.len() == 1 && model().paths[0].name == "Selection" && model().paths[0].active);

    // 取消選取,用路徑列的選單做 Path to Selection。
    app.press("Select").unwrap();
    app.press("None").unwrap();
    app.wait_for_gone("None", gone).unwrap();
    wait(&mut app, "selection cleared", || model().selection_bounds.is_none());
    app.press("Path menu").unwrap();
    app.press("Path to Selection").unwrap();
    app.wait_for_gone("Path to Selection", gone).unwrap();
    wait(&mut app, "path to selection", || model().selection_bounds.is_some());

    // 改名:在名稱欄輸入後按 Enter。
    app.clear("text:Selection").unwrap();
    app.type_text("text:Path name", "Frame").unwrap();
    app.press_key("Enter").unwrap();
    wait(&mut app, "renamed", || model().paths[0].name == "Frame");

    // 眼睛。
    app.press("label:Path visibility").unwrap();
    wait(&mut app, "path hidden", || !model().paths[0].visible);

    // Edit 選單:Fill Path、Stroke Path 各是一個復原步驟。
    app.press("Edit").unwrap();
    app.press("Fill Path").unwrap();
    wait(&mut app, "filled", || model().undo_label.as_deref() == Some("Fill Path"));
    app.press("Edit").unwrap();
    app.press("Stroke Path…").unwrap();
    app.press("Stroke").unwrap();
    wait(&mut app, "stroked", || model().undo_label.as_deref() == Some("Stroke Path"));

    // 刪除。
    app.press("Path menu").unwrap();
    app.press("Delete Path").unwrap();
    app.wait_for_gone("Delete Path", gone).unwrap();
    wait(&mut app, "deleted", || model().paths.is_empty());
}
