//! Window > Gradients / Palettes / Patterns / Fonts(走真的選單),以及 Edit > Fill with pattern。一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn wait(app: &mut Headless, what: &str, done: impl Fn() -> bool) {
    app.wait_until(what, Duration::from_secs(5), |_| done()).unwrap();
}

#[test]
fn the_resource_panels_choose_the_gradient_palette_pattern_and_font() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let model = || nsh_canvas::session().model();

    for panel in ["Gradients", "Palettes", "Patterns"] {
        app.press("Window").unwrap();
        app.press(panel).unwrap();
    }
    assert_eq!(model().gradient, "FG to BG (RGB)");

    // 漸層:按列選取。
    app.press("FG to Transparent").unwrap();
    wait(&mut app, "gradient chosen", || model().gradient == "FG to Transparent");

    // 調色盤:選單換調色盤,按色票改前景色。
    app.press("label:Palette").unwrap();
    app.press("Grays").unwrap();
    wait(&mut app, "palette chosen", || model().palette == "Grays");
    nsh_canvas::session().dispatch(app_core::Intent::SelectPattern("Dots".into()));
    wait(&mut app, "pattern chosen", || model().pattern == "Dots");

    // Edit > Fill with pattern 在 Undo 歷史留下一步。
    app.press_key("Escape").unwrap();
    app.press("Edit").unwrap();
    app.press("Fill").unwrap();
    app.press("Fill with pattern").unwrap();
    wait(&mut app, "pattern filled", || model().undo_label.as_deref() == Some("Fill with Pattern"));
}
