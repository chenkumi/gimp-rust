//! 指標、鍵盤、工具選項列與畫布上的文字輸入。

use super::*;

pub(super) fn trace_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CANVAS_TRACE").is_some())
}

/// When the newest pointer event arrived, and for every upload since then how old that event was.
pub(super) static LAST_INPUT: Mutex<Option<Instant>> = Mutex::new(None);
pub(super) static UPLOAD_LAGS: Mutex<Vec<f32>> = Mutex::new(Vec::new());

/// Called by the renderer after it uploaded tiles: records how old the newest pointer event was.
pub(crate) fn note_upload() {
    if !trace_on() {
        return;
    }
    if let Some(t) = *LAST_INPUT.lock().unwrap() {
        UPLOAD_LAGS.lock().unwrap().push(t.elapsed().as_secs_f32() * 1000.0);
    }
}

thread_local! {
    /// (arrival time, position in points, time spent dispatching it in ms) of every pointer event of the open stroke.
    pub(super) static TRACE: RefCell<Vec<(Instant, (f32, f32), f32, f64)>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn percentile(v: &mut [f32], p: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() - 1) as f32 * p) as usize]
}

pub(super) fn write_trace() {
    let ev = TRACE.with(|t| std::mem::take(&mut *t.borrow_mut()));
    let mut lags = std::mem::take(&mut *UPLOAD_LAGS.lock().unwrap());
    if ev.len() < 2 {
        return;
    }
    let span = ev.last().unwrap().0.duration_since(ev[0].0).as_secs_f32().max(1e-3);
    let mut gaps: Vec<f32> = ev.windows(2).map(|w| w[1].0.duration_since(w[0].0).as_secs_f32() * 1000.0).collect();
    let mut dist: Vec<f32> =
        ev.windows(2).map(|w| ((w[1].1.0 - w[0].1.0).powi(2) + (w[1].1.1 - w[0].1.1).powi(2)).sqrt()).collect();
    let mut disp: Vec<f32> = ev.iter().map(|e| e.2).collect();
    // How far handling falls behind the pointer: arrival time against the time the system stamped on the event.
    let mut late: Vec<f32> = ev.iter().map(|e| (e.0.duration_since(ev[0].0).as_secs_f64() * 1000.0 - (e.3 - ev[0].3)) as f32).collect();
    let least = late.iter().copied().fold(f32::MAX, f32::min);
    late.iter_mut().for_each(|v| *v -= least);
    let slow = gaps.iter().filter(|g| **g > 20.0).count();
    let text = format!(
        "pointer events {} in {:.2} s = {:.0} events/s\n\
         gap between events (ms): p50 {:.1}  p95 {:.1}  max {:.1}  ({} gaps over 20 ms)\n\
         distance between events (points): p50 {:.1}  p95 {:.1}  max {:.1}\n\
         UI thread per event (ms): p50 {:.2}  p95 {:.2}  max {:.2}\n\
         events waiting in the queue (ms behind): p50 {:.0}  p95 {:.0}  max {:.0}\n\
         newest event age at upload (ms), {} uploads: p50 {:.1}  p95 {:.1}  max {:.1}\n",
        ev.len(),
        span,
        ev.len() as f32 / span,
        percentile(&mut gaps.clone(), 0.5),
        percentile(&mut gaps.clone(), 0.95),
        percentile(&mut gaps, 1.0),
        slow,
        percentile(&mut dist.clone(), 0.5),
        percentile(&mut dist.clone(), 0.95),
        percentile(&mut dist, 1.0),
        percentile(&mut disp.clone(), 0.5),
        percentile(&mut disp.clone(), 0.95),
        percentile(&mut disp, 1.0),
        percentile(&mut late.clone(), 0.5),
        percentile(&mut late.clone(), 0.95),
        percentile(&mut late, 1.0),
        lags.len(),
        percentile(&mut lags.clone(), 0.5),
        percentile(&mut lags.clone(), 0.95),
        percentile(&mut lags, 1.0),
    );
    eprintln!("{text}");
    // Append (one block per stroke, numbered) so several strokes in one session are all kept.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open("stroke-trace.txt") {
        use std::io::Write;
        let _ = writeln!(file, "--- stroke {n} ---\n{text}");
    }
}

