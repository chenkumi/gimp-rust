//! `gimp_gradient_segment_range_*`:翻面、重複、分割、均分與混合端點。
use gimp_engine::Rgba;
use gimp_engine::gradient::{EndColor, Gradient, SegmentType};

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

#[test]
fn recenter_and_loading_end_colours() {
    let mut g = Gradient::fg_to_bg();
    g.split_uniform(0, 0, 4, BLACK, WHITE);
    g.segments[1].middle = 0.3;
    g.recenter(0, 3);
    assert_eq!(g.segments[1].middle, 0.375);
    // 頭尾相接:整條的左鄰段是最後一段,右鄰段是第一段。
    assert_eq!(g.neighbor_end(0, 3, false).0, g.segments[3].right_color);
    assert_eq!(g.neighbor_end(0, 3, true).0, g.segments[0].left_color);
    assert_eq!(g.neighbor_end(1, 2, false).0, g.segments[0].right_color);
    // 只改中間兩段:換左端色後整段重新漸變到右端色,外側不動。
    let (first, end) = (g.segments[0].clone(), g.segments[2].right_color);
    let clear = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 0.0 };
    g.load_end(1, 2, false, clear, EndColor::Fixed);
    assert_eq!((g.segments[1].left_color, g.segments[2].right_color), (clear, end));
    let middle = g.segments[1].right_color;
    assert!((middle.a - end.a / 2.0).abs() < 1e-6 && (middle.r - (1.0 + end.r) / 2.0).abs() < 1e-6);
    assert_eq!(g.segments[0], first);
}
