//! Layer > Mask:走真的選單新增、停用與套用圖層遮罩。一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn layer_mask_menu_adds_toggles_and_applies() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    let layer = || nsh_canvas::session().model().layers.into_iter().find(|l| l.active).unwrap();
    assert!(!layer().has_mask);

    app.press("Layer").unwrap();
    app.press("Mask").unwrap();
    app.press("Add layer mask").unwrap();
    app.press("Black (full transparency)").unwrap();
    app.wait_until("mask added", Duration::from_secs(5), |_| layer().has_mask).unwrap();
    app.wait_for_gone("Black (full transparency)", Duration::from_secs(5)).unwrap();

    // The layer thumbnail and the mask chip choose the edit target.
    assert!(layer().mask_edit);
    nsh_canvas::session().dispatch(app_core::Intent::SelectEditTarget { layer: layer().id, mask: false });
    app.wait_until("layer is the target", Duration::from_secs(5), |_| !layer().mask_edit).unwrap();
    nsh_canvas::session().dispatch(app_core::Intent::SelectEditTarget { layer: layer().id, mask: true });
    app.wait_until("mask is the target", Duration::from_secs(5), |_| layer().mask_edit).unwrap();

    app.press("Layer").unwrap();
    app.press("Mask").unwrap();
    app.press("Disable layer mask").unwrap();
    app.wait_until("mask disabled", Duration::from_secs(5), |_| !layer().mask_apply).unwrap();
    app.wait_for_gone("Disable layer mask", Duration::from_secs(5)).unwrap();

    app.press("Layer").unwrap();
    app.press("Mask").unwrap();
    app.press("Apply layer mask").unwrap();
    app.wait_until("mask applied", Duration::from_secs(5), |_| !layer().has_mask).unwrap();
    app.wait_for_gone("Apply layer mask", Duration::from_secs(5)).unwrap();

    // A channel initializes the mask; "Invert mask" turns its black (empty) content white.
    nsh_canvas::session().dispatch(app_core::Intent::NewChannel);
    app.wait_until("channel added", Duration::from_secs(5), |_| !nsh_canvas::session().model().channels.is_empty()).unwrap();
    app.press("Layer").unwrap();
    app.press("Mask").unwrap();
    app.press("Add layer mask").unwrap();
    app.press("Invert mask").unwrap();
    app.press("Layer").unwrap();
    app.press("Mask").unwrap();
    app.press("Add layer mask").unwrap();
    app.press("Selected channel").unwrap();
    app.wait_until("mask from channel", Duration::from_secs(5), |_| layer().has_mask).unwrap();
}