/// Touch events (the mouse is reported as a touch too) drive every tool through the tool framework: a real press
/// event, every sample the platform merged, and for a pen its pressure and tilt. A right-button drag (pan) produces no
/// touch events at all, so panning stays on the mouse events.
pub(super) fn tool_touch(e: &nsh_core::TouchEvent) {
    use app_core::tool::{Button, Mods, PointerSample, PointerSource, RawPointer};
    use nsh_core::{PointerType, TouchPhase};
    let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
    if workspace().is_empty() {
        return;
    }
    let vp = effective_vp();
    let pos = (p.page.x.0, p.page.y.0);
    if e.phase == TouchPhase::Start {
        // A brush locked to the view follows its rotation and flip.
        session().set_view_turn(global::<Turn>().get_untracked().0);
    }
    if global::<Hand>().get().0 || global::<Panning>().get_untracked().0 {
        let drag = global::<Drag>();
        match e.phase {
            TouchPhase::Start => drag.set(Drag(Some(pos))),
            TouchPhase::Move => {
                if let Some((x, y)) = drag.get().0 {
                    let mut v = vp;
                    v.pan_by(pos.0 - x, pos.1 - y);
                    store_user_vp(v);
                }
                drag.set(Drag(Some(pos)));
            }
            _ => drag.set(Drag(None)),
        }
        return;
    }
    // Device Status:最後一次輸入的裝置;只在換裝置時更新。
    let device = match p.pointer_type {
        PointerType::Mouse => "Mouse",
        PointerType::Pen if p.eraser => "Pen eraser",
        PointerType::Pen => "Pen",
        _ => "Touch",
    };
    if global::<LastDevice>().get_untracked().0 != device {
        switch_device(global::<LastDevice>().get_untracked().0, device);
        global::<LastDevice>().set(LastDevice(device));
    }
    global::<Hover>().set(Hover(match e.phase {
        TouchPhase::Cancel => None,
        TouchPhase::End if !matches!(p.pointer_type, PointerType::Mouse) => None,
        _ => Some(unturned(p.location.x.0, p.location.y.0).into()),
    }));
    let img = |x: f32, y: f32| {
        let (x, y) = unturned(x, y);
        vp.screen_to_image(x, y)
    };
    // Curves' Pick: drag on the image, the release reads the colour (Shift adds a point, Ctrl one on every channel).
    if global::<CurvesPick>().get_untracked().0 {
        if e.phase == TouchPhase::End {
            let (x, y) = img(p.location.x.0, p.location.y.0);
            let at = (x.floor() as i32, y.floor() as i32);
            if let Some(c) = session().layer_color_at(at) {
                let has_alpha = model().layers.iter().any(|l| l.active && l.has_alpha);
                let mut d = global::<CurvesDraft>().get();
                d.0.pick([c.r as f64, c.g as f64, c.b as f64], has_alpha.then_some(c.a as f64));
                if e.modifiers.shift || e.modifiers.ctrl {
                    d.0.add_picked(e.modifiers.ctrl);
                    preview_values("Curves", "gimp:curves", d.0.args());
                }
                global::<CurvesDraft>().set(d);
            }
        }
        if matches!(e.phase, TouchPhase::End | TouchPhase::Cancel) {
            global::<CurvesPick>().set(CurvesPick(false));
        }
        return;
    }
    if global::<OffsetDrag>().get_untracked().0 {
        thread_local! {
            static FROM: Cell<Option<(f32, f32, f64, f64)>> = const { Cell::new(None) };
        }
        let (x, y) = img(p.location.x.0, p.location.y.0);
        match e.phase {
            TouchPhase::Start => {
                let d = global::<OffsetDraft>().get_untracked();
                FROM.set(Some((x, y, d.x, d.y)));
            }
            TouchPhase::Move => {
                let Some((x0, y0, dx, dy)) = FROM.get() else { return };
                global::<OffsetDraft>().set(OffsetDraft { x: (dx + f64::from(x - x0)).round(), y: (dy + f64::from(y - y0)).round() });
                preview_offset();
            }
            _ => {
                FROM.set(None);
                global::<OffsetDrag>().set(OffsetDrag(false));
            }
        }
        return;
    }
    // Brightness-Contrast's drag (`gimp_brightness_contrast_tool_motion`): right raises the contrast, up the brightness, one
    // step per image pixel.
    if global::<AdjustDrag>().get_untracked().0 {
        thread_local! {
            static FROM: Cell<Option<(f32, f32, f64, f64)>> = const { Cell::new(None) };
        }
        let (x, y) = img(p.location.x.0, p.location.y.0);
        let Some(a) = global::<AdjustOpen>().get_untracked().0 else { return };
        let value = |key: &'static str| color_value(a.filter, key, 0.0);
        if a.proc != "gimp:brightness-contrast" {
            // 簡化版的畫面控制:暈影按下處是中心、拖出去的距離是半徑;線性動態模糊拖出的線是長度與角度。
            let Some(layer) = active_layer() else { return };
            let (w, h) = (layer.size.w.max(1) as f32, layer.size.h.max(1) as f32);
            let (lx, ly) = (x - layer.offset.x as f32, y - layer.offset.y as f32);
            match e.phase {
                TouchPhase::Start => {
                    FROM.set(Some((lx, ly, 0.0, 0.0)));
                    if a.proc == "gimp:vignette" {
                        set_color_value(a.filter, "x", f64::from(lx / w));
                        a.set("y", f64::from(ly / h));
                    }
                }
                TouchPhase::Move => {
                    let Some((x0, y0, ..)) = FROM.get() else { return };
                    let (dx, dy) = (lx - x0, ly - y0);
                    if a.proc == "gimp:vignette" {
                        // `gegl:vignette` 的半徑 1 = 到角落的距離(影像對角線的一半)。
                        a.set("radius", f64::from((dx * dx + dy * dy).sqrt() / ((w * w + h * h).sqrt() / 2.0)).clamp(0.0, 3.0));
                    } else {
                        set_color_value(a.filter, "length", f64::from((dx * dx + dy * dy).sqrt()).min(1000.0));
                        a.set("angle", f64::from((-dy).atan2(dx).to_degrees()));
                    }
                }
                _ => {
                    FROM.set(None);
                    global::<AdjustDrag>().set(AdjustDrag(false));
                }
            }
            return;
        }
        match e.phase {
            TouchPhase::Start => FROM.set(Some((x, y, value("brightness"), value("contrast")))),
            TouchPhase::Move => {
                let Some((x0, y0, brightness, contrast)) = FROM.get() else { return };
                a.set("brightness", (brightness + f64::from(y0 - y)).round().clamp(-127.0, 127.0));
                a.set("contrast", (contrast + f64::from(x - x0)).round().clamp(-127.0, 127.0));
            }
            _ => {
                FROM.set(None);
                global::<AdjustDrag>().set(AdjustDrag(false));
            }
        }
        return;
    }
    // A Levels picker takes the next press on the image; the rest of that press never reaches the tool.
    thread_local! {
        static PICK_PRESS: Cell<bool> = const { Cell::new(false) };
    }
    if let (Some(target), TouchPhase::Start) = (global::<AdjustPick>().get_untracked().0, e.phase) {
        let (x, y) = img(p.location.x.0, p.location.y.0);
        PICK_PRESS.set(true);
        global::<AdjustPick>().set(AdjustPick(None));
        if let Some(a) = global::<AdjustOpen>().get_untracked().0 {
            adjust_picked(&a, target, (x, y));
        }
        return;
    }
    if PICK_PRESS.get() {
        if matches!(e.phase, TouchPhase::End | TouchPhase::Cancel) {
            PICK_PRESS.set(false);
        }
        return;
    }
    let mouse = p.pointer_type == PointerType::Mouse;
    // A device without pressure reports 0.5 while down (DOM convention); the engine wants 1.0 for those.
    let pressure = |v: f32| if mouse { 1.0 } else { v };
    let raw = RawPointer {
        pos: img(p.location.x.0, p.location.y.0),
        screen_pos: (p.page.x.0, p.page.y.0),
        mods: Mods { shift: e.modifiers.shift, ctrl: e.modifiers.ctrl, alt: e.modifiers.alt },
        time_us: (e.timestamp * 1000.0) as u64,
        source: match p.pointer_type {
            PointerType::Mouse => PointerSource::Mouse,
            PointerType::Pen if p.eraser => PointerSource::Eraser,
            PointerType::Pen => PointerSource::Pen,
            _ => PointerSource::Touch,
        },
        pressure: pressure(p.pressure),
        tilt: (p.tilt_x, p.tilt_y),
        image_per_screen: 1.0 / vp.zoom.max(1e-4),
        coalesced: p
            .coalesced
            .iter()
            .map(|c| PointerSample {
                pos: img(c.location.x.0, c.location.y.0),
                pressure: pressure(c.pressure),
                tilt: (c.tilt_x, c.tilt_y),
                time_us: (c.timestamp * 1000.0) as u64,
            })
            .collect(),
    };
    let arrived = Instant::now();
    let s = session();
    // The Text tool: pressing on the active text layer puts the insertion point there (Shift extends the selection),
    // dragging selects.
    if model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT)
        && matches!(e.phase, TouchPhase::Start | TouchPhase::Move)
    {
        // A press on one of the box's handles (or Alt inside the box) drags the box: no caret or selection from it.
        thread_local! {
            static ON_HANDLE: Cell<bool> = const { Cell::new(false) };
        }
        if e.phase == TouchPhase::Start {
            let on = active_layer().filter(|l| l.text.is_some()).is_some_and(|l| {
                let rect = (l.offset.x as f32, l.offset.y as f32, (l.offset.x + l.size.w as i32) as f32, (l.offset.y + l.size.h as i32) as f32);
                let inside = raw.pos.0 >= rect.0 && raw.pos.0 < rect.2 && raw.pos.1 >= rect.1 && raw.pos.1 < rect.3;
                text_tool::handle_at(rect, raw.pos, text_tool::handle_size(1.0 / vp.zoom.max(1e-4))).is_some() || (e.modifiers.alt && inside)
            });
            ON_HANDLE.set(on);
        }
        if !ON_HANDLE.get()
        && let (Some(layer), Some(i)) = (active_layer().filter(|l| l.text.is_some()), s.text_index_at(raw.pos.0, raw.pos.1)) {
            // Presses in quick succession on the same spot: the second selects the word, the third the line
            // (`gimp_text_tool_editor_button_press`); the drag that follows leaves that selection alone.
            thread_local! {
                static CLICKS: Cell<(f64, (f32, f32), u8)> = const { Cell::new((-1e9, (0.0, 0.0), 0)) };
            }
            if e.phase == TouchPhase::Start {
                let (t, at, n) = CLICKS.get();
                let near = (raw.pos.0 - at.0).abs() <= 4.0 && (raw.pos.1 - at.1).abs() <= 4.0;
                CLICKS.set((e.timestamp, raw.pos, if near && e.timestamp - t < 500.0 && n < 3 { n + 1 } else { 1 }));
            }
            let clicks = CLICKS.get().2;
            let text = layer.text.as_ref().map_or("", |t| t.text.as_str());
            let c = match (e.phase, clicks) {
                (TouchPhase::Start, 2) => {
                    let (lo, hi) = app_core::text_edit::word_at(text, i);
                    app_core::text_edit::Caret { anchor: lo, caret: hi }
                }
                (TouchPhase::Start, 3) => {
                    let (lo, hi) = app_core::text_edit::line_at(text, i);
                    app_core::text_edit::Caret { anchor: lo, caret: hi }
                }
                (_, 2 | 3) => text_caret(layer.id, text),
                _ => {
                    let anchor = match (e.phase, TEXT_CARET.get()) {
                        (TouchPhase::Start, Some((l, c))) if l == layer.id && e.modifiers.shift => c.anchor,
                        (TouchPhase::Start, _) => i,
                        (_, Some((l, c))) if l == layer.id => c.anchor,
                        _ => i,
                    };
                    app_core::text_edit::Caret { anchor, caret: i }
                }
            };
            TEXT_CARET.set(Some((layer.id, c)));
            // The transparent input holds the keyboard and the selection the typing replaces.
            focus_text_field(Some((layer.text.as_ref().map_or("", |t| t.text.as_str()), c)));
        }
    }
    // The Move tool also grabs sample points (`gimp_move_tool`: guides and sample points near the pointer); dropping one
    // outside the image removes it.
    if model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::move_tool::MOVE) {
        let drag = global::<SampleDrag>();
        match (e.phase, drag.get().0) {
            (TouchPhase::Start, _) => {
                let points = if global::<ViewShow>().get_untracked().sample_points { model().sample_points } else { vec![] };
                let grab = points.iter().find(|sp| {
                    let (dx, dy) = ((sp.x as f32 + 0.5 - raw.pos.0) * vp.zoom, (sp.y as f32 + 0.5 - raw.pos.1) * vp.zoom);
                    (dx * dx + dy * dy).sqrt() <= 8.0
                });
                if let Some(sp) = grab {
                    drag.set(SampleDrag(Some((sp.id, sp.x as f32 + 0.5, sp.y as f32 + 0.5))));
                    return;
                }
            }
            (TouchPhase::Move, Some((id, _, _))) => {
                drag.set(SampleDrag(Some((id, raw.pos.0, raw.pos.1))));
                return;
            }
            (TouchPhase::End, Some((id, _, _))) => {
                drag.set(SampleDrag(None));
                let (w, h) = s.image_size();
                let (x, y) = (raw.pos.0.floor() as i32, raw.pos.1.floor() as i32);
                dispatch(if x >= 0 && y >= 0 && x < w as i32 && y < h as i32 { Intent::MoveSamplePoint(id, x, y) } else { Intent::RemoveSamplePoint(id) });
                return;
            }
            (TouchPhase::Cancel, Some(_)) => {
                drag.set(SampleDrag(None));
                return;
            }
            _ => {}
        }
    }
    // 籠套與 N 點變形的移動只看最新位置,而每次處理要幾十毫秒:逐一處理會在系統佇列裡排隊,畫面照著拖過的
    // 路線慢慢重播。只留最新的一個,由 8 ms 的定時器取出(見 `latest_move`)。筆畫類工具每個取樣都要,不能這樣做。
    let latest_only = model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::npd_tool::NPOINT_DEFORM || t.0 == app_core::tool::builtin::cage_tool::CAGE);
    if e.phase != TouchPhase::Move {
        flush_move();
    }
    match e.phase {
        TouchPhase::Start => {
            if trace_on() {
                UPLOAD_LAGS.lock().unwrap().clear();
            }
            s.pointer_down(&raw, Button::Primary);
        }
        TouchPhase::Move => {
            if trace_on() {
                *LAST_INPUT.lock().unwrap() = Some(arrived);
            }
            if latest_only {
                let raw = raw.clone();
                latest_move(move || session().pointer_moved(&raw));
            } else {
                s.pointer_moved(&raw);
            }
        }
        TouchPhase::End => {
            s.pointer_up(&raw, Button::Primary);
            if trace_on() {
                write_trace();
            }
        }
        TouchPhase::Cancel => s.pointer_lost(&raw),
    }
    // A mouse sends hundreds of moves a second; redrawing the panels for each one falls behind the pointer, so during
    // a drag the 8 ms UI tick publishes the model instead.
    if e.phase != TouchPhase::Move {
        publish_rubber();
        refresh_model();
    }
    // The whole cost of the event on the UI thread, the panels that redraw with the model included.
    if trace_on() && e.phase == TouchPhase::Move {
        let ms = arrived.elapsed().as_secs_f32() * 1000.0;
        TRACE.with(|t| t.borrow_mut().push((arrived, (p.location.x.0, p.location.y.0), ms, e.timestamp)));
    }
    // The Text tool: after a click the transparent input holds the keyboard, whether there is a layer or only a pending frame.
    if e.phase == TouchPhase::End && model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT) && (s.text_pending() || active_layer().is_some_and(|l| l.text.is_some())) {
        focus_text_field(None);
    }
}

