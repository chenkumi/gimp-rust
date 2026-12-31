//! 垂直切片測試:用**真實實作**驗證介面草案 v2 的契約。

use gimp_engine::{Interpolation, LayerId, Point};
use gimp_engine::render::TilePixels;
use std::time::Duration;

use gimp_engine::command::{BrushSettings, LayerPatch, LayerPosition, StrokeSample};
use gimp_engine::render::{RenderRequest, TileVersion};
use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{
    BlendMode, BlendSpace, ColorSpace, Command, DisplayFormat, DocId, Engine, EngineError, EngineEvent, LayerKind,
    PixelFormat, ProcedureCall, Rect, Rgba, Size, SubscribeOptions, TaskState, Value,
};
use gimp_engine_mem::MemEngine;

fn new_doc(e: &MemEngine, w: u32, h: u32, bg: Option<Rgba>) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w, h },
        format: PixelFormat::RGBA8,
        color_space: ColorSpace::SRGB,
        blend_space: BlendSpace::Perceptual,
        background: bg,
        resolution: Default::default(),
        unit: Default::default(),
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0]
}

const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
const BLUE: Rgba = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };

fn req(doc: DocId, level: u8, w: u32, h: u32) -> RenderRequest {
    RenderRequest {
        doc,
        level,
        region: Rect::new(0, 0, w, h),
        output: ColorSpace::SRGB,
        format: DisplayFormat::Bgra8,
        prefer_gpu: false,
        include_pending: false,
    }
}

fn blur(doc: DocId, layer: gimp_engine::LayerId, radius: f64) -> Command {
    let mut call = ProcedureCall::new("gimp:gaussian-blur");
    call.args.push(("radius".into(), Value::Float(radius)));
    Command::ApplyFilter { doc, layer, filter: call, region: None }
}

#[test]
fn dirty_follows_history_across_undo() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 64, 64, Some(RED));
    // 新文件:乾淨與否看 saved_history。未存過 = 髒(對齊 GIMP:新文件關閉會問)。
    let d0 = e.document(doc).unwrap();
    let layer = d0.layers[0].id;
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    let d1 = e.document(doc).unwrap();
    assert!(d1.revision > d0.revision);
    assert_ne!(d1.history, d0.history);
    e.undo(doc).unwrap();
    let d2 = e.document(doc).unwrap();
    // revision 只增不減(讓快取失效用),history 回到起點。
    assert!(d2.revision > d1.revision);
    assert_eq!(d2.history, d0.history);
}

#[test]
fn undo_restores_exact_pixels_and_redo_replays() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 300, 300, Some(RED));
    let layer = e.document(doc).unwrap().layers[0].id;
    let before = e.flatten(doc).unwrap();
    e.execute(blur(doc, layer, 9.0)).unwrap();
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    let after = e.flatten(doc).unwrap();
    assert_ne!(before.data, after.data);
    e.undo(doc).unwrap();
    e.undo(doc).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data, before.data, "pixels must be bit-identical after two undos");
    e.redo(doc).unwrap();
    e.redo(doc).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data, after.data);
    let us = e.undo_state(doc).unwrap();
    assert_eq!(us.steps.len(), 2);
    assert_eq!(us.current, 2);
}

#[test]
fn new_command_after_undo_drops_redo_branch() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 32, 32, Some(RED));
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    e.undo(doc).unwrap();
    e.execute(Command::Fill { doc, layer, color: Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 } }).unwrap();
    let us = e.undo_state(doc).unwrap();
    assert_eq!(us.steps.len(), 1);
    e.redo(doc).unwrap(); // 沒有可重做的,不應出錯也不應改變
    assert_eq!(e.undo_state(doc).unwrap().current, 1);
}

#[test]
fn second_transaction_is_rejected_not_blocked() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 16, 16, None);
    let tx = e.transaction(doc, "A").unwrap();
    let t0 = std::time::Instant::now();
    let second = e.transaction(doc, "B");
    assert!(matches!(second, Err(EngineError::DocumentBusy(d)) if d == doc));
    assert!(t0.elapsed() < Duration::from_millis(50), "must return immediately, never block");
    // 隱含單命令交易也一樣被擋。
    let layer = e.document(doc).unwrap().layers[0].id;
    assert!(matches!(e.execute(Command::Fill { doc, layer, color: RED }), Err(EngineError::DocumentBusy(_))));
    drop(tx);
    // Drop 之後寫入權釋放。
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
}

#[test]
fn dropping_uncommitted_transaction_rolls_back() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 64, 64, Some(RED));
    let layer = e.document(doc).unwrap().layers[0].id;
    let rev = e.document(doc).unwrap().revision;
    let pixels = e.flatten(doc).unwrap().data;
    {
        let mut tx = e.transaction(doc, "Trial").unwrap();
        tx.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
        tx.execute(Command::AddLayer { doc, name: "x".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap();
        // 不 commit
    }
    let d = e.document(doc).unwrap();
    assert_eq!(d.revision, rev, "readers must never see uncommitted changes");
    assert_eq!(d.layers.len(), 1);
    assert_eq!(e.flatten(doc).unwrap().data, pixels);
    assert_eq!(e.undo_state(doc).unwrap().steps.len(), 0);
}

#[test]
fn multi_command_transaction_is_one_undo_step() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 64, 64, Some(RED));
    let layer = e.document(doc).unwrap().layers[0].id;
    let mut tx = e.transaction(doc, "Compound").unwrap();
    tx.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    tx.execute(Command::AddLayer { doc, name: "Top".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap();
    tx.commit().unwrap();
    assert_eq!(e.undo_state(doc).unwrap().steps.len(), 1);
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().layers.len(), 1);
}

