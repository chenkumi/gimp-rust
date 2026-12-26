//! 選取工具的 Alt 拖曳:移動選取框、Ctrl+Alt 移動像素、Shift+Alt 複製像素。

use std::time::Duration;

use app_core::tool::builtin::select::RECT_SELECT;
use app_core::tool::{Button, Mods, RawPointer, ToolId};
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn drag(from: (f32, f32), to: (f32, f32), mods: Mods, at: u64) {
    let s = nsh_canvas::session();
    let pointer = |p: (f32, f32), t| RawPointer { mods, ..RawPointer::mouse(p.0, p.1, t) };
    s.pointer_down(&pointer(from, at), Button::Primary);
    s.pointer_moved(&pointer(to, at + 10_000));
    s.pointer_up(&pointer(to, at + 20_000), Button::Primary);
}

#[test]
fn alt_drags_move_the_outline_or_the_pixels() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let s = nsh_canvas::session();
    let model = || nsh_canvas::session().model();
    let wait = |app: &mut Headless, what: &str, done: &dyn Fn() -> bool| {
        app.wait_until(what, Duration::from_secs(5), |_| {
            nsh_canvas::session().pump();
            done()
        })
        .unwrap()
    };
    let bounds = || model().selection_bounds.map(|r| (r.x, r.y, r.w, r.h));
    let (alt, none) = (Mods { alt: true, ..Default::default() }, Mods::default());

    s.set_tool(&ToolId::new(RECT_SELECT));
    drag((10.0, 10.0), (60.0, 50.0), none, 1_000_000);
    wait(&mut app, "selected", &|| bounds() == Some((10, 10, 50, 40)));
    drag((20.0, 20.0), (50.0, 25.0), alt, 2_000_000);
    wait(&mut app, "outline moved", &|| bounds() == Some((40, 15, 50, 40)));

    // Shift+Alt:複製成浮動選取,原圖層不剪掉;Ctrl+Alt:剪下來搬。
    drag((50.0, 20.0), (70.0, 20.0), Mods { shift: true, ..alt }, 3_000_000);
    wait(&mut app, "floating copy", &|| model().layers.len() == 2);
    assert_eq!(model().undo_label.as_deref(), Some("Move Selection"));
    assert_eq!(model().layers[0].offset.x, 60);
}