pub(super) fn arrow_dir(code: &str) -> Option<app_core::tool::Dir> {
    use app_core::tool::Dir;
    match code {
        "ArrowLeft" => Some(Dir::Left),
        "ArrowRight" => Some(Dir::Right),
        "ArrowUp" => Some(Dir::Up),
        "ArrowDown" => Some(Dir::Down),
        _ => None,
    }
}

pub(super) fn send_arrow(dir: app_core::tool::Dir, shift: bool, pressed: bool) {
    use app_core::tool::{Key, KeyEvent, Mods};
    let s = session();
    s.set_view_scale(1.0 / effective_vp().zoom.max(1e-4));
    s.tool_key(&KeyEvent { key: Key::Arrow(dir), mods: Mods { shift, ctrl: false, alt: false }, pressed });
    refresh_model();
}

/// The toggle key (Ctrl) went down or up: the tools that react to it (Measure's orientation) hear it.
pub(super) fn send_modifier(pressed: bool, e: &nsh_core::KeyEvent) {
    use app_core::tool::{ModKey, Mods};
    session().modifier_changed(ModKey::Ctrl, pressed, Mods { shift: e.modifiers.shift, ctrl: pressed, alt: e.modifiers.alt });
    refresh_model();
}

/// Releasing an arrow ends the move it started.
pub(super) fn handle_key_up(e: &nsh_core::KeyEvent) {
    thread_local! {
        static LAST_UP: Cell<f64> = const { Cell::new(-1.0) };
    }
    if matches!(&*e.code, "ControlLeft" | "ControlRight") && LAST_UP.replace(e.timestamp) != e.timestamp {
        send_modifier(false, e);
    }
    if matches!(&*e.code, "ControlLeft" | "ControlRight") && global::<LayerSwitch>().get_untracked().0 {
        global::<LayerSwitch>().set(LayerSwitch(false));
    }
    if &*e.code == "Space" {
        global::<Panning>().set(Panning(false));
        global::<Drag>().set(Drag(None));
        if let Some(previous) = SPACE_TOOL.take() {
            set_tool(&previous);
        }
    }
    if let Some(dir) = arrow_dir(&e.code)
        && LAST_UP.replace(e.timestamp) != e.timestamp
    {
        send_arrow(dir, e.modifiers.shift, false);
    }
}

thread_local! {
    /// The tool to return to when the space bar that switched to Move is released.
    pub(super) static SPACE_TOOL: std::cell::RefCell<Option<ToolId>> = const { std::cell::RefCell::new(None) };
    /// The Text tool's insertion point and selection, with the layer they belong to.
    /// The Text tool's transparent input has the keyboard.
    pub(super) static TEXT_FOCUS: Cell<bool> = const { Cell::new(false) };
    pub(super) static TEXT_CARET: Cell<Option<(gimp_engine::LayerId, app_core::text_edit::Caret)>> = const { Cell::new(None) };
}

/// The insertion point of text layer `id`; a layer that has none yet gets one at the end of its text.
pub(super) fn text_caret(id: gimp_engine::LayerId, text: &str) -> app_core::text_edit::Caret {
    match TEXT_CARET.get() {
        Some((l, c)) if l == id => c,
        _ => app_core::text_edit::Caret::at(text.chars().count()),
    }
}

/// A two-finger rotation by `clockwise` degrees on screen: it turns a pending Rotate, Unified or 3D Transform, else
/// the view. GIMP's rotate gesture only ever turns the view.
pub(super) fn gesture_rotate(clockwise: f32) {
    // A view flipped once shows a turn of the image the other way round.
    let view = global::<Turn>().get_untracked().0;
    if session().turn_tool(if view.flip_h != view.flip_v { -clockwise } else { clockwise }) {
        refresh_model();
    } else {
        global::<Turn>().update(|t| t.0.rotate(clockwise));
    }
}