#[test]
fn storage_is_sparse_and_cow_shares_tiles_between_history_steps() {
    let e = MemEngine::new();
    // 8192×8192 的空白文件:沒寫過任何像素,不能配置 1024 個分塊。
    let doc = new_doc(&e, 8192, 8192, None);
    assert_eq!(e.stats(doc).unwrap().allocated_storage_tiles, 0);
    let layer = e.document(doc).unwrap().layers[0].id;
    // 只畫一筆:應該只配置筆劃經過的少數分塊。
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 20.0, hardness: 1.0, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color: RED, erase: false };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
    let samples: Vec<_> = (0..50)
        .map(|i| StrokeSample { pos: (100.0 + i as f32 * 4.0, 100.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: i * 8 })
        .collect();
    tx.execute(Command::StrokeSegment { doc, samples }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    let n = e.stats(doc).unwrap().allocated_storage_tiles;
    assert!((1..=4).contains(&n), "a short stroke should touch 1-4 tiles, got {n}");
}

#[test]
fn blur_has_no_seams_at_tile_borders() {
    // 在分塊交界上放一條銳利的邊,模糊後交界兩側必須連續(與整張一次模糊的結果一致)。
    let e = MemEngine::new();
    let doc = new_doc(&e, 600, 300, Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
    let layer = e.document(doc).unwrap().layers[0].id;
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 80.0, hardness: 1.0, spacing: 0.05, opacity: 1.0, incremental: false, hard: false, color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, erase: false };
    let mut tx = e.transaction(doc, "Black blob").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
    let samples: Vec<_> = (0..20)
        .map(|i| StrokeSample { pos: (200.0 + i as f32 * 8.0, 150.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: i })
        .collect();
    tx.execute(Command::StrokeSegment { doc, samples }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    e.execute(blur(doc, layer, 12.0)).unwrap();
    let img = e.flatten(doc).unwrap();
    let px = |x: u32, y: u32| img.data[((y * 600 + x) * 4) as usize] as i32;
    // 儲存分塊邊界在 x=256、y=256:相鄰像素差距要平滑(模糊半徑 12 → 梯度不可能一次跳 40 以上)。
    for y in [100u32, 150, 200, 255] {
        for x in [255u32, 511] {
            assert!((px(x, y) - px(x + 1, y)).abs() < 40, "tile seam @({x},{y}): {} vs {}", px(x, y), px(x + 1, y));
        }
    }
    for x in [250u32, 300, 400] {
        assert!((px(x, 255) - px(x, 256)).abs() < 40, "horizontal seam @x={x}");
    }
}

#[test]
fn filter_as_command_and_as_procedure_call_give_identical_pixels() {
    let make = || {
        let e = MemEngine::new();
        let doc = new_doc(&e, 128, 128, Some(RED));
        let layer = e.document(doc).unwrap().layers[0].id;
        e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
        (e, doc, layer)
    };
    let (e1, d1, l1) = make();
    let (e2, d2, l2) = make();
    e1.execute(Command::ApplyFilter { doc: d1, layer: l1, filter: ProcedureCall::new("gimp:invert"), region: None }).unwrap();
    let mut call = ProcedureCall::new("gimp:invert");
    call.args.push(("layer".into(), Value::Layer(l2)));
    call.args.push(("doc".into(), Value::Doc(d2)));
    e2.call(call).unwrap();
    assert_eq!(e1.flatten(d1).unwrap().data, e2.flatten(d2).unwrap().data);
}

#[test]
fn cancel_a_running_blur_leaves_document_untouched() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 4096, 4096, Some(RED));
    let layer = e.document(doc).unwrap().layers[0].id;
    let rev = e.document(doc).unwrap().revision;
    let task = e.submit(blur(doc, layer, 60.0)).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    task.cancel();
    let r = task.wait();
    assert!(matches!(r, Err(EngineError::Cancelled)), "expected Cancelled after cancel, got {r:?}");
    let d = e.document(doc).unwrap();
    assert_eq!(d.revision, rev, "a cancelled task must leave no changes");
    // 寫入權已釋放。
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
}

#[test]
fn task_events_report_progress_and_completion() {
    let e = MemEngine::new();
    let rx = e.subscribe(SubscribeOptions { capacity: 4096 });
    let doc = new_doc(&e, 1024, 1024, Some(RED));
    let layer = e.document(doc).unwrap().layers[0].id;
    let task = e.submit(blur(doc, layer, 6.0)).unwrap();
    task.wait().unwrap();
    let evs: Vec<_> = rx.try_iter().collect();
    let done = evs.iter().any(|e| matches!(e, EngineEvent::TaskChanged { state: TaskState::Completed, .. }));
    let pixels = evs.iter().any(|e| matches!(e, EngineEvent::PixelsChanged { doc: d, .. } if *d == doc));
    assert!(done, "expected a Completed event");
    assert!(pixels, "expected a PixelsChanged event");
}

#[test]
fn slow_subscriber_gets_resync_not_unbounded_memory() {
    let e = MemEngine::new();
    let rx = e.subscribe(SubscribeOptions { capacity: 2 });
    let doc = new_doc(&e, 16, 16, Some(RED));
    let layer = e.document(doc).unwrap().layers[0].id;
    for _ in 0..20 {
        e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    }
    let n = rx.try_iter().count();
    assert!(n <= 3, "queue is bounded; {n} events accumulated");
    // 消費後下一個事件之前應該先收到 Resync。
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    let evs: Vec<_> = rx.try_iter().collect();
    assert!(evs.iter().any(|e| matches!(e, EngineEvent::Resync { .. })), "a lagging subscriber must receive Resync: {evs:?}");
}

#[test]
fn render_tiles_versions_and_unchanged() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 1200, 700, Some(RED));
    let layer = e.document(doc).unwrap().layers[0].id;
    let b1 = e.render_tiles(&req(doc, 0, 1200, 700), &[]).unwrap();
    assert_eq!(b1.tiles.len(), 3 * 2); // 512px 顯示分塊:ceil(1200/512)=3, ceil(700/512)=2
    assert!(b1.unchanged.is_empty());
    let known: Vec<TileVersion> = b1.tiles.iter().map(|t| TileVersion { key: t.key, version: t.version }).collect();
    let b2 = e.render_tiles(&req(doc, 0, 1200, 700), &known).unwrap();
    assert!(b2.tiles.is_empty(), "nothing changed, so no tile should be resent");
    assert_eq!(b2.unchanged.len(), 6);
    // 只改左上角一小塊 → 只有受影響的顯示分塊版本改變。
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 10.0, hardness: 1.0, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color: BLUE, erase: false };
    let mut tx = e.transaction(doc, "Dot").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![StrokeSample { pos: (20.0, 20.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 }] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
    let b3 = e.render_tiles(&req(doc, 0, 1200, 700), &known).unwrap();
    assert_eq!(b3.tiles.len(), 1, "only the tile containing the stroke should be resent");
    assert_eq!(b3.unchanged.len(), 5);
    assert!(b3.revision > b1.revision);
}

#[test]
fn mip_levels_match_box_downsample_of_level0() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 2048, 2048, Some(Rgba { r: 0.2, g: 0.6, b: 0.9, a: 1.0 }));
    let b = e.render_tiles(&req(doc, 2, 2048, 2048), &[]).unwrap();
    // level 2 = 512×512 → 一個分塊
    assert_eq!(b.tiles.len(), 1);
    let t = &b.tiles[0];
    assert_eq!((t.width, t.height), (512, 512));
    // 純色影像:mip 後每個像素都應與原色一致(BGRA)。
    let gimp_engine::render::TilePixels::Cpu(d) = &t.pixels else { panic!("expected CPU pixels") };
    let want = [(0.9f32 * 255.0 + 0.5) as u8, (0.6f32 * 255.0 + 0.5) as u8, (0.2f32 * 255.0 + 0.5) as u8, 255];
    assert_eq!(&d[0..4], &want);
    assert_eq!(&d[d.len() - 4..], &want);
}

#[test]
fn png_roundtrip_is_lossless_and_layer_ops_composite_correctly() {
    let dir = std::env::temp_dir().join("gimp-engine-mem-test");
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.png");
    let b = dir.join("b.png");
    let e = MemEngine::new();
    let doc = new_doc(&e, 200, 120, Some(RED));
    let l0 = e.document(doc).unwrap().layers[0].id;
    // 半透明藍色圖層疊在紅底上:50% → (127.5, 0, 127.5)
    let l1 = e.execute(Command::AddLayer { doc, name: "Blue".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::Fill { doc, layer: l1, color: BLUE }).unwrap();
    e.execute(Command::SetLayer { doc, layer: l1, patch: gimp_engine::command::LayerPatch { opacity: Some(0.5), ..Default::default() } }).unwrap();
    let _ = l0;
    let flat = e.flatten(doc).unwrap();
    // Exact value is 127.5 per channel; the layer alpha is quantised to 8 bits, so 127 or 128 are both correct.
    let px = &flat.data[0..4];
    assert!(px[0].abs_diff(128) <= 1 && px[1] == 0 && px[2].abs_diff(128) <= 1 && px[3] == 255, "50% blue over red (blended directly on sRGB-encoded values), got {px:?}");
    // tIME 是匯出當下的時間,會讓兩次匯出跨秒時不同,所以關掉。
    let no_time = || vec![("time".to_owned(), gimp_engine::Value::Bool(false))];
    e.execute(Command::ExportImage { doc, path: a.clone(), format: None, options: no_time() }).unwrap();
    let doc2 = e.execute(Command::OpenDocument { path: a.clone() }).unwrap().created_docs[0];
    assert_eq!(e.flatten(doc2).unwrap().data, flat.data, "pixels loaded from PNG must equal pixels before export");
    e.execute(Command::ExportImage { doc: doc2, path: b.clone(), format: None, options: no_time() }).unwrap();
    assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap(), "re-exporting must produce identical bytes (deterministic)");
    // 開啟的 PNG 是乾淨的(saved_history = 起點)。
    let d = e.document(doc2).unwrap();
    assert!(!d.is_dirty());
    // check_export:PNG 不支援圖層 → 要警告。
    let w = e.check_export(doc, "png").unwrap();
    assert!(!w.is_empty());
}

/// GIMP's constant paint mode: one stroke never exceeds its opacity, however often it crosses itself.
#[test]
fn stroke_opacity_does_not_build_up_within_a_stroke() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 64, 64, None);
    let layer = e.document(doc).unwrap().layers[0].id;
    let paint = |incremental| {
        let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 20.0, hardness: 1.0, spacing: 0.05, color: RED, erase: false, opacity: 0.5, incremental, hard: false };
        let at = |x: f32| StrokeSample { pos: (x, 32.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
        let mut tx = e.transaction(doc, "Stroke").unwrap();
        tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
        tx.execute(Command::StrokeSegment { doc, samples: vec![at(16.0), at(48.0), at(16.0), at(48.0)] }).unwrap();
        tx.execute(Command::StrokeEnd { doc }).unwrap();
        tx.commit().unwrap();
        e.flatten(doc).unwrap().data[(32 * 64 + 32) * 4 + 3]
    };
    assert_eq!(paint(false), 128);
    assert_eq!(paint(false), 192, "a second stroke builds on the first");
    e.undo(doc).unwrap();
    e.undo(doc).unwrap();
    assert!(paint(true) > 240, "incremental: every stamp adds its own opacity");
}

