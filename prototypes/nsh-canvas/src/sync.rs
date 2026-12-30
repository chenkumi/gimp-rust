//! 把 `Session` 的狀態搬進介面,以及送出 `Intent`。

use super::*;

/// The tab being dragged along the tab strip.
#[derive(Clone, Copy)]
pub(super) struct TabDrag(pub(super) usize);

/// Pumps engine events and publishes the model to the UI signal when it changed.
pub(super) fn refresh_model() {
    // Another document became the active one: show it whole, and drop what belonged to the previous one.
    thread_local! {
        static LAST_EPOCH: Cell<u64> = const { Cell::new(0) };
    }
    let ws = workspace();
    let switched = LAST_EPOCH.replace(ws.epoch()) != ws.epoch();
    if switched {
        swap_view(ws);
        REVERT_ZOOM.set((None, None));
        global::<Drag>().set(Drag(None));
        global::<LayoutDraft>().set(LayoutDraft::default());
        global::<GridDraft>().set(GridDraft(None));
        global::<CanvasDraft>().set(CanvasDraft::reopened());
        global::<LayerBoundsDraft>().set(LayerBoundsDraft::default());
    }
    let tabs = Tabs(ws.tabs(), ws.active_index());
    if global::<Tabs>().get() != tabs {
        global::<Tabs>().set(tabs);
    }
    let s = session();
    s.pump();
    close_saved_tab();
    thread_local! {
        static CLOCK: Instant = Instant::now();
    }
    s.tool_tick(CLOCK.with(|c| c.elapsed().as_millis() as u64));
    // The documents in the background: their events (a task that finishes after the tab was switched away) still have
    // to be applied, and the Images panel redraws a thumbnail when any of them changed.
    let others: Vec<(u64, u64)> = ws
        .sessions()
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != ws.active_index())
        .map(|(_, o)| {
            o.pump();
            let m = o.model();
            (m.revision, m.overview_serial)
        })
        .collect();
    if global::<BackgroundDocs>().get().0 != others {
        global::<BackgroundDocs>().set(BackgroundDocs(others));
    }
    // A crop changes the image size: show the whole image again instead of an arbitrary part of the old one.
    thread_local! {
        static LAST_SIZE: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    }
    let size = s.image_size();
    if LAST_SIZE.replace(size) != size {
        global::<Vp>().set(Vp(None));
    }
    // Zoom requests of the active tool.
    for action in s.take_view_actions() {
        apply_view_action(action);
    }
    // The tool clears its band when a result arrives, which happens without any pointer event.
    publish_rubber();
    let m = s.model();
    // Remember which tool each toolbox group showed last.
    if let Some(t) = &m.tool_id
        && let Some(g) = group_of(&t.0) {
            let i = tool_groups()[g].iter().position(|x| *x == t.0).unwrap_or(0);
            let recent = global::<Recent>();
            if recent.get().0[g] != i {
                let mut all = recent.get().0;
                all[g] = i;
                recent.set(Recent(all));
            }
        }
    // Two documents can be at the same serial (a new one starts where the empty default does).
    if switched || global::<ModelSig>().get().0.serial != m.serial {
        global::<ModelSig>().set(ModelSig(m));
    }
}

pub(super) fn dispatch(intent: Intent) {
    // 檔案提示(「Opened …」)蓋在引擎訊息之上:下一個動作就收掉,否則這個動作的錯誤看不到。
    if !global::<FileStatus>().get_untracked().0.is_empty() {
        global::<FileStatus>().set(FileStatus(String::new()));
    }
    match intent {
        // The system clipboard is where Paste takes its picture from, so it is read first (`gimp_clipboard`).
        Intent::Paste { .. } | Intent::PasteInto | Intent::PasteIntoInPlace => spawn_detached(async move {
            take_system_image().await;
            session().dispatch(match intent {
                // GIMP 把貼上的圖置中於目前看得到的範圍。
                Intent::Paste { floating, in_place: false } => match visible_rect() {
                    Some(view) => Intent::PasteInView { floating, view },
                    None => intent,
                },
                _ => intent,
            });
            if session().take_preview_cancelled() {
                close_preview_dialogs();
            }
            refresh_model();
        }),
        _ => {
            let copies = matches!(intent, Intent::Copy | Intent::Cut | Intent::CopyVisible);
            session().dispatch(intent);
            if session().take_preview_cancelled() {
                close_preview_dialogs();
            }
            refresh_model();
            if copies {
                offer_system_image();
            }
        }
    }
}

/// 濾鏡預覽因為別的編輯被取消:關掉預覽它的對話框(GIMP 的濾鏡工具被 HALT 時一起消失)。
pub(super) fn close_preview_dialogs() {
    global::<AdjustOpen>().set(AdjustOpen(None));
    global::<AdjustPick>().set(AdjustPick(None));
    global::<AdjustDrag>().set(AdjustDrag(false));
    global::<CurvesOpen>().set(CurvesOpen(false));
    global::<CurvesPick>().set(CurvesPick(false));
    global::<OffsetOpen>().set(OffsetOpen(None));
    global::<OffsetDrag>().set(OffsetDrag(false));
}

/// The system clipboard's image as it was after our last copy or paste: while it is unchanged, Paste uses the engine's
/// own clipboard, which keeps the precision and the position.
pub(super) static SYSTEM_IMAGE: Mutex<Option<String>> = Mutex::new(None);

/// Off for headless tests: only a real platform answers a read of the system clipboard's image.
pub(super) static SYSTEM_EXCHANGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

#[doc(hidden)]
pub fn disable_system_clipboard() {
    SYSTEM_EXCHANGE.store(false, std::sync::atomic::Ordering::Relaxed);
}

// ponytail: encodes and decodes on the UI thread; move to a worker if large copies feel slow.
pub(super) fn offer_system_image() {
    if !SYSTEM_EXCHANGE.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Some(png) = app_core::system_clipboard::clipboard_png() else { return };
    nsh_core::element::set_clipboard_image(app_core::system_clipboard::png_data_uri(&png));
    spawn_detached(async {
        let image = nsh_core::element::clipboard_image().await;
        *SYSTEM_IMAGE.lock().unwrap() = image.map(|i| i.url);
    });
}

pub(super) async fn take_system_image() {
    if !SYSTEM_EXCHANGE.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Some(image) = nsh_core::element::clipboard_image().await else { return };
    if SYSTEM_IMAGE.lock().unwrap().as_deref() == Some(image.url.as_str()) {
        return;
    }
    let Some((extension, bytes)) = app_core::system_clipboard::decode_data_uri(&image.url) else { return };
    if app_core::system_clipboard::set_clipboard_image_file(&bytes, extension).is_ok() {
        *SYSTEM_IMAGE.lock().unwrap() = Some(image.url);
    }
}

// ---- input trace (CANVAS_TRACE=1): how fast the pointer events arrive and how long they take to reach the screen ----
