//! Colors > Curves…:拖曳曲線圖的端點,Apply 後圖層像素照曲線改變。一個測試檔一個行程。

use gimp_engine::Engine;
use nsh_core::geometry::Point;
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, TouchAction, TouchPointer};

#[test]
fn an_end_point_dragged_in_the_graph_changes_the_pixels_on_apply() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let flat = || {
        let s = nsh_canvas::session();
        s.engine().flatten(s.engine().documents()[0]).unwrap().data
    };
    let before = flat();
    app.press("Colors").unwrap();
    app.press("Curves…").unwrap();
    app.wait_for("Reset Channel").unwrap();
    // Grab the top-right end point and pull it halfway down: white becomes mid-grey.
    let at = |x: f32, y: f32| Point::new(px(x), px(y));
    let down = TouchAction::Down { target: "id:curve-graph".into(), position: Some(at(255.0, 0.0)) };
    app.touch(&[TouchPointer::new(1, vec![down, TouchAction::Move { position: at(255.0, 128.0) }, TouchAction::Up])]).unwrap();
    // The selected end point can be made a corner, and the histogram switched to the log scale.
    app.press("Corner").unwrap();
    app.press("Log").unwrap();
    app.press("Apply").unwrap();
    let t = std::time::Instant::now();
    while flat() == before && t.elapsed().as_secs() < 10 {
        nsh_canvas::session().pump();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(flat() != before, "the curve darkened the whites");
}
