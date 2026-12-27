//! Gfig 與 Image Map 編輯器:從選單開得起來,在畫板上拖曳會產生物件;Gfig 按 OK 後多一個圖層。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::{DragOptions, Headless};

#[test]
fn the_editors_draw_by_dragging() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1000.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.press("Filters").unwrap();
    app.press("Render").unwrap();
    app.press("Gfig…").unwrap();
    app.wait_for("Finish shape").unwrap();
    app.press("Rectangle").unwrap();
    app.drag("id:editor-board", nsh_core::geometry::point(px(120.0), px(80.0)), DragOptions::default()).unwrap();
    app.press("OK").unwrap();
    app.wait_for("GFig").unwrap();

    app.press("Filters").unwrap();
    app.press("Web").unwrap();
    app.press("Image Map…").unwrap();
    app.wait_for("0 areas").unwrap();
    app.drag("id:editor-board", nsh_core::geometry::point(px(100.0), px(60.0)), DragOptions::default()).unwrap();
    app.wait_for("Area 1 of 1").unwrap();
    app.press("Delete").unwrap();
    app.wait_for("0 areas").unwrap();
    app.press("Close").unwrap();
}
