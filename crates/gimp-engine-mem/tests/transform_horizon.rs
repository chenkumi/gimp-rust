//! 透視變形越過地平線:沿近平面裁切後照畫(`gimp_transform_polygon`)。

use gimp_engine::command::{Interpolation, TransformResize};
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn a_perspective_past_the_horizon_is_clipped() {
    let e = MemEngine::new();
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 40, h: 40 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(red), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    let run = |g: f32, resize| e.execute(Command::Transform { doc, layer, matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0, g, 0.0], interpolation: Interpolation::None, resize });
    assert!(run(-0.04, TransformResize::Crop).is_err(), "cropping needs all four corners");
    // w = 1 − 0.04x:右邊的兩角在地平線後面。
    run(-0.04, TransformResize::Adjust).unwrap();
    let info = e.document(doc).unwrap().layers[0].clone();
    assert!(info.size.w > 1000, "stretches toward the near plane: {}", info.size.w);
    let flat = e.flatten(doc).unwrap();
    assert_eq!(&flat.data[(5 * 40 + 5) * 4..][..4], &[255, 0, 0, 255]);
}
