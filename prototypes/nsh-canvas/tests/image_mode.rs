//! Image > Precision、Mode > Grayscale 與 Image Properties 的對應欄位。
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn precision_and_grayscale_show_in_image_properties() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Layers").unwrap();

    app.press("Image").unwrap();
    app.press("Precision").unwrap();
    app.press("16-bit integer").unwrap();
    app.press("Image").unwrap();
    app.press("Mode").unwrap();
    app.press("Grayscale").unwrap();

    app.press("Image").unwrap();
    app.press("Image Properties…").unwrap();
    app.wait_for("16-bit non-linear integer").unwrap();
    app.wait_for("Grayscale").unwrap();
    app.wait_for("Built-in grayscale").unwrap();
}
