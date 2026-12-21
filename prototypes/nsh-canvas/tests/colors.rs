//! Colors 選單:子選單裡的欄位、選擇群組與 Apply(走真的選單)。一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn wait(app: &mut Headless, what: &str, done: impl Fn() -> bool) {
    app.wait_until(what, Duration::from_secs(5), |_| done()).unwrap();
}

#[test]
fn colors_menu_applies_filters_as_undoable_tasks() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let undo = || nsh_canvas::session().model().undo_label;

    app.press("Colors").unwrap();
    app.press("Threshold").unwrap();
    app.press("Apply").unwrap();
    wait(&mut app, "threshold applied", || undo().is_some_and(|l| l.contains("gimp:threshold")));
    app.wait_for_gone("Apply", Duration::from_secs(5)).unwrap();

    app.press("Colors").unwrap();
    app.press("Desaturate").unwrap();
    app.press("Luma").unwrap();
    wait(&mut app, "desaturate applied", || undo().is_some_and(|l| l.contains("gimp:desaturate")));
    app.wait_for_gone("Luma", Duration::from_secs(5)).unwrap();

    // Components › Extract Component:選項(核取)再 Apply。
    app.press("Colors").unwrap();
    app.press("Components").unwrap();
    app.press("Mono Mixer").unwrap();
    app.press("Apply").unwrap();
    wait(&mut app, "mono mixer applied", || undo().is_some_and(|l| l.contains("gimp:mono-mixer")));
    app.wait_for_gone("Apply", Duration::from_secs(5)).unwrap();

    // Filters › Blur › Pixelize、Edge-Detect › Laplace(經鄰域運算的框架)。
    app.press("Filters").unwrap();
    app.press("Blur").unwrap();
    app.press("Pixelize").unwrap();
    app.press("Apply").unwrap();
    wait(&mut app, "pixelize applied", || undo().is_some_and(|l| l.contains("gimp:pixelize")));
    app.wait_for_gone("Apply", Duration::from_secs(5)).unwrap();
    app.press("Filters").unwrap();
    app.press("Edge-Detect").unwrap();
    app.press("Laplace").unwrap();
    wait(&mut app, "laplace applied", || undo().is_some_and(|l| l.contains("gimp:edge-laplace")));
    app.wait_for_gone("Laplace", Duration::from_secs(5)).unwrap();

    // 第二批:Noise › Hurl、Distorts › Spherize(整層窗口)、Light and Shadow › Vignette。
    for (menu, item, name) in [("Noise", "Hurl", "gimp:noise-hurl"), ("Distorts", "Spherize", "gimp:spherize"), ("Light and Shadow", "Vignette", "gimp:vignette")] {
        app.press("Filters").unwrap();
        app.press(menu).unwrap();
        app.press(item).unwrap();
        app.press("Apply").unwrap();
        wait(&mut app, item, || undo().is_some_and(|l| l.contains(name)));
        app.wait_for_gone("Apply", Duration::from_secs(5)).unwrap();
    }

    // Hue-Saturation:先選色域(Red),滑桿改的是那個色域,Apply 把七個色域一起送出。
    app.press("Colors").unwrap();
    app.press("Hue-Saturation").unwrap();
    app.press("Range").unwrap();
    app.press("Red").unwrap();
    app.wait_for_gone("Magenta", Duration::from_secs(5)).unwrap();
    app.press("Colors").unwrap();
    app.press("Hue-Saturation").unwrap();
    app.clear("role:spinbutton >> nth=0").unwrap();
    app.type_text("role:spinbutton >> nth=0", "30").unwrap();
    app.press("Apply").unwrap();
    wait(&mut app, "hue-saturation applied", || undo().is_some_and(|l| l.contains("gimp:hue-saturation")));
    app.wait_for_gone("Apply", Duration::from_secs(5)).unwrap();

    // Auto › Equalize(沒有選項,直接套用)。
    app.press("Colors").unwrap();
    app.press("Auto").unwrap();
    app.press("Equalize").unwrap();
    wait(&mut app, "equalize applied", || undo().is_some_and(|l| l.contains("gimp:equalize")));
}
