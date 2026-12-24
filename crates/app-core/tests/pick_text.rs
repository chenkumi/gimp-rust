//! 指標與取樣點面板的讀值格式(`gimp_color_frame_update`)。

use app_core::pick_text;
use gimp_engine::{ColorPickMode as M, Rgba};

#[test]
fn colour_managed_modes_follow_babl_without_a_profile() {
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    assert_eq!(pick_text(M::Lab, red), "L* 54.3  a* 80.8  b* 69.9  A 100.0%");
    assert_eq!(pick_text(M::Cmyk, red), "C 0%  M 100%  Y 100%  K 0%  A 100.0%");
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    assert_eq!(pick_text(M::Lch, white), "L* 100.0  C* 0.0  h° 0.0  A 100.0%");
    assert!(pick_text(M::Xyy, white).starts_with("x 0.345"), "D50 white point");
}
