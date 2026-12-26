//! File 選單:匯入來源檔的 Revert / Overwrite 路徑。

use app_core::tool::{Key, KeyEvent, Mods};
use app_core::{CanvasLayers, Intent, Session};
use gimp_engine::{ColorSpace, PixelFormat};

#[test]
fn an_imported_file_can_be_reverted_and_overwritten() {
    let blank = Session::new_blank((4, 4), Default::default(), Default::default(), None, PixelFormat::RGBA8, ColorSpace::SRGB, None);
    assert_eq!((blank.revert_path(), blank.overwrite_path()), (None, None));
    let path = std::env::temp_dir().join(format!("gimp-rust-source-{}.png", std::process::id()));
    blank.export(path.clone()).unwrap();
    let opened = Session::open(path.clone()).unwrap();
    assert_eq!((opened.revert_path(), opened.overwrite_path()), (Some(path.clone()), Some(path.clone())));
    std::fs::remove_file(path).ok();
}

#[test]
fn canvas_size_can_resize_the_layers_with_it() {
    let s = Session::new_blank((4, 4), Default::default(), Default::default(), None, PixelFormat::RGBA8, ColorSpace::SRGB, None);
    s.dispatch(Intent::ResizeCanvasAndLayers { width: 8, height: 6, offset_x: 2, offset_y: 1, layers: CanvasLayers::All, fill: None, resize_text: false });
    // The commands run on the tool executor's thread.
    let start = std::time::Instant::now();
    while s.model().image_size != (8, 6) && start.elapsed() < std::time::Duration::from_secs(5) {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let m = s.model();
    assert_eq!(m.image_size, (8, 6));
    assert_eq!((m.layers[0].size.w, m.layers[0].size.h, m.layers[0].offset.x, m.layers[0].offset.y), (8, 6, 0, 0));
}

#[test]
fn the_3d_transform_tool_moves_the_layer_in_depth_from_its_fields() {
    let s = Session::new_blank((100, 100), Default::default(), Default::default(), Some(gimp_engine::Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    s.set_tool(&app_core::tool::ToolId::new("gimp:transform-3d"));
    s.pump();
    assert!(s.tool_fields().iter().any(|f| f.name == "offset-z"), "{:?}", s.tool_fields());
    // One focal length back: half as big around the middle.
    let focal = 100.0 / (2.0 * 22.5f64.to_radians().tan());
    s.set_tool_field("offset-z", focal);
    s.tool_key(&KeyEvent { key: Key::Enter, mods: Mods::default(), pressed: true });
    let start = std::time::Instant::now();
    while s.model().layers[0].size.w == 100 && start.elapsed() < std::time::Duration::from_secs(5) {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let l = &s.model().layers[0];
    assert!((49..=52).contains(&l.size.w) && (24..=26).contains(&l.offset.x), "{:?} {:?}", l.size, l.offset);
}

#[test]
fn layers_resize_to_the_selection_and_the_view_fills_the_window() {
    let s = Session::new_blank((20, 20), Default::default(), Default::default(), None, PixelFormat::RGBA8, ColorSpace::SRGB, None);
    s.dispatch(Intent::SelectAll);
    s.dispatch(Intent::ShrinkSelection);
    let start = std::time::Instant::now();
    let r = s.model().select_radius;
    while s.model().selection_bounds.is_none_or(|b| b.w != 20 - 2 * r) && start.elapsed() < std::time::Duration::from_secs(5) {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    s.dispatch(Intent::LayersToSelection);
    let start = std::time::Instant::now();
    while s.model().layers[0].size.w == 20 && start.elapsed() < std::time::Duration::from_secs(5) {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let l = &s.model().layers[0];
    assert_eq!((l.size.w, l.size.h, l.offset.x, l.offset.y), (20 - 2 * r, 20 - 2 * r, r as i32, r as i32));

    let mut v = proto_common::Viewport { zoom: 1.0, pan_x: 0.0, pan_y: 0.0 };
    app_core::tool::ViewAction::FillWindow.apply(&mut v, (200.0, 100.0), (50.0, 50.0));
    assert_eq!((v.zoom, v.pan_x, v.pan_y), (4.0, 0.0, -50.0));
}

#[test]
fn a_link_layer_reloads_when_its_file_is_written_again() {
    let path = std::env::temp_dir().join(format!("gimp-rust-watched-{}.png", std::process::id()));
    let write = |w: u32| Session::new_blank((w, 4), Default::default(), Default::default(), None, PixelFormat::RGBA8, ColorSpace::SRGB, None).export(path.clone()).unwrap();
    write(4);
    let s = Session::new_blank((20, 20), Default::default(), Default::default(), None, PixelFormat::RGBA8, ColorSpace::SRGB, None);
    s.dispatch(Intent::OpenAsLinkLayer(path.clone()));
    let wait = |width: u32| {
        let start = std::time::Instant::now();
        while s.model().layers[0].size.w != width && start.elapsed() < std::time::Duration::from_secs(5) {
            s.pump();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(s.model().layers[0].size.w, width);
    };
    wait(4);
    // 第一次查到的時間當基準,之後寫新內容。
    std::thread::sleep(std::time::Duration::from_millis(600));
    s.pump();
    write(6);
    wait(6);
    std::fs::remove_file(path).ok();
}
