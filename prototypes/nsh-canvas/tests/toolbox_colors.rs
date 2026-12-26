//! 工具列的前景 / 背景色塊:對調與還原預設。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_toolbox_swaps_and_resets_the_colors() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(900.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();

    let colors = || {
        let s = nsh_canvas::session();
        (s.model().foreground, s.model().background)
    };
    let (fg, bg) = colors();
    app.press("Swap colors").unwrap();
    app.wait_until("swapped", Duration::from_secs(5), |_| {
        nsh_canvas::session().pump();
        colors() == (bg, fg)
    })
    .unwrap();
    app.press("Default colors").unwrap();
    app.wait_until("reset", Duration::from_secs(5), |_| {
        nsh_canvas::session().pump();
        colors() == ([0, 0, 0], [255, 255, 255])
    })
    .unwrap();
}
