//! NSH front-end for the shared application layer (`app-core`): toolbox, property bar, layer panel and a GPU-view canvas.
//!
//! The canvas is a GPU view: tiles are pulled from the engine and drawn on NSH's render thread (see `renderer`).
//! The UI thread owns input, the view model and (in scenario mode) the scripted workload.
//!
//! Input: left-drag paints (live preview while dragging, one undo step on release); right-drag pans; wheel zooms at the cursor.
//! Env: `CANVAS_SCENARIO=1` runs the scripted workload, writes `bench-nsh-app.txt`, then exits; `CANVAS_SIZE=WxH`.

mod icons;
mod renderer;
mod theme;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use app_core::tool::action::clamp_pan;
use app_core::tool::builtin::magnify::MAGNIFY;
use app_core::tool::builtin::{bucket_fill, color_picker, flip_tool, magnify, move_tool, paint, select, transform_tool};
use app_core::tool::{ToolId, ViewAction};
use app_core::{Intent, LayerRow, Model, Scenario, Session, StabilizerKind, Viewport, image_size_from_env};
use icons::icon;
use nsh_base::{ColorChannel, ColorPickerEvent, ColorSpace, SliderValue, button, color_area, color_field, color_picker as color_picker_widget, color_slider, number_input, popover, slider};
use theme::*;
use nsh_core::element::ImageSrc;
use nsh_core::geometry::{Axis, Bounds, Points};
use nsh_core::{JsonValue, element::desktop::window as app_window, prelude::*};
use nsh_gpu::GpuViewExt;
use renderer::CanvasRenderer;

static SESSION: OnceLock<Session> = OnceLock::new();
/// Why `--open` fell back to the demo document.
static OPEN_ERROR: OnceLock<String> = OnceLock::new();

/// The engine session, shared by the UI thread and the render thread.
pub fn session() -> &'static Session {
    SESSION.get_or_init(|| {
        let (w, h) = image_size_from_env();
        let t = Instant::now();
        // `--open <png>`: start on that file (File > Open starts another window this way).
        let args: Vec<String> = std::env::args().collect();
        if let Some(path) = args.iter().position(|a| a == "--open").and_then(|i| args.get(i + 1)) {
            match Session::open(path.into()) {
                Ok(s) => return s,
                Err(e) => {
                    eprintln!("cannot open {path}: {e}");
                    let _ = OPEN_ERROR.set(format!("Cannot open {path}: {e}"));
                }
            }
        }
        let s = Session::new(w, h);
        eprintln!("session ready in {:.0} ms ({w}x{h})", t.elapsed().as_secs_f32() * 1e3);
        s
    })
}

/// UI-thread viewport in points. `None` = not touched by the user yet, show "fit".
#[derive(Clone, Default, PartialEq)]
struct Vp(Option<[f32; 3]>);

#[derive(Clone, Default, PartialEq)]
struct ViewSize(f32, f32);

#[derive(Clone, Default, PartialEq)]
struct Drag(Option<(f32, f32)>);

#[derive(Clone, Default, PartialEq)]
struct Hud(String);

#[derive(Clone, Default, PartialEq)]
struct ModelSig(Model);

/// Rubber band of the selection drag in image coordinates: `[kind (0 rect, 1 ellipse), x0, y0, x1, y1]`.
#[derive(Clone, Default, PartialEq)]
struct Rubber(Option<[f32; 5]>);

/// Lines and handles of the active tool in image coordinates (the transform tools' outline).
#[derive(Clone, Default, PartialEq)]
struct Guides {
    lines: Vec<Vec<[f32; 2]>>,
    handles: Vec<[f32; 2]>,
}

/// The typed values of the active tool's pending operation.
#[derive(Clone, Default, PartialEq)]
struct Fields(Vec<app_core::tool::ToolField>);

/// A colour chooser is open: letters typed into its field are not tool shortcuts.
#[derive(Clone, Default, PartialEq)]
struct ChooserOpen(bool);

/// Zoom of the view in percent (reported by the render thread).
#[derive(Clone, Default, PartialEq)]
struct ZoomPct(f32);

/// The colour panel edits the background colour instead of the foreground.
#[derive(Clone, Default, PartialEq)]
struct EditBg(bool);

/// The tool each toolbox group last showed (index into its tools).
#[derive(Clone, Default, PartialEq)]
struct Recent([usize; 9]);

/// Toolbox groups: one button each, showing the tool used last; the property bar's first slot switches within a group.
const GROUPS: [&[&str]; 9] = [
    &[move_tool::MOVE],
    &[select::RECT_SELECT, select::ELLIPSE_SELECT, select::FUZZY_SELECT, select::BY_COLOR_SELECT],
    &[transform_tool::ROTATE, transform_tool::SCALE, flip_tool::FLIP],
    &[paint::PAINTBRUSH],
    &[paint::PENCIL],
    &[paint::ERASER],
    &[bucket_fill::BUCKET_FILL],
    &[color_picker::COLOR_PICKER],
    &[magnify::MAGNIFY],
];

fn tool_icon(id: &str) -> &'static str {
    match id {
        move_tool::MOVE => "move",
        select::RECT_SELECT => "select-rect",
        select::ELLIPSE_SELECT => "select-ellipse",
        select::FUZZY_SELECT => "select-fuzzy",
        select::BY_COLOR_SELECT => "select-color",
        transform_tool::ROTATE => "rotate",
        transform_tool::SCALE => "scale",
        flip_tool::FLIP => "flip",
        paint::PAINTBRUSH => "brush",
        paint::PENCIL => "pencil",
        paint::ERASER => "eraser",
        bucket_fill::BUCKET_FILL => "bucket",
        color_picker::COLOR_PICKER => "picker",
        _ => "zoom",
    }
}

fn group_of(id: &str) -> Option<usize> {
    GROUPS.iter().position(|g| g.contains(&id))
}

fn active_group() -> Option<usize> {
    if global::<Hand>().get().0 { return None; }
    model().tool_id.as_ref().and_then(|t| group_of(&t.0))
}

#[derive(Clone, Default, PartialEq)]
struct Hand(bool);

#[derive(Clone, Default, PartialEq)]
struct Hover(Option<[f32; 2]>);

#[derive(Clone, Default, PartialEq)]
struct FileStatus(String);

/// Which side panel sections are folded: bit 0 colour, bit 1 layers.
#[derive(Clone, Default, PartialEq)]
struct Folded(u8);

/// Counts close requests that need the "discard changes?" question.
#[derive(Clone, Default, PartialEq)]
struct CloseAsk(u32);

/// Closes the window, asking first when the document has unsaved changes.
fn request_close() {
    if model().dirty {
        global::<CloseAsk>().set(CloseAsk(global::<CloseAsk>().get().0 + 1));
    } else {
        nsh_core::element::desktop::quit();
    }
}


fn effective_vp() -> Viewport {
    let size = global::<ViewSize>().get();
    match global::<Vp>().get().0 {
        Some([zoom, pan_x, pan_y]) => Viewport { zoom, pan_x, pan_y },
        None => {
            let (iw, ih) = session().image_size();
            Viewport::fit(iw as f32, ih as f32, size.0, size.1)
        }
    }
}

fn store_vp(v: Viewport) {
    global::<Vp>().set(Vp(Some([v.zoom, v.pan_x, v.pan_y])));
}