/// Dragging a layer previews at the display level; after the commit the exact rendering agrees with it.
#[test]
fn a_move_preview_matches_the_committed_rendering() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 1200, 900, Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
    e.execute(Command::AddLayer { doc, name: "Square".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap();
    let layer = e.document(doc).unwrap().layers[0].id;
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 300.0, hardness: 1.0, spacing: 0.1, color: RED, erase: false, opacity: 1.0, incremental: false, hard: false };
    let at = StrokeSample { pos: (400.0, 400.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
    let mut tx = e.transaction(doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![at] }).unwrap();
    tx.commit().unwrap();

    let request = RenderRequest {
        doc,
        level: 2,
        region: Rect::new(0, 0, 1200, 900),
        output: ColorSpace::SRGB,
        format: DisplayFormat::Bgra8,
        prefer_gpu: false,
        include_pending: true,
    };
    let pixels = |batch: gimp_engine::render::RenderBatch| match batch.tiles.into_iter().next().unwrap().pixels {
        TilePixels::Cpu(data) => data,
        _ => panic!("CPU pixels"),
    };
    let before = pixels(e.render_tiles(&request, &[]).unwrap());
    let patch = LayerPatch { offset: Some(Point { x: 200, y: 100 }), ..Default::default() };
    let mut tx = e.transaction(doc, "Move Layer").unwrap();
    tx.execute(Command::SetLayer { doc, layer, patch }).unwrap();
    let preview = e.render_tiles(&request, &[]).unwrap();
    assert!(preview.pending);
    let preview = pixels(preview);
    tx.commit().unwrap();
    let exact = pixels(e.render_tiles(&request, &[]).unwrap());
    assert_ne!(preview, before, "the preview shows the new position");
    // The square's centre moved from (100, 100) to (150, 125) at this level.
    let px = |d: &[u8], x: usize, y: usize| d[(y * 300 + x) * 4..][..4].to_vec();
    assert_eq!(px(&preview, 150, 125), px(&exact, 150, 125));
    let differing = preview.iter().zip(exact.iter()).filter(|(a, b)| a.abs_diff(**b) > 8).count();
    assert!(differing < 2_000, "only anti-aliased edges may differ: {differing}");
}

/// Flip mirrors about the layer's centre; with a selection the selected pixels are floated, mirrored about their own
/// centre, and the selection is cleared.
#[test]
fn flip_mirrors_the_layer_or_the_selected_pixels() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 600, 300, Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
    let layer = e.document(doc).unwrap().layers[0].id;
    let select = |r: Rect| Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(r) };
    let red_at = |e: &MemEngine| {
        let flat = e.flatten(doc).unwrap();
        (0..600).filter(|x| flat.data[(20 * 600 + x) * 4..][..4] == [255, 0, 0, 255]).collect::<Vec<usize>>()
    };
    e.execute(select(Rect::new(10, 0, 5, 300))).unwrap();
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    assert_eq!(red_at(&e), (10..15).collect::<Vec<_>>());

    e.execute(Command::Flip { doc, layer, horizontal: true }).unwrap();
    assert_eq!(red_at(&e), (585..590).collect::<Vec<_>>());
    e.execute(Command::Flip { doc, layer, horizontal: false }).unwrap();
    assert_eq!(red_at(&e), (585..590).collect::<Vec<_>>(), "vertical flip keeps the columns");

    // The selection 580..600 mirrors about its own centre (590): 585..590 moves to 590..595.
    e.execute(select(Rect::new(580, 0, 20, 300))).unwrap();
    e.execute(Command::Flip { doc, layer, horizontal: true }).unwrap();
    assert_eq!(red_at(&e), (590..595).collect::<Vec<_>>());
    assert!(e.document(doc).unwrap().selection_bounds.is_none());
    assert!(e.document(doc).unwrap().layers[0].floating);
}

#[test]
fn locked_layer_rejects_edits_atomically() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 32, 32, Some(RED));
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::SetLayer { doc, layer, patch: gimp_engine::command::LayerPatch { locked: Some(true), ..Default::default() } }).unwrap();
    let steps = e.undo_state(doc).unwrap().steps.len();
    assert!(e.execute(Command::Fill { doc, layer, color: BLUE }).is_err());
    assert!(e.execute(blur(doc, layer, 3.0)).is_err());
    assert_eq!(e.undo_state(doc).unwrap().steps.len(), steps, "a failed command must leave no history");
    // 失敗後寫入權已釋放。
    e.execute(Command::SetLayer { doc, layer, patch: gimp_engine::command::LayerPatch { locked: Some(false), ..Default::default() } }).unwrap();
}

