//! 復原歷史超過記憶體上限時丟最舊的步驟,但至少留 5 步。

use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn old_steps_are_dropped_over_the_limit() {
    let e = MemEngine::new();
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 256, h: 256 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(white), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    let fill = |v: f32| e.execute(Command::Fill { doc, layer, color: Rgba { r: v, g: v, b: v, a: 1.0 } }).unwrap();
    for i in 0..8 {
        fill(i as f32 / 10.0);
    }
    assert_eq!(e.undo_state(doc).unwrap().steps.len(), 8);

    // 一步是一個分塊(256 KiB):上限小於 5 步時仍留 5 步。
    e.set_undo_size(1);
    fill(0.95);
    assert_eq!(e.undo_state(doc).unwrap().steps.len(), 5);
    e.set_undo_size(6 * 256 * 1024);
    for i in 0..4 {
        fill(i as f32 / 7.0);
    }
    assert_eq!(e.undo_state(doc).unwrap().steps.len(), 6);

    // 退到最舊的一步,像素是當時的內容,再退沒有作用。
    for _ in 0..6 {
        e.undo(doc).unwrap();
    }
    let oldest = e.flatten(doc).unwrap().data[..4].to_vec();
    e.undo(doc).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data[..4], oldest[..]);
    assert_ne!(oldest, [255, 255, 255, 255]);
}
