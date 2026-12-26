//! 漸層的 Instant mode 與 Modify active gradient。

use std::time::Duration;

use app_core::tool::builtin::gradient::GRADIENT;
use app_core::tool::{Button, RawPointer, ToolId};
use gimp_engine::Value;
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn drag(from: (f32, f32), to: (f32, f32), at: u64) {
    let s = nsh_canvas::session();
    s.pointer_down(&RawPointer::mouse(from.0, from.1, at), Button::Primary);
    s.pointer_moved(&RawPointer::mouse(to.0, to.1, at + 10_000));
    s.pointer_up(&RawPointer::mouse(to.0, to.1, at + 20_000), Button::Primary);
}

#[test]
fn instant_mode_commits_and_modify_active_writes_the_gradient_back() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-gradient-{}", std::process::id()));
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app_core::resources::set_user_gradient_dir(dir.clone());
    let s = nsh_canvas::session();
    let wait = |app: &mut Headless, what: &str, done: &dyn Fn() -> bool| app.wait_until(what, Duration::from_secs(5), |_| done()).unwrap();
    let undo = || nsh_canvas::session().model().undo_label.clone();

    s.set_tool(&ToolId::new(GRADIENT));
    let before = undo();
    drag((10.0, 10.0), (200.0, 10.0), 1_000_000);
    assert_eq!(undo(), before, "without instant mode the gradient waits for Enter");
    s.set_tool_option("instant", Value::Bool(true));
    s.tool_key(&app_core::tool::KeyEvent { key: app_core::tool::Key::Escape, mods: Default::default(), pressed: true });
    drag((10.0, 10.0), (200.0, 10.0), 2_000_000);
    wait(&mut app, "committed", &|| undo() != before);

    // 使用者自己的漸層:點線加一個色標,寫回同一個漸層與檔案。
    s.set_tool_option("instant", Value::Bool(false));
    s.set_tool_option("modify-active", Value::Bool(true));
    let name = app_core::resources::duplicate_gradient(app_core::resources::DEFAULT_GRADIENT).unwrap();
    s.dispatch(app_core::Intent::SelectGradient(name.clone()));
    let segments = || app_core::resources::gradient(&name).unwrap().segments.len();
    drag((10.0, 50.0), (200.0, 50.0), 3_000_000);
    drag((60.0, 50.0), (60.0, 50.0), 4_000_000);
    assert_eq!(segments(), 2);
    assert!(std::fs::read_to_string(dir.join(format!("{name}.ggr"))).unwrap().lines().count() >= 5);
    let _ = std::fs::remove_dir_all(dir);
}