#[test]
fn blur_matches_analytic_reference_on_a_blob() {
    // A 9x9 white blob next to the storage-tile border at x=256, radius=9 -> per-pass box radius r=3.
    // Variances add under convolution. A 3-pass box blur adds 3*((2r+1)^2-1)/12 = 12 per axis.
    // (A single-pixel impulse would lose its tails to 8-bit quantisation, so a larger blob is used.)
    let e = MemEngine::new();
    let doc = new_doc(&e, 300, 300, Some(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }));
    let layer = e.document(doc).unwrap().layers[0].id;
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 9.0, hardness: 1.0, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color: white, erase: false };
    let mut tx = e.transaction(doc, "Blob").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
    tx.execute(Command::StrokeSegment { doc, samples: vec![StrokeSample { pos: (255.0, 150.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 }] }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();

    // The blur works in linear light, so energy and variance are measured there.
    let linear = |v: u8| {
        let v = v as f64 / 255.0;
        if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let stats = |img: &gimp_engine::extension::PixelBuffer| {
        let v: Vec<f64> = img.data.chunks_exact(4).map(|p| linear(p[0])).collect();
        let total: f64 = v.iter().sum();
        let mx = (0..v.len()).map(|i| v[i] * (i % 300) as f64).sum::<f64>() / total;
        let my = (0..v.len()).map(|i| v[i] * (i / 300) as f64).sum::<f64>() / total;
        let vx = (0..v.len()).map(|i| v[i] * ((i % 300) as f64 - mx).powi(2)).sum::<f64>() / total;
        let vy = (0..v.len()).map(|i| v[i] * ((i / 300) as f64 - my).powi(2)).sum::<f64>() / total;
        (total, vx, vy)
    };
    let (t0, vx0, vy0) = stats(&e.flatten(doc).unwrap());
    e.execute(blur(doc, layer, 9.0)).unwrap();
    let (t1, vx1, vy1) = stats(&e.flatten(doc).unwrap());
    assert!((t1 - t0).abs() / t0 < 0.01, "energy must be conserved: {t1} vs {t0}");
    assert!((vx1 - vx0 - 12.0).abs() < 0.6, "x variance should grow by 12, grew by {}", vx1 - vx0);
    assert!((vy1 - vy0 - 12.0).abs() < 0.6, "y variance should grow by 12, grew by {}", vy1 - vy0);
}
/// 前綴快取的正確性:同一份編輯腳本在「有快取」與「無快取」兩個引擎上跑,每一步的畫面必須逐位元相同。
/// 涵蓋改上層、改下層、改中間、Undo/Redo、刪除與搬移圖層、改混合模式。
#[test]
fn prefix_cache_is_bit_identical_to_full_recompute() {
    let (w, h) = (1100, 700); // 3×2 個顯示分塊
    let frame = |e: &MemEngine, doc: DocId| -> Vec<(u32, u32, Vec<u8>)> {
        let b = e.render_tiles(&req(doc, 0, w, h), &[]).unwrap();
        let mut v: Vec<_> = b
            .tiles
            .iter()
            .map(|t| match &t.pixels {
                gimp_engine::render::TilePixels::Cpu(d) => (t.key.tx, t.key.ty, d.to_vec()),
                _ => panic!("expected CPU pixels"),
            })
            .collect();
        v.sort_by_key(|(x, y, _)| (*y, *x));
        v
    };
    let with = MemEngine::new();
    let without = MemEngine::new();
    let da = new_doc(&with, w, h, Some(Rgba { r: 0.9, g: 0.9, b: 0.9, a: 1.0 }));
    let db = new_doc(&without, w, h, Some(Rgba { r: 0.9, g: 0.9, b: 0.9, a: 1.0 }));
    without.set_prefix_cache(db, false).unwrap();

    // 兩個引擎的 id 序列相同,所以同一個命令可以對兩邊各執行一次。
    let mut ids = vec![with.document(da).unwrap().layers[0].id];
    let both = |cmd_a: Command, cmd_b: Command| {
        let a = with.execute(cmd_a).unwrap();
        let b = without.execute(cmd_b).unwrap();
        assert_eq!(a.created_layers, b.created_layers);
        a.created_layers
    };
    for i in 1..6u32 {
        let f = i as f32 / 6.0;
        let color = Rgba { r: f, g: 1.0 - f, b: 0.5, a: 0.5 };
        let id = both(
            Command::AddLayer { doc: da, name: format!("L{i}"), kind: LayerKind::Raster, at: LayerPosition::Top },
            Command::AddLayer { doc: db, name: format!("L{i}"), kind: LayerKind::Raster, at: LayerPosition::Top },
        )[0];
        both(Command::Fill { doc: da, layer: id, color }, Command::Fill { doc: db, layer: id, color });
        if i % 2 == 0 {
            let patch = LayerPatch { blend: Some(BlendMode::Multiply), ..Default::default() };
            both(Command::SetLayer { doc: da, layer: id, patch: patch.clone() }, Command::SetLayer { doc: db, layer: id, patch });
        }
        ids.push(id);
    }
    let check = |step: &str| assert!(frame(&with, da) == frame(&without, db), "frames differ after: {step}");
    check("initial render (cold)");

    let patch = |p: LayerPatch| (p.clone(), p);
    let edit = |layer, p: LayerPatch, name: &str| {
        let (pa, pb) = patch(p);
        both(Command::SetLayer { doc: da, layer, patch: pa }, Command::SetLayer { doc: db, layer, patch: pb });
        check(name);
    };
    edit(ids[5], LayerPatch { visible: Some(false), ..Default::default() }, "hide top layer");
    edit(ids[5], LayerPatch { visible: Some(true), ..Default::default() }, "show top layer");
    edit(ids[3], LayerPatch { opacity: Some(0.3), ..Default::default() }, "opacity of a middle layer");
    edit(ids[5], LayerPatch { opacity: Some(0.6), ..Default::default() }, "opacity of the top layer again");
    edit(ids[0], LayerPatch { opacity: Some(0.8), ..Default::default() }, "opacity of the bottom layer");
    edit(ids[2], LayerPatch { blend: Some(BlendMode::Screen), ..Default::default() }, "blend of a lower layer");
    edit(ids[4], LayerPatch { blend: Some(BlendMode::Overlay), ..Default::default() }, "blend of an upper layer");
    edit(ids[1], LayerPatch { offset: Some(gimp_engine::Point { x: 37, y: -21 }), ..Default::default() }, "move a layer");

    // 筆劃(只改一小塊像素)。
    for (e, d) in [(&with, da), (&without, db)] {
        let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 60.0, hardness: 1.0, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color: BLUE, erase: false };
        let mut tx = e.transaction(d, "Stroke").unwrap();
        tx.execute(Command::StrokeBegin { doc: d, layer: ids[3], brush }).unwrap();
        let samples: Vec<_> = (0..40)
            .map(|i| StrokeSample { pos: (300.0 + i as f32 * 12.0, 300.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: i * 8 })
            .collect();
        tx.execute(Command::StrokeSegment { doc: d, samples }).unwrap();
        tx.execute(Command::StrokeEnd { doc: d }).unwrap();
        tx.commit().unwrap();
    }
    check("brush stroke on a middle layer");

    for n in 0..4 {
        with.undo(da).unwrap();
        without.undo(db).unwrap();
        check(&format!("undo #{n}"));
    }
    for n in 0..2 {
        with.redo(da).unwrap();
        without.redo(db).unwrap();
        check(&format!("redo #{n}"));
    }
    both(Command::RemoveLayer { doc: da, layer: ids[2] }, Command::RemoveLayer { doc: db, layer: ids[2] });
    check("remove a layer");
    both(
        Command::MoveLayer { doc: da, layer: ids[5], to: LayerPosition::Below(ids[0]) },
        Command::MoveLayer { doc: db, layer: ids[5], to: LayerPosition::Below(ids[0]) },
    );
    check("reorder: top layer below the bottom one");
}

#[test]
fn prefix_cache_cuts_layer_blends_for_edits_near_the_top() {
    let e = MemEngine::new();
    let (w, h) = (1100, 700);
    let doc = new_doc(&e, w, h, Some(Rgba { r: 0.9, g: 0.9, b: 0.9, a: 1.0 }));
    let mut top = e.document(doc).unwrap().layers[0].id;
    for i in 1..10u32 {
        top = e
            .execute(Command::AddLayer { doc, name: format!("L{i}"), kind: LayerKind::Raster, at: LayerPosition::Top })
            .unwrap()
            .created_layers[0];
        e.execute(Command::Fill { doc, layer: top, color: Rgba { r: 0.2, g: 0.5, b: 0.8, a: 0.4 } }).unwrap();
    }
    let render = || {
        e.render_tiles(&req(doc, 0, w, h), &[]).unwrap();
    };
    let blends = || e.stats(doc).unwrap().layer_blends;
    render(); // cold: every layer on every tile
    let cold = blends();
    let toggle = |v: bool| {
        let patch = LayerPatch { visible: Some(v), ..Default::default() };
        e.execute(Command::SetLayer { doc, layer: top, patch }).unwrap();
    };
    toggle(false);
    render(); // first edit after the cold render: the snapshot sits below the active (top) layer
    let first = blends() - cold;
    toggle(true);
    render();
    let second = blends() - cold - first;
    let tiles = 6;
    assert_eq!(cold, 10 * tiles, "a cold render blends every layer on every tile");
    // The snapshot sits below the active (top) layer: hiding it leaves nothing to blend, showing it blends just that one.
    assert_eq!(first, 0, "hiding the top layer needs no blending at all, got {first}");
    assert_eq!(second, tiles, "showing it again should blend exactly one layer per tile, got {second}");
}
#[test]
fn prefix_cache_respects_its_memory_budget_and_stays_correct() {
    let (w, h) = (1100, 700); // 6 display tiles, 1 MiB prefix each at most (512x512x4)
    let build = |e: &MemEngine| {
        let doc = new_doc(e, w, h, Some(Rgba { r: 0.9, g: 0.9, b: 0.9, a: 1.0 }));
        let mut top = e.document(doc).unwrap().layers[0].id;
        for i in 1..5u32 {
            top = e
                .execute(Command::AddLayer { doc, name: format!("L{i}"), kind: LayerKind::Raster, at: LayerPosition::Top })
                .unwrap()
                .created_layers[0];
            e.execute(Command::Fill { doc, layer: top, color: Rgba { r: 0.3, g: 0.6, b: 0.2, a: 0.5 } }).unwrap();
        }
        (doc, top)
    };
    let pixels = |e: &MemEngine, doc: DocId| -> Vec<Vec<u8>> {
        let b = e.render_tiles(&req(doc, 0, w, h), &[]).unwrap();
        let mut v: Vec<_> = b
            .tiles
            .iter()
            .map(|t| match &t.pixels {
                gimp_engine::render::TilePixels::Cpu(d) => ((t.key.ty, t.key.tx), d.to_vec()),
                _ => panic!("expected CPU pixels"),
            })
            .collect();
        v.sort_by_key(|(k, _)| *k);
        v.into_iter().map(|(_, d)| d).collect()
    };
    let limited = MemEngine::new();
    let reference = MemEngine::new();
    let (dl, tl) = build(&limited);
    let (dr, tr) = build(&reference);
    reference.set_prefix_cache(dr, false).unwrap();

    // Room for roughly two full-size prefixes; the document needs six.
    let budget = 2 * 512 * 512 * 4 + 1000;
    limited.set_prefix_budget(dl, budget).unwrap();
    for visible in [false, true, false, true] {
        let patch = LayerPatch { visible: Some(visible), ..Default::default() };
        limited.execute(Command::SetLayer { doc: dl, layer: tl, patch: patch.clone() }).unwrap();
        reference.execute(Command::SetLayer { doc: dr, layer: tr, patch }).unwrap();
        assert!(pixels(&limited, dl) == pixels(&reference, dr), "pixels differ when the budget forces evictions");
        let used = limited.stats(dl).unwrap().prefix_bytes;
        assert!(used <= budget, "prefix cache uses {used} bytes, over the {budget} budget");
    }
    assert!(limited.stats(dl).unwrap().prefix_bytes > 0, "some prefixes should still be kept");

    // A zero budget keeps nothing but must still render correctly.
    limited.set_prefix_budget(dl, 0).unwrap();
    assert_eq!(limited.stats(dl).unwrap().prefix_bytes, 0);
}
#[test]
fn display_tile_cache_respects_its_budget_and_evicted_tiles_come_back_correct() {
    let (w, h) = (1100, 700); // 3x2 display tiles
    let tile_bytes = 512 * 512 * 4;
    let e = MemEngine::new();
    let reference = MemEngine::new();
    let make = |e: &MemEngine| {
        let doc = new_doc(e, w, h, Some(Rgba { r: 0.9, g: 0.9, b: 0.9, a: 1.0 }));
        let l = e.execute(Command::AddLayer { doc, name: "L".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
        e.execute(Command::Fill { doc, layer: l, color: Rgba { r: 0.2, g: 0.4, b: 0.9, a: 0.5 } }).unwrap();
        doc
    };
    let (d, dr) = (make(&e), make(&reference));
    e.set_tile_budget(d, 2 * tile_bytes).unwrap();

    let one = |e: &MemEngine, doc: DocId, tx: i32, ty: i32, known: &[TileVersion]| {
        let mut r = req(doc, 0, w, h);
        r.region = Rect::new(tx * 512, ty * 512, 512, 512);
        e.render_tiles(&r, known).unwrap()
    };
    let pixels = |b: &gimp_engine::render::RenderBatch| match &b.tiles[0].pixels {
        gimp_engine::render::TilePixels::Cpu(d) => d.to_vec(),
        _ => panic!("expected CPU pixels"),
    };
    let mut first_version = None;
    for ty in 0..2 {
        for tx in 0..2 {
            let b = one(&e, d, tx, ty, &[]);
            if (tx, ty) == (0, 0) {
                first_version = Some((b.tiles[0].key, b.tiles[0].version));
            }
            assert!(e.stats(d).unwrap().display_bytes <= 2 * tile_bytes, "display cache is over its budget");
        }
    }
    // Bottom-row tiles are shorter (700 = 512 + 188), so the budget in bytes, not the tile count, is the invariant.
    assert!(e.stats(d).unwrap().cached_display_tiles < 4, "something must have been evicted");

    // Tile (0,0) was evicted. Asking again with its old version must not claim "unchanged"; the pixels must be right.
    let (key, version) = first_version.unwrap();
    let again = one(&e, d, 0, 0, &[TileVersion { key, version }]);
    assert!(again.unchanged.is_empty() && again.tiles.len() == 1, "an evicted tile must be re-sent, not reported unchanged");
    assert!(pixels(&again) == pixels(&one(&reference, dr, 0, 0, &[])), "re-rendered tile differs from the reference");

    // A request bigger than the budget still returns everything.
    let all = e.render_tiles(&req(d, 0, w, h), &[]).unwrap();
    assert_eq!(all.tiles.len(), 6);
}
// ───────────────────────── live preview of an open transaction ─────────────────────────

struct PreviewRig {
    e: MemEngine,
    doc: DocId,
    layer: gimp_engine::LayerId,
}

fn preview_rig() -> PreviewRig {
    let e = MemEngine::new();
    let doc = new_doc(&e, 1100, 700, Some(Rgba { r: 0.9, g: 0.9, b: 0.9, a: 1.0 }));
    let layer = e.document(doc).unwrap().layers[0].id;
    PreviewRig { e, doc, layer }
}

fn frame(e: &MemEngine, doc: DocId, pending: bool, known: &[TileVersion]) -> gimp_engine::render::RenderBatch {
    let mut r = req(doc, 0, 1100, 700);
    r.include_pending = pending;
    e.render_tiles(&r, known).unwrap()
}

fn bytes_of(b: &gimp_engine::render::RenderBatch) -> Vec<((u32, u32), Vec<u8>)> {
    let mut v: Vec<_> = b
        .tiles
        .iter()
        .map(|t| match &t.pixels {
            gimp_engine::render::TilePixels::Cpu(d) => ((t.key.ty, t.key.tx), d.to_vec()),
            _ => panic!("expected CPU pixels"),
        })
        .collect();
    v.sort_by_key(|(k, _)| *k);
    v
}

fn versions(b: &gimp_engine::render::RenderBatch) -> Vec<TileVersion> {
    b.tiles.iter().map(|t| TileVersion { key: t.key, version: t.version }).collect()
}

fn stroke_samples(x0: f32, n: u32) -> Vec<StrokeSample> {
    (0..n).map(|i| StrokeSample { pos: (x0 + i as f32 * 6.0, 120.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: i * 8 }).collect()
}

fn brush() -> BrushSettings {
    BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 30.0, hardness: 1.0, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color: RED, erase: false }
}

#[test]
fn preview_shows_an_open_stroke_only_when_asked_and_leaves_the_document_untouched() {
    let r = preview_rig();
    let before = frame(&r.e, r.doc, false, &[]);
    let (rev, dirty_before, history_before) = {
        let i = r.e.document(r.doc).unwrap();
        (i.revision, i.is_dirty(), i.history)
    };
    let events = r.e.subscribe(SubscribeOptions::default());

    let mut tx = r.e.transaction(r.doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc: r.doc, layer: r.layer, brush: brush() }).unwrap();
    tx.execute(Command::StrokeSegment { doc: r.doc, samples: stroke_samples(100.0, 20) }).unwrap();

    // Committed view: untouched. Preview: shows the stroke.
    let committed = frame(&r.e, r.doc, false, &[]);
    let preview = frame(&r.e, r.doc, true, &[]);
    assert!(!committed.pending && preview.pending);
    assert!(bytes_of(&committed) == bytes_of(&before), "the committed view must not change while a transaction is open");
    assert!(bytes_of(&preview) != bytes_of(&before), "the preview must show the uncommitted stroke");
    assert_eq!(preview.revision, rev, "a preview carries the last committed revision");
    let info = r.e.document(r.doc).unwrap();
    assert_eq!(info.revision, rev);
    assert_eq!(info.is_dirty(), dirty_before, "an uncommitted stroke must not change the dirty state");
    assert_eq!(info.history, history_before, "an uncommitted stroke must not touch the history");

    // The stroke grows with each segment and the preview follows.
    tx.execute(Command::StrokeSegment { doc: r.doc, samples: stroke_samples(230.0, 20) }).unwrap();
    let longer = frame(&r.e, r.doc, true, &[]);
    assert!(bytes_of(&longer) != bytes_of(&preview));

    // Events: one PreviewChanged per execute with a region that covers the stroke; no PixelsChanged before commit.
    let got: Vec<_> = events.try_iter().collect();
    let previews: Vec<Rect> = got.iter().filter_map(|e| if let EngineEvent::PreviewChanged { region, .. } = e { Some(*region) } else { None }).collect();
    assert_eq!(previews.len(), 2, "one PreviewChanged per stroke segment, got {got:?}");
    assert!(previews[0].x <= 100 && previews[0].y <= 120, "region {:?} should cover the stroke start", previews[0]);
    assert!(!got.iter().any(|e| matches!(e, EngineEvent::PixelsChanged { .. })), "nothing is committed yet");
    drop(tx);
}

#[test]
fn preview_without_an_open_transaction_equals_the_committed_view() {
    let r = preview_rig();
    let a = frame(&r.e, r.doc, false, &[]);
    let b = frame(&r.e, r.doc, true, &[]);
    assert!(!b.pending, "no transaction: nothing is pending");
    assert!(bytes_of(&a) == bytes_of(&b));
    // Same tiles, same versions: switching between the two views never re-sends anything.
    assert!(frame(&r.e, r.doc, true, &versions(&a)).tiles.is_empty());
}

#[test]
fn commit_adopts_the_preview_tiles_without_recomputing_or_resending() {
    let r = preview_rig();
    let mut tx = r.e.transaction(r.doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc: r.doc, layer: r.layer, brush: brush() }).unwrap();
    tx.execute(Command::StrokeSegment { doc: r.doc, samples: stroke_samples(100.0, 30) }).unwrap();
    tx.execute(Command::StrokeEnd { doc: r.doc }).unwrap();
    let preview = frame(&r.e, r.doc, true, &[]);
    tx.commit().unwrap();
    let recomputed = r.e.stats(r.doc).unwrap().display_tiles_recomputed;

    // After the commit the committed view equals what the user already saw: same versions, nothing recomputed.
    let after = frame(&r.e, r.doc, false, &versions(&preview));
    assert!(after.tiles.is_empty(), "{} tiles were re-sent after commit", after.tiles.len());
    assert_eq!(after.unchanged.len(), preview.tiles.len());
    assert_eq!(r.e.stats(r.doc).unwrap().display_tiles_recomputed, recomputed, "commit must not recompute tiles");

    // And it is the right picture: an engine that never previewed produces the same pixels.
    let plain = preview_rig();
    let mut tx = plain.e.transaction(plain.doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc: plain.doc, layer: plain.layer, brush: brush() }).unwrap();
    tx.execute(Command::StrokeSegment { doc: plain.doc, samples: stroke_samples(100.0, 30) }).unwrap();
    tx.execute(Command::StrokeEnd { doc: plain.doc }).unwrap();
    tx.commit().unwrap();
    assert!(bytes_of(&frame(&r.e, r.doc, false, &[])) == bytes_of(&frame(&plain.e, plain.doc, false, &[])));
}

#[test]
fn dropping_the_transaction_removes_the_preview_and_tells_the_front_end_where() {
    let r = preview_rig();
    let before = frame(&r.e, r.doc, false, &[]);
    let events = r.e.subscribe(SubscribeOptions::default());
    {
        let mut tx = r.e.transaction(r.doc, "Stroke").unwrap();
        tx.execute(Command::StrokeBegin { doc: r.doc, layer: r.layer, brush: brush() }).unwrap();
        tx.execute(Command::StrokeSegment { doc: r.doc, samples: stroke_samples(100.0, 20) }).unwrap();
        assert!(frame(&r.e, r.doc, true, &[]).pending);
    } // dropped without commit
    let after = frame(&r.e, r.doc, true, &[]);
    assert!(!after.pending, "the preview must be gone");
    assert!(bytes_of(&after) == bytes_of(&before), "rolled back: the picture is the committed one again");
    let got: Vec<_> = events.try_iter().collect();
    let last = got.iter().rev().find_map(|e| if let EngineEvent::PreviewChanged { region, .. } = e { Some(*region) } else { None });
    let region = last.expect("a PreviewChanged on rollback");
    assert!(region.x <= 100 && region.y <= 120 && region.w > 100, "rollback region {region:?} must cover everything the stroke touched");
    // The document can be edited again.
    r.e.execute(Command::Fill { doc: r.doc, layer: r.layer, color: BLUE }).unwrap();
}

#[test]
fn each_preview_segment_only_recomputes_the_tiles_it_touched() {
    let r = preview_rig();
    let mut tx = r.e.transaction(r.doc, "Stroke").unwrap();
    tx.execute(Command::StrokeBegin { doc: r.doc, layer: r.layer, brush: brush() }).unwrap();
    tx.execute(Command::StrokeSegment { doc: r.doc, samples: stroke_samples(100.0, 4) }).unwrap();
    let first = frame(&r.e, r.doc, true, &[]); // cold: all 6 display tiles
    assert_eq!(first.tiles.len(), 6);
    let base = r.e.stats(r.doc).unwrap().display_tiles_recomputed;
    tx.execute(Command::StrokeSegment { doc: r.doc, samples: stroke_samples(125.0, 4) }).unwrap();
    let next = frame(&r.e, r.doc, true, &versions(&first));
    assert_eq!(next.tiles.len(), 1, "a short segment inside one display tile re-sends one tile");
    assert_eq!(r.e.stats(r.doc).unwrap().display_tiles_recomputed - base, 1);
    drop(tx);
}
/// Bucket fill: the connected area of similar colour, limited by the selection; `at: None` fills the selection.
#[test]
fn bucket_fill_fills_the_similar_area_inside_the_selection() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 100, 40, Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
    let layer = e.document(doc).unwrap().layers[0].id;
    let select = |shape| Command::Select { doc, op: SelectionOp::Replace, shape };
    // A blue wall at x 40..45 splits the white layer in two.
    e.execute(select(SelectionShape::Rect(Rect::new(40, 0, 5, 40)))).unwrap();
    e.execute(Command::Fill { doc, layer, color: BLUE }).unwrap();
    e.execute(select(SelectionShape::None)).unwrap();
    let fill = |at, color, opacity| Command::BucketFill { doc, layer, at, also: Vec::new(), color, opacity, options: Default::default(), mode: Default::default(), border: None };
    let px = |x: usize| e.flatten(doc).unwrap().data[(10 * 100 + x) * 4..][..4].to_vec();

    e.execute(fill(Some(gimp_engine::Point { x: 5, y: 10 }), RED, 1.0)).unwrap();
    assert_eq!((px(5), px(39), px(42), px(60)), (vec![255, 0, 0, 255], vec![255, 0, 0, 255], vec![0, 0, 255, 255], vec![255; 4]));

    e.execute(select(SelectionShape::Rect(Rect::new(50, 0, 10, 40)))).unwrap();
    e.execute(fill(Some(gimp_engine::Point { x: 70, y: 10 }), RED, 1.0)).unwrap();
    assert_eq!((px(49), px(50), px(59), px(60)), (vec![255; 4], vec![255, 0, 0, 255], vec![255, 0, 0, 255], vec![255; 4]));

    // Half opacity over the whole selection, whatever its colours.
    e.execute(fill(None, BLUE, 0.5)).unwrap();
    assert_eq!(px(55), vec![127, 0, 128, 255]);

    // Nothing to fill (the seed is outside the layer): no undo step.
    let before = e.document(doc).unwrap().history;
    e.execute(fill(Some(gimp_engine::Point { x: 500, y: 10 }), BLUE, 1.0)).unwrap();
    assert_eq!(e.document(doc).unwrap().history, before);
}