/// Stores a viewport the user scrolled or zoomed, keeping the image reachable.
fn store_user_vp(mut v: Viewport) {
    let size = global::<ViewSize>().get();
    let (iw, ih) = session().image_size();
    clamp_pan(&mut v, (size.0, size.1), (iw as f32, ih as f32));
    store_vp(v);
}

/// Pumps engine events and publishes the model to the UI signal when it changed.
fn refresh_model() {
    let s = session();
    s.pump();
    // Zoom requests of the active tool.
    for action in s.take_view_actions() {
        apply_view_action(action);
    }
    // The tool clears its band when a result arrives, which happens without any pointer event.
    publish_rubber();
    let m = s.model();
    // Remember which tool each toolbox group showed last.
    if let Some(t) = &m.tool_id {
        if let Some(g) = group_of(&t.0) {
            let i = GROUPS[g].iter().position(|x| *x == t.0).unwrap_or(0);
            let recent = global::<Recent>();
            if recent.get().0[g] != i {
                let mut all = recent.get().0;
                all[g] = i;
                recent.set(Recent(all));
            }
        }
    }
    if global::<ModelSig>().get().0.serial != m.serial {
        global::<ModelSig>().set(ModelSig(m));
    }
}

fn dispatch(intent: Intent) {
    session().dispatch(intent);
    refresh_model();
}

// ---- input trace (CANVAS_TRACE=1): how fast the pointer events arrive and how long they take to reach the screen ----

fn trace_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CANVAS_TRACE").is_some())
}

/// When the newest pointer event arrived, and for every upload since then how old that event was.
static LAST_INPUT: Mutex<Option<Instant>> = Mutex::new(None);
static UPLOAD_LAGS: Mutex<Vec<f32>> = Mutex::new(Vec::new());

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
    static TRACE: RefCell<Vec<(Instant, (f32, f32), f32)>> = const { RefCell::new(Vec::new()) };
}

fn percentile(v: &mut [f32], p: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() - 1) as f32 * p) as usize]
}

