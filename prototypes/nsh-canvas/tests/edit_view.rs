//! Edit › Clear / Fill、Layer › Transparency ▸、View › Show selection、File › Close all(都走真的選單)。
//! 一個測試檔一個行程(App 的全域狀態)。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn selected() -> bool {
    nsh_canvas::session().model().selection_bounds.is_some()
}

fn wait(app: &mut Headless, what: &str, done: impl Fn() -> bool) {
    app.wait_until(what, Duration::from_secs(5), |_| done()).unwrap();
}

fn alpha_to_selection(app: &mut Headless) {
    app.press("Layer").unwrap();
    app.press("Transparency").unwrap();
    app.press("role:menuitem[Alpha to selection] >> nth=0").unwrap();
    app.wait_for_gone("Add alpha channel", Duration::from_secs(5)).unwrap(); // 選單關掉了才能再開
}

#[test]
fn clear_and_fill_change_the_alpha_and_close_all_closes_every_tab() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();

    // 白色的背景圖層不透明:Alpha to selection 選到整張。
    alpha_to_selection(&mut app);
    wait(&mut app, "the alpha selection", selected);
    app.press("Select").unwrap();
    app.press("None").unwrap();
    wait(&mut app, "no selection", || !selected());

    // 白色的 Background 沒有 Alpha 色版:Clear 填背景色,Alpha to selection 還是整張。先加上 Alpha 色版,
    // Clear 才會變透明。
    app.press("Layer").unwrap();
    app.press("Transparency").unwrap();
    app.press("Add alpha channel").unwrap();
    wait(&mut app, "the alpha channel", || nsh_canvas::session().model().layers.iter().all(|l| l.has_alpha));
    app.wait_for_gone("Add alpha channel", Duration::from_secs(5)).unwrap();
    // Edit › Clear:整層變透明,Alpha to selection 什麼都選不到。
    app.press("Edit").unwrap();
    app.press("Clear").unwrap();
    alpha_to_selection(&mut app);
    app.idle(Duration::from_millis(300)).unwrap();
    assert!(!selected(), "a cleared layer has no alpha to select");
    app.press("Edit").unwrap();
    app.press("Fill").unwrap();
    app.press("Fill with foreground color").unwrap();
    alpha_to_selection(&mut app);
    // 填色之後再選,選到整張。
    wait(&mut app, "the filled layer to select", selected);

    // View › Show selection:關掉只影響顯示,選取還在。
    assert!(nsh_canvas::session().model().show_selection);
    app.press("View").unwrap();
    app.press("Show").unwrap();
    app.press("Show selection").unwrap();
    wait(&mut app, "the ants to hide", || !nsh_canvas::session().model().show_selection);
    assert!(selected());

    // File › Close all:改過的影像先問,確認後所有分頁都關掉。
    app.press("File").unwrap();
    app.press("Close all").unwrap();
    app.wait_for("Close and discard unsaved changes?").unwrap();
    app.press("Discard and close").unwrap();
    wait(&mut app, "the tabs to close", || nsh_canvas::workspace().tabs().is_empty());
}
