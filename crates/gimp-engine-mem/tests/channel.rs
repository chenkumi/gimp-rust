//! 自訂通道:Save to Channel、Channel to Selection、刪除、Undo、跟著影像幾何運算、XCF 往返。

use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, PixelFormat, Point, Rect, Rgba, Size};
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

fn select(e: &MemEngine, d: DocId, shape: SelectionShape) {
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape }).unwrap();
}

fn bounds(e: &MemEngine, d: DocId) -> Option<Rect> {
    e.document(d).unwrap().selection_bounds
}

#[test]
fn a_saved_channel_restores_the_selection_and_follows_the_image() {
    let e = MemEngine::new();
    let d = doc(&e);
    select(&e, d, SelectionShape::Rect(Rect::new(2, 3, 5, 4)));
    e.execute(Command::SaveSelectionToChannel { doc: d }).unwrap();
    select(&e, d, SelectionShape::None);
    let channels = e.document(d).unwrap().channels.clone();
    assert_eq!(channels.len(), 1);
    assert_eq!(channels[0].name, "Selection Mask copy");
    let id = channels[0].id;
    select(&e, d, SelectionShape::FromChannel(id));
    assert_eq!(bounds(&e, d), Some(Rect::new(2, 3, 5, 4)));
    // 加到另一個選取、再用 Intersect 取交集:Channel to Selection 走一般的選取運算。
    e.execute(Command::Select { doc: d, op: SelectionOp::Intersect, shape: SelectionShape::Rect(Rect::new(0, 0, 4, 5)) }).unwrap();
    assert_eq!(bounds(&e, d), Some(Rect::new(2, 3, 2, 2)));
    // 影像幾何運算:翻轉、加大畫布,通道跟著選取範圍一起動。
    e.execute(Command::FlipImage { doc: d, horizontal: true }).unwrap();
    e.execute(Command::ResizeCanvas { doc: d, size: Size { w: 30, h: 14 }, offset: Point { x: 4, y: 2 } }).unwrap();
    select(&e, d, SelectionShape::FromChannel(id));
    // 水平翻轉:x 2..7 → 13..18;畫布位移 (4, 2)。
    assert_eq!(bounds(&e, d), Some(Rect::new(17, 5, 5, 4)));
    // 刪除與 Undo。
    e.execute(Command::DeleteChannel { doc: d, channel: id }).unwrap();
    assert!(e.document(d).unwrap().channels.is_empty());
    assert!(e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::FromChannel(id) }).is_err());
    e.undo(d).unwrap();
    assert_eq!(e.document(d).unwrap().channels.len(), 1);
}

#[test]
fn channels_survive_an_xcf_round_trip_but_the_selection_is_not_one() {
    let e = MemEngine::new();
    let d = doc(&e);
    select(&e, d, SelectionShape::Rect(Rect::new(1, 1, 6, 3)));
    e.execute(Command::SaveSelectionToChannel { doc: d }).unwrap();
    let path = std::env::temp_dir().join(format!("gimp-rust-channel-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
    let n = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    std::fs::remove_file(&path).ok();
    let info = e.document(n).unwrap();
    assert_eq!(info.channels.len(), 1);
    assert_eq!(info.channels[0].name, "Selection Mask copy");
    assert!(info.selection_bounds.is_none(), "the document's selection is not saved");
    select(&e, n, SelectionShape::FromChannel(info.channels[0].id));
    assert_eq!(bounds(&e, n), Some(Rect::new(1, 1, 6, 3)));
}

#[test]
fn channels_can_be_renamed_and_duplicated() {
    let e = MemEngine::new();
    let d = doc(&e);
    select(&e, d, SelectionShape::Rect(Rect::new(1, 1, 4, 4)));
    e.execute(Command::SaveSelectionToChannel { doc: d }).unwrap();
    e.execute(Command::SaveSelectionToChannel { doc: d }).unwrap();
    let first = e.document(d).unwrap().channels[0].id;
    assert!(e.execute(Command::RenameChannel { doc: d, channel: first, name: "  ".into() }).is_err());
    e.execute(Command::RenameChannel { doc: d, channel: first, name: "Sky".into() }).unwrap();
    e.execute(Command::DuplicateChannel { doc: d, channel: first }).unwrap();
    let info = e.document(d).unwrap();
    let names: Vec<_> = info.channels.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Sky", "Sky copy", "Selection Mask copy"], "the copy sits right after its original");
    select(&e, d, SelectionShape::None);
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::FromChannel(info.channels[1].id) }).unwrap();
    assert_eq!(bounds(&e, d), Some(Rect::new(1, 1, 4, 4)));
    for _ in 0..3 {
        e.undo(d).unwrap(); // Channel to Selection, Select None, Duplicate Channel
    }
    assert_eq!(e.document(d).unwrap().channels.len(), 2);
}