fn write_trace() {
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
    let slow = gaps.iter().filter(|g| **g > 20.0).count();
    let text = format!(
        "pointer events {} in {:.2} s = {:.0} events/s\n\
         gap between events (ms): p50 {:.1}  p95 {:.1}  max {:.1}  ({} gaps over 20 ms)\n\
         distance between events (points): p50 {:.1}  p95 {:.1}  max {:.1}\n\
         dispatch per event (ms): p50 {:.2}  p95 {:.2}  max {:.2}\n\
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
fn tool_touch(e: &nsh_core::TouchEvent) {
    use app_core::tool::{Button, Mods, PointerSample, PointerSource, RawPointer};
    use nsh_core::{PointerType, TouchPhase};
    let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
    let vp = effective_vp();
    let pos = (p.page.x.0, p.page.y.0);
    if global::<Hand>().get().0 {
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
    global::<Hover>().set(Hover(match e.phase {
        TouchPhase::Cancel => None,
        TouchPhase::End if !matches!(p.pointer_type, PointerType::Mouse) => None,
        _ => Some([p.location.x.0, p.location.y.0]),
    }));
    let mouse = p.pointer_type == PointerType::Mouse;
    // A device without pressure reports 0.5 while down (DOM convention); the engine wants 1.0 for those.
    let pressure = |v: f32| if mouse { 1.0 } else { v };
    let img = |x: f32, y: f32| vp.screen_to_image(x, y);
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
            s.pointer_moved(&raw);
            if trace_on() {
                let ms = arrived.elapsed().as_secs_f32() * 1000.0;
                TRACE.with(|t| t.borrow_mut().push((arrived, (p.location.x.0, p.location.y.0), ms)));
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
    publish_rubber();
    refresh_model();
}

fn arrow_dir(code: &str) -> Option<app_core::tool::Dir> {
    use app_core::tool::Dir;
    match code {
        "ArrowLeft" => Some(Dir::Left),
        "ArrowRight" => Some(Dir::Right),
        "ArrowUp" => Some(Dir::Up),
        "ArrowDown" => Some(Dir::Down),
        _ => None,
    }
}

fn send_arrow(dir: app_core::tool::Dir, shift: bool, pressed: bool) {
    use app_core::tool::{Key, KeyEvent, Mods};
    let s = session();
    s.set_view_scale(1.0 / effective_vp().zoom.max(1e-4));
    s.tool_key(&KeyEvent { key: Key::Arrow(dir), mods: Mods { shift, ctrl: false, alt: false }, pressed });
    refresh_model();
}

/// Releasing an arrow ends the move it started.
fn handle_key_up(e: &nsh_core::KeyEvent) {
    thread_local! {
        static LAST_UP: Cell<f64> = const { Cell::new(-1.0) };
    }
    if let Some(dir) = arrow_dir(&e.code)
        && LAST_UP.replace(e.timestamp) != e.timestamp
    {
        send_arrow(dir, e.modifiers.shift, false);
    }
}

/// Keyboard: the active tool gets the key first (Escape cancels a stroke); otherwise GIMP's default shortcuts: each
/// tool's own (from the registry), X swap colours, D default colours (`context-actions.c`).
fn handle_key(e: &nsh_core::KeyEvent) {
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
    // Pan mode: the tool must not receive keys.
    if global::<Hand>().get().0 {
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
    if m.ctrl || m.alt || m.cmd || global::<ChooserOpen>().get().0 {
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
    let letter = e.code.strip_prefix("Key").and_then(|c| c.chars().next()).map(|c| c.to_ascii_lowercase());
    let tool = s.tools().into_iter().find(|t| {
        t.shortcut.is_some_and(|k| matches!(k.key, Key::Char(c) if Some(c) == letter) && k.mods.shift == m.shift)
    });
    if let Some(t) = tool {
        set_tool(&t.id);
    } else if !m.shift && &*e.code == "KeyX" {
        s.swap_colors();
        refresh_model();
    } else if !m.shift && &*e.code == "KeyD" {
        s.reset_colors();
        refresh_model();
    }
}

fn set_tool(id: &ToolId) {
    global::<Hand>().set(Hand(false));
    global::<Drag>().set(Drag(None));
    session().set_tool(id);
    refresh_model();
}

/// Changes an option of the active tool.
fn set_option(name: &str, value: gimp_engine::Value) {
    session().set_tool_option(name, value);
    refresh_model();
}

fn set_stabilizer(k: StabilizerKind) {
    set_option("stabilizer", gimp_engine::Value::String(app_core::tool::builtin::options::stabilizer_name(k).into()));
}

/// Hands the active tool's rubber band to the renderer (`[kind, x0, y0, x1, y1]`, kind 0 rectangle, 1 ellipse).
fn publish_rubber() {
    use app_core::tool::OverlayShape;
    let s = session();
    let band = s.host().overlay().shapes.iter().find_map(|(_, shape)| match *shape {
        OverlayShape::Rect { from, to } => Some([0.0, from.0, from.1, to.0, to.1]),
        OverlayShape::Ellipse { from, to } => Some([1.0, from.0, from.1, to.0, to.1]),
        _ => None,
    });
    let mut guides = Guides::default();
    for (_, shape) in &s.host().overlay().shapes {
        match shape {
            OverlayShape::Polyline { points, closed } => {
                let mut line: Vec<[f32; 2]> = points.iter().map(|p| [p.0, p.1]).collect();
                line.extend(closed.then(|| line.first().copied()).flatten());
                guides.lines.push(line);
            }
            OverlayShape::Handle { at, .. } | OverlayShape::Crosshair { at } => guides.handles.push([at.0, at.1]),
            _ => {}
        }
    }
    if global::<Rubber>().get().0 != band {
        global::<Rubber>().set(Rubber(band));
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
fn field_widget(item: ReadSignal<app_core::tool::ToolField>, _index: ReadSignal<usize>) -> impl IntoElement {
    let now = item.get_untracked();
    view()
        .flex_row()
        .items_center()
        .gap_1()
        .child(text(move || item.get().label.to_owned()).text_color(rgb(TEXT)))
        .child(
            number_input()
                .value(move || Some(item.get().value))
                .min(Some(now.min))
                .max(Some(now.max))
                .input_style(|s| s.w(px(72.0)).text_color(rgb(TEXT)).bg(rgb(BTN)))
                .on_change(move |v: &Option<f64>| {
                    if let Some(v) = *v {
                        session().set_tool_field(item.get_untracked().name, v);
                        refresh_model();
                    }
                })
                // Keys typed here are not tool shortcuts.
                .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
                .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false))),
        )
}

/// The pending operation's values with its Apply / Cancel buttons.
fn pending_fields() -> impl IntoElement {
    let send = |key| {
        use app_core::tool::{KeyEvent, Mods};
        global::<ChooserOpen>().set(ChooserOpen(false));
        session().tool_key(&KeyEvent { key, mods: Mods::default(), pressed: true });
        refresh_model();
    };
    let action = move |label: &'static str, key: app_core::tool::Key| {
        button()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .bg(rgb(BTN))
            .on_press(move || send(key))
            .child(text(move || label.to_string()).text_color(rgb(TEXT)))
    };
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(each(|| global::<Fields>().get().0, |f: &app_core::tool::ToolField| f.name, field_widget))
        .child(action("Apply", app_core::tool::Key::Enter))
        .child(action("Cancel", app_core::tool::Key::Escape))
}

/// One option of the active tool in the property bar: a toggle, or a number with - / + buttons.
fn option_widget(item: ReadSignal<app_core::OptionRow>, _index: ReadSignal<usize>) -> impl IntoElement {
    use app_core::OptionValue;
    let toggle = view().child(
        button()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .bg(move || rgb(if matches!(item.get().value, OptionValue::Bool(true)) { BTN_ON } else { BTN }))
            .on_press(move || {
                if let OptionValue::Bool(b) = item.get().value {
                    session().set_tool_option(&item.get().name, gimp_engine::Value::Bool(!b));
                    refresh_model();
                }
            })
            .child(text(move || item.get().label).text_color(rgb(TEXT))),
    );
    let step = move |dir: f64| {
        if let OptionValue::Float { value, min, max } = item.get().value {
            let step = if max - min >= 100.0 { 5.0 } else { (max - min) / 20.0 };
            session().set_tool_option(&item.get().name, gimp_engine::Value::Float((value + dir * step).clamp(min, max)));
            refresh_model();
        }
    };
    let number = view()
        .flex_row()
        .items_center()
        .gap_1()
        .child(text(move || match item.get().value {
            OptionValue::Float { value, .. } => format!("{} {:.0}", item.get().label, value),
            _ => String::new(),
        })
        .text_color(rgb(TEXT)))
        .child(button().px(px(8.0)).py(px(4.0)).rounded(px(4.0)).bg(rgb(BTN)).on_press(move || step(-1.0)).child(text(|| "-").text_color(rgb(TEXT))))
        .child(button().px(px(8.0)).py(px(4.0)).rounded(px(4.0)).bg(rgb(BTN)).on_press(move || step(1.0)).child(text(|| "+").text_color(rgb(TEXT))));
    let choices = move || {
        let row = item.get();
        match row.value {
            OptionValue::Choice { current, choices } => choices
                .into_iter()
                .map(|(value, label)| {
                    let on = value == current;
                    (row.name.clone(), value, label, on)
                })
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        }
    };
    view()
        .flex_row()
        .gap_1()
        .child(each(choices, |c: &(String, String, String, bool)| c.1.clone(), choice_button))
        .child(when(move || matches!(item.get().value, OptionValue::Bool(_)), move || toggle.clone()))
        .child(when(move || matches!(item.get().value, OptionValue::Float { .. }), move || number.clone()))
}

/// One value of a choice option: `(option, value, label, selected)`.
fn choice_button(item: ReadSignal<(String, String, String, bool)>, _index: ReadSignal<usize>) -> impl IntoElement {
    button()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(4.0))
        .bg(move || rgb(if item.get().3 { BTN_ON } else { BTN }))
        .on_press(move || set_option(&item.get().0, gimp_engine::Value::String(item.get().1)))
        .child(text(move || item.get().2).text_color(rgb(TEXT)))
}

/// The colour panel: saturation / brightness area, hue slider, the two colours, a hex field and a few swatches.
/// It edits the foreground colour, or the background after pressing that swatch.
fn color_panel() -> impl IntoElement {
    let editing_bg = || global::<EditBg>().get().0;
    let color_of = |background: bool| {
        let m = model();
        let [r, g, b] = if background { m.background } else { m.foreground };
        rgb(u32::from_be_bytes([0, r, g, b]))
    };
    let swatch = move |background: bool| {
        view()
            .focusable(true)
            .w(px(28.0))
            .h(px(28.0))
            .border_2()
            .border_color(move || rgb(if editing_bg() == background { 0xffffff } else { BORDER }))
            .bg(move || color_of(background))
            .on_press(move || global::<EditBg>().set(EditBg(background)))
    };
    let palette = [0xf5ece4u32, 0xf4a98b, 0xf5b83d, 0x76803a, 0x26a69a, 0x1475b0, 0x6fa3ff, 0x6e6275];
    let mut row = view().flex_row().gap_2();
    for c in palette {
        row = row.child(view().focusable(true).w(px(24.0)).h(px(24.0)).bg(rgb(c)).on_press(move || {
            let [_, r, g, b] = c.to_be_bytes();
            let c = gimp_engine::Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 };
            session().set_color(editing_bg(), c);
            refresh_model();
        }));
    }
    color_picker_widget()
        .value(move || Some(Hsla::from(color_of(editing_bg()))))
        .on_change(move |e: &ColorPickerEvent| {
            if let ColorPickerEvent::Change(value, _) = e {
                let c = nsh_core::Rgba::from(*value);
                session().set_color(editing_bg(), gimp_engine::Rgba { r: c.r, g: c.g, b: c.b, a: 1.0 });
                refresh_model();
            }
        })
        .child(
            view()
                .flex_col()
                .gap_2()
                .p_2()
                .child(
                    view()
                        .flex_row()
                        .gap_2()
                        .child(color_area().accessibility_label("Saturation and brightness").flex_1().h(px(150.0)).thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).border_2().border_color(rgb(0xffffff))))
                        .child(
                            color_slider()
                                .color_space(ColorSpace::Hsb)
                                .channel(ColorChannel::Hue)
                                .axis(Axis::Vertical)
                                .accessibility_label("Hue")
                                .w(px(18.0))
                                .h(px(150.0))
                                .items_center()
                                .track_style(|s| s.w(px(10.0)).h(px(150.0)).rounded(px(5.0)))
                                .thumb_style(|s| s.size(px(14.0)).rounded(px(7.0)).border_2().border_color(rgb(0xffffff))),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(swatch(false))
                        .child(swatch(true))
                        .child(
                            color_field()
                                .accessibility_label("Hex colour")
                                .flex_1()
                                .h(px(32.0))
                                .px_2()
                                .bg(rgb(BTN))
                                .border_1()
                                .border_color(rgb(BORDER))
                                .text_color(rgb(TEXT)),
                        )
                        .child(button()
                            .w(px(HIT))
                            .h(px(32.0))
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .bg(move || rgb(if model().tool_id.as_ref().is_some_and(|t| t.0 == color_picker::COLOR_PICKER) { BTN_ON } else { BTN }))
                            .text_color(rgb(TEXT))
                            .on_press(|| set_tool(&ToolId::new(color_picker::COLOR_PICKER)))
                            .child(icon("picker", 20.0))),
                )
                .child(row),
        )
}

fn model() -> Model {
    global::<ModelSig>().get().0
}

/// A small text button; `active` highlights it.
fn chip(label: impl Fn() -> String + 'static, active: impl Fn() -> bool + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    button()
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(2.0))
        .bg(move || rgb(if active() { BTN_ON } else { BTN }))
        .on_press(press)
        .child(text(move || label()).text_color(rgb(TEXT)))
}

