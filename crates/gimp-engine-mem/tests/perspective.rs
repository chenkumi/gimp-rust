//! 透視變形(`gimpdrawable-transform.c`):矩陣的第 7、8 個參數是透視列。

use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, Interpolation, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn a_perspective_transform_narrows_the_far_side_and_is_one_step() {
    let e = MemEngine::new();
    let created = e
        .execute(Command::NewDocument {
            size: Size { w: 40, h: 40 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap();
    let doc = created.created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    // 沒有 alpha 的圖層空出來的地方會填背景色(同 GIMP),這裡要看的是透明。
    e.execute(Command::AddAlphaChannel { doc, layer }).unwrap();
    // w = 1 + y / 40:下緣(y = 40)的 w = 2,寬高都減半。
    let matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0 / 40.0];
    e.execute(Command::Transform { doc, layer, matrix, interpolation: Interpolation::None, resize: Default::default() }).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!((info.layers[0].size.w, info.layers[0].size.h), (40, 20));
    let pixels = e.flatten(doc).unwrap().data;
    let alpha = |x: usize, y: usize| pixels[(y * 40 + x) * 4 + 3];
    assert_eq!((alpha(35, 1), alpha(35, 18), alpha(10, 18)), (255, 0, 255), "the far side is half as wide");
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().layers[0].size.h, 40);
    // 部分越過地平線時裁切後照畫(見 `transform_horizon.rs`)。
    let through = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -1.0 / 20.0];
    assert!(e.execute(Command::Transform { doc, layer, matrix: through, interpolation: Interpolation::None, resize: Default::default() }).is_ok());
}
