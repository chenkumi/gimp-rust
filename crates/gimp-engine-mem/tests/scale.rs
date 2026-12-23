//! 影像與圖層縮放(`gimp_image_scale`、`gimp_item_scale_by_origin`)。

use gimp_engine::*;
use gimp_engine_mem::MemEngine;

fn new_doc(e: &MemEngine) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w: 100, h: 80 },
        format: PixelFormat::RGBA8,
        color_space: ColorSpace::SRGB,
        blend_space: BlendSpace::Linear,
        background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }),
        resolution: Resolution::default(),
        unit: Unit::Pixel,
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0]
}

#[test]
fn image_and_layer_scale() {
    let e = MemEngine::new();
    let doc = new_doc(&e);
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::AddGuide { doc, orientation: Orientation::Vertical, position: 51 }).unwrap();

    e.execute(Command::ScaleImage { doc, size: Size { w: 50, h: 40 }, interpolation: Interpolation::Linear }).unwrap();
    let d = e.document(doc).unwrap();
    assert_eq!(d.size, Size { w: 50, h: 40 });
    assert_eq!((d.layers[0].size, d.layers[0].offset), (Size { w: 50, h: 40 }, Point { x: 0, y: 0 }));
    assert_eq!(d.guides[0].position, 25, "integer division");

    // 中心不動:(50 - 21) / 2 = 14.5,朝零截斷。
    e.execute(Command::ScaleLayer { doc, layer, size: Size { w: 21, h: 40 }, interpolation: Interpolation::Cubic }).unwrap();
    let d = e.document(doc).unwrap();
    assert_eq!((d.layers[0].size, d.layers[0].offset), (Size { w: 21, h: 40 }, Point { x: 14, y: 0 }));

    e.undo(doc).unwrap();
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().size, Size { w: 100, h: 80 });
}