/// A square button with an icon; `enabled` false dims it and ignores presses.
fn icon_button(name: &'static str, enabled: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    let on = enabled.clone();
    button()
        .w(px(HIT))
        .h(px(HIT))
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(px(2.0))
        .bg(rgb(BTN))
        .on_press(move || {
            if enabled() {
                press()
            }
        })
        .child(view().text_color(move || rgb(if on() { TEXT } else { MUTED })).child(icon(name, ICON)))
}

fn separator() -> impl IntoElement {
    view().w(px(1.0)).h(px(24.0)).bg(rgb(BORDER))
}

/// A number field with the same value on a slider: `value` and `set` are in the field's unit.
fn value_field(
    label: &'static str,
    unit: &'static str,
    value: impl Fn() -> f64 + Clone + 'static,
    range: (f64, f64),
    slider_max: f64,
    set: impl Fn(f64) + Clone + 'static,
) -> impl IntoElement {
    let (shown, on_slider) = (value.clone(), value);
    let (set_field, set_slider) = (set.clone(), set);
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(text(move || label).text_color(rgb(MUTED)))
        .child(
            number_input()
                .value(move || Some(shown()))
                .min(Some(range.0))
                .max(Some(range.1))
                .input_style(|s| s.w(px(56.0)).text_color(rgb(TEXT)).bg(rgb(BTN)))
                .on_change(move |v: &Option<f64>| {
                    if let Some(v) = *v {
                        set_field(v);
                    }
                })
                // Keys typed here are not tool shortcuts.
                .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
                .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false))),
        )
        .child(text(move || unit).text_color(rgb(MUTED)))
        .child(
            slider()
                .min(range.0)
                .max(slider_max)
                .step(1.0)
                .value(move || Some(SliderValue::Single(on_slider().min(slider_max))))
                .on_change(move |v: &SliderValue| set_slider(v.start()))
                .w(px(110.0))
                .h(px(16.0))
                .justify_center()
                .track_style(|s| s.h(px(4.0)).rounded(px(2.0)).bg(rgb(BORDER)))
                .range_style(|s| s.bg(rgb(BTN_ON)))
                .thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).bg(rgb(0xffffff))),
        )
}

/// One row of a menu.
#[derive(Clone)]
enum Entry {
    Item(String, Rc<dyn Fn()>),
    Sep,
    /// A number: label, current value, setter, range.
    Field(&'static str, Rc<dyn Fn() -> f64>, Rc<dyn Fn(f64)>, (f64, f64)),
}

fn entry(label: &str, run: impl Fn() + 'static) -> Entry {
    Entry::Item(label.to_owned(), Rc::new(run))
}

fn intent_entry(label: &str, intent: Intent) -> Entry {
    entry(label, move || dispatch(intent.clone()))
}

/// The active layer, if any.
fn active_layer() -> Option<LayerRow> {
    model().layers.into_iter().find(|l| l.active)
}

/// `trigger` opens a popup holding `content`; `open` lets the content close it.
fn popup(open: Signal<bool>, trigger: impl IntoElement + 'static, content: impl IntoElement + 'static) -> impl IntoElement {
    popover()
        .open(move || Some(open.get()))
        .on_open_change(move |e: &nsh_base::PopoverEvent| {
            if let nsh_base::PopoverEvent::OpenChange(now, _) = e {
                open.set(*now);
            }
        })
        .popup_style(|s| s.bg(rgb(PANEL)).p_1().border_1().border_color(rgb(BORDER)))
        .trigger(trigger)
        .child(content)
}

/// A menu: its `trigger` opens a list of `entries`; choosing one runs it and closes the menu.
fn dropdown(trigger: impl IntoElement + 'static, entries: Vec<Entry>) -> impl IntoElement {
    dropdown_with(signal(false), trigger, entries)
}

/// Like [`dropdown`], with an `open` signal the caller can also set.
fn dropdown_with(open: Signal<bool>, trigger: impl IntoElement + 'static, entries: Vec<Entry>) -> impl IntoElement {
    let mut list = view().flex_col().min_w(px(200.0));
    for e in entries {
        list = match e {
            Entry::Item(label, run) => list.child(
                button()
                    .flex_row()
                    .px(px(12.0))
                    .py(px(6.0))
                    .on_press(move || {
                        run();
                        open.set(false);
                    })
                    .child(text(move || label.clone()).text_color(rgb(TEXT))),
            ),
            Entry::Sep => list.child(view().py(px(4.0)).child(view().h(px(1.0)).bg(rgb(BORDER)))),
            Entry::Field(label, get, set, range) => list.child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px(px(12.0))
                    .py(px(4.0))
                    .child(text(move || label).text_color(rgb(MUTED)))
                    .child(
                        number_input()
                            .value(move || Some(get()))
                            .min(Some(range.0))
                            .max(Some(range.1))
                            .input_style(|s| s.w(px(64.0)).text_color(rgb(TEXT)).bg(rgb(BTN)))
                            .on_change(move |v: &Option<f64>| {
                                if let Some(v) = *v {
                                    set(v);
                                }
                            })
                            .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
                            .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false))),
                    ),
            ),
        };
    }
    popup(open, trigger, list)
}

/// The group the active tool belongs to shows its own way to pick a variant: the tools of the group, or the brush.
fn tool_switcher(labels: Rc<HashMap<String, String>>) -> impl IntoElement {
    let mut row = view().flex_row().items_center();
    for g in 0..GROUPS.len() {
        let labels = labels.clone();
        row = row.child(when(move || active_group() == Some(g), move || switcher_for(g, labels.clone())));
    }
    row
}

