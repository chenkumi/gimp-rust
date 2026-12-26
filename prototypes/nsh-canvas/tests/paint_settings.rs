//! 繪畫選項:Expand layers、Enable dynamics、筆刷連結與重設為筆刷原生值。
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use app_core::OptionValue;

fn size() -> f32 {
    nsh_canvas::session().model().brush_size
}

#[test]
fn links_and_reset_follow_the_brush() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(2400.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Layers").unwrap();
    app.press("Settings").unwrap();
    app.wait_for("Enable dynamics").unwrap();
    app.press("Expand layers").unwrap();
    app.wait_for("Expand amount").unwrap();

    let session = nsh_canvas::session();
    session.pick_brush("round");
    let native = size();
    assert_ne!(native, 77.0);
    session.set_tool_option("size", gimp_engine::Value::Float(77.0));
    app.press("Reset to brush values").unwrap();
    assert_eq!(size(), native);
    // 不連結時換筆刷保留目前的大小。
    app.press("Link size to brush").unwrap();
    session.set_tool_option("size", gimp_engine::Value::Float(77.0));
    session.pick_brush("round");
    assert_eq!(size(), 77.0);
    let model = session.model();
    assert!(model.tool_options.iter().any(|o| o.name == "link-size" && o.value == OptionValue::Bool(false)), "{:?}", model.message);
}