/// A shortcut with Ctrl (Command) or Alt. While text is being edited the clipboard keys are the text's, never the layer's.
/// False when nothing takes `combo`.
fn run_shortcut(combo: &str) -> bool {
    if global::<ChooserOpen>().get().0 {
        return false;
    }
    let editing = model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT) && active_layer().is_some_and(|l| l.text.is_some());
    if editing && matches!(combo, "Ctrl+KeyA" | "Ctrl+KeyC" | "Ctrl+KeyX" | "Ctrl+KeyV") {
        if let Some(layer) = active_layer().filter(|_| combo == "Ctrl+KeyA") {
            let end = layer.text.as_ref().map_or(0, |t| t.text.chars().count());
            TEXT_CARET.set(Some((layer.id, app_core::text_edit::Caret { anchor: 0, caret: end })));
            refresh_model();
        } else if combo == "Ctrl+KeyV" {
            paste_into_text();
        }
        return true;
    }
    let Some(action) = bound_action(combo) else { return false };
    run_action(&action);
    true
}

/// Ctrl+V in the Text tool: the clipboard's text replaces the selection (the side panel's input pastes by itself).
fn paste_into_text() {
    spawn_detached(async move {
        let clip = nsh_core::element::clipboard_text().await.replace("\r\n", "\n").replace('\r', "\n");
        let Some(layer) = active_layer().filter(|l| l.text.is_some()) else { return };
        if clip.is_empty() {
            return;
        }
        let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
        let (lo, hi) = text_caret(layer.id, &text).range();
        let chars: Vec<char> = text.chars().collect();
        let (lo, hi) = (lo.min(chars.len()), hi.min(chars.len()));
        let new: String = chars[..lo].iter().chain(clip.chars().collect::<Vec<_>>().iter()).chain(chars[hi..].iter()).collect();
        let at = lo + clip.chars().count();
        TEXT_CARET.set(Some((layer.id, app_core::text_edit::Caret::at(at))));
        dispatch(Intent::SetLayerText(new));
    });
}

/// macOS 的原生「編輯」選單佔用這些 Cmd 鍵:選單只查 keymap 綁定,查不到就交給 AppKit,`on_key_down` 收不到。
/// 在這裡綁定,讓它們和 `handle_key` 走同一套快捷鍵;有文字欄位取得焦點時,按鍵仍屬於欄位(`When::Auto`)。
pub(super) fn bind_command_keys() {
    if !cfg!(target_os = "macos") {
        return;
    }
    // 和 `bind_text_keys` 同一優先層(否則它放行用的綁定會先擋住 Undo / Redo);較新者勝,所以要在它之後綁定。
    let options = nsh_core::element::KeyOptions { over_focused: nsh_core::keymap::OverFocused::Always, ..Default::default() };
    for (stroke, combo) in [
        ("mod+z", "Ctrl+KeyZ"),
        ("mod+shift+z", "Ctrl+Shift+KeyZ"),
        ("mod+x", "Ctrl+KeyX"),
        ("mod+c", "Ctrl+KeyC"),
        ("mod+v", "Ctrl+KeyV"),
        ("mod+a", "Ctrl+KeyA"),
    ] {
        nsh_core::element::on_key_with_handle(stroke, options, move |_| {
            // 與 `handle_key` 相同的前置條件。
            if global::<ShortcutsOpen>().get_untracked().0
                || global::<CurvesOpen>().get_untracked().0
                || global::<ResponseCurve>().get_untracked().0.is_some()
                || global::<Hand>().get_untracked().0
                || (no_document() && !bound_action(combo).is_some_and(|a| a.starts_with("menu:")))
            {
                return;
            }
            run_shortcut(combo);
        });
    }
}

/// Keyboard: the active tool gets the key first (Escape cancels a stroke); otherwise GIMP's default shortcuts: each
/// tool's own (from the registry), X swap colours, D default colours (`context-actions.c`).
pub(super) fn handle_key(e: &nsh_core::KeyEvent, on_canvas: bool) {
    use app_core::tool::{Key, KeyEvent, Mods};
    thread_local! {
        /// The handler sits on two views (canvas and root) so it works wherever the focus is; a key that bubbles
        /// through both is handled once.
        static LAST_KEY: Cell<f64> = const { Cell::new(-1.0) };
    }
    // Held arrows keep moving; every other key acts once.
    if (e.repeat && !e.code.starts_with("Arrow")) || LAST_KEY.replace(e.timestamp) == e.timestamp {
        return;
    }
    // The shortcuts dialog takes the key it is waiting for; no shortcut acts while it is open.
    if global::<ShortcutsOpen>().get_untracked().0 {
        capture_shortcut(e);
        return;
    }
    if matches!(&*e.code, "ControlLeft" | "ControlRight") && !e.repeat {
        send_modifier(true, e);
        return;
    }
    // The Curves dialog takes the arrow keys and Delete for its selected point.
    if global::<CurvesOpen>().get().0 || global::<ResponseCurve>().get().0.is_some() {
        return;
    }
    // Pan mode: the tool must not receive keys.
    if global::<Hand>().get().0 {
        return;
    }
    if &*e.key == "F11" && !e.repeat {
        toggle_fullscreen();
        return;
    }
    // Without a document only the menu items that need none have something to act on (the menus are dimmed the same way).
    if no_document() {
        let combo = prefs::combo(e.modifiers.ctrl || e.modifiers.cmd, e.modifiers.shift, e.modifiers.alt, &key_code(e));
        if let Some(action) = bound_action(&combo).filter(|a| a.starts_with("menu:")) {
            run_action(&action);
        }
        return;
    }
    // Wacom's two-finger rotation arrives as Alt+F13 (clockwise) and Alt+F14, several presses per gesture.
    if e.modifiers.alt && matches!(&*e.code, "F13" | "F14") {
        gesture_rotate(if &*e.code == "F13" { 5.0 } else { -5.0 });
        return;
    }
    if e.modifiers.ctrl && e.modifiers.alt && &*e.code == "KeyF" {
        show_in_file_manager();
        return;
    }
    let m = &e.modifiers;
    let s = session();
    if &*e.key == "Escape" {
        let ev = KeyEvent { key: Key::Escape, mods: Mods { shift: m.shift, ctrl: m.ctrl, alt: m.alt }, pressed: true };
        s.tool_key(&ev);
        refresh_model();
        return;
    }
    if m.ctrl && &*e.code == "KeyH" && !global::<ChooserOpen>().get().0 {
        s.tool_key(&KeyEvent { key: Key::Char('h'), mods: Mods { shift: false, ctrl: true, alt: false }, pressed: true });
        refresh_model();
        return;
    }
    // Ctrl with the arrows and the delete keys moves and deletes by words in the text being edited.
    if m.ctrl && !m.alt && matches!(&*e.key, "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Backspace" | "Delete")
        && model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT)
        && !global::<ChooserOpen>().get().0
        && let Some(layer) = active_layer().filter(|l| l.text.is_some())
    {
        let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
        let along = layer.text.as_ref().is_some_and(|t| t.direction.is_vertical());
        let key = match &*e.key {
            "ArrowUp" if along => "ArrowLeft",
            "ArrowDown" if along => "ArrowRight",
            key => key,
        };
        if let Some((t, c)) = app_core::text_edit::apply_key(&text, text_caret(layer.id, &text), &format!("Ctrl+{key}"), m.shift) {
            TEXT_CARET.set(Some((layer.id, c)));
            if t != text { dispatch(Intent::SetLayerText(t)) } else { refresh_model() }
            return;
        }
    }
    // Shortcuts with Ctrl or Alt work even while text is being typed (the tool gets the first chance at Undo, see
    // `Session::dispatch`).
    let combo = prefs::combo(m.ctrl || m.cmd, m.shift, m.alt, &key_code(e));
    if (m.ctrl || m.cmd || m.alt) && run_shortcut(&combo) {
        return;
    }
    if m.ctrl || m.alt || m.cmd || global::<ChooserOpen>().get().0 {
        return;
    }
    // The Text tool edits the active text layer (insertion point, selection with Shift+arrows; see `app_core::text_edit`).
    if model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT) {
        // An empty frame waiting for its first character: the tool makes the layer from it.
        if s.text_pending() {
            let mut chars = e.key.chars();
            let key = match (&*e.key, chars.next(), chars.next()) {
                ("Escape", _, _) => Some(Key::Escape),
                (_, Some(c), None) => Some(Key::Char(c)),
                _ => None,
            };
            if let Some(key) = key {
                s.tool_key(&KeyEvent { key, mods: Mods { shift: m.shift, ctrl: false, alt: false }, pressed: true });
                // The layer must exist before the next key arrives, or that key would find no text layer (and be taken for a
                // tool shortcut): wait for the one command that makes it.
                s.host().executor().flush();
                s.pump();
                refresh_model();
                return;
            }
        }
        if let Some(layer) = active_layer().filter(|l| l.text.is_some()) {
            let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
            let state = text_caret(layer.id, &text);
            // Up and Down keep the horizontal position, which the character columns of `apply_key` cannot.
            // In vertical text they go along the column, which is what Left and Right do for `apply_key`.
            let along = layer.text.as_ref().is_some_and(|t| t.direction.is_vertical());
            let vertical = match &*e.key {
                "ArrowUp" if !along => s.text_index_vertical(state.caret, false),
                "ArrowDown" if !along => s.text_index_vertical(state.caret, true),
                _ => None,
            };
            if let Some(i) = vertical {
                TEXT_CARET.set(Some((layer.id, app_core::text_edit::Caret { anchor: if m.shift { state.anchor } else { i }, caret: i })));
                refresh_model();
                return;
            }
            let key = match &*e.key {
                "ArrowUp" if along => "ArrowLeft",
                "ArrowDown" if along => "ArrowRight",
                key => key,
            };
            if let Some((t, c)) = app_core::text_edit::apply_key(&text, state, key, m.shift) {
                TEXT_CARET.set(Some((layer.id, c)));
                if t != text {
                    dispatch(Intent::SetLayerText(t));
                } else {
                    refresh_model();
                }
                return;
            }
        }
    }
    // GIMP's `space-bar-action` (pan): while Space is held the pointer pans, with or without the button.
    if &*e.code == "Space" && !m.ctrl && !m.alt && !m.cmd {
        space_pressed();
        return;
    }
    // Applies what the active tool holds (rotate, scale).
    if &*e.key == "Enter" {
        let ev = KeyEvent { key: Key::Enter, mods: Mods { shift: m.shift, ctrl: false, alt: false }, pressed: true };
        s.tool_key(&ev);
        refresh_model();
        return;
    }
    // Arrow keys go to the active tool (the move tool nudges the layer).
    if let Some(dir) = arrow_dir(&e.code) {
        send_arrow(dir, m.shift, true);
        return;
    }
    // By physical key, so the shortcuts do not depend on the keyboard layout.
    // Tab moves the focus everywhere but on the canvas, where it is GIMP's "Hide Docks".
    if &*e.key == "Tab" && !on_canvas {
        return;
    }
    if let Some(action) = bound_action(&combo) {
        run_action(&action);
    }
}

