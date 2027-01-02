//! 對話框裡的下拉(NSH 的 `select`):File > New… 的 Fill 依序選 Middle gray、White、Middle gray,觸發鈕的字要跟著變。
//! 一個測試檔一個行程(App 的全域狀態)。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn choosing_in_a_form_select_sets_the_draft() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    // 工具列的背景色塊同名,排在前面;要按的是對話框裡那一個。
    app.press("label:Fill with").unwrap();
    app.press("Middle gray (CIELAB)").unwrap();
    app.wait_for("Middle gray (CIELAB)").unwrap();
    app.press("label:Fill with").unwrap();
    app.press("White").unwrap();
    app.wait_for("White").unwrap();
    app.press("label:Fill with").unwrap();
    app.press("Middle gray (CIELAB)").unwrap();
    app.wait_for("Middle gray (CIELAB)").unwrap();
}
