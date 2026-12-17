//! NSH front-end for the shared application layer (`app-core`): toolbox, property bar, layer panel and a GPU-view canvas.
//!
//! The canvas is a GPU view: tiles are pulled from the engine and drawn on NSH's render thread (see `renderer`).
//! The UI thread owns input, the view model and (in scenario mode) the scripted workload.
//!
//! Input: left-drag paints (live preview while dragging, one undo step on release); right-drag pans; wheel zooms at the cursor.
//! Env: `CANVAS_SCENARIO=1` runs the scripted workload, writes `bench-nsh-app.txt`, then exits; `CANVAS_SIZE=WxH`.

mod renderer;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use app_core::tool::action::clamp_pan;
use app_core::tool::builtin::magnify::MAGNIFY;
use app_core::tool::{ToolId, ViewAction};
use app_core::{Intent, LayerRow, Model, Scenario, Session, StabilizerKind, Viewport, image_size_from_env};
use nsh_base::{ColorChannel, ColorPickerEvent, ColorSpace, button, color_area, color_field, color_picker, color_slider, number_input, popover};
use nsh_core::geometry::{Bounds, Points};
use nsh_core::{JsonValue, element::desktop::window as app_window, prelude::*};
use nsh_gpu::GpuViewExt;
use renderer::CanvasRenderer;

static SESSION: OnceLock<Session> = OnceLock::new();

/// The engine session, shared by the UI thread and the render thread.
pub fn session() -> &'static Session {
    SESSION.get_or_init(|| {
        let (w, h) = image_size_from_env();
        let t = Instant::now();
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

thread_local! {
}

const PANEL: u32 = 0x333333;
const BTN: u32 = 0x444444;
const BTN_ON: u32 = 0x2f6fd0;
const TEXT: u32 = 0xe6e6e6;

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

/// The foreground and background colours. Pressing one opens its chooser; X swaps them, D restores black on white.
fn color_swatches() -> impl IntoElement {
    view()
        .flex_row()
        .gap_1()
        .p_1()
        .child(color_chooser(false))
        .child(color_chooser(true))
}

/// A swatch with a popover: saturation / brightness area, hue slider and a hex field. Changes apply at once.
fn color_chooser(background: bool) -> impl IntoElement {
    let color = move || {
        let m = model();
        let [r, g, b] = if background { m.background } else { m.foreground };
        rgb(u32::from_be_bytes([0, r, g, b]))
    };
    popover()
        .on_open_change(move |e: &nsh_base::PopoverEvent| {
            if let nsh_base::PopoverEvent::OpenChange(open, _) = e {
                global::<ChooserOpen>().set(ChooserOpen(*open));
            }
        })
        .on_close(move || global::<ChooserOpen>().set(ChooserOpen(false)))
        .popup_style(|s| s.bg(rgb(PANEL)).p_2().rounded(px(6.0)).border_1().border_color(rgb(BTN)))
        .trigger(view().focusable(true).w(px(32.0)).h(px(32.0)).rounded(px(4.0)).border_1().border_color(rgb(TEXT)).bg(color))
        .child(
            color_picker()
                .value(move || Some(Hsla::from(color())))
                .on_change(move |e: &ColorPickerEvent| {
                    if let ColorPickerEvent::Change(value, _) = e {
                        let c = nsh_core::Rgba::from(*value);
                        session().set_color(background, gimp_engine::Rgba { r: c.r, g: c.g, b: c.b, a: 1.0 });
                        refresh_model();
                    }
                })
                .child(
                    view()
                        .flex_col()
                        .gap_2()
                        .child(color_area().accessibility_label("Saturation and brightness").w(px(200.0)).h(px(150.0)).thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).border_2().border_color(rgb(0xffffff))))
                        .child(
                            color_slider()
                                .color_space(ColorSpace::Hsb)
                                .channel(ColorChannel::Hue)
                                .accessibility_label("Hue")
                                .w(px(200.0))
                                .h(px(16.0))
                                .justify_center()
                                .track_style(|s| s.h(px(10.0)).rounded(px(5.0)))
                                .thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).border_2().border_color(rgb(0xffffff))),
                        )
                        .child(
                            color_field()
                                .accessibility_label("Hex colour")
                                .w(px(200.0))
                                .h(px(28.0))
                                .px_2()
                                .rounded(px(4.0))
                                .bg(rgb(BTN))
                                .text_color(rgb(TEXT)),
                        ),
                ),
        )
}

fn model() -> Model {
    global::<ModelSig>().get().0
}

/// A toolbar button: `label` is reactive so it can reflect state; `active` highlights it.
fn tool_button(
    label: impl Fn() -> String + 'static,
    active: impl Fn() -> bool + 'static,
    intent: impl Fn() -> Intent + 'static,
) -> impl IntoElement {
    button()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(4.0))
        .bg(move || rgb(if active() { BTN_ON } else { BTN }))
        .on_press(move || dispatch(intent()))
        .child(text(move || label()).text_color(rgb(TEXT)))
}

