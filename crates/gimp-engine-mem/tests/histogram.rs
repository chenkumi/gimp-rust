//! 色階分佈圖:各色版的格、Alpha 加權、選取範圍限制、統計值(GIMP `gimphistogram.c` 的定義)。

use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Rect, Rgba, Size};
use gimp_engine_mem::{HistogramChannel as Ch, MemEngine};

fn doc(e: &MemEngine, color: Rgba) -> (gimp_engine::DocId, gimp_engine::LayerId) {
    let d = e
        .execute(Command::NewDocument {
            size: Size { w: 8, h: 4 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: Some(color),
            resolution: Default::default(),
            unit: Default::default(),
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    (d, e.document(d).unwrap().layers[0].id)
}

#[test]
fn a_flat_red_layer_fills_one_bin_per_channel() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
    let h = e.histogram(d, l).unwrap();
    assert_eq!(h.value(Ch::Value, 255), 32.0);
    assert_eq!(h.value(Ch::Red, 255), 32.0);
    assert_eq!(h.value(Ch::Green, 0), 32.0);
    assert_eq!(h.value(Ch::Alpha, 255), 32.0);
    // Luminance 是線性的 Y:0.2126 × 255 ≈ 54。
    assert_eq!(h.value(Ch::Luminance, 54), 32.0);
    assert_eq!(h.maximum(Ch::Value), 32.0);
    assert_eq!(h.count(Ch::Value, 0, 255), 32.0);
    assert_eq!(h.count(Ch::Rgb, 0, 255), 96.0, "RGB adds the three channels");
    assert_eq!(h.mean(Ch::Value, 0, 255), 1.0);
    assert_eq!(h.mean(Ch::Green, 0, 255), 0.0);
    assert_eq!(h.median(Ch::Red, 0, 255), 1.0);
    assert_eq!(h.std_dev(Ch::Red, 0, 255), 0.0);
    // Rgb 在一格的值是三色版的最小值:紅 32、綠 0 → 0。
    assert_eq!(h.value(Ch::Rgb, 255), 0.0);
}

#[test]
fn colour_channels_are_weighted_by_alpha_but_alpha_is_not() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.5 });
    let h = e.histogram(d, l).unwrap();
    let a = (0.5f64 * 255.0).round();
    assert_eq!(h.value(Ch::Alpha, a as usize), 32.0);
    let w = 32.0 * a / 255.0;
    assert!((h.value(Ch::Value, 255) - w).abs() < 1e-9);
}

#[test]
fn only_the_selection_counts_and_its_value_is_the_weight() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(1, 1, 2, 2)) }).unwrap();
    let h = e.histogram(d, l).unwrap();
    assert_eq!(h.value(Ch::Blue, 255), 4.0);
    assert_eq!(h.count(Ch::Value, 0, 255), 4.0);
}
