//! 從影像取色做出新的使用者調色盤。
use app_core::{Intent, Session};

#[test]
fn the_image_colors_become_a_palette() {
    let s = Session::new(16, 16);
    s.dispatch(Intent::PaletteFromImage { colors: 256, interval: 1, selection_only: false });
    s.pump();
    let name = s.model().palette;
    let p = app_core::resources::palette(&name).expect("the new palette is selected");
    assert!(p.colors.len() > 1 && p.colors.len() <= 256, "{}", p.colors.len());
    assert!(p.colors[0].name.starts_with("Untitled (occurs "), "{}", p.colors[0].name);
}
