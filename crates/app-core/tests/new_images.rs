//! `script-fu-gradient-example` 與 `script-fu-font-map`:開新影像。
use app_core::{scripts::Script, Session};
use gimp_engine::{ColorSpace, Engine, PixelFormat, Resolution, Unit};

fn session() -> Session {
    Session::new_blank((8, 8), Resolution::default(), Unit::Pixel, None, PixelFormat::RGBA8, ColorSpace::SRGB, None)
}

#[test]
fn gradient_example_runs_foreground_to_background_across_the_width() {
    let made = session().run_script(Script::GradientExample { width: 101, height: 3, reverse: false });
    let s = &made[0];
    let px = s.engine().flatten(s.doc_id()).unwrap().data;
    assert!(px[0] < 20 && px[100 * 4] > 235, "{} {}", px[0], px[100 * 4]);
}

#[test]
fn font_map_stacks_one_line_per_font() {
    let font = app_core::resources::system_fonts()[0].clone();
    let made = session().run_script(Script::FontMap { text: "Ab".into(), use_name: false, labels: true, filter: font, size: 32, border: 10, active_colors: false });
    let s = &made[0];
    let info = s.engine().document(s.doc_id()).unwrap();
    // 背景、範例文字、標籤(同名字型家族可能不只一個符合)。
    assert!(info.layers.len() >= 3);
    assert!(info.size.w > 20 && info.size.h > 48);
}
