//! 整張影像的任意矩陣變形(`gimp_image_transform`)。

use gimp_engine::command::{Interpolation, TransformResize};
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, Orientation, PixelFormat, Rect, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn the_canvas_layers_and_guides_follow_the_matrix() {
    let e = MemEngine::new();
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 40, h: 20 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(red), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    e.execute(Command::AddGuide { doc, orientation: Orientation::Vertical, position: 10 }).unwrap();
    let run = |resize| e.execute(Command::TransformImage { doc, matrix: [2.0, 0.0, 0.0, 2.0, 5.0, 0.0, 0.0, 0.0], interpolation: Interpolation::None, resize });
    run(TransformResize::Adjust).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!(info.size, Size { w: 80, h: 40 });
    assert_eq!((info.layers[0].offset.x, info.layers[0].size.w), (0, 80));
    assert_eq!(info.guides[0].position, 20);
    e.undo(doc).unwrap();
    run(TransformResize::Clip).unwrap();
    let info = e.document(doc).unwrap();
    assert_eq!(info.size, Size { w: 40, h: 20 });
    // 圖層照樣取外框,超出畫布的部分保留。
    assert_eq!(Rect::new(info.layers[0].offset.x, info.layers[0].offset.y, info.layers[0].size.w, info.layers[0].size.h), Rect::new(5, 0, 80, 40));
    assert_eq!(info.guides[0].position, 25);
}