pub(super) fn set_tool(id: &ToolId) {
    if let Some(now) = model().tool_id.filter(|now| now != id) {
        PREVIOUS_TOOL.set(Some(now));
    }
    global::<Hand>().set(Hand(false));
    global::<Drag>().set(Drag(None));
    session().set_tool(id);
    refresh_model();
}

/// Changes an option of the active tool.
pub(super) fn set_option(name: &str, value: gimp_engine::Value) {
    if name == "shape-type"
        && let gimp_engine::Value::String(shape) = &value {
            global::<LastShape>().set(LastShape(Some(shape.clone())));
        }
    session().set_tool_option(name, value);
    refresh_model();
}

pub(super) fn set_stabilizer(k: StabilizerKind) {
    set_option("stabilizer", gimp_engine::Value::String(app_core::tool::builtin::options::stabilizer_name(k).into()));
}

/// Hands the active tool's rubber band to the renderer (`[kind, x0, y0, x1, y1, radius]`, kind 0 rectangle, 1 ellipse,
/// 2 rectangle with rounded corners).
pub(super) fn publish_rubber() {
    use app_core::tool::OverlayShape;
    let s = session();
    let band = s.host().overlay().shapes.iter().find_map(|(_, shape)| match *shape {
        OverlayShape::Rect { from, to } => Some([0.0, from.0, from.1, to.0, to.1, 0.0]),
        OverlayShape::Ellipse { from, to } => Some([1.0, from.0, from.1, to.0, to.1, 0.0]),
        OverlayShape::RoundRect { from, to, radius } => Some([2.0, from.0, from.1, to.0, to.1, radius]),
        _ => None,
    });
    let mut guides = Guides::default();
    for (_, shape) in &s.host().overlay().shapes {
        match shape {
            // 以四分之一像素為單位的整數:整數的序列化遠比浮點數快,上萬條線時差很多。
            OverlayShape::Mesh(lines) => guides.mesh.extend(lines.iter().flatten().map(|v| (v * 4.0).round() as i32)),
            OverlayShape::Polyline { points, closed } => {
                let mut line: Vec<[f32; 2]> = points.iter().map(|p| [p.0, p.1]).collect();
                line.extend(closed.then(|| line.first().copied()).flatten());
                guides.lines.push(line);
            }
            OverlayShape::Handle { at, kind } => guides.handles.push([at.0, at.1, match kind {
                app_core::tool::HandleKind::Square => 0.0,
                app_core::tool::HandleKind::Circle => 1.0,
                app_core::tool::HandleKind::Selected => 2.0,
            }]),
            OverlayShape::Crosshair { at } => guides.handles.push([at.0, at.1, 0.0]),
            OverlayShape::ShiftSelection { by } => guides.ant_shift = [by.0, by.1],
            OverlayShape::Shade { keep, opacity } => guides.shade = Some([keep.0 .0, keep.0 .1, keep.1 .0, keep.1 .1, *opacity]),
            _ => {}
        }
    }
    // The Text tool's insertion point (a line) and selection (a filled box per row), on the active text layer.
    if model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT) {
        // While the box is dragged its new bounds are the tool's overlay (drawn above), so the layer's own frame waits.
        let dragging_box = session().host().overlay().shapes.iter().any(|(_, sh)| matches!(sh, app_core::tool::OverlayShape::Rect { .. }));
        if let Some(layer) = active_layer().filter(|l| l.text.is_some()).filter(|_| !session().text_pending() && !dragging_box) {
            let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
            let c = text_caret(layer.id, &text);
            let s = session();
            // The text box: the layer's bounds, dashed like a guide.
            let (x0, y0, x1, y1) = (layer.offset.x as f32, layer.offset.y as f32, (layer.offset.x + layer.size.w as i32) as f32, (layer.offset.y + layer.size.h as i32) as f32);
            guides.lines.push(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]);
            // The handles of the box (`text_tool::handle_rects`): squares outside the corners and edges, a crosshair in the middle.
            let side = text_tool::handle_size(1.0 / effective_vp().zoom.max(1e-4));
            for (h, r) in text_tool::handle_rects((x0, y0, x1, y1), side) {
                if h == text_tool::BoxHandle::Center {
                    guides.handles.push([(r.0 + r.2) / 2.0, (r.1 + r.3) / 2.0, 4.0]);
                } else {
                    guides.lines.push(vec![[r.0, r.1], [r.2, r.1], [r.2, r.3], [r.0, r.3], [r.0, r.1]]);
                }
            }
            if let Some((x, y, h)) = s.text_caret_rect(c.caret) {
                // Vertical text: the insertion point lies across the column.
                let vertical = layer.text.as_ref().is_some_and(|t| t.direction.is_vertical());
                guides.caret = Some(if vertical { [x, y, x + h, y] } else { [x, y, x, y + h] });
            }
            let (lo, hi) = c.range();
            if lo != hi {
                // Row by row: from the start of the selection to the end of its row, and so on.
                let chars: Vec<char> = text.chars().collect();
                let mut from = lo;
                while from < hi {
                    let to = chars[from..hi].iter().position(|ch| *ch == '\n').map_or(hi, |p| from + p);
                    if let (Some(a), Some(b)) = (s.text_caret_rect(from), s.text_caret_rect(to)) {
                        let vertical = layer.text.as_ref().is_some_and(|t| t.direction.is_vertical());
                        guides.fills.push(if vertical { [a.0, a.1, a.0 + a.2, b.1] } else { [a.0, a.1, b.0, b.1 + b.2] });
                    }
                    from = to + 1;
                }
            }
        }
    }
    // The sample points (a point being dragged follows the pointer).
    let dragged = global::<SampleDrag>().get().0;
    let shown = global::<ViewShow>().get().sample_points;
    for sp in model().sample_points.into_iter().filter(|_| shown) {
        let (x, y) = match dragged {
            Some((id, x, y)) if id == sp.id => (x, y),
            _ => (sp.x as f32 + 0.5, sp.y as f32 + 0.5),
        };
        guides.handles.push([x, y, 3.0]);
    }
    // The visible paths; the Paths tool draws the one it edits itself.
    let editing = model().tool_id.as_ref().is_some_and(|t| t.0 == path_tool::PATH);
    for p in model().paths.iter().filter(|p| p.visible && !(p.active && editing)) {
        for stroke in &p.strokes {
            let mut line: Vec<[f32; 2]> = stroke.flatten().into_iter().map(|p| [p.0, p.1]).collect();
            line.extend(stroke.closed.then(|| line.first().copied()).flatten());
            guides.lines.push(line);
        }
    }
    // The image's guides; the ones a drag holds are drawn from the drag's own overlay.
    if !model().hide_guides {
        let (w, h) = s.image_size();
        let held = s.dragged_guides();
        for g in model().guides.iter().filter(|g| !held.contains(&g.id)) {
            let p = g.position as f32;
            guides.lines.push(match g.orientation {
                gimp_engine::Orientation::Horizontal => vec![[0.0, p], [w as f32, p]],
                gimp_engine::Orientation::Vertical => vec![[p, 0.0], [p, h as f32]],
            });
        }
    }
    if global::<Rubber>().get().0 != band {
        global::<Rubber>().set(Rubber(band));
    }
    let pending = Pending(s.pending());
    let unclosed = Unclosed(s.unclosed());
    if global::<Unclosed>().get() != unclosed {
        global::<Unclosed>().set(unclosed);
    }
    if global::<Pending>().get() != pending {
        global::<Pending>().set(pending);
    }
    let fields = s.tool_fields();
    if global::<Fields>().get().0 != fields {
        // A field that disappears never reports its blur.
        if fields.is_empty() {
            global::<ChooserOpen>().set(ChooserOpen(false));
        }
        global::<Fields>().set(Fields(fields));
    }
    if global::<Guides>().get() != guides {
        global::<Guides>().set(guides);
    }
}