fn switcher_for(g: usize, labels: Rc<HashMap<String, String>>) -> impl IntoElement {
    let tools = GROUPS[g];

    let label_of = {
        let labels = labels.clone();
        move || model().tool_id.as_ref().and_then(|t| labels.get(&t.0).cloned()).unwrap_or_default()
    };
    let slot = |label: Box<dyn Fn() -> String>| {
        view().flex_row().items_center().gap_1().h(px(HIT)).px_2().text_color(rgb(TEXT)).child(text(move || label()).text_color(rgb(TEXT)))
    };
    let holder = view().flex_row().items_center();
    if tools.len() > 1 {
        let entries = tools
            .iter()
            .map(|id| {
                let id = *id;
                entry(labels.get(id).map_or(id, String::as_str), move || set_tool(&ToolId::new(id)))
            })
            .collect();
        holder.child(dropdown(slot(Box::new(label_of)).child(icon("chevron", 16.0)), entries))
    } else {
        holder.child(slot(Box::new(label_of)))
    }
}

/// The paintbrush controls of the property bar (shown only for tools that have them).
fn brush_fields() -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(value_field("Size", "px", || model().brush_size as f64, (1.0, 1000.0), 200.0, |v| {
            set_option("size", gimp_engine::Value::Float(v))
        }))
        .child(separator())
        .child(value_field("Opacity", "%", || (model().brush_opacity * 100.0).round() as f64, (0.0, 100.0), 100.0, |v| {
            set_option("opacity", gimp_engine::Value::Float(v / 100.0))
        }))
        .child(separator())
        .child(value_field("Hardness", "%", || (model().brush_hardness * 100.0).round() as f64, (0.0, 100.0), 100.0, |v| {
            set_option("hardness", gimp_engine::Value::Float(v / 100.0))
        }))
        .child(separator())
        .child(brush_more())
}

/// The brush options the property bar has no room for.
fn brush_more() -> impl IntoElement {
    let open = signal(false);
    let stabilizer = |label: &'static str, k: StabilizerKind| chip(move || label.to_string(), move || model().stabilizer == k, move || set_stabilizer(k));
    let content = view()
        .flex_col()
        .gap_2()
        .p_2()
        .child(value_field("Spacing", "%", || (model().brush_spacing * 100.0).round() as f64, (1.0, 5000.0), 200.0, |v| {
            set_option("spacing", gimp_engine::Value::Float(v / 100.0))
        }))
        .child(chip(
            || "Lock to view".into(),
            || model().brush_lock_to_view,
            || set_option("lock-to-view", gimp_engine::Value::Bool(!model().brush_lock_to_view)),
        ))
        .child(chip(
            || "Incremental".into(),
            || model().brush_incremental,
            || set_option("incremental", gimp_engine::Value::Bool(!model().brush_incremental)),
        ))
        .child(text(|| "Stroke").text_color(rgb(MUTED)))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap_1()
                .child(stabilizer("Raw", StabilizerKind::Raw))
                .child(stabilizer("Curve", StabilizerKind::Curve))
                .child(stabilizer("Smooth", StabilizerKind::Smooth))
                .child(stabilizer("Smooth+Curve", StabilizerKind::SmoothCurve)),
        );
    popup(open, chip(|| "More".into(), || false, || {}), content)
}

/// One toolbox group: shows the tool used last in it and picks that tool. A group with several tools has a small
/// triangle in its corner (or a long press) that lists them.
fn rail_button(g: usize, labels: &HashMap<String, String>) -> impl IntoElement {
    let tools = GROUPS[g];
    let mut icons = view().flex_row().items_center().justify_center();
    for id in tools {
        let id = *id;
        icons = icons.child(when(move || tools[global::<Recent>().get().0[g]] == id, move || icon(tool_icon(id), ICON)));
    }
    let shown = move || tools[global::<Recent>().get().0[g]];
    let open = signal(false);
    let main = button()
        .w(px(HIT))
        .h(px(HIT))
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(px(2.0))
        .bg(move || rgb(if active_group() == Some(g) { BTN_ON } else { PANEL }))
        .text_color(rgb(TEXT))
        .on_press(move || set_tool(&ToolId::new(shown())))
        .child(icons);
    let wrapper = view().relative().w(px(HIT)).h(px(HIT));
    if tools.len() == 1 {
        return wrapper.child(main);
    }
    let entries = tools.iter().map(|&id| entry(&labels[id], move || set_tool(&ToolId::new(id)))).collect();
    let corner = view()
        .focusable(true)
        .absolute()
        .bottom_0()
        .right_0()
        .w(px(16.0))
        .h(px(16.0))
        .flex_row()
        .items_center()
        .justify_center()
        .text_color(rgb(MUTED))
        .child(icon("triangle", 7.0));
    wrapper.on_long_press(move || open.set(true)).child(main).child(dropdown_with(open, corner, entries))
}

/// The zoom tool's buttons that act on the whole view at once, set apart from the direction option of click / drag.
fn zoom_controls() -> impl IntoElement {
    let step = |label: &'static str, action: ViewAction| {
        button()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .bg(rgb(BTN))
            .on_press(move || apply_view_action(action))
            .child(text(move || label.to_string()).text_color(rgb(TEXT)))
    };
    view()
        .flex_row()
        .items_center()
        .gap_1()
        .child(view().w(px(1.0)).h(px(20.0)).mx(px(8.0)).bg(rgb(BTN)))
        .child(step("+", ViewAction::Step { out: false }))
        .child(step("−", ViewAction::Step { out: true }))
        .child(step("100%", ViewAction::ActualSize))
}

fn apply_view_action(action: ViewAction) {
    let mut v = effective_vp();
    let size = global::<ViewSize>().get();
    let (iw, ih) = session().image_size();
    action.apply(&mut v, (size.0, size.1), (iw as f32, ih as f32));
    store_vp(v);
}

thread_local! {
    /// Layer thumbnails of one document revision.
    static THUMBS: RefCell<(u64, HashMap<u64, ImageSrc>)> = RefCell::new((0, HashMap::new()));
}

const THUMB: f32 = 36.0;

/// The layer's thumbnail (the whole layer scaled to fit a square), cached until the document changes.
fn thumbnail(layer: &LayerRow) -> (ImageSrc, f32, f32) {
    let scale = THUMB / layer.size.w.max(layer.size.h).max(1) as f32;
    let (w, h) = (((layer.size.w as f32 * scale).round() as u32).max(1), ((layer.size.h as f32 * scale).round() as u32).max(1));
    let revision = model().revision;
    let src = THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        if t.0 != revision {
            *t = (revision, HashMap::new());
        }
        t.1.entry(layer.id.0)
            .or_insert_with(|| {
                let pixels = session().layer_preview(layer.id, w, h).unwrap_or_else(|_| vec![0; (w * h * 4) as usize]);
                ImageSrc::rgba(w, h, pixels)
            })
            .clone()
    });
    (src, w as f32, h as f32)
}