/// Pencil (`GIMP_BRUSH_HARD`, `gimp_brush_core_solidify_mask`): every pixel the brush mask touches is fully painted, at
/// whole-pixel positions, so even the faintest rim pixel becomes full. The paintbrush stamps the sub-pixel version of the
/// mask, whose faint rim rounds to "unpainted", so it shows no more pixels than the pencil.
#[test]
fn a_hard_brush_leaves_no_antialiased_pixels() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 64, 64, Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
    let layer = e.document(doc).unwrap().layers[0].id;
    let stroke = |hard| {
        let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 21.0, hardness: 0.5, spacing: 0.1, color: RED, erase: false, opacity: 1.0, incremental: false, hard };
        let at = StrokeSample { pos: (32.3, 31.7), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 };
        let mut tx = e.transaction(doc, "Stroke").unwrap();
        tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
        tx.execute(Command::StrokeSegment { doc, samples: vec![at] }).unwrap();
        tx.commit().unwrap();
        let data = e.flatten(doc).unwrap().data;
        e.undo(doc).unwrap();
        let partial = data.chunks_exact(4).filter(|p| p[1] != 0 && p[1] != 255).count();
        let painted = data.chunks_exact(4).filter(|p| p[1] != 255).count();
        (partial, painted)
    };
    let (soft_partial, soft) = stroke(false);
    let (hard_partial, hard) = stroke(true);
    assert!(soft_partial > 0);
    assert_eq!(hard_partial, 0);
    assert!(soft > 0 && soft <= hard, "the pencil shows at least what the paintbrush shows: {soft} vs {hard}");
}