/// One typed value of the pending operation: a label and a number field.
pub(super) fn field_widget(item: ReadSignal<app_core::tool::ToolField>, _index: ReadSignal<usize>) -> impl IntoElement {
    let now = item.get_untracked();
    panel::number_row(now.label, "", move || round3(item.get().value), (now.min, now.max), move |v| {
        session().set_tool_field(item.get_untracked().name, v);
        refresh_model();
    })
}

/// The rotation centre as one of nine places on the frame (GIMP's pivot selector).
pub(super) fn pivot_selector() -> impl IntoElement {
    let row = |first: u8| {
        let cell = move |n: u8, label: &'static str| {
            control!(button(), || BTN())
                .on_press(move || {
                    session().set_tool_field("pivot", f64::from(first + n));
                    refresh_model();
                })
                .child(text(label).text_color(rgb(TEXT())))
        };
        const MARKS: [[&str; 3]; 3] = [["↖", "↑", "↗"], ["←", "•", "→"], ["↙", "↓", "↘"]];
        let marks = MARKS[usize::from(first / 3)];
        view().flex_row().gap(px(SWATCH_GAP)).child(cell(0, marks[0])).child(cell(1, marks[1])).child(cell(2, marks[2]))
    };
    view().flex_col().gap(px(SWATCH_GAP)).child(row(0)).child(row(3)).child(row(6))
}

/// Something waits for Enter or Escape (see `Session::pending`).
#[derive(Clone, Default, PartialEq)]
pub(super) struct Pending(pub(super) bool);

/// The tool is still placing the points of an area: `Some(whether it can be closed)`.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Unclosed(pub(super) Option<bool>);

/// Cancel / Apply, floating at the bottom of the canvas while an operation waits; the same as Escape / Enter.
pub(super) fn pending_bar() -> impl IntoElement {
    let action = |label: &'static str, key: app_core::tool::Key| {
        control!(button(), || BTN())
            .h(px(PANEL_H))
            .flex_row()
            .items_center()
            .on_press(move || {
                use app_core::tool::{KeyEvent, Mods};
                global::<ChooserOpen>().set(ChooserOpen(false));
                session().tool_key(&KeyEvent { key, mods: Mods::default(), pressed: true });
                refresh_model();
            })
            .child(text(move || label.to_string()).text_color(rgb(TEXT())))
    };
    when(
        || !no_document() && !global::<Hand>().get().0 && global::<Pending>().get().0,
        move || {
            view().absolute().left_0().right_0().bottom_4().flex_row().justify_center().child(
                view()
                    .flex_row()
                    .gap(px(GAP))
                    .p(px(GAP))
                    .bg(rgb(PANEL()))
                    .border_1()
                    .border_color(rgb(BORDER()))
                    .child(action("Cancel", app_core::tool::Key::Escape))
                    .child(when(|| global::<Unclosed>().get().0.is_none(), move || action("Apply", app_core::tool::Key::Enter)))
                    .child(when(
                        || global::<Unclosed>().get().0.is_some(),
                        || {
                            control!(button(), || BTN())
                                .h(px(PANEL_H))
                                .flex_row()
                                .items_center()
                                .on_press(|| {
                                    session().close_shape();
                                    refresh_model();
                                })
                                .child(text("Close cage").text_color(rgb(if global::<Unclosed>().get().0 == Some(true) { TEXT() } else { MUTED() })))
                        },
                    )),
            )
        },
    )
}

/// The pending operation's values.
pub(super) fn pending_fields() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(PANEL_GAP))
        .child(each(|| global::<Fields>().get().0, |f: &app_core::tool::ToolField| f.name, field_widget))
        .child(when(|| global::<Fields>().get().0.iter().any(|f| f.name == "center-x"), pivot_selector))
        .child(when(
            || model().tool_id.as_ref().is_some_and(|t| t.0 == "gimp:rect-select" || t.0 == "gimp:ellipse-select"),
            || {
                control!(button(), || BTN())
                    .on_press(|| {
                        session().set_tool_field("auto-shrink", 0.0);
                        refresh_model();
                    })
                    .child(text("Auto shrink").text_color(rgb(TEXT())))
            },
        ))
}

/// One option of the active tool in the property bar: a toggle, a choice, or a number typed into an input.
/// Values that went through `f32` would otherwise fill the field with digits.
pub(super) fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// The options the panel has no component of its own for: a line of text, and a response curve.
pub(super) fn option_widget(item: ReadSignal<app_core::OptionRow>, _index: ReadSignal<usize>) -> impl IntoElement {
    use app_core::OptionValue;
    // A line of text typed in, applied as it changes.
    let line = view()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .child(text(move || item.get().label).text_color(rgb(TEXT())))
        .child(
            nsh_core::element::input()
                .label(move || item.get().label)
                .value(move || match item.get().value {
                    OptionValue::Text(t) => t,
                    _ => String::new(),
                })
                .on_change(move |t: &str| {
                    session().set_tool_option(&item.get_untracked().name, gimp_engine::Value::String(t.to_owned()));
                    refresh_model();
                })
                .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
                .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
                .flex_1()
                .h(px(PANEL_H))
                .px_2()
                .rounded(px(RADIUS))
                .bg(rgb(BTN()))
                .border_1()
                .border_color(rgb(BORDER()))
                .text_color(rgb(TEXT())),
        );
    // A response curve is edited on a graph, not typed.
    let is_curve = move || item.get().name.ends_with("-curve");
    let curve = view().child(chip(
        move || format!("{}…", item.get().label),
        || false,
        move || {
            let row = item.get_untracked();
            if let OptionValue::Text(text) = row.value {
                let editor = app_core::curve_editor::CurveEditor::from_text(&text);
                global::<ResponseCurve>().set(ResponseCurve(Some((row.name.to_string(), row.label.to_string(), editor))));
            }
        },
    ));
    view()
        .child(when(move || !is_curve() && matches!(item.get().value, OptionValue::Text(_)), move || line.clone()))
        .child(when(move || is_curve(), move || curve.clone()))
}