/// A toolbox entry, built from the registry.
fn toolbox_entry(id: ToolId, label: String) -> impl IntoElement {
    let active = id.clone();
    button()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(4.0))
        .bg(move || rgb(if model().tool_id.as_ref() == Some(&active) { BTN_ON } else { BTN }))
        .on_press(move || set_tool(&id))
        .child(text(move || label.clone()).text_color(rgb(TEXT)))
}

/// The paintbrush controls of the property bar (shown only for tools that have them).
fn brush_controls() -> impl IntoElement {
    let size = |delta: f32| {
        move || set_option("size", gimp_engine::Value::Float((model().brush_size + delta) as f64))
    };
    let opacity = |delta: f32| {
        move || set_option("opacity", gimp_engine::Value::Float(((model().brush_opacity * 100.0 + delta).round() / 100.0).clamp(0.0, 1.0) as f64))
    };
    // 百分比選項:以整數百分比加減,避免浮點累積誤差。
    let percent = |name: &'static str, current: fn(&Model) -> f32, delta: f32, min: f32, max: f32| {
        move || set_option(name, gimp_engine::Value::Float(((current(&model()) * 100.0 + delta).round().clamp(min, max) / 100.0) as f64))
    };
    let hardness = |delta| percent("hardness", |m| m.brush_hardness, delta, 0.0, 100.0);
    // GIMP 的間距範圍是 1%..5000%。
    let spacing = |delta| percent("spacing", |m| m.brush_spacing, delta, 1.0, 5000.0);
    let stabilizer = |label: &'static str, k: StabilizerKind| {
        button()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .bg(move || rgb(if model().stabilizer == k { BTN_ON } else { BTN }))
            .on_press(move || set_stabilizer(k))
            .child(text(move || label.to_string()).text_color(rgb(TEXT)))
    };
    let step = |label: &'static str, on_press: Box<dyn Fn()>| {
        button()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .bg(rgb(BTN))
            .on_press(move || on_press())
            .child(text(move || label.to_string()).text_color(rgb(TEXT)))
    };
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(text(move || format!("Brush size {:.0}", model().brush_size)).text_color(rgb(TEXT)))
        .child(step("-", Box::new(size(-4.0))))
        .child(step("+", Box::new(size(4.0))))
        .child(
            button()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(4.0))
                .bg(|| rgb(if model().brush_lock_to_view { BTN_ON } else { BTN }))
                .on_press(|| set_option("lock-to-view", gimp_engine::Value::Bool(!model().brush_lock_to_view)))
                .child(text(|| "Lock to view").text_color(rgb(TEXT))),
        )
        .child(text(move || format!("Opacity {:.0}%", model().brush_opacity * 100.0)).text_color(rgb(TEXT)))
        .child(step("-", Box::new(opacity(-10.0))))
        .child(step("+", Box::new(opacity(10.0))))
        .child(text(move || format!("Hardness {:.0}%", model().brush_hardness * 100.0)).text_color(rgb(TEXT)))
        .child(step("-", Box::new(hardness(-10.0))))
        .child(step("+", Box::new(hardness(10.0))))
        .child(text(move || format!("Spacing {:.0}%", model().brush_spacing * 100.0)).text_color(rgb(TEXT)))
        .child(step("-", Box::new(spacing(-5.0))))
        .child(step("+", Box::new(spacing(5.0))))
        .child(
            button()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(4.0))
                .bg(|| rgb(if model().brush_incremental { BTN_ON } else { BTN }))
                .on_press(|| set_option("incremental", gimp_engine::Value::Bool(!model().brush_incremental)))
                .child(text(|| "Incremental").text_color(rgb(TEXT))),
        )
        .child(text(|| "Stroke").text_color(rgb(TEXT)))
        .child(stabilizer("Raw", StabilizerKind::Raw))
        .child(stabilizer("Curve", StabilizerKind::Curve))
        .child(stabilizer("Smooth", StabilizerKind::Smooth))
        .child(stabilizer("Smooth+Curve", StabilizerKind::SmoothCurve))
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

fn simple_button(label: &'static str, active: impl Fn() -> bool + 'static, intent: impl Fn() -> Intent + 'static) -> impl IntoElement {
    tool_button(move || label.to_string(), active, intent)
}