fn layer_row(item: ReadSignal<LayerRow>, _index: ReadSignal<usize>) -> impl IntoElement {
    let eye = |name: &'static str, shown: fn(&LayerRow) -> bool| {
        when(move || shown(&item.get()), move || icon(name, 20.0))
    };
    let now = item.get_untracked();
    let (_, tw, th) = thumbnail(&now);
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .px_2()
        .h(px(48.0))
        .bg(move || rgb(if item.get().active { BTN_ON } else { PANEL }))
        .text_color(rgb(TEXT))
        .child(
            button()
                .flex_row()
                .items_center()
                .justify_center()
                .w(px(28.0))
                .h(px(28.0))
                .on_press(move || dispatch(Intent::ToggleVisible(item.get().id)))
                .child(eye("eye", |l| l.visible))
                .child(eye("eye-off", |l| !l.visible)),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_center()
                .w(px(THUMB + 4.0))
                .h(px(THUMB + 4.0))
                .bg(rgb(BG))
                .child(image(move || thumbnail(&item.get()).0).w(px(tw)).h(px(th))),
        )
        .child(
            button()
                .flex_1()
                .flex_row()
                .items_center()
                .gap_2()
                .h(px(44.0))
                .on_press(move || dispatch(Intent::SelectLayer(item.get().id)))
                .child(text(move || item.get().name).text_color(rgb(TEXT)))
                .child(when(move || item.get().floating, || text(|| "Floating").text_color(rgb(MUTED)))),
        )
}

const BLENDS: [(gimp_engine::BlendMode, &str); 7] = [
    (gimp_engine::BlendMode::Normal, "Normal"),
    (gimp_engine::BlendMode::Multiply, "Multiply"),
    (gimp_engine::BlendMode::Screen, "Screen"),
    (gimp_engine::BlendMode::Overlay, "Overlay"),
    (gimp_engine::BlendMode::Darken, "Darken"),
    (gimp_engine::BlendMode::Lighten, "Lighten"),
    (gimp_engine::BlendMode::Difference, "Difference"),
];

/// Blend mode and opacity of the active layer, the scrolling layer list, and the layer buttons that stay at the bottom.
fn layers_panel() -> impl IntoElement {
    let has_layer = || active_layer().is_some();
    let blend_name = || {
        let mode = active_layer().map(|l| l.blend);
        BLENDS.iter().find(|(m, _)| Some(*m) == mode).map_or("Normal", |(_, n)| n).to_owned()
    };
    let entries = BLENDS
        .iter()
        .map(|&(mode, name)| {
            entry(name, move || {
                if let Some(l) = active_layer() {
                    dispatch(Intent::SetBlend(l.id, mode));
                }
            })
        })
        .collect();
    let blend = dropdown(
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_1()
            .w(px(130.0))
            .h(px(32.0))
            .px_2()
            .bg(rgb(BTN))
            .border_1()
            .border_color(rgb(BORDER))
            .text_color(rgb(TEXT))
            .child(text(move || blend_name()).text_color(rgb(TEXT)))
            .child(icon("chevron", 16.0)),
        entries,
    );
    let opacity = view()
        .flex_row()
        .items_center()
        .gap_1()
        .child(text(|| "Opacity").text_color(rgb(MUTED)))
        .child(
            number_input()
                .value(|| Some(active_layer().map_or(100.0, |l| (l.opacity * 100.0).round() as f64)))
                .min(Some(0.0))
                .max(Some(100.0))
                .input_style(|s| s.w(px(48.0)).text_color(rgb(TEXT)).bg(rgb(BTN)).border_1().border_color(rgb(BORDER)))
                .on_change(|v: &Option<f64>| {
                    if let (Some(v), Some(l)) = (*v, active_layer()) {
                        dispatch(Intent::SetOpacity(l.id, (v / 100.0) as f32));
                    }
                })
                .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
                .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false))),
        )
        .child(text(|| "%").text_color(rgb(MUTED)));
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.0))
        .gap_2()
        .p_2()
        .child(view().flex_row().items_center().justify_between().child(blend).child(opacity))
        .child(scroll().flex_1().min_h(px(0.0)).child(each(move || model().layers, |l: &LayerRow| l.id.0, layer_row)))
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap_2()
                .child(icon_button("plus", || true, || dispatch(Intent::AddLayer)))
                .child(icon_button("duplicate", has_layer, || {
                    if let Some(l) = active_layer() {
                        dispatch(Intent::DuplicateLayer(l.id));
                    }
                }))
                .child(icon_button("trash", has_layer, || {
                    if let Some(l) = active_layer() {
                        dispatch(Intent::RemoveLayer(l.id));
                    }
                })),
        )
}

fn folded(bit: u8) -> bool {
    global::<Folded>().get().0 & bit != 0
}

/// A section title that folds its section when pressed.
fn section_header(label: &'static str, bit: u8) -> impl IntoElement {
    button()
        .flex_row()
        .items_center()
        .justify_between()
        .px_2()
        .h(px(36.0))
        .w_full()
        .bg(rgb(PANEL))
        .text_color(rgb(TEXT))
        .on_press(move || global::<Folded>().set(Folded(global::<Folded>().get().0 ^ bit)))
        .child(text(move || label).text_color(rgb(TEXT)))
        .child(
            view()
                .text_color(rgb(MUTED))
                .child(when(move || !folded(bit), || icon("chevron", 16.0)))
                .child(when(move || folded(bit), || icon("chevron-right", 16.0))),
        )
}

fn hairline() -> impl IntoElement {
    view().h(px(1.0)).bg(rgb(BORDER))
}

/// Exports the flattened image as PNG to a file picked in the system dialog.
fn export_png() {
    let _ = spawn(async move {
        let name = format!("{}.png", model().doc_name);
        let picked = FileDialog::new()
            .title("Export PNG")
            .button_label("Export")
            .file_name(name)
            .filter(FileFilter::new("PNG image", ["png"]))
            .save_file()
            .await;
        let note = match picked {
            Ok(Some(path)) => match session().export_png(path.clone()) {
                Ok(()) => format!("Exported {}", path.display()),
                Err(e) => format!("Export failed: {e}"),
            },
            Ok(None) => return,
            Err(e) => format!("Export failed: {e}"),
        };
        global::<FileStatus>().set(FileStatus(note));
    });
}

/// Picks a PNG and opens it in another window of this program (this window's document stays as it is).
fn open_png() {
    let _ = spawn(async move {
        let picked = FileDialog::new()
            .title("Open PNG")
            .button_label("Open")
            .filter(FileFilter::new("PNG image", ["png"]))
            .open_file()
            .await;
        let note = match picked {
            Ok(Some(path)) => {
                let started = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--open").arg(&path).spawn());
                match started {
                    Ok(_) => format!("Opening {} in a new window", path.display()),
                    Err(e) => format!("Open failed: {e}"),
                }
            }
            Ok(None) => return,
            Err(e) => format!("Open failed: {e}"),
        };
        global::<FileStatus>().set(FileStatus(note));
    });
}