/// Twenty common colours, two rows of ten.
pub(super) const PALETTE: [u32; 20] = [
    0x000000, 0xffffff, 0x7f7f7f, 0xc3c3c3, 0x880015, 0xed1c24, 0xff7f27, 0xfff200, 0xffc90e, 0xb97a57, //
    0x22b14c, 0xb5e61d, 0x00a2e8, 0x99d9ea, 0x3f48cc, 0x7092be, 0xa349a4, 0xc8bfe7, 0xffaec9, 0xefe4b0,
];

/// The text of the active text layer, `None` when the active layer is not one.
pub(super) fn active_text() -> Option<String> {
    model().layers.iter().find(|l| l.active).and_then(|l| l.text.as_ref().map(|t| t.text.clone()))
}

/// The selection of a text input (UTF-16 units) becomes the Text tool's selection: the style buttons and the canvas follow it.
pub(super) fn caret_from_input(s: &nsh_core::element::Selection) {
    let Some(layer) = active_layer().filter(|l| l.text.is_some()) else { return };
    let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
    let at = |u: u32| {
        let mut n = 0u32;
        text.chars().take_while(|c| { let keep = n < u; n += c.len_utf16() as u32; keep }).count()
    };
    let c = app_core::text_edit::Caret { anchor: at(s.start), caret: at(s.end) };
    if TEXT_CARET.get() != Some((layer.id, c)) {
        TEXT_CARET.set(Some((layer.id, c)));
        refresh_model();
    }
}

thread_local! {
    /// The transparent input over the canvas that receives the typing of the Text tool (see `text_field`).
    pub(super) static TEXT_FIELD: Cell<Option<nsh_core::element::ElementRef>> = const { Cell::new(None) };
}

/// How far the transparent input is moved from the text box so that its own caret is where the engine's insertion point is: the
/// input method puts its candidate window at the input's caret, and the input lays the text out with its own font and wrapping.
#[derive(Clone, Default, PartialEq)]
pub(super) struct CaretShift(pub(super) f32, pub(super) f32);

/// The text being composed by an input method (empty when none): drawn at the insertion point, underlined.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Preedit(pub(super) String);

/// Where the Text tool's box is on screen, relative to the canvas, with the text's size in screen pixels: the active text layer's
/// box, or the pending frame's insertion point. `None` when the tool is not in use.
pub(super) fn text_box_on_screen() -> Option<(f32, f32, f32, f32, f32)> {
    if no_document() || !model().tool_id.as_ref().is_some_and(|t| t.0 == text_tool::TEXT) {
        return None;
    }
    let (vp, s) = (effective_vp(), session());
    if s.text_pending() {
        let at = s.host().overlay().shapes.iter().find_map(|(_, shape)| match shape {
            app_core::tool::OverlayShape::Polyline { points, .. } => points.first().copied(),
            _ => None,
        })?;
        let size = s.host().option_values().and_then(|(_, o)| o.float("font-size")).unwrap_or(24.0) as f32 * vp.zoom;
        return Some((at.0 * vp.zoom + vp.pan_x, at.1 * vp.zoom + vp.pan_y, 200.0, size * 1.3, size));
    }
    let layer = active_layer().filter(|l| l.text.is_some())?;
    let size = layer.text.as_ref().map_or(24.0, |t| t.size) * vp.zoom;
    Some((layer.offset.x as f32 * vp.zoom + vp.pan_x, layer.offset.y as f32 * vp.zoom + vp.pan_y, (layer.size.w as f32 * vp.zoom).max(40.0), (layer.size.h as f32 * vp.zoom).max(size), size))
}

/// Text entered in `text_field`: the first characters make the layer of a pending frame, then it is the layer's text.
pub(super) fn text_field_changed(t: &str) {
    let s = session();
    s.preview_preedit(0, 0, "");
    if s.text_pending() {
        use app_core::tool::{Key, KeyEvent, Mods};
        let Some(first) = t.chars().find(|c| !c.is_control()) else { return };
        s.tool_key(&KeyEvent { key: Key::Char(first), mods: Mods { shift: false, ctrl: false, alt: false }, pressed: true });
        s.host().executor().flush();
        s.pump();
        refresh_model();
        if t.chars().count() > 1 {
            dispatch(Intent::SetLayerText(t.to_owned()));
        }
    } else if active_layer().is_some_and(|l| l.text.is_some()) {
        if t.trim().is_empty() {
            s.text_emptied();
            s.host().executor().flush();
            s.pump();
            refresh_model();
            focus_text_field(None);
        } else {
            dispatch(Intent::SetLayerText(t.to_owned()));
        }
    }
}

/// The input method composes `text` at the insertion point: it goes into the layer for the screen only, underlined. With no
/// layer yet (a pending frame) it is drawn at the insertion point by `preedit_view`.
pub(super) fn composition_changed(text: &str) {
    global::<Preedit>().set(Preedit(text.to_owned()));
    let s = session();
    if s.text_pending() {
        return;
    }
    let Some(layer) = active_layer().filter(|l| l.text.is_some()) else { return };
    let plain = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
    let c = text_caret(layer.id, &plain);
    s.preview_preedit(c.anchor.min(c.caret), c.anchor.max(c.caret), text);
}

/// Puts the selection of the Text tool into the transparent input and gives it the keyboard.
pub(super) fn focus_text_field(select: Option<(&str, app_core::text_edit::Caret)>) {
    let Some(field) = TEXT_FIELD.get() else { return };
    if let Some((text, c)) = select {
        let u = |n: usize| text.chars().take(n).map(|ch| ch.len_utf16() as u32).sum::<u32>();
        field.set_selection(u(c.anchor), u(c.caret));
    } else if session().text_pending() {
        // The input still holds the text of the layer edited before: the first typed characters replace it.
        field.select_all();
    }
    field.focus();
}

/// Space went down (GIMP's `space-bar-action`).
pub(super) fn space_pressed() {
    match pref_index("space-action", 0) {
        0 => global::<Panning>().set(Panning(true)),
        1 => {
            // Held: the Move tool; released: the tool that was in use.
            if SPACE_TOOL.with_borrow(Option::is_none) {
                SPACE_TOOL.set(model().tool_id);
                set_tool(&ToolId(app_core::tool::builtin::move_tool::MOVE.into()));
            }
        }
        _ => {}
    }
}

thread_local! {
    pub(super) static SPACE_KEY: std::cell::RefCell<Option<nsh_core::element::KeyBindingHandle>> = const { std::cell::RefCell::new(None) };
}

/// A button, layer row or tab that was clicked keeps the keyboard focus, and Space would press it again instead of panning
/// (GIMP's canvas takes Space). A control focused with the keyboard still gets its Space, as do text inputs.
pub(super) fn bind_space_key() {
    use nsh_core::{element::KeyOptions, keymap::OverFocused};
    let options = KeyOptions { over_focused: OverFocused::Pointer, repeat: true, ..Default::default() };
    let handle = nsh_core::element::on_key_with_handle("space", options, |_| {
        if !global::<ChooserOpen>().get_untracked().0 {
            space_pressed();
        }
    });
    SPACE_KEY.with(|k| *k.borrow_mut() = Some(handle));
}

