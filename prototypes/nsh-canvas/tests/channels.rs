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
    wait(&mut app, "channel listed", || model().channels.len() == 1);

    // 描邊:整張選取的邊界,走 Edit 選單的欄位與按鈕。
    app.press("Edit").unwrap();
    app.press("Stroke Selection…").unwrap();
    app.press("Stroke").unwrap();
    wait(&mut app, "stroke applied", || model().undo_label.is_some_and(|l| l.contains("Stroke Selection")));
    app.wait_for_gone("Stroke", gone).unwrap();

    // 取消選取,再用通道列的選單做 Channel to Selection。
    app.press("Select").unwrap();
    app.press("None").unwrap();
    app.wait_for_gone("None", gone).unwrap();
    wait(&mut app, "selection cleared", || model().selection_bounds.is_none());
    app.press("Channel menu").unwrap();
    app.press("Channel to Selection").unwrap();
    app.wait_for_gone("Channel to Selection", gone).unwrap();
    wait(&mut app, "channel to selection", || model().selection_bounds.is_some());

    // 改名:在名稱欄輸入後按 Enter。
    app.clear("text:Selection Mask copy").unwrap();
    app.type_text("text:Channel name", "Sky").unwrap();
    app.press_key("Enter").unwrap();
    wait(&mut app, "renamed", || model().channels[0].name == "Sky");

    // 複製。
    app.press("Channel menu").unwrap();
    app.press("Duplicate Channel").unwrap();
    app.wait_for_gone("Duplicate Channel", gone).unwrap();
    wait(&mut app, "duplicated", || model().channels.len() == 2 && model().channels[1].name == "Sky copy");

    // 眼睛:第一個通道變成可見。
    app.press("label:Channel visibility >> nth=0").unwrap();
    wait(&mut app, "channel shown", || model().channels[0].visible);

    // Quick Mask:選取範圍進通道、通道成為編輯目標;再按一次還原。
    app.press("Select").unwrap();
    app.press("Toggle Quick Mask").unwrap();
    app.wait_for_gone("Toggle Quick Mask", gone).unwrap();
    wait(&mut app, "quick mask on", || model().quick_mask && model().selection_bounds.is_none() && model().channels.iter().any(|c| c.name == "Quick Mask" && c.active));
    app.press("Select").unwrap();
    app.press("Toggle Quick Mask").unwrap();
    app.wait_for_gone("Toggle Quick Mask", gone).unwrap();
    wait(&mut app, "quick mask off", || !model().quick_mask && model().selection_bounds.is_some() && model().channels.len() == 2);

    // Histogram 與 Undo History 從 Window 選單打開;按歷史的第一列跳回最初狀態。
    app.press("Window").unwrap();
    app.press("Histogram").unwrap();
    app.wait_for("Logarithmic").unwrap();
    app.press("Window").unwrap();
    app.press("Undo History").unwrap();
    app.wait_for("Original").unwrap();
    wait(&mut app, "history listed", || model().history.len() >= 4);
    app.press("Original").unwrap();
    wait(&mut app, "back to the first state", || model().history_current == 0 && model().channels.is_empty());
}
