//! 鎖住介面中「不靠實作也能檢查」的契約。介面一旦改動,這些測試會提醒作者這是行為變更。

use gimp_engine::*;

fn doc(history: u64, saved: Option<u64>, revision: u64) -> DocumentInfo {
    DocumentInfo {
        has_hidden_profile: false,
        colormap: None,
        comment: String::new(),
        id: DocId(1),
        name: "t".into(),
        size: Size { w: 8, h: 8 },
        format: PixelFormat::RGBA8,
        color_space: ColorSpace::SRGB,
        icc_profile: None,
        simulation: Default::default(),
        blend_space: BlendSpace::Perceptual,
        layers: vec![],
        channels: vec![],
        active_channel: None,
        paths: vec![],
        active_path: None,
        sample_points: vec![],
        quick_mask: false,
        quick_mask_inverted: false,
        active_layer: None,
        selection_bounds: None,
        revision: Revision(revision),
        history: HistoryId(history),
        saved_history: saved.map(HistoryId),
        guides: vec![],
        grid: Default::default(),
        resolution: Default::default(),
        unit: Default::default(),
    }
}

#[test]
fn dirty_follows_history_not_revision() {
    // 從未存檔 = 有未存檔內容。
    assert!(doc(0, None, 0).is_dirty());
    // 存檔當下乾淨。
    assert!(!doc(3, Some(3), 7).is_dirty());
    // 存檔後畫一筆:歷史前進,變髒。
    assert!(doc(4, Some(3), 8).is_dirty());
    // 再 Undo 回存檔狀態:revision 仍增加(9),但歷史回到 3,恢復乾淨。
    assert!(!doc(3, Some(3), 9).is_dirty());
}

#[test]
fn pixel_format_sizes() {
    assert_eq!(PixelFormat::GRAY8.bytes_per_pixel(), 1);
    assert_eq!(PixelFormat::RGBA8.bytes_per_pixel(), 4);
    assert_eq!(PixelFormat::RGBA16.bytes_per_pixel(), 8);
    assert_eq!(PixelFormat::RGBA_F32.bytes_per_pixel(), 16);
}

#[test]
fn event_delivery_policy() {
    let region = Rect::new(0, 0, 4, 4);
    let px = EngineEvent::PixelsChanged { doc: DocId(1), revision: Revision(2), region };
    assert_eq!(px.delivery(), Delivery::CoalescePerDoc);
    assert_eq!(EngineEvent::PreviewChanged { doc: DocId(1), region }.delivery(), Delivery::CoalescePerDoc);
    assert_eq!(EngineEvent::DocumentClosed(DocId(1)).delivery(), Delivery::Guaranteed);
    assert_eq!(EngineEvent::Resync { doc: None }.delivery(), Delivery::Guaranteed);

    let task = |state| EngineEvent::TaskChanged { task: TaskId(1), doc: None, state, fraction: 0.5, label: String::new() };
    assert_eq!(task(TaskState::Running).delivery(), Delivery::LatestOnly);
    // 結束狀態一定要送達,否則 UI 的進度條會永遠停著。
    for done in [TaskState::Completed, TaskState::Cancelled, TaskState::Failed] {
        assert_eq!(task(done).delivery(), Delivery::Guaranteed);
    }
}

#[test]
fn undo_labels() {
    let step = |i, l: &str| undo::HistoryStep { id: HistoryId(i), label: l.into() };
    let mut s = UndoState { steps: vec![step(1, "Fill"), step(2, "Gaussian Blur")], current: 2, current_id: HistoryId(2), initial_id: HistoryId(0) };
    assert!(s.can_undo() && !s.can_redo());
    assert_eq!(s.undo_label(), Some("Gaussian Blur"));
    s.current = 0;
    assert!(!s.can_undo() && s.can_redo());
    assert_eq!(s.redo_label(), Some("Fill"));
}

#[test]
fn halo_helper_for_neighbourhood_filters() {
    // 高斯模糊算 256×256 的分塊,半徑 5 → 需要向外多讀 15px,否則分塊交界會有接縫。
    let out = Rect::new(256, 256, 256, 256);
    assert_eq!(out.inflate(15), Rect::new(241, 241, 286, 286));
}

/// 編譯期檢查:所有擴充點 trait 都必須能當 `dyn` 使用,否則前端與外掛宿主無法持有它們。
#[allow(dead_code)]
fn traits_are_object_safe(
    _: &dyn Engine,
    _: &dyn FileFormat,
    _: &dyn Procedure,
    _: &dyn extension::PluginHost,
    _: &dyn extension::ImageAccess,
    _: Box<dyn Transaction>,
    _: Box<dyn TaskHandle>,
) {
}

/// `Engine` 要能跨執行緒共享(UI 執行緒與外掛宿主執行緒同時使用)。
#[allow(dead_code)]
fn engine_is_shareable(e: std::sync::Arc<dyn Engine>) {
    fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn Engine>();
    let _ = e;
}
/// Mandala 與 Tiling 對稱的複本位置(`gimpsymmetry-mandala.c` / `-tiling.c`)。
#[test]
fn mandala_and_tiling_copies_follow_gimp() {
    use gimp_engine::command::{Mandala, Mirror, Tiling};
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9;
    // 4 份:每份轉 -90°。
    let m = Mirror { mandala: Some(Mandala { size: 4, kaleidoscope: false }), ..Default::default() };
    let c = m.copies((60.0, 50.0), (50.0, 50.0), (100.0, 100.0));
    assert!(near(c[1].1, (50.0, 40.0)) && near(c[2].1, (40.0, 50.0)) && near(c[3].1, (50.0, 60.0)), "{c:?}");
    assert_eq!(c[1].2, (90.0, false));
    // 反射:2 份時第 1 份是對目前這一份中線鏡射後再轉。
    let m = Mirror { mandala: Some(Mandala { size: 2, kaleidoscope: true }), ..Default::default() };
    let c = m.copies((60.0, 55.0), (50.0, 50.0), (100.0, 100.0));
    assert!(near(c[1].1, (60.0, 45.0)) && c[1].2.1, "{c:?}");
    // 平鋪:落筆點對間距取餘數起鋪,超出圖層一格為止。
    let t = Tiling { interval_x: 50.0, interval_y: 50.0, ..Default::default() };
    let c = Mirror { tiling: Some(t), ..Default::default() }.copies((10.0, 20.0), (0.0, 0.0), (100.0, 100.0));
    assert!(c.iter().any(|c| near(c.1, (10.0, 20.0))) && c.iter().any(|c| near(c.1, (60.0, 70.0))));
    assert_eq!(c.len(), 16);
}
