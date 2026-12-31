//! 選項按鈕(NSH 的 `radio` / `toggle`):View > Display intents… 的渲染意圖是單選、黑點補償是核取方塊。
//! 一個測試檔一個行程(App 的全域狀態)。

use nsh_core::{Checked, Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

const PNG: &[u8] = include_bytes!("data/1x1.png");

#[test]
fn intents_are_one_choice_and_black_point_compensation_is_a_check_box() {
    let png = std::env::temp_dir().join("nsh-canvas-chips-test.png");
    std::fs::write(&png, PNG).unwrap();
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.on_open_dialog(vec![png]).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("Open…").unwrap();
    app.wait_for("nsh-canvas-chips-test").unwrap();
    app.press("View").unwrap();
    app.press("Color Management").unwrap();
    app.press("Display intents…").unwrap();
    app.wait_for("Out of gamut color (R, G, B)").unwrap();

    // 對話框有兩排意圖(顯示、軟校樣),所以同名的選項有兩個;取第一排(顯示用)。
    app.press("role:radio[Saturation] >> nth=0").unwrap();
    assert_eq!(app.screen().accessibility_state("role:radio[Saturation] >> nth=0").unwrap().checked, Some(Checked::True), "the pressed intent is checked");
    assert_ne!(app.screen().accessibility_state("role:radio[Perceptual] >> nth=0").unwrap().checked, Some(Checked::True), "and the others are not");

    let bpc = |app: &Headless| app.screen().accessibility_state("role:checkbox[Black point compensation] >> nth=0").unwrap().checked;
    let before = bpc(&app);
    app.press("role:checkbox[Black point compensation] >> nth=0").unwrap();
    assert_ne!(bpc(&app), before, "pressing the check box flipped it");
}
