//! Preferences > Plug-ins:安裝套件、啟用替換、移除。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn a_plug_in_package_is_installed_enabled_and_removed() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-ui-plugins-{}", std::process::id()));
    app_core::load_plugins(&dir).unwrap();
    let package = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/fast-blur.zip");
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(900.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.on_open_dialog(vec![package]).unwrap();
    app.first_render().unwrap();
    app.press("Edit").unwrap();
    app.press("Preferences…").unwrap();
    app.press("Plug-ins").unwrap();
    app.press("Install…").unwrap();
    app.wait_for("Gaussian Blur 0.1").unwrap();

    let chosen = || app_core::plugins::chosen("gimp:gaussian-blur-fir");
    assert_eq!(chosen(), None, "installing does not replace anything");
    app.press("Use instead of the built-in filter").unwrap();
    assert_eq!(chosen().as_deref(), Some("example.fast-blur"));
    app.press("Remove").unwrap();
    assert_eq!(chosen(), None, "removing clears the choice");
    assert!(app_core::plugins::installed().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}
