//! View > Display intents… 的色域警告色:輸入時就套用(不必關掉對話框)。
//! 畫布何時重畫由 GPU view 的 `redraw` 屬性決定,但無視窗測試不掛載 GPU view,看不到它,那部分只能目視驗證。
//! 一個測試檔一個行程(App 的全域狀態)。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

const PNG: &[u8] = include_bytes!("data/1x1.png");

#[test]
fn the_out_of_gamut_colour_applies_while_typing() {
    let png = std::env::temp_dir().join("nsh-canvas-alarm-test.png");
    std::fs::write(&png, PNG).unwrap();
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.on_open_dialog(vec![png]).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("Open…").unwrap();
    app.wait_for("nsh-canvas-alarm-test").unwrap();
    assert_eq!(nsh_canvas::display_alarm(), [255, 0, 255], "magenta by default, as GIMP's out-of-gamut-color");

    app.press("View").unwrap();
    app.press("Color Management").unwrap();
    app.press("Display intents…").unwrap();
    app.wait_for("Out of gamut color (R, G, B)").unwrap();
    // 數字欄的順序:對話框是 modal 層,只算它自己的欄位,依序是 R、G、B(第 1、2、3 個,從 0 起算為 0、1、2)。
    app.clear("role:spinbutton >> nth=1").unwrap();
    app.type_text("role:spinbutton >> nth=1", "128").unwrap();
    assert_eq!(nsh_canvas::display_alarm(), [255, 128, 255], "the colour was taken while typing, with the dialog still open");
}