fn layer_row(item: ReadSignal<LayerRow>, _index: ReadSignal<usize>) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap_1()
        .p_1()
        .rounded(px(4.0))
        .bg(move || rgb(if item.get().active { 0x3a4a66 } else { 0x3a3a3a }))
        .child(tool_button(
            move || if item.get().visible { "On".into() } else { "Off".into() },
            move || item.get().visible,
            move || Intent::ToggleVisible(item.get().id),
        ))
        .child(
            button()
                .flex_1()
                .on_press(move || dispatch(Intent::SelectLayer(item.get().id)))
                .child(text(move || item.get().name).text_color(rgb(TEXT))),
        )
        .child(simple_button("-", || false, move || {
            let l = item.get();
            Intent::SetOpacity(l.id, (l.opacity - 0.1).max(0.0))
        }))
        .child(text(move || format!("{:.0}%", item.get().opacity * 100.0)).text_color(rgb(TEXT)))
        .child(simple_button("+", || false, move || {
            let l = item.get();
            Intent::SetOpacity(l.id, (l.opacity + 0.1).min(1.0))
        }))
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

    app_window().id("main").content(move || {
        let on_ready = on_ready.clone();

        let property_bar = view()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .flex_wrap()
            .min_h(px(38.0))
            .bg(rgb(PANEL))
            .child(when(move || model().has_brush, brush_controls))
            .child(each(move || model().tool_options, |o: &app_core::OptionRow| o.name.clone(), option_widget))
            .child(when(move || model().tool_id.as_ref().is_some_and(|t| t.0 == MAGNIFY), zoom_controls))
            .child(when(|| !global::<Fields>().get().0.is_empty(), pending_fields))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(text(move || format!("Selection radius {}", model().select_radius)).text_color(rgb(TEXT)))
                    .child(simple_button("-", || false, || Intent::SetSelectRadius(model().select_radius.saturating_sub(5))))
                    .child(simple_button("+", || false, || Intent::SetSelectRadius(model().select_radius + 5)))
                    .child(simple_button("Feather", || false, || Intent::FeatherSelection))
                    .child(simple_button("Grow", || false, || Intent::GrowSelection))
                    .child(simple_button("Shrink", || false, || Intent::ShrinkSelection))
                    .child(simple_button("Float", || false, || Intent::FloatSelection))
                    .child(simple_button("Anchor", || false, || Intent::AnchorFloating))
                    .child(simple_button("Cancel float", || false, || Intent::CancelFloating))
                    .child(simple_button("To layer", || false, || Intent::FloatingToLayer)),
            )
            // 三個一組,換行時不拆開。
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(text(move || format!("Blur radius {:.0}", model().blur_radius)).text_color(rgb(TEXT)))
                    .child(simple_button("-", || false, || Intent::SetBlurRadius(model().blur_radius - 2.0)))
                    .child(simple_button("+", || false, || Intent::SetBlurRadius(model().blur_radius + 2.0))),
            )
            .child(
                text(move || match model().task {
                    Some(t) if t.fraction < 0.0 => t.label,
                    Some(t) => format!("{} {:.0}%", t.label, t.fraction * 100.0),
                    None => model().message.unwrap_or_default(),
                })
                .text_color(rgb(TEXT))
                .flex_1(),
            )
            .child(when(move || model().task.is_some(), || simple_button("Cancel", || false, || Intent::CancelTask)));

        let mut toolbox = view()
            .flex_col()
            .gap_1()
            .p_1()
            .w(px(136.0))
            .bg(rgb(PANEL));
        for t in session().tools() {
            toolbox = toolbox.child(toolbox_entry(t.id, t.label));
        }
        let toolbox = toolbox
            .child(color_swatches())
            .child(simple_button("All", || false, || Intent::SelectAll))
            .child(simple_button("None", || false, || Intent::SelectNone))
            .child(simple_button("Invert sel.", || false, || Intent::SelectInvert))
            .child(simple_button("Blur", || false, || Intent::Blur))
            .child(simple_button("Invert", || false, || Intent::Invert))
            .child(simple_button("Undo", || false, || Intent::Undo))
            .child(simple_button("Redo", || false, || Intent::Redo))
            .child(simple_button("New layer", || false, || Intent::AddLayer));

        let layers = view()
            .flex_col()
            .gap_1()
            .p_1()
            .w(px(280.0))
            .bg(rgb(PANEL))
            .child(each(move || model().layers, |l: &LayerRow| l.id.0, layer_row));

        let canvas = view()
            .flex_1()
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
                    .on_touch(|e: &nsh_core::TouchEvent| tool_touch(e)),
            )
            .child(
                text(move || global::<Hud>().get().0)
                    .text_color(rgb(0xffffff))
                    .absolute()
                    .top_2()
                    .left_2(),
            );

        view()
            .flex_1()
            .flex_col()
            .focusable(true)
            .on_key_down(|e: &nsh_core::KeyEvent| handle_key(e))
            .on_key_up(|e: &nsh_core::KeyEvent| handle_key_up(e))
            .bg(rgb(0x2b2b2b))
            .child(property_bar)
            .child(view().flex_1().flex_row().child(toolbox).child(canvas).child(layers))
    })
}
