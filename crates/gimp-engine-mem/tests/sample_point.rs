//! 取樣點:新增 / 移動 / 移除、Undo、跟著影像變換、XCF 往返。

use gimp_engine::{BlendSpace, ColorPickMode, ColorSpace, Command, DocId, Engine, PixelFormat, Rect, Rgba, Rotation, SamplePointId, Size};
use gimp_engine_mem::MemEngine;

fn doc(e: &MemEngine) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w: 20, h: 10 },
        format: PixelFormat::RGBA8,
        color_space: ColorSpace::SRGB,
        blend_space: BlendSpace::Perceptual,
        background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
        resolution: Default::default(),
        unit: Default::default(),
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0]
}

fn points(e: &MemEngine, d: DocId) -> Vec<(i32, i32)> {
    e.document(d).unwrap().sample_points.iter().map(|p| (p.x, p.y)).collect()
}

fn add(e: &MemEngine, d: DocId, x: i32, y: i32) {
    e.execute(Command::AddSamplePoint { doc: d, x, y }).unwrap();
}

#[test]
fn sample_points_are_added_moved_and_removed_with_undo() {
    let e = MemEngine::new();
    let d = doc(&e);
    add(&e, d, 3, 4);
    add(&e, d, 15, 2);
    assert_eq!(points(&e, d), [(3, 4), (15, 2)]);
    // 影像外不能放(`gimp_image_add_sample_point_at_pos` 要求落在影像內)。
    for (x, y) in [(-1, 0), (0, -1), (20, 0), (0, 10)] {
        assert!(e.execute(Command::AddSamplePoint { doc: d, x, y }).is_err(), "{x},{y}");
    }
    let first = e.document(d).unwrap().sample_points[0].id;
    e.execute(Command::MoveSamplePoint { doc: d, id: first, x: 7, y: 8 }).unwrap();
    e.execute(Command::SetSamplePointMode { doc: d, id: first, mode: ColorPickMode::Hsv }).unwrap();
    assert_eq!(e.document(d).unwrap().sample_points[0].pick_mode, ColorPickMode::Hsv);
    assert!(e.execute(Command::MoveSamplePoint { doc: d, id: first, x: 99, y: 0 }).is_err());
    e.execute(Command::RemoveSamplePoint { doc: d, id: first }).unwrap();
    assert_eq!(points(&e, d), [(15, 2)]);
    assert!(e.execute(Command::RemoveSamplePoint { doc: d, id: SamplePointId(999) }).is_err());
    e.undo(d).unwrap();
    assert_eq!(points(&e, d), [(7, 8), (15, 2)]);
}

#[test]
fn sample_points_follow_flip_rotate_and_crop_like_gimp() {
    let e = MemEngine::new();
    let d = doc(&e);
    add(&e, d, 3, 4);
    e.execute(Command::FlipImage { doc: d, horizontal: true }).unwrap();
    assert_eq!(points(&e, d), [(17, 4)], "x becomes width - x");
    e.execute(Command::RotateImage { doc: d, rotation: Rotation::Cw90 }).unwrap();
    assert_eq!(points(&e, d), [(6, 17)], "(height - y, x) with the old height 10");
    // 新畫布 10 × 20:裁掉 x 在 [0, 5) 之外的左邊,點的 x 變 1。
    e.execute(Command::Crop { doc: d, rect: Rect::new(5, 0, 5, 20), delete_pixels: false }).unwrap();
    assert_eq!(points(&e, d), [(1, 17)]);
    // 裁到點的外面:點被移除。
    e.execute(Command::Crop { doc: d, rect: Rect::new(0, 0, 5, 5), delete_pixels: false }).unwrap();
    assert!(points(&e, d).is_empty());
}

#[test]
fn sample_points_survive_an_xcf_round_trip() {
    let e = MemEngine::new();
    let d = doc(&e);
    add(&e, d, 3, 4);
    add(&e, d, 15, 9);
    let second = e.document(d).unwrap().sample_points[1].id;
    e.execute(Command::SetSamplePointMode { doc: d, id: second, mode: ColorPickMode::RgbU8 }).unwrap();
    let path = std::env::temp_dir().join(format!("gimp-rust-samples-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
    let n = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    let _ = std::fs::remove_file(&path);
    let info = e.document(n).unwrap();
    assert_eq!(info.sample_points.iter().map(|p| (p.x, p.y, p.pick_mode)).collect::<Vec<_>>(), [(3, 4, ColorPickMode::Pixel), (15, 9, ColorPickMode::RgbU8)]);
}
