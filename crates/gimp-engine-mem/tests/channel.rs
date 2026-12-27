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

#[test]
fn a_visible_channel_tints_the_display_but_not_the_flattened_image() {
    use gimp_engine::render::{DisplayFormat, RenderRequest, TilePixels};
    let e = MemEngine::new();
    let d = doc(&e);
    select(&e, d, SelectionShape::Rect(Rect::new(0, 0, 10, 10)));
    e.execute(Command::SaveSelectionToChannel { doc: d }).unwrap();
    let ch = e.document(d).unwrap().channels[0].id;
    let flat = |e: &MemEngine| e.flatten(d).unwrap().data[..4].to_vec();
    // 顯示分塊(BGRA)在第 x 欄第 0 列的像素,轉成 RGBA 方便讀。
    let shown = |e: &MemEngine, x: usize| {
        let request = RenderRequest { doc: d, level: 0, region: Rect::new(0, 0, 20, 10), output: ColorSpace::SRGB, format: DisplayFormat::Bgra8, prefer_gpu: false, include_pending: false };
        let batch = e.render_tiles(&request, &[]).unwrap();
        let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("CPU pixels") };
        [data[x * 4 + 2], data[x * 4 + 1], data[x * 4], data[x * 4 + 3]]
    };
    // 預設不可見:顯示與合併相同(白底)。
    assert_eq!(shown(&e, 0), [255, 255, 255, 255]);
    // 紅色、50%、蓋在未選取處(show_masked):x < 10 是選取內 → 不變;x >= 10 → 白與紅約各半(alpha 128/255)。
    e.execute(Command::SetChannelProps { doc: d, channel: ch, visible: Some(true), color: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 0.5 }), show_masked: Some(true) }).unwrap();
    assert_eq!(shown(&e, 0), [255, 255, 255, 255]);
    assert_eq!(shown(&e, 15), [255, 127, 127, 255]);
    // 不是 show_masked:蓋在選取處。
    e.execute(Command::SetChannelProps { doc: d, channel: ch, visible: None, color: None, show_masked: Some(false) }).unwrap();
    assert_eq!(shown(&e, 0), [255, 127, 127, 255]);
    assert_eq!(shown(&e, 15), [255, 255, 255, 255]);
    // 匯出用的 flatten 不含通道。
    assert_eq!(flat(&e), vec![255, 255, 255, 255]);
}

fn paint(e: &MemEngine, d: DocId, at: (f32, f32), color: Rgba, erase: bool) {
    use gimp_engine::command::{BrushSettings, StrokeSample};
    let layer = e.document(d).unwrap().layers[0].id;
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 4.0, hardness: 1.0, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color, erase };
    let mut tx = e.transaction(d, "Dot").unwrap();
    tx.execute(Command::StrokeBegin { doc: d, layer, brush }).unwrap();
    tx.execute(Command::StrokeSegment { doc: d, samples: vec![StrokeSample { pos: at, pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 }] }).unwrap();
    tx.execute(Command::StrokeEnd { doc: d }).unwrap();
    tx.commit().unwrap();
}

#[test]
fn quick_mask_turns_the_selection_into_a_paintable_channel_and_back() {
    const WHITE: Rgba = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let e = MemEngine::new();
    let d = doc(&e);
    let pixel_before = e.flatten(d).unwrap().data;
    select(&e, d, SelectionShape::Rect(Rect::new(2, 2, 4, 4)));
    e.execute(Command::SetQuickMask { doc: d, enabled: true }).unwrap();
    let info = e.document(d).unwrap();
    assert!(info.quick_mask);
    assert_eq!(info.selection_bounds, None, "the selection moves into the channel");
    let c = &info.channels[0];
    assert_eq!(c.name, "Quick Mask");
    assert!(c.visible && c.show_masked);
    assert_eq!((c.color.r, c.color.a), (1.0, 0.5), "red, 50%");
    assert_eq!(info.active_channel, Some(c.id));
    // 白色畫進通道 = 加入選取;橡皮擦 = 移除。
    paint(&e, d, (12.0, 5.0), WHITE, false);
    paint(&e, d, (3.0, 3.0), WHITE, true);
    assert_eq!(e.flatten(d).unwrap().data, pixel_before, "painting on the channel leaves the layer alone");
    // 關閉:通道變成選取範圍,通道消失,編輯目標回到圖層。
    e.execute(Command::SetQuickMask { doc: d, enabled: false }).unwrap();
    let info = e.document(d).unwrap();
    assert!(!info.quick_mask && info.channels.is_empty() && info.active_channel.is_none());
    let b = info.selection_bounds.expect("a selection came back");
    assert!(b.x + b.w as i32 > 12, "the painted dab is selected: {b:?}");
    select(&e, d, SelectionShape::None);
    // Undo 逐步回到原狀。
    e.undo(d).unwrap();
    e.undo(d).unwrap();
    assert!(e.document(d).unwrap().quick_mask);
}

