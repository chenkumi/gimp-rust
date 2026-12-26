//! GIMP 的預設快速鍵(`app/actions/*-actions.c`):選單動作與沒有選單項目的動作。一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn wait(app: &mut Headless, what: &str, done: impl Fn() -> bool) {
    app.wait_until(what, Duration::from_secs(5), |_| done()).unwrap();
}

#[test]
fn gimp_keys_drive_menu_and_tool_actions() {
    let mut config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    // 無視窗引擎只在模擬 Linux 時把原始按鍵(on_key_down)送給 view。
    config.environment.os = nsh_core::platform::Os::Linux;
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    let model = || nsh_canvas::session().model();
    // 沒有文件時,不需要文件的選單動作照樣有效。
    // Tab 讓按鍵有去處(焦點移到第一個控制項)。
    app.press_key("Tab").unwrap();
    app.press_key("ctrl+n").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();

    app.press_key("ctrl+a").unwrap();
    wait(&mut app, "select all", || model().selection_bounds.is_some());
    app.press_key("ctrl+shift+a").unwrap();
    wait(&mut app, "select none", || model().selection_bounds.is_none());

    app.press_key("ctrl+shift+n").unwrap();
    wait(&mut app, "new layer", || model().layers.len() == 2);
    let top = model().layers[0].id;
    app.press_key("End").unwrap();
    wait(&mut app, "bottom layer", || model().layers.iter().any(|l| l.active && l.id != top));
    app.press_key("Home").unwrap();
    wait(&mut app, "top layer", || model().layers[0].active);
    app.press_key("PageDown").unwrap();
    wait(&mut app, "next layer", || model().layers[1].active);
    app.press_key("ctrl+d").unwrap();
    wait(&mut app, "duplicated image", || nsh_canvas::workspace().len() == 2);

    app.press_key("p").unwrap();
    wait(&mut app, "paintbrush", || model().tool_id.is_some_and(|t| t.0 == "gimp:paintbrush"));
    let size = model().brush_size;
    app.press_key("]").unwrap();
    wait(&mut app, "bigger brush", || model().brush_size == size + 1.0);
    app.press_key("shift+[").unwrap();
    wait(&mut app, "smaller brush", || model().brush_size == size - 9.0);
    app.press_key("\\").unwrap();
    wait(&mut app, "default size", || model().brush_size == size);
    app.press_key("shift+,").unwrap();
    wait(&mut app, "less opaque", || (model().foreground_alpha - 0.99).abs() < 1e-4);
    app.press_key("e").unwrap();
    app.press_key("shift+x").unwrap();
    wait(&mut app, "previous tool", || model().tool_id.is_some_and(|t| t.0 == "gimp:paintbrush"));
    let active = || model().layers.iter().position(|l| l.active);
    app.press_key("ctrl+shift+n").unwrap();
    wait(&mut app, "another layer", || model().layers.len() >= 2);
    let before = active();
    app.press_key("ctrl+Tab").unwrap();
    wait(&mut app, "layer switch", || active() != before);
    app.press_key("ctrl+shift+o").unwrap();
    app.wait_for("Fill with background").unwrap();
}
