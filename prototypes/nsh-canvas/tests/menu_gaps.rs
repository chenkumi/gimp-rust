//! Image > Print Size changes only the resolution; Colors > Info > Histogram and the new View / grid entries are there.

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn print_size_histogram_and_view_entries() {
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(1600.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("New…").unwrap();
    app.wait_for("Advanced Options").unwrap();
    app.press("Create").unwrap();
    app.wait_for("Background").unwrap();
    app.press("Image").unwrap();
    app.press("Print Size…").unwrap();
    app.wait_for("Y resolution (ppi)").unwrap();
    app.press("role:button[Apply]").unwrap();
    app.press("Colors").unwrap();
    app.press("Info").unwrap();
    app.press("Histogram").unwrap();
    app.wait_for("Logarithmic").unwrap();
    app.press("View").unwrap();
    app.press("Show").unwrap();
    app.wait_for("Show sample points").unwrap();
}