fn transform(e: &MemEngine, doc: DocId, layer: LayerId, matrix: [f32; 6], interpolation: Interpolation) {
    e.execute(Command::Transform { doc, layer, matrix: gimp_engine::projective(matrix), interpolation, resize: Default::default() }).unwrap();
}

/// GIMP's affine transform with "adjust" clipping: the layer takes the transformed bounds, a quarter turn moves
/// pixels exactly, and linear interpolation samples at pixel centres with transparency outside.
#[test]
fn transform_moves_pixels_and_adjusts_the_layer() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 64, 64, None);
    let layer = e.document(doc).unwrap().layers[0].id;
    let select = |rect| e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(rect) }).unwrap();
    select(Rect::new(10, 20, 4, 2));
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    let alpha = |x: u32, y: u32| e.flatten(doc).unwrap().data[((y * 64 + x) * 4 + 3) as usize];
    let info = || {
        let l = e.document(doc).unwrap().layers[0].clone();
        (l.offset.x, l.offset.y, l.size.w, l.size.h)
    };

    // 90° clockwise around (32, 32): (x, y) -> (64 - y, x).
    transform(&e, doc, layer, [0.0, 1.0, -1.0, 0.0, 64.0, 0.0], Interpolation::Linear);
    assert_eq!(info(), (0, 0, 64, 64));
    assert_eq!((alpha(42, 10), alpha(43, 13), alpha(41, 10), alpha(42, 14)), (255, 255, 0, 0));
    e.undo(doc).unwrap();

    // Twice as wide: the layer grows with it; the half covered edge pixel is half transparent.
    transform(&e, doc, layer, [2.0, 0.0, 0.0, 1.0, 0.0, 0.0], Interpolation::Linear);
    assert_eq!(info(), (0, 0, 128, 64));
    assert_eq!((alpha(21, 20), alpha(20, 20), alpha(19, 20), alpha(19, 19)), (255, 191, 64, 0));
    e.undo(doc).unwrap();
    transform(&e, doc, layer, [2.0, 0.0, 0.0, 1.0, 0.0, 0.0], Interpolation::None);
    assert_eq!((alpha(20, 20), alpha(19, 20), alpha(27, 20), alpha(28, 20)), (255, 0, 255, 0));
    e.undo(doc).unwrap();

    // With a selection its pixels are cut into a floating layer that is transformed; the layer keeps its size and
    // the selection is cleared. A second transform then moves only the floating layer.
    select(Rect::new(10, 20, 2, 2));
    transform(&e, doc, layer, [1.0, 0.0, 0.0, 1.0, 20.0, 0.0], Interpolation::Linear);
    assert_eq!((alpha(10, 20), alpha(12, 20), alpha(30, 20), alpha(32, 20)), (0, 255, 255, 0));
    let d = e.document(doc).unwrap();
    assert_eq!(d.layers.len(), 2);
    let f = &d.layers[0];
    assert!(f.floating && !d.layers[1].floating);
    assert_eq!((f.offset.x, f.offset.y, f.size.w, f.size.h), (30, 20, 2, 2));
    assert_eq!((d.layers[1].size.w, d.layers[1].size.h), (64, 64));
    assert_eq!(d.active_layer, Some(f.id));
    assert_eq!(d.selection_bounds, None);
    transform(&e, doc, f.id, [1.0, 0.0, 0.0, 1.0, 5.0, 0.0], Interpolation::Linear);
    assert_eq!((alpha(12, 20), alpha(30, 20), alpha(36, 20), alpha(37, 20)), (255, 0, 255, 0), "the layer below stays put");
}

