//! Colors > Curves…:拖曳時畫面即時預覽(交易內),Cancel 後文件回復、Undo 不留痕跡。一個測試檔一個行程。

use gimp_engine::render::RenderRequest;
use gimp_engine::{ColorSpace, DisplayFormat, Engine, Rect};
use nsh_core::geometry::Point;
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, TouchAction, TouchPointer};

#[test]
fn dragging_previews_and_cancel_rolls_back() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let s = nsh_canvas::session();
    let doc = s.engine().documents()[0];
    let history = || s.engine().undo_state(doc).unwrap().undo_label().map(str::to_owned);
    let before = history();
    // 含未提交修改的畫面:取第一個分塊的像素。
    let shown = || {
        let req = RenderRequest { doc, level: 0, region: Rect::new(0, 0, 64, 64), output: ColorSpace::SRGB, format: DisplayFormat::Bgra8, prefer_gpu: false, include_pending: true };
        let batch = s.engine().render_tiles(&req, &[]).unwrap();
        format!("{:?}", batch.tiles.first().map(|t| t.version))
    };
    let first = shown();
    app.press("Colors").unwrap();
    app.press("Curves…").unwrap();
    app.wait_for("Reset Channel").unwrap();
    let at = |x: f32, y: f32| Point::new(px(x), px(y));
    let down = TouchAction::Down { target: "id:curve-graph".into(), position: Some(at(255.0, 0.0)) };
    app.touch(&[TouchPointer::new(1, vec![down, TouchAction::Move { position: at(255.0, 128.0) }, TouchAction::Up])]).unwrap();
    let t = std::time::Instant::now();
    while shown() == first && t.elapsed().as_secs() < 10 {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(shown() != first, "the pending curve changes what is shown");
    app.press("Cancel").unwrap();
    let t = std::time::Instant::now();
    while shown() != first && t.elapsed().as_secs() < 10 {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(history(), before, "cancel leaves no undo step");
}
