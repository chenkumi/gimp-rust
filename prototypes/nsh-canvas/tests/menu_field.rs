//! 選單裡需要參數的項目(Select > Feather…):開對話框、輸入半徑、按鈕執行並關閉。
//! 一個測試檔一個行程(App 的全域狀態)。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn a_menu_dialog_takes_typing_and_runs() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.press("Select").unwrap();
    app.press("All").unwrap();
    app.press("Select").unwrap();
    app.press("Feather…").unwrap();
    app.clear("role:spinbutton[Radius]").unwrap();
    app.type_text("role:spinbutton[Radius]", "12").unwrap();
    assert_eq!(nsh_canvas::session().model().select_radius, 12);
    app.press("role:button[Feather]").unwrap();
    assert!(!app.shows("role:button[Feather]"), "the dialog should close");
}
