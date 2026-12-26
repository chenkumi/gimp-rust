//! Colors > Map、Hot(新圖層)、Border Average、Difference Clouds 的接線。

use app_core::{Intent, Session};
use gimp_engine::{ColorSpace, PixelFormat, Rgba};

fn settle(s: &Session, done: impl Fn(&app_core::Model) -> bool) {
    let start = std::time::Instant::now();
    while !done(&s.model()) && start.elapsed() < std::time::Duration::from_secs(10) {
        s.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(done(&s.model()), "{:?}", s.model().message);
}

#[test]
fn map_hot_border_average_and_clouds() {
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let s = Session::new_blank((8, 8), Default::default(), Default::default(), Some(red), PixelFormat::RGBA8, ColorSpace::SRGB, None);
    s.pump();

    s.dispatch(Intent::BorderAverage { thickness: 2, exponent: 4 });
    // 紅色落在 240–255 的桶,取桶中央 248。
    settle(&s, |m| m.foreground == [248, 8, 8]);

    s.dispatch(Intent::ApplyProcedure { label: "Hot", name: "gimp:hot", args: vec![("mode", 0.0), ("action", 2.0), ("mask-only", 1.0)] });
    settle(&s, |m| m.layers.len() == 2);
    assert!(s.model().layers.iter().any(|l| l.name == "hot mask (ntsc, flag)" && l.active));

    s.dispatch(Intent::DifferenceClouds { seed: 1.0, detail: 1.0, tileable: false, turbulent: false, x_size: 4.0, y_size: 4.0 });
    settle(&s, |m| m.history.iter().any(|h| h.1 == "Difference Clouds"));
    assert_eq!(s.model().layers.len(), 2);

    let before = s.model().history.len();
    s.dispatch(Intent::ApplyProcedure { label: "Gradient Map", name: "gimp:gradient-map", args: vec![] });
    settle(&s, |m| m.history.len() > before && m.task.is_none());
}