/// The document tab: name on the accent colour, and a close button that asks first when there is something to lose.
fn doc_tab() -> impl IntoElement {
    let open = signal(false);
    effect(move || {
        if global::<CloseAsk>().get().0 > 0 {
            open.set(true);
        }
    });
    let confirm = view()
        .flex_col()
        .gap_2()
        .p_2()
        .child(text(|| "Close and discard unsaved changes?").text_color(rgb(TEXT)))
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap_2()
                .child(chip(|| "Keep editing".into(), || false, move || open.set(false)))
                .child(chip(|| "Discard and close".into(), || false, nsh_core::element::desktop::quit)),
        );
    let close = button()
        .w(px(24.0))
        .h(px(24.0))
        .flex_row()
        .items_center()
        .justify_center()
        .text_color(rgb(0xffffff))
        .on_press(request_close)
        .child(icon("close", 16.0));
    view().flex_row().items_end().px_2().h(px(TAB_H)).bg(rgb(BG)).child(
        view()
            .flex_row()
            .items_center()
            .gap_2()
            .px(px(14.0))
            .h(px(TAB_H))
            .bg(rgb(BTN_ON))
            .child(text(move || model().doc_name).text_color(rgb(0xffffff)))
            .child(popup(open, close, confirm)),
    )
}

/// The menu bar. Entries call the same intents the rest of the UI does.
fn menu_bar() -> impl IntoElement {
    let title = |label: &'static str| {
        view().focusable(true).flex_row().items_center().px(px(12.0)).h(px(MENU_H)).child(text(move || label).text_color(rgb(TEXT)))
    };
    let radius = Entry::Field(
        "Radius",
        Rc::new(|| model().select_radius as f64),
        Rc::new(|v| dispatch(Intent::SetSelectRadius(v as u32))),
        (1.0, 500.0),
    );
    let blur = Entry::Field(
        "Blur radius",
        Rc::new(|| model().blur_radius),
        Rc::new(|v| dispatch(Intent::SetBlurRadius(v))),
        (1.0, 100.0),
    );
    let view_action = |label: &str, action: ViewAction| entry(label, move || apply_view_action(action));
    view()
        .flex_row()
        .items_center()
        .px_2()
        .h(px(MENU_H))
        .bg(rgb(PANEL))
        .child(dropdown(title("File"), vec![entry("Open PNG… (new window)", open_png), entry("Export PNG…", export_png)]))
        .child(dropdown(title("Edit"), vec![intent_entry("Undo", Intent::Undo), intent_entry("Redo", Intent::Redo)]))
        .child(dropdown(
            title("Select"),
            vec![
                intent_entry("All", Intent::SelectAll),
                intent_entry("None", Intent::SelectNone),
                intent_entry("Invert", Intent::SelectInvert),
                Entry::Sep,
                radius,
                intent_entry("Feather", Intent::FeatherSelection),
                intent_entry("Grow", Intent::GrowSelection),
                intent_entry("Shrink", Intent::ShrinkSelection),
                Entry::Sep,
                intent_entry("Float", Intent::FloatSelection),
                intent_entry("Anchor floating selection", Intent::AnchorFloating),
                intent_entry("Cancel floating selection", Intent::CancelFloating),
                intent_entry("Floating selection to layer", Intent::FloatingToLayer),
            ],
        ))
        .child(dropdown(
            title("View"),
            vec![
                view_action("Zoom in", ViewAction::Step { out: false }),
                view_action("Zoom out", ViewAction::Step { out: true }),
                view_action("Fit image", ViewAction::FitImage),
                view_action("Zoom 100%", ViewAction::ActualSize),
            ],
        ))
        .child(dropdown(
            title("Layer"),
            vec![
                intent_entry("New layer", Intent::AddLayer),
                entry("Duplicate layer", || {
                    if let Some(l) = active_layer() {
                        dispatch(Intent::DuplicateLayer(l.id));
                    }
                }),
                entry("Delete layer", || {
                    if let Some(l) = active_layer() {
                        dispatch(Intent::RemoveLayer(l.id));
                    }
                }),
            ],
        ))
        .child(dropdown(title("Filters"), vec![blur, intent_entry("Blur", Intent::Blur), intent_entry("Invert", Intent::Invert)]))
        .child(view().flex_1())
        .child(
            button()
                .flex_row()
                .items_center()
                .gap_2()
                .px(px(14.0))
                .h(px(32.0))
                .bg(rgb(BTN_ON))
                .text_color(rgb(0xffffff))
                .on_press(export_png)
                .child(icon("export", 18.0))
                .child(text(|| "Export PNG").text_color(rgb(0xffffff))),
        )
}

/// The bar under the canvas: image size and zoom.
fn status_bar() -> impl IntoElement {
    let zoom_button = |label: &'static str, out: bool| chip(move || label.into(), || false, move || apply_view_action(ViewAction::Step { out }));
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .px_2()
        .h(px(STATUS_H))
        .bg(rgb(PANEL))
        .text_color(rgb(TEXT))
        .child(icon("image", 18.0))
        .child(text(|| {
            let (w, h) = session().image_size();
            format!("{w} × {h} px")
        })
        .text_color(rgb(TEXT)))
        .child(view().flex_1())
        .child(chip(|| "Fit".into(), || false, || apply_view_action(ViewAction::FitImage)))
        .child(zoom_button("-", true))
        .child(text(|| format!("{:.0}%", global::<ZoomPct>().get().0)).text_color(rgb(TEXT)))
        .child(zoom_button("+", false))
        .child(chip(|| "100%".into(), || false, || apply_view_action(ViewAction::ActualSize)))
}

#[native_module("canvas/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

