//! 影像 / 圖層腳本。

use app_core::scripts::{AlignOptions, AlignStyle, Script};
use app_core::{Intent, Session};
use gimp_engine::{ColorSpace, PixelFormat, Rgba};

const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };

fn blank(w: u32, h: u32) -> Session {
    let s = Session::new_blank((w, h), Default::default(), Default::default(), Some(RED), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    s.pump();
    s
}

fn run(s: &Session, script: Script) -> Vec<Session> {
    let made = s.run_script(script);
    s.pump();
    made.iter().for_each(Session::pump);
    assert_eq!(s.model().message, None);
    made
}

fn settle(s: &Session, done: impl Fn(&app_core::Model) -> bool) {
    let start = std::time::Instant::now();
    while !done(&s.model()) && start.elapsed() < std::time::Duration::from_secs(10) {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(done(&s.model()), "{:?}", s.model().message);
}

#[test]
fn borders_corners_bevel_and_fuzzy_border() {
    let s = blank(40, 30);
    run(&s, Script::AddBorder { x: 4, y: 3, color: Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 }, delta: 25, allow_resize: true });
    assert_eq!((s.model().image_size, s.model().layers.len()), ((48, 36), 2));

    let s = blank(40, 30);
    let made = run(&s, Script::RoundCorners { radius: 8, shadow: true, shadow_x: 4, shadow_y: 4, blur: 3, background: true, copy: true });
    let m = made[0].model();
    assert_eq!((s.model().layers.len(), m.layers.len()), (1, 3), "the original is left alone");
    assert_eq!(m.image_size, (47, 37));

    let s = blank(40, 30);
    run(&s, Script::AddBevel { thickness: 5, copy: false, keep_bump: true });
    assert_eq!(s.model().layers.len(), 2);

    let s = blank(40, 30);
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let made = run(&s, Script::FuzzyBorder { color: white, size: 6, blur: true, granularity: 3.0, shadow: true, weight: 80.0, copy: true, flatten: false });
    assert_eq!(made[0].model().layers.len(), 3);
}

#[test]
fn guides_slice_crop_tile_and_order() {
    let s = blank(30, 30);
    run(&s, Script::GuidesFromRule(1));
    assert_eq!(s.model().guides.len(), 4);
    let slices = run(&s, Script::SliceUsingGuides);
    assert_eq!(slices.len(), 9);
    assert_eq!(slices[0].model().image_size, (10, 10));

    let s = blank(20, 20);
    run(&s, Script::RoundedSelection { radius: 50.0, concave: false });
    s.dispatch(Intent::FillWithColor { foreground: false });
    let made = run(&s, Script::Tile { width: 50, height: 50, new_image: true });
    assert_eq!(made[0].model().image_size, (50, 50));
    assert_eq!(s.model().image_size, (20, 20));

    // Every row and column is one colour: nothing to crop.
    let s = blank(8, 8);
    assert!(s.run_script(Script::ZealousCrop).is_empty());
    s.pump();
    assert!(s.model().message.as_deref().is_some_and(|m| m.contains("Nothing to crop")), "{:?}", s.model().message);

    let s = blank(8, 8);
    s.dispatch(Intent::AddLayer);
    settle(&s, |m| m.layers.len() == 2);
    let before: Vec<_> = s.model().layers.iter().map(|l| l.name.clone()).collect();
    run(&s, Script::ReverseLayerOrder);
    let after: Vec<_> = s.model().layers.iter().map(|l| l.name.clone()).collect();
    assert_eq!(after, before.iter().rev().cloned().collect::<Vec<_>>());

    run(&s, Script::AlignVisibleLayers(AlignOptions { horizontal: AlignStyle::Collect, ..Default::default() }));
}
