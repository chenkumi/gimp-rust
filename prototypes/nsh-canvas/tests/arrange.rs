//! 影像與圖層的整理:Image › Transform ▸、Layer › Merge down / Stack ▸、File › Open as layers…(都走真的選單,
//! 含子選單)。一個測試檔一個行程(App 的全域狀態)。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

const PNG: &[u8] = include_bytes!("data/1x1.png");

fn layers() -> usize {
    nsh_canvas::session().model().layers.len()
}

fn wait(app: &mut Headless, what: &str, done: impl Fn() -> bool) {
    app.wait_until(what, Duration::from_secs(5), |_| done()).unwrap();
}

#[test]
fn the_image_and_layer_menus_transform_stack_merge_and_open_layers() {
    let png = std::env::temp_dir().join("nsh-canvas-arrange-test.png");
    std::fs::write(&png, PNG).unwrap();
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.on_open_dialog(vec![png]).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();

    // Image › Transform ▸ Rotate 90° clockwise: 寬高對調。
    let (w, h) = nsh_canvas::session().image_size();
    assert_ne!(w, h, "a square image would not show the swap");
    app.press("Image").unwrap();
    app.press("Transform").unwrap();
    app.press("Rotate 90° clockwise").unwrap();
    wait(&mut app, "the image to turn", || nsh_canvas::session().image_size() == (h, w));

    // Layer › Merge down:兩層合成一層。
    app.press("Layer").unwrap();
    app.press("New layer").unwrap();
    wait(&mut app, "a second layer", || layers() == 2);
    app.wait_for_gone("Duplicate layer", Duration::from_secs(5)).unwrap(); // 選單關掉了才能再開
    app.press("Layer").unwrap();
    app.press("Merge down").unwrap();
    wait(&mut app, "the merge", || layers() == 1);
    app.wait_for_gone("Duplicate layer", Duration::from_secs(5)).unwrap(); // 選單關掉了才能再開

    // Layer › Stack ▸ Layer to bottom:新圖層(最上、作用中)移到最下。
    app.press("Layer").unwrap();
    app.press("New layer").unwrap();
    wait(&mut app, "a second layer", || layers() == 2);
    app.wait_for_gone("Duplicate layer", Duration::from_secs(5)).unwrap(); // 選單關掉了才能再開
    app.press("Layer").unwrap();
    app.press("Stack").unwrap();
    app.press("Layer to bottom").unwrap();
    wait(&mut app, "the move", || nsh_canvas::session().model().layers.last().is_some_and(|l| l.active));

    // File › Open as layers…:檔案的圖層加進目前的影像。
    app.press("File").unwrap();
    app.press("Open as layers…").unwrap();
    wait(&mut app, "the imported layer", || layers() == 3);
}