#[component]
pub fn App() -> impl IntoElement {
    let scenario_mode = std::env::var_os("CANVAS_SCENARIO").is_some();
    let scenario: Rc<RefCell<Option<Scenario>>> = Rc::new(RefCell::new(scenario_mode.then(|| Scenario::new(session()))));
    let start: Rc<Cell<Option<Instant>>> = Rc::default();

    // UI tick: drain engine events, publish the model, drive the scripted scenario.
    {
        let (scenario, start) = (scenario.clone(), start.clone());
        set_interval(Duration::from_millis(8), move || {
            refresh_model();
            let Some(t0) = start.get() else { return };
            let mut guard = scenario.borrow_mut();
            let Some(sc) = guard.as_mut() else { return };
            let t = t0.elapsed().as_secs_f32();
            if t > sc.duration {
                let report = session().report("NSH front-end (GPU view on render thread, TileWorker)");
                println!("{report}");
                let _ = std::fs::write("bench-nsh-app.txt", &report);
                std::process::exit(0);
            }
            sc.run_due(t, session());
            let size = global::<ViewSize>().get();
            store_vp(sc.viewport(t, session(), (size.0, size.1)));
            refresh_model();
        });
    }
    let on_ready = start.clone();

    app_window()
        .id("main")
        .attributes({
            let mut a = nsh_core::desktop::WindowAttributes::default();
            a.close_on_press = Some(false);
            a
        })
        .on_close_press(|_| request_close())
        .content(move || {
        let on_ready = on_ready.clone();

        let labels: Rc<HashMap<String, String>> = Rc::new(session().tools().into_iter().map(|t| (t.id.0.clone(), t.label.clone())).collect());

        let float_controls = view()
            .flex_row()
            .items_center()
            .gap_1()
            .child(separator())
            .child(chip(|| "Anchor".into(), || false, || dispatch(Intent::AnchorFloating)))
            .child(chip(|| "Cancel float".into(), || false, || dispatch(Intent::CancelFloating)));

        let property_bar = view()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .flex_wrap()
            .min_h(px(BAR_H))
            .bg(rgb(PANEL))
            .child(when(|| global::<Hand>().get().0, || text(|| "Pan").text_color(rgb(TEXT))))
            .child(tool_switcher(labels.clone()))
            .child(separator())
            .child(when(move || !global::<Hand>().get().0 && model().has_brush, brush_fields))
            .child(each(move || if global::<Hand>().get().0 { vec![] } else { model().tool_options }, |o: &app_core::OptionRow| o.name.clone(), option_widget))
            .child(when(move || !global::<Hand>().get().0 && model().tool_id.as_ref().is_some_and(|t| t.0 == MAGNIFY), zoom_controls))
            .child(when(|| !global::<Fields>().get().0.is_empty(), pending_fields))
            .child(when(move || model().layers.iter().any(|l| l.floating), move || float_controls.clone()))
            .child(
                text(move || match model().task {
                    Some(t) if t.fraction < 0.0 => t.label,
                    Some(t) => format!("{} {:.0}%", t.label, t.fraction * 100.0),
                    None => match global::<FileStatus>().get().0 {
                        note if !note.is_empty() => note,
                        _ => OPEN_ERROR.get().cloned().or_else(|| model().message).unwrap_or_default(),
                    },
                })
                .text_color(rgb(MUTED))
                .flex_1(),
            )
            .child(when(move || model().task.is_some(), || chip(|| "Cancel".into(), || false, || dispatch(Intent::CancelTask))))
            .child(icon_button("undo", || model().can_undo, || dispatch(Intent::Undo)))
            .child(icon_button("redo", || model().can_redo, || dispatch(Intent::Redo)));

        let mut rail = view().flex_col().items_center().gap_1().py_2().w(px(RAIL_W)).bg(rgb(PANEL));
        for g in 0..GROUPS.len() {
            rail = rail.child(rail_button(g, &labels));
        }

        rail = rail.child(button().size(px(HIT)).items_center().justify_center()
            .bg(|| rgb(if global::<Hand>().get().0 { BTN_ON } else { PANEL }))
            .text_color(rgb(TEXT)).child(icon("hand", ICON))
            .on_press(|| {
                global::<Drag>().set(Drag(None));
                let hand = !global::<Hand>().get().0;
                if hand {
                    // Drop what the previous tool holds (stroke, rubber band, pending transform).
                    session().tool_key(&app_core::tool::KeyEvent { key: app_core::tool::Key::Escape, mods: Default::default(), pressed: true });
                    refresh_model();
                }
                global::<Hand>().set(Hand(hand));
            }));

        let side = view()
            .flex_col()
            .w(px(SIDE_W))
            .bg(rgb(PANEL))
            .child(section_header("Color", 1))
            .child(when(|| !folded(1), color_panel))
            .child(hairline())
            .child(section_header("Layers", 2))
            .child(view().flex_1().flex_col().min_h(px(0.0)).child(when(|| !folded(2), layers_panel)));

        let canvas = view()
            .flex_1()
            .bg(rgb(BG))
            .focusable(true)
            .on_key_down(|e: &nsh_core::KeyEvent| handle_key(e))
            .on_key_up(|e: &nsh_core::KeyEvent| handle_key_up(e))
            .child(
                gpu_view()
                    .renderer(CanvasRenderer::new)
                    .flex_1()
                    .prop("vp", move || match global::<Vp>().get().0 {
                        Some([z, x, y]) => serde_json::json!([z, x, y]),
                        None => JsonValue::Null,
                    })
                    .prop("serial", move || serde_json::json!(model().serial))
                    .prop("scenario", move || JsonValue::Bool(scenario_mode))
                    .prop("brush_cursor", || {
                        let m = model();
                        if m.has_brush && !global::<Hand>().get().0 {
                            if let Some([x, y]) = global::<Hover>().get().0 {
                                let zoom = if m.brush_lock_to_view { 1.0 } else { effective_vp().zoom };
                                return serde_json::json!([x, y, m.brush_size * zoom * 0.5]);
                            }
                        }
                        JsonValue::Null
                    })
                    .prop("rubber", move || match global::<Rubber>().get().0 {
                        Some(r) => serde_json::json!(r),
                        None => JsonValue::Null,
                    })
                    .prop("guides", move || {
                        let g = global::<Guides>().get();
                        serde_json::json!([g.lines, g.handles])
                    })
                    .on_layout(|bounds: &Bounds<Points>| global::<ViewSize>().set(ViewSize(bounds.size.width.0, bounds.size.height.0)))
                    .on_native_event(move |e: &NativeEvent| match &*e.name {
                        "hud" => {
                            if let Some(t) = e.data.get("text").and_then(JsonValue::as_str) {
                                global::<Hud>().set(Hud(t.to_owned()));
                            }
                            if let Some(z) = e.data.get("zoom").and_then(JsonValue::as_f64) {
                                global::<ZoomPct>().set(ZoomPct(z as f32));
                            }
                        }
                        "ready" => {
                            if on_ready.get().is_none() {
                                on_ready.set(Some(Instant::now()));
                            }
                        }
                        _ => {}
                    })
                    .on_wheel(|e: &WheelEvent| {
                        let dy = match e.delta {
                            WheelDelta::Points(p) => p.y.0,
                            WheelDelta::Lines(l) => l.y * 20.0,
                        };
                        let mut v = effective_vp();
                        v.zoom_at(e.position.x.0, e.position.y.0, (dy * 0.002).exp());
                        store_user_vp(v);
                    })
                    .on_mouse_move(|e: &MouseEvent| {
                        global::<Hover>().set(Hover(Some([e.position.x.0, e.position.y.0])));
                        // In pan mode the touch events own the drag; the mouse only pans with the right button.
                        if global::<Hand>().get().0 && e.pressed_button != Some(MouseButton::Right) { return; }
                        let drag = global::<Drag>();
                        match e.pressed_button {
                            Some(MouseButton::Right) => {
                                let (cx, cy) = (e.page_position.x.0, e.page_position.y.0);
                                if let Some((lx, ly)) = drag.get().0 {
                                    let mut v = effective_vp();
                                    v.pan_by(cx - lx, cy - ly);
                                    store_user_vp(v);
                                }
                                drag.set(Drag(Some((cx, cy))));
                            }
                            // Every tool takes its input from the touch events (`tool_touch`); only panning uses the mouse.
                            _ => drag.set(Drag(None)),
                        }
                    })
                    .on_mouse_leave(|_: &MouseEvent| global::<Hover>().set(Hover(None)))
                    .on_touch(|e: &nsh_core::TouchEvent| tool_touch(e)),
            )
            .child(when(trace_on, || {
                text(move || global::<Hud>().get().0).text_color(rgb(0xffffff)).absolute().top_2().left_2()
            }));

        view()
            .flex_1()
            .flex_col()
            .focusable(true)
            .on_key_down(|e: &nsh_core::KeyEvent| handle_key(e))
            .on_key_up(|e: &nsh_core::KeyEvent| handle_key_up(e))
            .bg(rgb(BG))
            .child(menu_bar())
            .child(hairline())
            .child(doc_tab())
            .child(property_bar)
            .child(hairline())
            .child(
                view()
                    .flex_1()
                    .flex_row()
                    .child(rail)
                    .child(view().w(px(1.0)).bg(rgb(BORDER)))
                    .child(canvas)
                    .child(view().w(px(1.0)).bg(rgb(BORDER)))
                    .child(side),
            )
            .child(hairline())
            .child(status_bar())
    })
}
