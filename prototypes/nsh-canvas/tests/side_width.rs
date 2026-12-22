//! 右側欄寬度:拖曳手把會改變它。一個測試檔一個行程。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_side_column_handle_changes_its_width() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    // Nothing was dragged yet: the handle has not reported a width.
    assert_eq!(nsh_canvas::side_width(), 0.0);
    app.drag("label:Side column width", Point::new(px(-60.0), px(0.0)), Default::default()).unwrap();
    let now = nsh_canvas::side_width();
    // The handle is left of the column: dragging it left widens the column (the default is 320, `SIDE_MAX_W` is 560).
    assert!(now > 320.0 && now <= 560.0, "the column width after the drag: {now}");
}
