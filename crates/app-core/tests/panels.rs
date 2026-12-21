//! The data behind the Navigation, Pointer and Sample Points panels.

use app_core::{pick_text, Intent};
use gimp_engine::{ColorPickMode, Rgba};

fn settle(s: &app_core::Session) {
    s.host().executor().flush();
    s.pump();
}

#[test]
fn the_overview_is_the_whole_image_and_follows_edits() {
    let s = app_core::Session::new(400, 300);
    let wait = |s: &app_core::Session| {
        let t = std::time::Instant::now();
        loop {
            if let Some(o) = s.overview() {
                return o;
            }
            assert!(t.elapsed().as_secs() < 5, "no overview came");
            s.pump();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    let o = wait(&s);
    assert_eq!((o.w, o.h, o.rgba.len()), (400, 300, 400 * 300 * 4));
    // After a change, the older picture is handed out until the new one is ready, then the serial moves.
    let before = s.model().overview_serial;
    s.dispatch(Intent::SelectAll);
    settle(&s);
    let _ = s.overview();
    let t = std::time::Instant::now();
    while s.model().overview_serial == before {
        s.pump();
        assert!(t.elapsed().as_secs() < 5, "the overview never refreshed");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
fn the_colour_under_the_pointer_is_read_inside_the_image_only() {
    let s = app_core::Session::new(400, 300);
    assert!(s.color_at((10, 10)).is_some_and(|c| c.a > 0.0));
    assert_eq!(s.color_at((400, 10)), None);
    assert_eq!(s.color_at((-1, 10)), None);
}

#[test]
fn colours_print_in_the_chosen_mode() {
    let c = Rgba { r: 1.0, g: 0.5, b: 0.0, a: 1.0 };
    assert_eq!(pick_text(ColorPickMode::RgbU8, c), "R 255  G 128  B 0  A 255");
    assert_eq!(pick_text(ColorPickMode::RgbPercent, c), "R 100.0  G 50.0  B 0.0  A 100.0  %");
    assert_eq!(pick_text(ColorPickMode::Hsv, c), "H 30.0°  S 100.0%  V 100.0%  A 100.0%");
    assert_eq!(pick_text(ColorPickMode::Grayscale, Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.5 }), "Gray 100.0%  A 50.0%");
}

#[test]
fn sample_point_intents_reach_the_model() {
    let s = app_core::Session::new(400, 300);
    s.dispatch(Intent::AddSamplePoint { x: 20, y: 30 });
    settle(&s);
    let id = s.model().sample_points[0].id;
    assert_eq!((s.model().sample_points[0].x, s.model().sample_points[0].y), (20, 30));
    s.dispatch(Intent::SetSamplePointMode(id, ColorPickMode::Hsv));
    settle(&s);
    assert_eq!(s.model().sample_points[0].mode, ColorPickMode::Hsv);
    s.dispatch(Intent::RemoveSamplePoint(id));
    settle(&s);
    assert!(s.model().sample_points.is_empty());
}