/// GIMP's floating selection: float cuts the selected pixels into a layer attached above the source, anchoring
/// composites it back, a new selection anchors it, and "to layer" keeps it as an ordinary layer.
#[test]
fn floating_selection_floats_anchors_and_becomes_a_layer() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 64, 64, None);
    let layer = e.document(doc).unwrap().layers[0].id;
    let select = |rect| e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(rect) }).unwrap();
    select(Rect::new(10, 20, 4, 2));
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    let alpha = |x: u32, y: u32| e.flatten(doc).unwrap().data[((y * 64 + x) * 4 + 3) as usize];

    // Only the columns 12 and 13 of the red block are selected.
    select(Rect::new(12, 20, 4, 2));
    e.execute(Command::FloatSelection { doc, layer }).unwrap();
    let d = e.document(doc).unwrap();
    assert_eq!(d.layers.len(), 2);
    let f = d.layers[0].clone();
    assert!(f.floating && f.name == "Floated Layer");
    assert_eq!((f.offset.x, f.offset.y, f.size.w, f.size.h), (12, 20, 4, 2));
    assert_eq!(d.selection_bounds, None);
    assert_eq!((alpha(10, 20), alpha(13, 20), alpha(14, 20)), (255, 255, 0), "the composite does not change");
    assert!(e.execute(Command::FloatSelection { doc, layer }).is_err(), "only one floating selection");

    // Move the floating layer: the cut left a hole in the source.
    let patch = gimp_engine::command::LayerPatch { offset: Some(gimp_engine::Point { x: 32, y: 20 }), ..Default::default() };
    e.execute(Command::SetLayer { doc, layer: f.id, patch }).unwrap();
    assert_eq!((alpha(11, 20), alpha(12, 20), alpha(32, 20), alpha(33, 20), alpha(34, 20)), (255, 0, 255, 255, 0));
    e.execute(Command::AnchorFloating { doc }).unwrap();
    let d = e.document(doc).unwrap();
    assert_eq!(d.layers.len(), 1);
    assert_eq!(d.active_layer, Some(layer));
    assert_eq!((alpha(11, 20), alpha(12, 20), alpha(32, 20), alpha(33, 20), alpha(34, 20)), (255, 0, 255, 255, 0));
    assert!(e.execute(Command::AnchorFloating { doc }).is_err());
    e.undo(doc).unwrap();
    assert_eq!(e.document(doc).unwrap().layers.len(), 2);

    // A new selection anchors the floating selection first.
    select(Rect::new(0, 0, 4, 4));
    assert_eq!(e.document(doc).unwrap().layers.len(), 1);
    e.undo(doc).unwrap();
    assert!(e.document(doc).unwrap().layers[0].floating);

    // Cancel: the layer and the selection come back as they were before the float, even after the floating layer moved.
    e.execute(Command::CancelFloating { doc }).unwrap();
    let d = e.document(doc).unwrap();
    assert_eq!((d.layers.len(), d.selection_bounds), (1, Some(Rect::new(12, 20, 4, 2))));
    e.undo(doc).unwrap();
    assert!(e.document(doc).unwrap().layers[0].floating);
    // ...but not when the layer changed meanwhile.
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    assert!(e.execute(Command::CancelFloating { doc }).is_err());
    e.undo(doc).unwrap();

    // To layer: it stays where it is, as a normal layer.
    e.execute(Command::FloatingToLayer { doc }).unwrap();
    let d = e.document(doc).unwrap();
    assert_eq!(d.layers.len(), 2);
    assert!(!d.layers[0].floating);
}

/// A transform preview is display only; the next commit removes it.
#[test]
fn a_transform_preview_does_not_change_the_document() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 64, 64, None);
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 8, 8)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    let shown = |pending| {
        let request = RenderRequest { doc, level: 0, region: Rect::new(0, 0, 64, 64), format: DisplayFormat::Bgra8, output: ColorSpace::SRGB, include_pending: pending, prefer_gpu: false };
        let batch = e.render_tiles(&request, &[]).unwrap();
        let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tiles") };
        (data[3], data[(40 * batch.tiles[0].width as usize + 40) * 4 + 3])
    };
    let before = e.flatten(doc).unwrap().data;
    let moved = [1.0, 0.0, 0.0, 1.0, 40.0, 40.0];
    e.preview_transform(doc, Some((layer, gimp_engine::projective(moved), Interpolation::Linear))).unwrap();
    assert_eq!(shown(true), (0, 255));
    assert_eq!(shown(false), (255, 0));
    assert_eq!(e.flatten(doc).unwrap().data, before);
    e.undo(doc).unwrap();
    e.redo(doc).unwrap();
    assert_eq!(shown(true), (255, 0), "history changes drop the preview");
}

/// Selecting from the floating layer anchors it first; the source then resolves to the layer it was anchored into
/// instead of failing with `LayerNotFound`.
#[test]
fn a_selection_sourced_from_the_floating_layer_resolves_to_the_anchor_target() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 64, 64, None);
    let layer = e.document(doc).unwrap().layers[0].id;
    let select = |shape| e.execute(Command::Select { doc, op: SelectionOp::Replace, shape });
    select(SelectionShape::Rect(Rect::new(10, 20, 8, 8))).unwrap();
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    e.execute(Command::FloatSelection { doc, layer }).unwrap();
    let floating = e.document(doc).unwrap().layers[0].id;
    assert_ne!(floating, layer);

    let wand = SelectionShape::Wand { layer: floating, at: Point { x: 12, y: 22 }, options: Default::default() };
    select(wand).unwrap();
    let d = e.document(doc).unwrap();
    assert_eq!(d.layers.len(), 1, "the floating layer was anchored");
    assert_eq!(d.selection_bounds, Some(Rect::new(10, 20, 8, 8)));

    e.undo(doc).unwrap();
    assert!(e.document(doc).unwrap().layers[0].floating);
    select(SelectionShape::FromLayerAlpha(floating)).unwrap();
    assert_eq!(e.document(doc).unwrap().selection_bounds, Some(Rect::new(10, 20, 8, 8)));
}

