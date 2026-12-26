//! Layer > New Layer… 與 Image > Merge Visible Layers… 對話框。
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn the_dialogs_add_and_merge_layers() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Layers").unwrap();

    app.press("Layer").unwrap();
    app.press("New layer…").unwrap();
    app.press("White").unwrap();
    app.press("Create layer").unwrap();
    app.wait_for("Layer").unwrap();
    assert_eq!(nsh_canvas::session().model().layers.len(), 2);

    app.press("Image").unwrap();
    app.press("Merge visible layers…").unwrap();
    app.press("Merge").unwrap();
    app.wait_for("Layers").unwrap();
    assert_eq!(nsh_canvas::session().model().layers.len(), 1);
}
