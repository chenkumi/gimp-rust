//! 圖樣填充:對齊影像原點平鋪、受選取與不透明度限制、相似色區域。

use std::sync::Arc;

use gimp_engine::command::{SelectionOp, SelectionShape, WandOptions};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, Pattern, PixelFormat, Point, Rect, Rgba, Size};
use gimp_engine_mem::MemEngine;

fn doc(e: &MemEngine) -> (DocId, LayerId) {
    let d = e
        .execute(Command::NewDocument {
            size: Size { w: 6, h: 4 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
            resolution: Default::default(),
            unit: Default::default(),
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    (d, e.document(d).unwrap().active_layer.unwrap())
}

/// 2 × 2:左上黑、右上紅、左下綠、右下藍。
fn pattern() -> Arc<Pattern> {
    let rgba = vec![0, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255];
    Arc::new(Pattern { name: "t".into(), w: 2, h: 2, rgba })
}

fn px(e: &MemEngine, d: DocId, l: LayerId, x: i32, y: i32) -> [u8; 4] {
    let (b, _) = e.read_layer(d, l, Rect::new(x, y, 1, 1)).unwrap();
    [b.data[0], b.data[1], b.data[2], b.data[3]]
}

#[test]
fn the_pattern_tiles_from_the_image_origin_inside_the_selection() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(1, 1, 4, 2)) }).unwrap();
    e.execute(Command::PatternFill { doc: d, layer: l, at: None, also: Vec::new(), pattern: pattern(), opacity: 1.0, options: WandOptions::default(), mode: Default::default(), border: None }).unwrap();
    // (1,1) 是圖樣的 (1,1) = 藍;(2,1) 是 (0,1) = 綠;(3,2) 是 (1,0) = 紅;選取外保持白色。
    assert_eq!(px(&e, d, l, 1, 1), [0, 0, 255, 255]);
    assert_eq!(px(&e, d, l, 2, 1), [0, 255, 0, 255]);
    assert_eq!(px(&e, d, l, 3, 2), [255, 0, 0, 255]);
    assert_eq!(px(&e, d, l, 4, 2), [0, 0, 0, 255]);
    assert_eq!(px(&e, d, l, 0, 0), [255, 255, 255, 255]);
    assert_eq!(px(&e, d, l, 5, 3), [255, 255, 255, 255]);
    assert_eq!(e.undo_state(d).unwrap().steps.last().unwrap().label, "Fill with Pattern");
}

#[test]
fn opacity_scales_the_pattern_and_a_click_fills_the_similar_area() {
    let e = MemEngine::new();
    let (d, l) = doc(&e);
    e.execute(Command::PatternFill { doc: d, layer: l, at: Some(Point { x: 0, y: 0 }), also: Vec::new(), pattern: pattern(), opacity: 0.5, options: WandOptions::default(), mode: Default::default(), border: None }).unwrap();
    // 整張都是白,所以相似色區域是全圖;黑色的一半不透明度疊在白上是灰。
    let grey = px(&e, d, l, 0, 0);
    assert!((grey[0] as i32 - 128).abs() <= 1 && grey[3] == 255, "{grey:?}");
    let half_blue = px(&e, d, l, 1, 1);
    assert!((half_blue[0] as i32 - 128).abs() <= 1 && half_blue[2] == 255, "{half_blue:?}");
}