/// With a selection the preview shows the transformed pixels outside the layer's own bounds too, as the commit does
/// (it floats the selection first and the floating layer takes the transformed bounds).
#[test]
fn a_selected_transform_preview_is_not_clipped_to_the_layer() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 64, 64, None);
    let layer = e.document(doc).unwrap().layers[0].id;
    // The layer covers -50..14, so scaling the corner block by 3 reaches past its right and bottom edges.
    let patch = LayerPatch { offset: Some(Point { x: -50, y: -50 }), ..Default::default() };
    e.execute(Command::SetLayer { doc, layer, patch }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 10, 10)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    let alpha_in_preview = |x: usize, y: usize| {
        let request = RenderRequest { doc, level: 0, region: Rect::new(0, 0, 64, 64), format: DisplayFormat::Bgra8, output: ColorSpace::SRGB, include_pending: true, prefer_gpu: false };
        let batch = e.render_tiles(&request, &[]).unwrap();
        let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tiles") };
        data[(y * batch.tiles[0].width as usize + x) * 4 + 3]
    };
    let matrix = [3.0, 0.0, 0.0, 3.0, 0.0, 0.0];
    e.preview_transform(doc, Some((layer, gimp_engine::projective(matrix), Interpolation::Linear))).unwrap();
    let previewed = (alpha_in_preview(20, 20), alpha_in_preview(25, 25), alpha_in_preview(31, 31));
    assert_eq!(previewed, (255, 255, 0));

    transform(&e, doc, layer, matrix, Interpolation::Linear);
    let flat = e.flatten(doc).unwrap();
    let committed = |x: usize, y: usize| flat.data[(y * 64 + x) * 4 + 3];
    assert_eq!((committed(20, 20), committed(25, 25), committed(31, 31)), previewed);
}

/// A 180 degree rotation has no off-diagonal terms but is not a scale.
#[test]
fn a_half_turn_is_labelled_rotate() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 16, 16, None);
    let layer = e.document(doc).unwrap().layers[0].id;
    transform(&e, doc, layer, [-1.0, 0.0, 0.0, -1.0, 16.0, 16.0], Interpolation::None);
    assert_eq!(e.undo_state(doc).unwrap().undo_label().map(str::to_owned).as_deref(), Some("Rotate"));
    transform(&e, doc, layer, [2.0, 0.0, 0.0, 2.0, 0.0, 0.0], Interpolation::None);
    assert_eq!(e.undo_state(doc).unwrap().undo_label().map(str::to_owned).as_deref(), Some("Scale"));
}

/// Pixel reads refuse empty and oversized requests instead of panicking or overflowing.
#[test]
fn layer_reads_reject_degenerate_sizes() {
    let e = MemEngine::new();
    let doc = new_doc(&e, 16, 16, None);
    let layer = e.document(doc).unwrap().layers[0].id;
    assert!(e.layer_preview(doc, layer, 0, 4).is_err());
    assert!(e.layer_preview(doc, layer, 4, 0).is_err());
    assert_eq!(e.layer_preview(doc, layer, 4, 4).unwrap().len(), 64);
    assert!(e.read_layer(doc, layer, Rect::new(0, 0, 40_000, 40_000)).is_err());
    assert_eq!(e.read_layer(doc, layer, Rect::new(0, 0, 4, 4)).unwrap().0.data.len(), 64);
}

/// NoHalo and LoHalo (GEGL samplers with their own downsampling): a flat red layer stays flat red when it is enlarged or
/// shrunk, and a shrunk layer loses no area (the edge is only partly covered).
#[test]
fn nohalo_and_lohalo_resample_a_flat_layer_without_changing_its_colour() {
    for interpolation in [Interpolation::NoHalo, Interpolation::LoHalo] {
        let e = MemEngine::new();
        let doc = new_doc(&e, 64, 64, None);
        let layer = e.document(doc).unwrap().layers[0].id;
        e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
        let px = |x: u32, y: u32| {
            let f = e.flatten(doc).unwrap();
            let i = ((y * 64 + x) * 4) as usize;
            [f.data[i], f.data[i + 1], f.data[i + 2], f.data[i + 3]]
        };
        transform(&e, doc, layer, [0.25, 0.0, 0.0, 0.25, 0.0, 0.0], interpolation);
        let inside = px(8, 8);
        assert!(inside[3] == 255 && inside[0] >= 253 && inside[1] <= 2 && inside[2] <= 2, "{interpolation:?} shrunk: {inside:?}");
        e.undo(doc).unwrap();
        transform(&e, doc, layer, [1.0, 0.0, 0.0, 1.0, 0.5, 0.25], interpolation);
        let shifted = px(30, 30);
        assert!(shifted[3] == 255 && shifted[0] >= 253 && shifted[1] <= 2, "{interpolation:?} shifted: {shifted:?}");
    }
}

/// 拖曳中的預覽:交易退回起點時畫面不回到原圖,下一個命令從原圖算起(不疊在上一次的結果上)。
#[test]
fn restarting_a_transaction_keeps_the_preview_until_the_next_command() {
    use gimp_engine::command::MeshQuad;
    let e = gimp_engine_mem::MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: gimp_engine::Size { w: 16, h: 16 }, format: gimp_engine::PixelFormat::RGBA8, color_space: gimp_engine::ColorSpace::SRGB, blend_space: gimp_engine::BlendSpace::Perceptual, background: Some(gimp_engine::Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), resolution: gimp_engine::Resolution::default(), unit: gimp_engine::Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    let shift = |dx: f32| {
        let from = [(0.0, 0.0), (16.0, 0.0), (16.0, 16.0), (0.0, 16.0)];
        Command::MeshWarp { doc, layer, quads: std::sync::Arc::new(vec![MeshQuad { from, to: from.map(|p| (p.0 + dx, p.1)) }]), draft: false }
    };
    let shown = || {
        let region = Rect { x: 0, y: 0, w: 16, h: 16 };
        let request = RenderRequest { doc, level: 0, region, output: ColorSpace::SRGB, format: DisplayFormat::Bgra8, prefer_gpu: false, include_pending: true };
        let batch = e.render_tiles(&request, &[]).unwrap();
        let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tiles") };
        data.to_vec()
    };
    let mut tx = e.transaction(doc, "Preview").unwrap();
    tx.execute(shift(8.0)).unwrap();
    let first = shown();
    tx.restart().unwrap();
    assert_eq!(shown(), first, "the preview stays until the next command");
    tx.execute(shift(4.0)).unwrap();
    // 左邊 4 欄透明、其餘不透明:若疊在上一次上面會是 12 欄。
    let second = shown();
    assert_eq!((second[3 * 4 + 3], second[4 * 4 + 3]), (0, 255));
}

/// 草稿預覽(拖曳中的變形):只有改到的區塊用一半解析度,沒動到的像素保持原樣;小圖層不降。
#[test]
fn a_draft_warp_keeps_untouched_pixels_at_full_resolution() {
    use gimp_engine::command::MeshQuad;
    let e = MemEngine::new();
    let doc = new_doc(&e, 1000, 1000, Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }));
    let layer = e.document(doc).unwrap().layers[0].id;
    let whole = [(0.0, 0.0), (1000.0, 0.0), (1000.0, 1000.0), (0.0, 1000.0)];
    // 整張右移 101 像素:全解析度時左邊 101 欄透明;一半解析度只能以 2 像素為單位。
    let warp = |draft| Command::MeshWarp { doc, layer, quads: std::sync::Arc::new(vec![MeshQuad { from: whole, to: whole.map(|p| (p.0 + 101.0, p.1)) }]), draft };
    let alpha_edge = |draft| {
        let mut tx = e.transaction(doc, "Preview").unwrap();
        tx.execute(warp(draft)).unwrap();
        tx.commit().unwrap();
        let data = e.flatten(doc).unwrap().data;
        e.undo(doc).unwrap();
        (0..1000).find(|x| data[x * 4 + 3] != 0).unwrap()
    };
    assert_eq!(alpha_edge(false), 101);
    assert_eq!(alpha_edge(true) % 2, 0);
}
