//! Select > Save to Channel、Channels 面板、Edit > Stroke Selection(走真的選單)。一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn wait(app: &mut Headless, what: &str, done: impl Fn() -> bool) {
    app.wait_until(what, Duration::from_secs(5), |_| done()).unwrap();
}

#[test]
fn a_selection_is_saved_to_a_channel_listed_in_the_panel_and_stroked() {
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

    app.press("Select").unwrap();
    app.press("All").unwrap();
    app.wait_for_gone("All", gone).unwrap();
    app.press("Select").unwrap();
    app.press("Save to Channel").unwrap();
    app.wait_for_gone("Save to Channel", gone).unwrap();
    app.wait_for("Selection Mask copy").unwrap();
    assert_eq!(model().channels.len(), 1);

    // 描邊:整張選取的邊界,走 Edit 選單的欄位與按鈕。
    app.press("Edit").unwrap();
    app.press("Stroke Selection").unwrap();
    app.press("Stroke").unwrap();
    wait(&mut app, "stroke applied", || model().undo_label.is_some_and(|l| l.contains("Stroke Selection")));
    app.wait_for_gone("Stroke", gone).unwrap();

    // 取消選取,再按面板上的通道 = Channel to Selection。
    app.press("Select").unwrap();
    app.press("None").unwrap();
    app.wait_for_gone("None", gone).unwrap();
    wait(&mut app, "selection cleared", || model().selection_bounds.is_none());
    app.press("Selection Mask copy").unwrap();
    wait(&mut app, "channel to selection", || model().selection_bounds.is_some());
}
