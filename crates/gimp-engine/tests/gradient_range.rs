//! `gimp_gradient_segment_range_*`:翻面、重複、分割、均分與混合端點。
use gimp_engine::Rgba;
use gimp_engine::gradient::{Gradient, SegmentType};

const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
const WHITE: Rgba = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

fn edges(g: &Gradient) -> Vec<(f64, f64, f64)> {
    g.segments.iter().map(|s| (s.left, s.middle, s.right)).collect()
}

#[test]
fn flip_mirrors_positions_colors_and_sphere_direction() {
    let mut g = Gradient::fg_to_bg();
    g.segments[0].middle = 0.25;
    g.segments[0].kind = SegmentType::SphereIncreasing;
    g.flip(0, 0);
    assert_eq!(edges(&g), [(0.0, 0.75, 1.0)]);
    assert_eq!((g.segments[0].left_color, g.segments[0].right_color), (WHITE, BLACK));
    assert_eq!(g.segments[0].kind, SegmentType::SphereDecreasing);
}

#[test]
fn replicate_split_and_redistribute() {
    let mut g = Gradient::fg_to_bg();
    g.replicate(0, 0, 2);
    assert_eq!(edges(&g), [(0.0, 0.25, 0.5), (0.5, 0.75, 1.0)]);
    g.split_midpoints(0, 1, BLACK, WHITE);
    assert_eq!(g.segments.len(), 4);
    let mut g = Gradient::fg_to_bg();
    g.split_uniform(0, 0, 4, BLACK, WHITE);
    assert_eq!(g.segments.len(), 4);
    assert!((g.segments[0].right_color.r - g.segments[1].left_color.r).abs() < 1e-6, "both sides of a cut match");
    g.segments[0].right = 0.1;
    g.segments[1].left = 0.1;
    g.redistribute(0, 3);
    assert_eq!(edges(&g)[1], (0.25, 0.375, 0.5));
    g.segments[1].left_color.a = 0.0;
    g.blend(0, 3, false);
    assert_eq!(g.segments[1].left_color.a, 1.0, "opacity follows the two ends");
}
