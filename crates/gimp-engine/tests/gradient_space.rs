//! 漸層的混色空間(`GimpGradientBlendColorSpace`)。

use gimp_engine::{Gradient, GradientBlendSpace, Rgba};

#[test]
fn the_midpoint_of_black_to_white_depends_on_the_blend_space() {
    let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let g = Gradient::fg_to_bg();
    let mid = |space| (g.color_at_in(0.5, false, black, white, space).r * 255.0).round() as u8;
    assert_eq!(mid(GradientBlendSpace::Perceptual), 128);
    assert_eq!(mid(GradientBlendSpace::Linear), 188, "half of the linear light");
    assert_eq!(mid(GradientBlendSpace::CieLab), 119, "L* = 50");
}
