//! Marching-ants geometry: turns closed polylines (screen pixels) into alternating black / white dash quads.
//!
//! Independent of any UI framework or GPU API: a front end uploads the vertices and draws them as triangles.

/// One vertex of a dash quad. `pos` is in clip space; `shade` is 0 (black) or 1 (white).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AntVertex {
    pub pos: [f32; 2],
    pub shade: f32,
}

/// Length of one black or white dash, in physical pixels.
pub const DASH: f64 = 4.0;
/// Points closer than this to the previously kept one are dropped before dashing. At low zoom a pixel-edge outline has
/// many sub-pixel steps; keeping them would cost a quad each without changing what is drawn.
const MIN_STEP: f64 = 1.5;

/// Appends the dashes of one closed polyline.
///
/// - `pts`: vertices in screen pixels.
/// - `phase`: how far along the pattern starts, in pixels (animate it to make the ants march).
/// - `half`: half the line width in pixels.
/// - `view`: viewport size in pixels. Dashes outside it are skipped but still advance the pattern.
/// - `cap`: stops once `out` holds this many vertices.
///
/// Distances are accumulated in `f64`: with `f32` the pattern position of a long outline loses sub-pixel precision and
/// the dash boundary can stop advancing.
pub fn push_dashes(out: &mut Vec<AntVertex>, pts: &[(f32, f32)], phase: f32, half: f32, view: (f32, f32), cap: usize) {
    let pts = decimate(pts);
    let n = pts.len();
    if n < 2 {
        return;
    }
    let (vw, vh) = (view.0 as f64, view.1 as f64);
    let phase = phase as f64;
    let half = half as f64;
    let ndc = |x: f64, y: f64| [(x / vw * 2.0 - 1.0) as f32, (1.0 - y / vh * 2.0) as f32];
    let mut d = 0.0f64;
    for i in 0..n {
        if out.len() >= cap {
            return;
        }
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len <= 1e-6 {
            continue;
        }
        let (ux, uy) = (dx / len, dy / len);
        let (nx, ny) = (-uy * half, ux * half);
        let visible = a.0.max(b.0) >= -8.0 && a.0.min(b.0) <= vw + 8.0 && a.1.max(b.1) >= -8.0 && a.1.min(b.1) <= vh + 8.0;
        if visible {
            let mut t = 0.0f64;
            while t < len {
                let k = ((d + t + phase) / DASH).floor();
                // Always make progress, and never step past the end of the segment.
                let end = (((k + 1.0) * DASH) - (d + phase)).max(t + 1e-3).min(len);
                let shade = if (k as i64).rem_euclid(2) == 0 { 0.0 } else { 1.0 };
                let (p0, p1) = ((a.0 + ux * t, a.1 + uy * t), (a.0 + ux * end, a.1 + uy * end));
                let q = [(p0.0 + nx, p0.1 + ny), (p0.0 - nx, p0.1 - ny), (p1.0 + nx, p1.1 + ny), (p1.0 - nx, p1.1 - ny)];
                for idx in [0, 1, 2, 2, 1, 3] {
                    out.push(AntVertex { pos: ndc(q[idx].0, q[idx].1), shade });
                }
                t = end;
                if out.len() >= cap {
                    return;
                }
            }
        }
        d += len;
    }
}

/// Drops points closer than `MIN_STEP` to the last kept one (always keeps the first).
fn decimate(pts: &[(f32, f32)]) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(pts.len().min(4096));
    for &(x, y) in pts {
        let p = (x as f64, y as f64);
        match out.last() {
            Some(l) if (p.0 - l.0).hypot(p.1 - l.1) < MIN_STEP => {}
            _ => out.push(p),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: (f32, f32) = (1000.0, 800.0);

    fn dashes(pts: &[(f32, f32)], phase: f32) -> Vec<AntVertex> {
        let mut v = Vec::new();
        push_dashes(&mut v, pts, phase, 0.5, VIEW, usize::MAX);
        v
    }

    #[test]
    fn a_square_alternates_black_and_white_dashes_of_the_dash_length() {
        let v = dashes(&[(100.0, 100.0), (200.0, 100.0), (200.0, 200.0), (100.0, 200.0)], 0.0);
        assert_eq!(v.len() % 6, 0, "whole quads only");
        // Perimeter 400 px / 4 px dashes = 100 quads; colours alternate.
        assert_eq!(v.len() / 6, 100);
        let shades: Vec<f32> = v.chunks(6).map(|q| q[0].shade).collect();
        assert!(shades.windows(2).all(|w| w[0] != w[1]));
    }

    #[test]
    fn phase_shifts_the_pattern_without_changing_the_count() {
        let sq = [(100.0, 100.0), (200.0, 100.0), (200.0, 200.0), (100.0, 200.0)];
        let a = dashes(&sq, 0.0);
        let b = dashes(&sq, 1.0);
        assert_ne!(a, b);
        // Shifting by one dash length flips every colour.
        let c = dashes(&sq, DASH as f32);
        assert!(a.chunks(6).zip(c.chunks(6)).all(|(x, y)| x[0].shade != y[0].shade));
    }

    #[test]
    fn a_segment_shorter_than_the_minimum_step_does_not_panic_or_loop() {
        // Regression: a sliver at the end of a segment once made `clamp(min > max)` panic.
        let v = dashes(&[(10.0, 10.0), (233.0, 10.0), (233.0, 10.005), (10.0, 10.005)], 3.3);
        assert!(!v.is_empty());
        let v = dashes(&[(0.0, 0.0), (233.00998, 0.0), (233.0, 0.0), (0.0, 0.0)], 0.0);
        assert!(v.len() < 100_000);
    }

    #[test]
    fn offscreen_dashes_are_skipped_but_the_pattern_stays_continuous() {
        // The same line, started far left of the view versus inside it, gives the same dashes in view.
        let inside = dashes(&[(0.0, 50.0), (900.0, 50.0), (900.0, 60.0)], 0.0);
        let shifted = dashes(&[(-2000.0, 50.0), (900.0, 50.0), (900.0, 60.0)], 0.0);
        // 2000 px is a multiple of 2 * DASH, so the colour at x = 0 matches.
        assert_eq!(inside[0].shade, shifted.iter().find(|v| v.pos[0] >= 0.5 / 500.0 - 1.0).unwrap().shade);
    }

    #[test]
    fn the_cap_bounds_the_output() {
        let mut v = Vec::new();
        push_dashes(&mut v, &[(0.0, 0.0), (900.0, 0.0), (900.0, 700.0), (0.0, 700.0)], 0.0, 0.5, VIEW, 600);
        assert!(v.len() <= 606, "got {}", v.len());
    }

    #[test]
    fn a_dense_outline_is_thinned_so_it_costs_per_pixel_not_per_vertex() {
        // 100k points on a 600 px circle (like a pixel-edge outline seen from far away).
        let pts: Vec<(f32, f32)> = (0..100_000)
            .map(|i| {
                let a = i as f32 / 100_000.0 * std::f32::consts::TAU;
                (500.0 + 300.0 * a.cos(), 400.0 + 300.0 * a.sin())
            })
            .collect();
        let t = std::time::Instant::now();
        let v = dashes(&pts, 0.0);
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        // Circumference ~1885 px => about 470 dashes, a few more where the thinned corners bend.
        assert!(v.len() / 6 < 2000, "{} quads", v.len() / 6);
        assert!(ms < 50.0, "{ms} ms");
    }
}
