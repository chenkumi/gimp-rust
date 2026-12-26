//! 開啟帶 `oFFs` 偏移的 PNG:先詢問,按 Open 才開。一個測試檔一個行程。

use std::time::Duration;

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn a_png_with_an_offset_is_asked_about_before_opening() {
    let mut config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    // 檔案拖放只有桌面平台有。
    config.environment.os = nsh_core::platform::Os::Linux;
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    let mut bytes = include_bytes!("data/1x1.png").to_vec();
    let mut chunk = b"oFFs".to_vec();
    chunk.extend_from_slice(&[0, 0, 0, 5, 0, 0, 0, 0, 0]);
    let crc = !chunk.iter().fold(!0u32, |c, &b| (0..8).fold(c ^ u32::from(b), |c, _| (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())));
    let mut full = 9u32.to_be_bytes().to_vec();
    full.extend_from_slice(&chunk);
    full.extend_from_slice(&crc.to_be_bytes());
    bytes.splice(33..33, full);
    let file = std::env::temp_dir().join("gimp-rust-offset.png");
    std::fs::write(&file, bytes).unwrap();
    let uri = format!("file:///{}", file.to_string_lossy().replace('\\', "/").trim_start_matches('/'));
    app.drop_files("Export", vec![uri]).unwrap();
    app.wait_for("Apply the PNG offset (5, 0)").unwrap();
    assert!(nsh_canvas::workspace().is_empty());
    app.press("role:button[Open]").unwrap();
    app.wait_until("opened", Duration::from_secs(10), |_| !nsh_canvas::workspace().is_empty()).unwrap();
    assert_eq!(nsh_canvas::session().model().layers[0].offset.x, 5);
}
