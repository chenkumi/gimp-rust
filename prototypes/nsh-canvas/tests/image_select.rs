//! Image › Duplicate / Merge visible layers、Select › Border / Sharpen / Remove holes(都走真的選單)。
//! 一個測試檔一個行程(App 的全域狀態)。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn wait(app: &mut Headless, what: &str, done: impl Fn() -> bool) {
    app.wait_until(what, Duration::from_secs(5), |_| done()).unwrap();
}

#[test]
fn duplicate_merge_visible_and_the_selection_modifiers_work_from_the_menus() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();

    // Select › All 之後 Border:用預設(Smooth、5 px);全選的邊框是畫布邊緣一圈,選取還在。
    app.press("Select").unwrap();
    app.press("All").unwrap();
    wait(&mut app, "the selection", || nsh_canvas::session().model().selection_bounds.is_some());
    app.press("Select").unwrap();
    app.press("Border…").unwrap();
    app.press("Border selection").unwrap();
    wait(&mut app, "the border", || nsh_canvas::session().model().undo_label.as_deref() == Some("Border Selection"));
    app.press("Select").unwrap();
    app.press("Sharpen").unwrap();
    wait(&mut app, "sharpen", || nsh_canvas::session().model().undo_label.as_deref() == Some("Sharpen Selection"));
    app.press("Select").unwrap();
    app.press("Remove holes").unwrap();
    wait(&mut app, "remove holes", || nsh_canvas::session().model().undo_label.as_deref() == Some("Remove Holes"));

    // Layer › New layer 再 Image › Merge visible layers:兩層變一層。
    app.press("Layer").unwrap();
    app.press("New layer").unwrap();
    wait(&mut app, "two layers", || nsh_canvas::session().model().layers.len() == 2);
    app.press("Image").unwrap();
    app.press("Merge visible layers…").unwrap();
    app.press("Merge").unwrap();
    wait(&mut app, "one layer", || nsh_canvas::session().model().layers.len() == 1);

    // Image › Duplicate:多一個分頁,新的是目前分頁,有未存檔標記。
    let tabs = nsh_canvas::workspace().tabs().len();
    app.press("Image").unwrap();
    app.press("Duplicate").unwrap();
    wait(&mut app, "the copy's tab", || nsh_canvas::workspace().tabs().len() == tabs + 1);
    assert!(nsh_canvas::workspace().tabs().last().unwrap().dirty);
}
