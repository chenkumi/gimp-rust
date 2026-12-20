//! 選單裡的數字欄(Select > Radius):在原生選單內輸入,模型要跟著更新。
//! 一個測試檔一個行程(App 的全域狀態)。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn a_number_field_in_a_menu_takes_typing() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("Select").unwrap();
    app.wait_for("Radius").unwrap();
    app.clear("role:spinbutton >> nth=2").unwrap();
    app.type_text("role:spinbutton >> nth=2", "12").unwrap();
    assert_eq!(nsh_canvas::session().model().select_radius, 12);
}
