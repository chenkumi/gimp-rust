//! 浮動選取保持作用中,並以自己的模式錨定。(剪貼簿是整個行程共用的,所以與 `clipboard.rs` 分開。)

use gimp_engine::command::LayerPatch;
use gimp_engine::{BlendMode, BlendSpace, ColorSpace, Command, Engine, PixelFormat, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn a_floating_layer_keeps_the_focus_and_anchors_with_its_mode() {
    let e = MemEngine::new();
    let gray = Rgba { r: 128.0 / 255.0, g: 128.0 / 255.0, b: 128.0 / 255.0, a: 1.0 };
    let d = e
        .execute(Command::NewDocument {
            size: Size { w: 8, h: 8 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(gray),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let bottom = e.document(d).unwrap().layers[0].id;
    e.execute(Command::Copy { doc: d, layer: bottom }).unwrap();
    e.execute(Command::Paste { doc: d, floating: true, in_place: true }).unwrap();
    let float = e.document(d).unwrap().active_layer.unwrap();
    e.execute(Command::SetActiveLayer { doc: d, layer: bottom }).unwrap();
    assert_eq!(e.document(d).unwrap().active_layer, Some(float), "the floating selection stays active");
    e.execute(Command::SetLayer { doc: d, layer: float, patch: LayerPatch { blend: Some(BlendMode::Multiply), ..Default::default() } }).unwrap();
    e.execute(Command::AnchorFloating { doc: d }).unwrap();
    // 線性光相乘:0.2158² → 編碼 61。
    assert_eq!(e.flatten(d).unwrap().data[..4], [61, 61, 61, 255]);
}
