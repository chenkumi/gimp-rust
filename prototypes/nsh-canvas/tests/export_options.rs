//! File > Export As 存成 GIF 且有兩個以上圖層時先問匯出選項,勾「As animation」寫出一層一格。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn exporting_layers_as_an_animated_gif() {
    let path = std::env::temp_dir().join("nsh-canvas-export-test.gif");
    let _ = std::fs::remove_file(&path);

    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.on_save_dialog(Some(path.clone())).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.press("Layer").unwrap();
    app.press("New layer").unwrap();
    app.press("File").unwrap();
    app.press("Export As…").unwrap();
    app.wait_for("Export options").unwrap();
    app.press("As animation").unwrap();
    app.press("Export >> nth=0").unwrap(); // 對話框的按鈕(另一個是選單列的)

    let file = std::fs::read(&path).expect("the GIF was written");
    // 每一格前面有一個圖形控制區塊(21 F9 04)。
    assert_eq!(file.windows(3).filter(|w| *w == [0x21, 0xF9, 0x04]).count(), 2, "one frame per layer");
}
