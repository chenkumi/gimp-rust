//! View > Soft-proof profile…:選到的描述檔要套用到目前影像(對話框結果在選單關閉後仍要送回)。
//! 一個測試檔一個行程(App 的全域狀態)。

use std::time::{Duration, Instant};

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

const PNG: &[u8] = include_bytes!("data/1x1.png");
const PROFILE: &str = r"C:\Windows\System32\spool\drivers\color\sRGB Color Space Profile.icm";

#[test]
fn the_chosen_soft_proof_profile_goes_to_the_current_image() {
    let profile = std::path::PathBuf::from(PROFILE);
    if !profile.exists() {
        return; // 沒有系統描述檔的機器略過
    }
    let png = std::env::temp_dir().join("nsh-canvas-profile-test.png");
    std::fs::write(&png, PNG).unwrap();

    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.on_open_dialog(vec![png]).unwrap();
    app.first_render().unwrap();
    app.press("File").unwrap();
    app.press("Open…").unwrap();
    app.wait_for("nsh-canvas-profile-test").unwrap();
    assert!(nsh_canvas::session().model().simulation.profile.is_none(), "a new image has no soft-proofing profile");

    app.on_open_dialog(vec![profile.clone()]).unwrap();
    app.press("View").unwrap();
    app.press("Color Management").unwrap();
    app.press("Soft-proof profile…").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while nsh_canvas::session().model().simulation.profile.is_none() && Instant::now() < deadline {
        app.wait(Duration::from_millis(50)).unwrap();
    }
    let got = nsh_canvas::session().model().simulation.profile.clone();
    assert_eq!(got.as_deref().map(|p| p.as_slice()), Some(std::fs::read(&profile).unwrap().as_slice()), "the image got the chosen profile");
}