thread_local! {
    pub(super) static TEXT_KEYS: std::cell::RefCell<Vec<nsh_core::element::KeyBindingHandle>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The keys the transparent input would use for itself (its own undo, the arrows, ...) that the Text tool does differently, as
/// `gimptexttool-editor.c`: Ctrl+Z / Y undo and redo the document, Ctrl+B / I / U style the selection, Up and Down follow the
/// layout of the engine (wrapped lines, the same horizontal position). They fire inside the input (`When::Always`); while it has
/// no focus they pass through, so the shortcuts keep working elsewhere.
pub(super) fn bind_text_keys() {
    use app_core::text_markup::StyleChange;
    use nsh_core::{element::KeyOptions, keymap::{OverFocused, When}};
    let options = KeyOptions { when: When::Always, over_focused: OverFocused::Always, pass_through: true, repeat: true, ..Default::default() };
    let mut handles = Vec::new();
    let mut bind = |stroke: &'static str, action: fn()| {
        handles.push(nsh_core::element::on_key_with_handle(stroke, options, move |_| {
            if TEXT_FOCUS.get() {
                action();
            }
        }));
    };
    bind("mod+z", || dispatch(Intent::Undo));
    bind("mod+shift+z", || dispatch(Intent::Redo));
    bind("mod+y", || dispatch(Intent::Redo));
    bind("mod+b", || apply_text_style(StyleChange::Bold));
    bind("mod+i", || apply_text_style(StyleChange::Italic));
    bind("mod+u", || apply_text_style(StyleChange::Underline));
    bind("up", || move_text_caret_vertically(false));
    bind("down", || move_text_caret_vertically(true));
    TEXT_KEYS.with(|k| *k.borrow_mut() = handles);
}

/// Whether the bindings of `bind_text_keys` take their keys (the input has the focus) or let them through.
pub(super) fn set_text_keys(focused: bool) {
    TEXT_KEYS.with(|k| k.borrow().iter().for_each(|h| h.set_pass_through(!focused)));
}

/// Up / Down in the Text tool: the insertion point goes one line up or down in the engine's layout.
pub(super) fn move_text_caret_vertically(down: bool) {
    let Some(layer) = active_layer().filter(|l| l.text.is_some()) else { return };
    let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
    let state = text_caret(layer.id, &text);
    // In vertical text Up and Down go along the column: the previous or next character.
    let along = layer.text.as_ref().is_some_and(|t| t.direction.is_vertical());
    let next = if along { Some(if down { (state.caret + 1).min(text.chars().count()) } else { state.caret.saturating_sub(1) }) } else { session().text_index_vertical(state.caret, down) };
    if let Some(i) = next {
        let c = app_core::text_edit::Caret::at(i);
        TEXT_CARET.set(Some((layer.id, c)));
        focus_text_field(Some((&text, c)));
        refresh_model();
    }
}

/// A transparent input over the canvas: the input method, the typing, the selection keys and copy / cut / paste of the Text tool
/// come from it (as in `nsh_base::otp_input`: the input is there for the keyboard, what the user sees is drawn by the engine).
/// GIMP does the same with a `GtkIMContext` (`gimptexttool-editor.c`: key presses go to the input method first).
pub(super) fn text_field() -> impl IntoElement {
    let field = nsh_core::element::element_ref();
    TEXT_FIELD.set(Some(field));
    bind_text_keys();
    bind_space_key();
    bind_command_keys();
    let geometry = || text_box_on_screen();
    nsh_core::element::input()
        .element_ref(&field)
        .multiline(true)
        .absolute()
        .left(move || Length::from(px(geometry().map_or(-10000.0, |g| turned(g.0, g.1).0 + global::<CaretShift>().get().0))))
        .top(move || Length::from(px(geometry().map_or(-10000.0, |g| turned(g.0, g.1).1 + global::<CaretShift>().get().1))))
        .w(move || px(geometry().map_or(1.0, |g| g.2)))
        .h(move || px(geometry().map_or(1.0, |g| g.3)))
        .p_0()
        .border(px(0.0))
        .bg(nsh_core::color::transparent_black())
        .text_color(nsh_core::color::transparent_black())
        .selection_color(nsh_core::color::transparent_black())
        .caret(false)
        .pointer_events(nsh_core::PointerEvents::None)
        .label("Text")
        .value(|| if session().text_pending() { String::new() } else { active_text().unwrap_or_default() })
        .on_change(|t: &str| text_field_changed(t))
        .on_selection_change(caret_from_input)
        .on_caret_move(|c: &nsh_core::element::CaretEvent| {
            // The input's caret (in its own coordinates) is where it is drawn: move the input so that it lands on the engine's.
            let (Some(g), Some(target)) = (text_box_on_screen(), caret_on_screen()) else { return };
            let shift = global::<CaretShift>().get();
            // The field itself stays upright; only its caret (where the input method shows up) is put on the turned caret.
            let (corner, target) = (turned(g.0, g.1), turned(target.0, target.1));
            let at = (corner.0 + shift.0 + c.bounds.origin.x.0, corner.1 + shift.1 + c.bounds.origin.y.0);
            let d = (target.0 - at.0, target.1 - at.1);
            if d.0.abs() > 0.5 || d.1.abs() > 0.5 {
                global::<CaretShift>().set(CaretShift(shift.0 + d.0, shift.1 + d.1));
            }
        })
        .on_composition_change(|c: &nsh_core::element::Composition| composition_changed(&c.text))
        // Up and Down follow the engine's layout (wrapped lines, the same horizontal position), not the input's own.
        .on_focus(|| {
            TEXT_FOCUS.set(true);
            set_text_keys(true);
            global::<ChooserOpen>().set(ChooserOpen(true));
        })
        .on_blur(|| {
            TEXT_FOCUS.set(false);
            set_text_keys(false);
            global::<ChooserOpen>().set(ChooserOpen(false));
        })
}

/// The insertion point on the screen: `(x, y, line height, font size)`.
pub(super) fn caret_on_screen() -> Option<(f32, f32, f32, f32)> {
    let (vp, s) = (effective_vp(), session());
    if s.text_pending() {
        let (l, t, _, h, size) = text_box_on_screen()?;
        return Some((l, t, h, size));
    }
    let layer = active_layer().filter(|l| l.text.is_some())?;
    let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
    let (x, y, h) = s.text_caret_rect(text_caret(layer.id, &text).caret)?;
    Some((x * vp.zoom + vp.pan_x, y * vp.zoom + vp.pan_y, h * vp.zoom, layer.text.as_ref().map_or(24.0, |t| t.size) * vp.zoom))
}

/// The text composed before there is a layer, at the insertion point, underlined (see `composition_changed`).
pub(super) fn preedit_view() -> impl IntoElement {
    when(
        || !global::<Preedit>().get().0.is_empty() && session().text_pending(),
        || {
            text(|| global::<Preedit>().get().0)
                .text_color(rgb(TEXT()))
                .text_size(|| Length::from(px(caret_on_screen().map_or(14.0, |c| c.3))))
                .underline()
                .bg(rgb(PANEL()))
                .absolute()
                .left(|| Length::from(px(caret_on_screen().map_or(0.0, |c| turned(c.0, c.1).0))))
                .top(|| Length::from(px(caret_on_screen().map_or(0.0, |c| turned(c.0, c.1).1))))
        },
    )
}

/// Text tool > Open text file: the file's UTF-8 content replaces the layer's text.
pub(super) fn open_text_file() {
    spawn_detached(async move {
        match FileDialog::new().title(tr("Open Text File")).button_label(tr("Open")).open_file().await {
            Ok(Some(path)) => match std::fs::read_to_string(&path) {
                Ok(text) => dispatch(Intent::SetLayerText(text)),
                Err(e) => global::<FileStatus>().set(FileStatus(format!("Open failed: {e}"))),
            },
            Ok(None) => {}
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Open failed: {e}"))),
        }
    });
}

/// The Text tool's text: typed into this input and applied to the layer as it changes (the engine merges the steps of one
/// editing run into one undo step).
pub(super) fn text_input() -> impl IntoElement {
    nsh_core::element::input()
        .placeholder(tr("Layer text"))
        .multiline(true)
        .value(|| active_text().unwrap_or_default())
        .on_change(|t: &str| dispatch(Intent::SetLayerText(t.to_owned())))
        // The selection made here is the one the style buttons act on (UTF-16 units to characters).
        .on_selection_change(caret_from_input)
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
        .w_full()
        .min_h(px(FIELD_H * 2.0))
        .p_2()
        .bg(rgb(BTN()))
        .border_1()
        .border_color(rgb(BORDER()))
        .text_color(rgb(TEXT()))
}
