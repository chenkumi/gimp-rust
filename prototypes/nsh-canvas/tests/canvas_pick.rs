//! 濾鏡對話框的「從影像點選」:點畫布後,顏色與座標填進對話框。一個測試檔一個行程。

use std::time::Duration;

use app_core::Intent;
use nsh_core::{Point, Points, Size, geometry::point, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, TouchAction, TouchPointer};

fn tap(app: &mut Headless, at: Point<Points>) {
    app.touch(&[TouchPointer::new(1, vec![TouchAction::Down { target: "id:image-canvas".into(), position: Some(at) }, TouchAction::Up])]).unwrap();
}

#[test]
fn a_tap_on_the_canvas_picks_a_color_and_a_point_for_the_open_filter() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1600.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let s = nsh_canvas::session();
    let pixel = || nsh_canvas::session().layer_color_at((900, 500)).unwrap();
    // Color to Alpha 要有 alpha 的圖層,Background 沒有。
    s.dispatch(Intent::AddLayer);
    app.wait_until("the new layer", Duration::from_secs(5), |_| nsh_canvas::session().model().layers.len() == 2).unwrap();
    // 整層填黑;Color to Alpha 的預設顏色是白,沒點到黑色時套用後黑色仍不透明。
    s.dispatch(Intent::FillWithColor { foreground: true });
    app.wait_until("black layer", Duration::from_secs(5), |_| pixel().r < 0.01 && pixel().a > 0.99).unwrap();

    // 無視窗下畫布尺寸是 0,「符合視窗」的比例沒有意義;先設成 100%,點選座標才落在影像內。
    app.press("View").unwrap();
    app.press("role:menuitem[Zoom]").unwrap();
    app.press("Zoom 100%").unwrap();
    app.press("Colors").unwrap();
    app.press("Color to Alpha…").unwrap();
    app.press("Pick color").unwrap();
    tap(&mut app, point(Points(300.0), Points(300.0)));
    app.press("Merge filter").unwrap();
    app.press("Apply").unwrap();
    app.wait_until("black became transparent", Duration::from_secs(5), |_| pixel().a < 0.01).unwrap();

    // 座標:相對於圖層大小的中心點(100% 時點在畫布的同一處,換算出 (826, 110))。
    app.press("Filters").unwrap();
    app.press("Blur").unwrap();
    app.press("Zoom Motion Blur…").unwrap();
    app.press("Pick center").unwrap();
    tap(&mut app, point(Points(300.0), Points(300.0)));
    // "Merge filter" 沿用上一個對話框的勾選;取消它,參數留在效果上才看得到。
    app.press("Merge filter").unwrap();
    app.press("Apply").unwrap();
    let center = || {
        let m = nsh_canvas::session().model();
        let e = m.layers.iter().flat_map(|l| &l.effects).find(|e| e.procedure.ends_with("motion-blur-zoom"))?;
        let get = |k: &str| e.args.iter().find(|(n, _)| n == k).and_then(|(_, v)| match v {
            gimp_engine::Value::Float(f) => Some(*f),
            _ => None,
        });
        Some((get("center-x")?, get("center-y")?))
    };
    app.wait_until("the effect with the picked center", Duration::from_secs(5), |_| center().is_some()).unwrap();
    let (x, y) = center().unwrap();
    let size = nsh_canvas::session().image_size();
    assert!((x - 826.0 / size.0 as f64).abs() < 0.01 && (y - 110.0 / size.1 as f64).abs() < 0.01, "picked {x} {y}");
}
