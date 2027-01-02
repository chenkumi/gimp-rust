//! 圖層群組:選單與面板新增群組,新圖層放進作用中的群組,收合群組隱藏它的子層。一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// 群組列最左邊的收合箭頭(`Tree` 畫的,沒有自己的名稱)。
fn chevron(app: &mut Headless) {
    let row = "role:treeitem[Layer Group 1]";
    let height = app.screen().layout(row).unwrap().unwrap().bounds.size.height.0;
    app.press_at(row, nsh_core::geometry::Point { x: px(14.0), y: px(height / 2.0) }).unwrap();
}

#[test]
fn a_layer_group_holds_new_layers_and_collapses_in_the_panel() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let gone = Duration::from_secs(5);

    app.press("Layer").unwrap();
    app.press("New layer group").unwrap();
    app.wait_for("Layer Group 1").unwrap();
    app.wait_for_gone("New layer group", gone).unwrap();
    // 作用中是群組,新圖層放進群組(縮排一層)。
    app.press("Layer").unwrap();
    app.press("New layer").unwrap();
    app.wait_for("Layer 3").unwrap();
    app.wait_for_gone("New layer group", gone).unwrap();
    let rows: Vec<(String, u32)> = nsh_canvas::session().model().layers.iter().map(|l| (l.name.clone(), l.depth)).collect();
    assert_eq!(rows, vec![("Layer Group 1".into(), 0), ("Layer 3".into(), 1), ("Background".into(), 0)]);

    // 收合:子層從面板消失,再展開又回來。
    chevron(&mut app);
    app.wait_for_gone("Layer 3", gone).unwrap();
    app.wait_for("Background").unwrap();
    chevron(&mut app);
    app.wait_for("Layer 3").unwrap();
}