#[test]
fn an_inverted_quick_mask_marks_the_selected_area() {
    let e = MemEngine::new();
    let d = doc(&e);
    select(&e, d, SelectionShape::Rect(Rect::new(0, 0, 10, 10)));
    e.execute(Command::SetQuickMaskInverted { doc: d, inverted: true }).unwrap();
    e.execute(Command::SetQuickMask { doc: d, enabled: true }).unwrap();
    // 通道是反相的選取(未選取處為滿值),關閉時再反相回來。
    e.execute(Command::SetQuickMask { doc: d, enabled: false }).unwrap();
    assert_eq!(bounds(&e, d), Some(Rect::new(0, 0, 10, 10)));
}

#[test]
fn channels_keep_their_look_and_edit_target_in_xcf_and_fill_works() {
    let e = MemEngine::new();
    let d = doc(&e);
    select(&e, d, SelectionShape::Rect(Rect::new(1, 1, 6, 3)));
    e.execute(Command::SaveSelectionToChannel { doc: d }).unwrap();
    let ch = e.document(d).unwrap().channels[0].id;
    e.execute(Command::SetChannelProps { doc: d, channel: ch, visible: Some(true), color: Some(Rgba { r: 0.0, g: 0.0, b: 1.0, a: 0.25 }), show_masked: Some(false) }).unwrap();
    e.execute(Command::SetActiveChannel { doc: d, channel: Some(ch) }).unwrap();
    // 填色只動選取內:選取 (1,1,6,3) 內填 0 → 通道在那裡變空。
    e.execute(Command::FillChannel { doc: d, channel: ch, value: 0 }).unwrap();
    select(&e, d, SelectionShape::FromChannel(ch));
    assert_eq!(bounds(&e, d), None, "the channel was emptied inside the selection");
    // 重新做一個:先 Undo 回到有內容的通道,存檔再開。
    e.undo(d).unwrap();
    e.undo(d).unwrap();
    let path = std::env::temp_dir().join(format!("gimp-rust-channel-look-{}.xcf", std::process::id()));
    e.execute(Command::SaveDocument { doc: d, path: path.clone() }).unwrap();
    let n = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    std::fs::remove_file(&path).ok();
    let info = e.document(n).unwrap();
    let c = &info.channels[0];
    assert!(c.visible && !c.show_masked);
    assert_eq!((c.color.r, c.color.g, c.color.b), (0.0, 0.0, 1.0));
    assert!((c.color.a - 0.25).abs() < 0.005, "opacity {}", c.color.a);
    assert_eq!(info.active_channel, Some(c.id));
}

#[test]
fn fill_and_gradient_paint_the_active_channel() {
    let e = MemEngine::new();
    let d = doc(&e);
    select(&e, d, SelectionShape::Rect(Rect::new(0, 0, 4, 4)));
    e.execute(Command::SaveSelectionToChannel { doc: d }).unwrap();
    let ch = e.document(d).unwrap().channels[0].id;
    let layer = e.document(d).unwrap().layers[0].id;
    e.execute(Command::SetActiveChannel { doc: d, channel: Some(ch) }).unwrap();
    // A black fill with the channel as the target empties it (the layer's pixels stay as they were).
    let before = e.flatten(d).unwrap().data;
    e.execute(Command::Fill { doc: d, layer, color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 } }).unwrap();
    assert_eq!(e.flatten(d).unwrap().data, before, "the layer was not painted");
    select(&e, d, SelectionShape::FromChannel(ch));
    assert_eq!(bounds(&e, d), None, "the channel was emptied by the fill");
}
