//! Window > Navigation / Pointer / Sample Points(走真的選單)。一個測試檔一個行程。

use std::time::Duration;

use app_core::Intent;
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn wait(app: &mut Headless, what: &str, done: impl Fn() -> bool) {
    app.wait_until(what, Duration::from_secs(5), |_| done()).unwrap();
}

#[test]
fn the_navigation_pointer_and_sample_points_panels_open_from_the_window_menu() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let model = || nsh_canvas::session().model();

    for panel in ["Selection Editor", "Navigation", "Pointer", "Sample Points"] {
        app.press("Window").unwrap();
        app.press(panel).unwrap();
        // The menu closes after the press; the next "Window" press would hit its backdrop until it is gone.
        app.wait_for_gone("Hide Docks", std::time::Duration::from_secs(5)).unwrap();
    }
    app.wait_for("Fit").unwrap();

    // 取樣點:列出位置,換顯示模式,移除。
    nsh_canvas::session().dispatch(Intent::AddSamplePoint { x: 10, y: 20 });
    wait(&mut app, "sample point listed", || model().sample_points.len() == 1);
    app.wait_for("1   10, 20 px").unwrap();
    app.press("label:Sample point mode").unwrap();
    app.press("HSV >> nth=1").unwrap();
    wait(&mut app, "mode changed", || model().sample_points[0].mode == gimp_engine::ColorPickMode::Hsv);
    app.press("label:Remove sample point").unwrap();
    wait(&mut app, "sample point removed", || model().sample_points.is_empty());

    // Selection Editor:按鈕作用在選取範圍上。
    app.press("All").unwrap();
    wait(&mut app, "all selected", || model().selection_bounds.is_some());
    app.press("To Path").unwrap();
    wait(&mut app, "selection to path", || model().paths.len() == 1);

    // 導覽:按 100% 與 Fit 不會出錯,畫面仍在。
    app.press("100%").unwrap();
    app.press("Fit").unwrap();
}
