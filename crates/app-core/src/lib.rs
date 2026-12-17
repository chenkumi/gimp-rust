//! UI-framework-independent application layer shared by every front-end prototype.
//!
//! - [`Session`]: owns the engine and one document; turns UI [`Intent`]s into engine commands.
//! - [`Model`]: the view model both UIs render (layer rows, tool state, task progress).
//! - [`TileSource`]: pulls changed display tiles for a viewport (the "event -> render side pulls tiles" pipeline).
//! - [`Scenario`]: a deterministic scripted interaction, so two front-ends run the *same* workload.
//! - [`Metrics`]: intent-to-screen latency and frame-time statistics, split by "engine busy" vs "idle".

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gimp_engine::command::{BrushSettings, LayerPatch, LayerPosition, SelectionShape, StrokeSample, WandOptions};
use gimp_engine::render::{DisplayTileKey, RenderRequest, TilePixels, TileVersion};
use gimp_engine::{
    BlendSpace, ColorSpace, Command, DisplayFormat, DocId, Engine, EngineEvent, LayerId, LayerKind, PixelFormat,
    Point, ProcedureCall, Rect, Rgba, Size, SubscribeOptions, TaskId, TaskState, Transaction, Value,
};
use gimp_engine_mem::MemEngine;
pub use proto_common::Viewport;

pub mod ants;
pub mod stabilizer;
pub mod tool;
pub use stabilizer::{StabilizerKind, StrokeStabilizer};
use stabilizer::{RawSample, StrokeContext};

pub const TILE: u32 = gimp_engine_mem::DISPLAY_TILE;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tool {
    #[default]
    Brush,
    Eraser,
    RectSelect,
    EllipseSelect,
    /// Fuzzy select (magic wand).
    Wand,
}

impl Tool {
    pub fn is_selection(self) -> bool {
        matches!(self, Tool::RectSelect | Tool::EllipseSelect | Tool::Wand)
    }
}

/// How a new selection combines with the existing one (Shift = Add, Alt = Subtract, both = Intersect in GIMP).
pub use gimp_engine::command::SelectionOp;

#[derive(Clone, Debug, PartialEq)]
pub struct LayerRow {
    pub id: LayerId,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub active: bool,
}

/// One tool option the option bar shows (booleans and numbers; the brush's own controls are separate).
#[derive(Clone, Debug, PartialEq)]
pub struct OptionRow {
    pub name: String,
    pub label: String,
    pub value: OptionValue,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OptionValue {
    Bool(bool),
    Float { value: f64, min: f64, max: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskView {
    /// Negative = unknown (the executor does not report progress).
    pub fraction: f32,
    pub label: String,
}

/// Everything a UI needs to draw its panels. Cheap to clone (a handful of rows).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Model {
    /// Bumped on every change, so a UI can cheaply detect "needs repaint".
    pub serial: u64,
    pub layers: Vec<LayerRow>,
    pub revision: u64,
    pub can_undo: bool,
    pub can_redo: bool,
    pub undo_label: Option<String>,
    pub task: Option<TaskView>,
    pub tool: Tool,
    /// The active framework tool.
    pub tool_id: Option<tool::ToolId>,
    /// The active tool paints with a brush: `brush_size` and `stabilizer` are its options.
    pub has_brush: bool,
    pub brush_size: f32,
    /// How pointer samples are turned into stroke points (applies to the next stroke).
    pub stabilizer: StabilizerKind,
    pub blur_radius: f64,
    pub message: Option<String>,
    /// A stroke is open (pointer down): its uncommitted result is visible through the live preview.
    pub stroking: bool,
    /// Counts live-preview updates, so a UI that repaints on model changes repaints while a stroke grows.
    pub preview_ticks: u64,
    /// Bounding box of the current selection; `None` = nothing selected.
    pub selection_bounds: Option<Rect>,
    /// Bumped whenever the selection changes, so a UI knows when to fetch the outline again.
    pub selection_gen: u64,
    /// The active tool's options for the option bar.
    pub tool_options: Vec<OptionRow>,
}

#[derive(Clone, Debug)]
pub enum Intent {
    SelectLayer(LayerId),
    ToggleVisible(LayerId),
    SetOpacity(LayerId, f32),
    AddLayer,
    RemoveLayer(LayerId),
    /// Gaussian blur on the active layer, runs as a background task.
    Blur,
    /// Invert on the active layer, runs as a background task.
    Invert,
    CancelTask,
    Undo,
    Redo,
    /// A complete stroke in image coordinates, committed as one undo step.
    Stroke(Vec<(f32, f32)>),
    /// Pointer down at an image position: opens a transaction on the active layer and paints the first dab (live
    /// preview). The second value is image pixels per screen pixel (1 / zoom), so smoothing can tell real motion
    /// from the pointer's one-pixel quantisation.
    StrokeStart((f32, f32), f32),
    /// Pointer moved: appends points to the open stroke.
    StrokeMove(Vec<(f32, f32)>),
    /// Pointer up: commits the open stroke as one undo step.
    StrokeEnd,
    /// Escape / pointer lost: throws the open stroke away; the document is untouched.
    StrokeCancel,
    /// Rectangle / ellipse select from two image-space corners (any order).
    SelectRect { from: (f32, f32), to: (f32, f32), op: SelectionOp },
    SelectEllipse { from: (f32, f32), to: (f32, f32), op: SelectionOp },
    /// Magic wand at an image position, sampling the active layer, with GIMP's default options.
    SelectWand { at: (f32, f32), op: SelectionOp },
    SelectAll,
    SelectNone,
    SelectInvert,
    SetTool(Tool),
    SetBrushSize(f32),
    SetStabilizer(StabilizerKind),
    SetBlurRadius(f64),
}

impl Intent {
    fn name(&self) -> &'static str {
        match self {
            Intent::SelectLayer(_) => "select-layer",
            Intent::ToggleVisible(_) => "toggle-visibility",
            Intent::SetOpacity(..) => "set-opacity",
            Intent::AddLayer => "add-layer",
            Intent::RemoveLayer(_) => "remove-layer",
            Intent::Blur => "blur (background task)",
            Intent::Invert => "invert (background task)",
            Intent::CancelTask => "cancel-task",
            Intent::Undo => "undo",
            Intent::Redo => "redo",
            Intent::Stroke(_) => "paint-stroke",
            Intent::StrokeStart(..) => "stroke-start",
            Intent::StrokeMove(_) => "stroke-move",
            Intent::StrokeEnd => "stroke-end",
            Intent::StrokeCancel => "stroke-cancel",
            Intent::SelectRect { .. } => "select-rect",
            Intent::SelectEllipse { .. } => "select-ellipse",
            Intent::SelectWand { .. } => "select-wand",
            Intent::SelectAll => "select-all",
            Intent::SelectNone => "select-none",
            Intent::SelectInvert => "select-invert",
            Intent::SetTool(_) => "set-tool",
            Intent::SetBrushSize(_) => "set-brush-size",
            Intent::SetStabilizer(_) => "set-stabilizer",
            Intent::SetBlurRadius(_) => "set-blur-radius",
        }
    }
}

// ───────────────────────────── metrics ─────────────────────────────

struct Pending {
    name: &'static str,
    t0: Instant,
    is_async: bool,
    /// Document revision when the intent was dispatched.
    base_rev: u64,
    /// Set when the engine has committed: (revision, time of commit).
    committed: Option<(u64, Instant)>,
}

#[derive(Clone, Debug)]
pub struct OpResult {
    pub name: &'static str,
    /// Dispatch -> engine committed.
    pub engine_ms: f32,
    /// Committed -> tiles for that revision handed to the GPU path.
    pub to_screen_ms: f32,
}

#[derive(Default)]
pub struct Metrics {
    pending: Vec<Pending>,
    pub done: Vec<OpResult>,
    idle_frames: Vec<f32>,
    busy_frames: Vec<f32>,
    last_frame: Option<Instant>,
    busy: bool,
    /// Time spent inside UI-thread dispatches that ran synchronously (blocks the frame).
    pub ui_blocking_ms: Vec<(&'static str, f32)>,
    /// Every tile pull that returned changed tiles: (ms, changed tiles). Time the caller was blocked in the engine.
    pub pulls: Vec<(f32, usize)>,
    /// Same pulls with the time since the first frame (seconds) and level, for the verbose timeline.
    pub timeline: Vec<String>,
    first_frame: Option<Instant>,
}

fn pct(v: &[f32], p: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    s[((s.len() - 1) as f32 * p).round() as usize]
}

impl Metrics {
    fn frame_line(label: &str, v: &[f32]) -> String {
        if v.is_empty() {
            return format!("{label:<22} no frames\n");
        }
        let avg = v.iter().sum::<f32>() / v.len() as f32;
        format!(
            "{label:<22} frames {:>5}  avg {:6.2} ms ({:5.1} fps)  p95 {:6.2}  p99 {:6.2}  max {:7.2}\n",
            v.len(),
            avg,
            1000.0 / avg,
            pct(v, 0.95),
            pct(v, 0.99),
            v.iter().cloned().fold(0.0, f32::max)
        )
    }

    pub fn report(&self, title: &str) -> String {
        let mut s = format!("=== {title} ===\n");
        s += "-- intent latency (ms) --\n";
        for r in &self.done {
            s += &format!("{:<26} engine {:8.1}   to-screen {:7.1}\n", r.name, r.engine_ms, r.to_screen_ms);
        }
        s += "-- UI-thread blocking inside dispatch (ms) --\n";
        for (n, ms) in &self.ui_blocking_ms {
            s += &format!("{n:<26} {ms:8.1}\n");
        }
        let n = self.pulls.len();
        if n > 0 {
            let ms: Vec<f32> = self.pulls.iter().map(|p| p.0).collect();
            let tiles: usize = self.pulls.iter().map(|p| p.1).sum();
            s += &format!(
                "-- tile pulls with changes: {n} pulls, {tiles} tiles; ms avg {:.1}  p95 {:.1}  max {:.1} --\n",
                ms.iter().sum::<f32>() / n as f32,
                pct(&ms, 0.95),
                ms.iter().cloned().fold(0.0, f32::max)
            );
        }
        if std::env::var_os("APP_CORE_VERBOSE").is_some() {
            for l in &self.timeline {
                s += l;
                s += "\n";
            }
        }
        s += "-- frame times --\n";
        s += &Self::frame_line("engine task running", &self.busy_frames);
        s += &Self::frame_line("idle", &self.idle_frames);
        s
    }
}

// ───────────────────────────── session ─────────────────────────────

struct Shared {
    engine: MemEngine,
    doc: DocId,
    size: (u32, u32),
    events: Mutex<Receiver<EngineEvent>>,
    model: Mutex<Model>,
    task: Mutex<Option<TaskId>>,
    /// Name of the running task: engine progress events carry no label of their own for state changes.
    task_label: Mutex<String>,
    /// The open stroke (pointer is down). While it lives, other edits get `DocumentBusy`.
    stroke: Mutex<Option<OpenStroke>>,
    /// Called after intents that make new engine content available, so a waiting `TileWorker` pulls right away
    /// instead of at its next poll tick.
    wakers: Mutex<Vec<Box<dyn Fn() + Send + Sync>>>,
    metrics: Mutex<Metrics>,
    /// Outline of the selection, cached per `Model::selection_gen`.
    outline: Mutex<Option<(u64, Arc<gimp_engine::SelectionOutline>)>>,
    /// The `selection_gen` a background outline computation is running for.
    outline_job: Mutex<Option<u64>>,
    /// The selection changed and the tool has not been told yet (it is told once the new outline is ready).
    selection_unannounced: std::sync::atomic::AtomicBool,
    /// The tool framework: the active tool, the document executor and the tool options. Lock order: `host` before
    /// `model`.
    host: Mutex<tool::ToolHost>,
}

/// Tools cannot read pixels yet (the colour picker is phase 9).
struct NoPixels;

impl tool::ToolQuery for NoPixels {
    fn sample_pixel(&self, _: (i32, i32), _: bool) -> Option<Rgba> {
        None
    }
}

/// The tool a [`Tool`] enum value stands for.
fn framework_tool(t: Tool) -> tool::ToolId {
    use tool::builtin::{paint, select};
    tool::ToolId::new(match t {
        Tool::Brush => paint::PAINTBRUSH,
        Tool::Eraser => paint::ERASER,
        Tool::RectSelect => select::RECT_SELECT,
        Tool::EllipseSelect => select::ELLIPSE_SELECT,
        Tool::Wand => select::FUZZY_SELECT,
    })
}

#[derive(Clone)]
pub struct Session(Arc<Shared>);

/// A stroke in progress: its transaction, the stabilizer that turns raw pointer samples into engine points, and timing.
struct OpenStroke {
    tx: Box<dyn Transaction>,
    stabilizer: Box<dyn StrokeStabilizer>,
    ctx: StrokeContext,
    started: Instant,
    /// Seconds since `started` of the newest sample, so a batch of points can be spread over the time since.
    last_time: f32,
}

const INK: Rgba = Rgba { r: 0.85, g: 0.25, b: 0.1, a: 1.0 };

fn brush(size: f32, erase: bool) -> BrushSettings {
    BrushSettings { brush: "round".into(), size, hardness: 0.8, spacing: 0.1, color: INK, erase }
}

/// Rectangle spanned by two image-space corners, snapped outwards to whole pixels.
fn corner_rect(a: (f32, f32), b: (f32, f32)) -> Rect {
    let (x0, y0) = (a.0.min(b.0).floor() as i32, a.1.min(b.1).floor() as i32);
    let (x1, y1) = (a.0.max(b.0).ceil() as i32, a.1.max(b.1).ceil() as i32);
    Rect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
}

fn samples(points: &[(f32, f32)]) -> Vec<StrokeSample> {
    points
        .iter()
        .enumerate()
        .map(|(i, &pos)| StrokeSample { pos, pressure: 1.0, tilt: (0.0, 0.0), time_ms: i as u32 * 8 })
        .collect()
}

pub fn image_size_from_env() -> (u32, u32) {
    std::env::var("CANVAS_SIZE")
        .ok()
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((8000, 6000))
}

impl Session {
    /// Builds the starting document: grey background, a "Sketch" layer with some strokes, a translucent "Overlay".
    pub fn new(w: u32, h: u32) -> Self {
        let engine = MemEngine::new();
        let events = engine.subscribe(SubscribeOptions { capacity: 4096 });
        let doc = engine
            .execute(Command::NewDocument {
                size: Size { w, h },
                format: PixelFormat::RGBA8,
                color_space: ColorSpace::SRGB,
                blend_space: BlendSpace::Perceptual,
                background: Some(Rgba { r: 0.92, g: 0.92, b: 0.92, a: 1.0 }),
            })
            .expect("new document")
            .created_docs[0];
        let add = |name: &str| {
            engine
                .execute(Command::AddLayer { doc, name: name.into(), kind: LayerKind::Raster, at: LayerPosition::Top })
                .expect("add layer")
                .created_layers[0]
        };
        let sketch = add("Sketch");
        // Some starting content so the canvas is not blank: a few long strokes.
        let (fw, fh) = (w as f32, h as f32);
        let mut tx = engine.transaction(doc, "Initial strokes").expect("tx");
        tx.execute(Command::StrokeBegin { doc, layer: sketch, brush: brush(fw.min(fh) * 0.02, false) }).expect("begin");
        for k in 0..6 {
            let y = fh * (0.12 + 0.15 * k as f32);
            let pts: Vec<(f32, f32)> =
                (0..=80).map(|i| (fw * (0.05 + 0.9 * i as f32 / 80.0), y + (i as f32 * 0.4 + k as f32).sin() * fh * 0.04)).collect();
            tx.execute(Command::StrokeSegment { doc, samples: samples(&pts) }).expect("segment");
        }
        tx.execute(Command::StrokeEnd { doc }).expect("end");
        tx.commit().expect("commit");
        let overlay = add("Overlay");
        engine.execute(Command::Fill { doc, layer: overlay, color: Rgba { r: 0.1, g: 0.3, b: 0.9, a: 0.35 } }).expect("fill");
        engine.execute(Command::SetActiveLayer { doc, layer: sketch }).expect("active");

        let host = {
            let e: Arc<dyn Engine> = Arc::new(engine.clone());
            let mut registry = tool::ToolRegistry::new();
            tool::builtin::register_all(&mut registry);
            let env = tool::EngineEnvSource { engine: e.clone(), doc, selection_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)) };
            tool::ToolHost::new(registry, tool::Executor::threaded(e, doc), Arc::new(env), Arc::new(NoPixels))
        };
        let s = Session(Arc::new(Shared {
            engine,
            doc,
            size: (w, h),
            events: Mutex::new(events),
            model: Mutex::new(Model { brush_size: 24.0, blur_radius: 12.0, ..Default::default() }), // stabilizer: StabilizerKind::default() = Smooth
            task: Mutex::new(None),
            task_label: Mutex::new(String::new()),
            stroke: Mutex::new(None),
            wakers: Mutex::new(Vec::new()),
            metrics: Mutex::new(Metrics::default()),
            outline: Mutex::new(None),
            outline_job: Mutex::new(None),
            selection_unannounced: std::sync::atomic::AtomicBool::new(false),
            host: Mutex::new(host),
        }));
        // Results of executor commands wake the tile worker like the old intents did.
        {
            let weak = Arc::downgrade(&s.0);
            s.0.host.lock().unwrap().executor().set_waker(move || {
                if let Some(sh) = weak.upgrade() {
                    for f in sh.wakers.lock().unwrap().iter() {
                        f();
                    }
                }
            });
        }
        s.select_framework_tool(Tool::Brush);
        s.refresh();
        s
    }

    /// Registers a callback run after intents that produce new engine content (stroke moves, commits).
    /// `TileWorker` uses it to pull immediately instead of waiting for its poll tick.
    pub fn on_activity(&self, f: impl Fn() + Send + Sync + 'static) {
        self.0.wakers.lock().unwrap().push(Box::new(f));
    }

    fn notify(&self) {
        for f in self.0.wakers.lock().unwrap().iter() {
            f();
        }
    }

    pub fn image_size(&self) -> (u32, u32) {
        self.0.size
    }

    pub fn engine(&self) -> &MemEngine {
        &self.0.engine
    }

    pub fn model(&self) -> Model {
        self.0.model.lock().unwrap().clone()
    }

    pub fn max_level(&self) -> usize {
        let m = self.0.size.0.max(self.0.size.1);
        (0..).find(|&n| (m >> n) <= TILE).unwrap_or(0)
    }

    /// Re-reads the document into the model.
    fn refresh(&self) {
        let s = &self.0;
        let info = s.engine.document(s.doc).expect("doc");
        let us = s.engine.undo_state(s.doc).expect("undo state");
        let mut m = s.model.lock().unwrap();
        let next = Model {
            serial: m.serial,
            layers: info
                .layers
                .iter()
                .map(|l| LayerRow {
                    id: l.id,
                    name: l.name.clone(),
                    visible: l.visible,
                    opacity: l.opacity,
                    active: info.active_layer == Some(l.id),
                })
                .collect(),
            revision: info.revision.0,
            can_undo: us.current > 0,
            can_redo: us.current < us.steps.len(),
            undo_label: (us.current > 0).then(|| us.steps[us.current - 1].label.clone()),
            task: m.task.clone(),
            tool: m.tool,
            tool_id: m.tool_id.clone(),
            has_brush: m.has_brush,
            brush_size: m.brush_size,
            stabilizer: m.stabilizer,
            blur_radius: m.blur_radius,
            message: m.message.clone(),
            stroking: m.stroking,
            preview_ticks: m.preview_ticks,
            selection_bounds: info.selection_bounds,
            selection_gen: m.selection_gen,
            tool_options: m.tool_options.clone(),
        };
        if next != *m {
            *m = Model { serial: m.serial + 1, ..next };
        }
    }

    fn edit_model(&self, f: impl FnOnce(&mut Model)) {
        let mut m = self.0.model.lock().unwrap();
        let before = m.clone();
        f(&mut m);
        if *m != before {
            m.serial += 1;
        }
    }

    /// Drains engine events. Call once per frame from whichever thread drives the UI.
    pub fn pump(&self) {
        let mut changed = false;
        let mut async_commits = Vec::new();
        {
            let rx = self.0.events.lock().unwrap();
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    EngineEvent::TaskChanged { task, state, fraction, label, .. } => {
                        if *self.0.task.lock().unwrap() == Some(task) {
                            match state {
                                TaskState::Completed | TaskState::Failed | TaskState::Cancelled => {
                                    *self.0.task.lock().unwrap() = None;
                                    self.edit_model(|m| m.task = None);
                                    self.0.metrics.lock().unwrap().busy = false;
                                }
                                _ => {
                                    let label = if label.is_empty() { self.0.task_label.lock().unwrap().clone() } else { label };
                                    self.edit_model(|m| m.task = Some(TaskView { fraction, label }))
                                }
                            }
                        }
                    }
                    EngineEvent::PixelsChanged { revision, .. } => {
                        async_commits.push(revision.0);
                        changed = true;
                    }
                    EngineEvent::PreviewChanged { .. } => self.edit_model(|m| m.preview_ticks += 1),
                    EngineEvent::SelectionChanged { .. } => {
                        self.0.selection_unannounced.store(true, std::sync::atomic::Ordering::SeqCst);
                        self.edit_model(|m| m.selection_gen += 1);
                        changed = true;
                    }
                    EngineEvent::Message { text, .. } => self.edit_model(|m| m.message = Some(text)),
                    EngineEvent::StructureChanged { .. } | EngineEvent::HistoryChanged { .. } | EngineEvent::Resync { .. } => {
                        changed = true
                    }
                    _ => {}
                }
            }
        }
        if !async_commits.is_empty() {
            let mut mt = self.0.metrics.lock().unwrap();
            for r in async_commits {
                if let Some(p) = mt.pending.iter_mut().find(|p| p.is_async && p.committed.is_none()) {
                    p.committed = Some((r, Instant::now()));
                }
            }
        }
        if changed {
            self.refresh();
        }
        // Results of tool commands go back to the tool that issued them; errors become the model's message.
        // The tools hear about a selection change only once its marching ants can be drawn, so a rubber band can stay
        // on screen until then and the hand-over has no gap and no flash of the previous selection's outline.
        if self.0.selection_unannounced.load(std::sync::atomic::Ordering::SeqCst) {
            let sel = self.model().selection_bounds.is_some();
            if sel {
                let _ = self.selection_outline_ready(); // starts the computation if it is not running yet
            }
            if !sel {
                // Nothing selected: drop the old outline now, so the next selection never shows it while its own is
                // being computed.
                let gen_now = self.model().selection_gen;
                let empty = gimp_engine::SelectionOutline { revision: gimp_engine::Revision(0), loops: Vec::new() };
                *self.0.outline.lock().unwrap() = Some((gen_now, Arc::new(empty)));
            }
            if !sel || self.outline_is_current() {
                self.0.selection_unannounced.store(false, std::sync::atomic::Ordering::SeqCst);
                self.0.host.lock().unwrap().document_changed(tool::DirtyKind::Selection);
            }
        }
        let (routed, messages) = {
            let mut h = self.0.host.lock().unwrap();
            let routed = h.pump();
            (routed, h.take_messages())
        };
        // Every frame: the executor's running label appears and disappears without any pointer event.
        let _ = routed;
        self.sync_tool_state();
        if let Some(m) = messages.last() {
            self.fail(m);
        }
    }

    // ───────────── tool framework ─────────────

    /// The tool host. Lock order: take it before touching the model (`edit_model` is fine while holding it).
    pub fn host(&self) -> std::sync::MutexGuard<'_, tool::ToolHost> {
        self.0.host.lock().unwrap()
    }

    /// Mirrors the host's state into the model (a stroke is open, the active tool's size and stabilizer).
    fn sync_tool_state(&self) {
        let (busy, size, stab, rows, running) = {
            let h = self.0.host.lock().unwrap();
            let opts = h.option_values().map(|(_, o)| o);
            let rows: Vec<OptionRow> = h
                .option_values()
                .map(|(specs, vals)| {
                    specs
                        .iter()
                        .filter(|sp| sp.group != "Brush" && sp.group != "Stroke")
                        .filter_map(|sp| {
                            let p = &sp.param;
                            let value = match p.ty {
                                gimp_engine::extension::ParamType::Bool => {
                                    OptionValue::Bool(vals.bool(&p.name).or(match &p.default { Some(Value::Bool(b)) => Some(*b), _ => None })?)
                                }
                                gimp_engine::extension::ParamType::Float => {
                                    let (min, max) = p.range?;
                                    let d = match &p.default { Some(Value::Float(f)) => Some(*f), _ => None };
                                    OptionValue::Float { value: vals.float(&p.name).or(d)?, min, max }
                                }
                                _ => return None,
                            };
                            Some(OptionRow { name: p.name.clone(), label: p.label.clone(), value })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let running = if h.busy() { None } else { h.executor().running().map(|r| r.label) };
            let size = opts.as_ref().and_then(|o| o.float("size")).map(|f| f as f32);
            let stab = opts
                .as_ref()
                .and_then(|o| match o.get("stabilizer") {
                    Some(Value::String(n)) => tool::builtin::options::stabilizer_kind(n),
                    _ => None,
                });
            (h.busy(), size, stab, rows, running)
        };
        // A running executor command shows its label like the engine tasks do (no progress is reported).
        let engine_task = self.0.task.lock().unwrap().is_some();
        self.edit_model(|m| {
            m.stroking = busy;
            m.tool_options = rows;
            m.has_brush = size.is_some();
            if !engine_task {
                m.task = running.map(|label| TaskView { fraction: -1.0, label });
            }
            if let Some(v) = size {
                m.brush_size = v;
            }
            if let Some(k) = stab {
                m.stabilizer = k;
            }
        });
    }

    /// Every registered tool, in toolbox order.
    pub fn tools(&self) -> Vec<tool::ToolInfo> {
        self.0.host.lock().unwrap().registry().infos().cloned().collect()
    }

    /// Makes `id` the active tool (the host sends the old one Commit then Halt).
    pub fn set_tool(&self, id: &tool::ToolId) {
        let r = self.0.host.lock().unwrap().set_tool(id);
        if let Err(e) = r {
            self.fail(e);
            return;
        }
        self.edit_model(|m| m.tool_id = Some(id.clone()));
        self.sync_tool_state();
        self.notify();
    }

    fn select_framework_tool(&self, t: Tool) {
        let id = framework_tool(t);
        self.set_tool(&id);
        if self.model().tool_id == Some(id) {
            self.edit_model(|m| m.tool = t);
        }
    }

    fn queue_select(&self, label: &str, shape: SelectionShape) {
        let command = Command::Select { doc: self.0.doc, op: SelectionOp::Replace, shape };
        self.host().edit(label, command);
    }

    /// Runs `input`, which ends in one commit on the executor, and records its latency under `name`.
    fn measure_commit(&self, name: &'static str, input: impl FnOnce()) {
        let t0 = Instant::now();
        let base_rev = self.model().revision;
        self.0.metrics.lock().unwrap().pending.push(Pending { name, t0, is_async: true, base_rev, committed: None });
        input();
        self.0.metrics.lock().unwrap().ui_blocking_ms.push((name, t0.elapsed().as_secs_f32() * 1000.0));
    }

    /// Sets an option of the active tool (checkbox / number in the option bar).
    pub fn set_tool_option(&self, name: &str, value: Value) {
        let r = self.0.host.lock().unwrap().set_option(name, value);
        if let Err(e) = r {
            self.fail(e);
        }
        self.sync_tool_state();
    }

    /// Pointer input for the active tool. The front end must also keep calling `pump`.
    pub fn pointer_down(&self, raw: &tool::RawPointer, button: tool::Button) {
        self.0.host.lock().unwrap().down(raw, button);
        self.sync_tool_state();
    }

    pub fn pointer_moved(&self, raw: &tool::RawPointer) {
        self.0.host.lock().unwrap().moved(raw);
        self.sync_tool_state();
    }

    pub fn pointer_up(&self, raw: &tool::RawPointer, button: tool::Button) {
        self.0.host.lock().unwrap().up(raw, button);
        self.sync_tool_state();
    }

    pub fn pointer_lost(&self, raw: &tool::RawPointer) {
        self.0.host.lock().unwrap().pointer_lost(raw);
        self.sync_tool_state();
    }

    /// Keyboard input for the active framework tool; `true` = consumed.
    pub fn tool_key(&self, e: &tool::KeyEvent) -> bool {
        let consumed = self.0.host.lock().unwrap().key(e);
        self.sync_tool_state();
        consumed
    }

    fn outline_is_current(&self) -> bool {
        let want = self.0.model.lock().unwrap().selection_gen;
        self.0.outline.lock().unwrap().as_ref().is_some_and(|(g, _)| *g == want)
    }

    /// Like [`Self::selection_outline`] but never computes on the calling thread (the renderer calls it every frame).
    /// Returns the outline of the current selection if it is ready; otherwise starts a background computation and
    /// returns the previous outline (empty if there is none) until it finishes, then wakes the activity callbacks.
    pub fn selection_outline_ready(&self) -> Arc<gimp_engine::SelectionOutline> {
        let s = &self.0;
        let want = s.model.lock().unwrap().selection_gen;
        let stale = {
            let cache = s.outline.lock().unwrap();
            match cache.as_ref() {
                Some((g, o)) if *g == want => return o.clone(),
                Some((_, o)) => o.clone(),
                None => Arc::new(gimp_engine::SelectionOutline { revision: gimp_engine::Revision(0), loops: Vec::new() }),
            }
        };
        let mut job = s.outline_job.lock().unwrap();
        if *job != Some(want) {
            *job = Some(want);
            let sh = self.0.clone();
            std::thread::spawn(move || {
                if let Ok(o) = sh.engine.selection_outline(sh.doc) {
                    let mut cache = sh.outline.lock().unwrap();
                    // An older computation finishing late must not replace a newer result.
                    if cache.as_ref().is_none_or(|(g, _)| *g < want) {
                        *cache = Some((want, Arc::new(o)));
                    }
                }
                let mut job = sh.outline_job.lock().unwrap();
                if *job == Some(want) {
                    *job = None;
                }
                drop(job);
                for f in sh.wakers.lock().unwrap().iter() {
                    f();
                }
            });
        }
        stale
    }

    /// The selection outline for marching ants (cached until the selection changes). Empty when nothing is selected.
    pub fn selection_outline(&self) -> Arc<gimp_engine::SelectionOutline> {
        let s = &self.0;
        let want = s.model.lock().unwrap().selection_gen;
        let mut cache = s.outline.lock().unwrap();
        if let Some((g, o)) = cache.as_ref() {
            if *g == want {
                return o.clone();
            }
        }
        let o = Arc::new(s.engine.selection_outline(s.doc).expect("doc"));
        *cache = Some((want, o.clone()));
        o
    }

    /// Runs `command` as a background task and shows `label` in the model right away, so the UI can say
    /// "working" before the engine has reported anything.
    /// Runs `command` as a background task and shows `label` in the model right away, so the UI can say
    /// "working" before the engine has reported anything.
    fn start_task(&self, label: &str, command: Command, name: &'static str, t0: Instant) {
        let s = &self.0;
        if s.task.lock().unwrap().is_some() {
            self.fail("a task is already running");
            return;
        }
        match s.engine.submit(command) {
            Ok(handle) => {
                *s.task_label.lock().unwrap() = label.to_owned();
                *s.task.lock().unwrap() = Some(handle.id());
                let base_rev = s.model.lock().unwrap().revision;
                let mut mt = s.metrics.lock().unwrap();
                mt.busy = true;
                mt.pending.push(Pending { name, t0, is_async: true, base_rev, committed: None });
                drop(mt);
                self.edit_model(|m| m.task = Some(TaskView { fraction: 0.0, label: label.to_owned() }));
            }
            Err(e) => self.fail(e),
        }
    }

    fn sync_done(&self, name: &'static str, t0: Instant) {
        let rev = self.0.engine.document(self.0.doc).map(|d| d.revision.0).unwrap_or(0);
        let mut mt = self.0.metrics.lock().unwrap();
        mt.ui_blocking_ms.push((name, t0.elapsed().as_secs_f32() * 1000.0));
        mt.pending.push(Pending { name, t0, is_async: false, base_rev: rev, committed: Some((rev, Instant::now())) });
    }

    fn fail(&self, e: impl std::fmt::Display) {
        let text = e.to_string();
        self.edit_model(|m| m.message = Some(text));
    }

    pub fn dispatch(&self, intent: Intent) {
        let s = &self.0;
        let doc = s.doc;
        let name = intent.name();
        let t0 = Instant::now();
        let m = self.model();
        let active = m.layers.iter().find(|l| l.active).map(|l| l.id);
        let sync = |cmd: Command| match s.engine.execute(cmd) {
            Ok(_) => self.sync_done(name, t0),
            Err(e) => self.fail(e),
        };
        match intent {
            Intent::SelectLayer(layer) => sync(Command::SetActiveLayer { doc, layer }),
            Intent::ToggleVisible(layer) => {
                let visible = m.layers.iter().find(|l| l.id == layer).is_some_and(|l| l.visible);
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { visible: Some(!visible), ..Default::default() } })
            }
            Intent::SetOpacity(layer, v) => {
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { opacity: Some(v), ..Default::default() } })
            }
            Intent::AddLayer => sync(Command::AddLayer {
                doc,
                name: format!("Layer {}", m.layers.len() + 1),
                kind: LayerKind::Raster,
                at: LayerPosition::Top,
            }),
            Intent::RemoveLayer(layer) => sync(Command::RemoveLayer { doc, layer }),
            // Queued behind whatever is still running, so they apply to what the user saw them follow.
            Intent::Undo => self.measure_commit(name, || self.host().undo()),
            Intent::Redo => self.measure_commit(name, || self.host().redo()),
            Intent::Stroke(points) => {
                let Some(layer) = active else { return };
                let b = brush(m.brush_size, m.tool == Tool::Eraser);
                let result = (|| -> gimp_engine::Result<()> {
                    let mut tx = s.engine.transaction(doc, "Paint Stroke")?;
                    tx.execute(Command::StrokeBegin { doc, layer, brush: b })?;
                    tx.execute(Command::StrokeSegment { doc, samples: samples(&points) })?;
                    tx.execute(Command::StrokeEnd { doc })?;
                    tx.commit()?;
                    Ok(())
                })();
                match result {
                    Ok(()) => self.sync_done(name, t0),
                    Err(e) => self.fail(e),
                }
            }
            Intent::StrokeStart(p, image_per_screen) => {
                let Some(layer) = active else { return };
                if s.stroke.lock().unwrap().is_some() {
                    return;
                }
                let b = brush(m.brush_size, m.tool == Tool::Eraser);
                let opened = (|| -> gimp_engine::Result<Box<dyn Transaction>> {
                    let mut tx = s.engine.transaction(doc, "Paint Stroke")?;
                    tx.execute(Command::StrokeBegin { doc, layer, brush: b })?;
                    tx.execute(Command::StrokeSegment { doc, samples: samples(&[p]) })?;
                    Ok(tx)
                })();
                match opened {
                    Ok(tx) => {
                        let ctx = StrokeContext { image_per_screen: image_per_screen.max(1e-3), step: (m.brush_size * 0.25).max(1.0) };
                        let mut stabilizer = m.stabilizer.create();
                        stabilizer.begin(RawSample { pos: p, time: 0.0 }, &ctx);
                        *s.stroke.lock().unwrap() = Some(OpenStroke { tx, stabilizer, ctx, started: Instant::now(), last_time: 0.0 });
                        self.edit_model(|m| m.stroking = true);
                        self.notify();
                    }
                    Err(e) => self.fail(e),
                }
            }
            Intent::StrokeMove(points) => {
                let failed = match s.stroke.lock().unwrap().as_mut() {
                    Some(st) => {
                        // Spread a batch over the time since the previous one, so the filter sees realistic intervals.
                        let now = st.started.elapsed().as_secs_f32();
                        let (t0, n) = (st.last_time, points.len().max(1) as f32);
                        let mut out = Vec::new();
                        for (i, p) in points.into_iter().enumerate() {
                            let time = t0 + (now - t0) * (i + 1) as f32 / n;
                            out.extend(st.stabilizer.push(RawSample { pos: p, time }, &st.ctx));
                        }
                        st.last_time = now;
                        if out.is_empty() { None } else { st.tx.execute(Command::StrokeSegment { doc, samples: samples(&out) }).err() }
                    }
                    None => None,
                };
                if let Some(e) = failed {
                    self.fail(e);
                }
                self.notify();
            }            Intent::StrokeEnd => {
                let Some(mut st) = s.stroke.lock().unwrap().take() else { return };
                self.edit_model(|m| m.stroking = false);
                let tail = st.stabilizer.finish(&st.ctx);
                let result = (|| {
                    if !tail.is_empty() {
                        st.tx.execute(Command::StrokeSegment { doc, samples: samples(&tail) })?;
                    }
                    st.tx.execute(Command::StrokeEnd { doc })?;
                    st.tx.commit()
                })();
                match result {
                    Ok(_) => self.sync_done(name, t0),
                    Err(e) => self.fail(e),
                }
                self.notify();
            }
            Intent::StrokeCancel => {
                // Dropping the transaction rolls it back and tells the front end which area to redraw.
                drop(s.stroke.lock().unwrap().take());
                self.edit_model(|m| m.stroking = false);
                self.notify();
            }
            Intent::Blur | Intent::Invert => {
                let Some(layer) = active else { return };
                if s.task.lock().unwrap().is_some() {
                    self.fail("a task is already running");
                    return;
                }
                let filter = if matches!(intent, Intent::Blur) {
                    let mut c = ProcedureCall::new("gimp:gaussian-blur");
                    c.args.push(("radius".into(), Value::Float(m.blur_radius)));
                    c
                } else {
                    ProcedureCall::new("gimp:invert")
                };
                let label = if matches!(intent, Intent::Blur) { "Blur" } else { "Invert" };
                self.start_task(label, Command::ApplyFilter { doc, layer, filter, region: None }, name, t0);
            }
            Intent::CancelTask => {
                if let Some(id) = *s.task.lock().unwrap() {
                    s.engine.cancel(id);
                }
            }
            Intent::SelectRect { from, to, op } => sync(Command::Select { doc, op, shape: SelectionShape::Rect(corner_rect(from, to)) }),
            Intent::SelectEllipse { from, to, op } => {
                sync(Command::Select { doc, op, shape: SelectionShape::Ellipse { rect: corner_rect(from, to), antialias: true } })
            }
            Intent::SelectWand { at, op } => {
                let Some(layer) = active else { return };
                let at = Point { x: at.0.floor() as i32, y: at.1.floor() as i32 };
                self.start_task(
                    "Magic wand",
                    Command::Select { doc, op, shape: SelectionShape::Wand { layer, at, options: WandOptions::default() } },
                    name,
                    t0,
                );
            }
            Intent::SelectAll => self.queue_select("Select All", SelectionShape::All),
            Intent::SelectNone => self.queue_select("Select None", SelectionShape::None),
            Intent::SelectInvert => self.queue_select("Invert Selection", SelectionShape::Invert),
            Intent::SetTool(t) => self.select_framework_tool(t),
            Intent::SetBrushSize(v) => {
                let v = v.clamp(2.0, 400.0);
                self.edit_model(|m| m.brush_size = v);
                // The active framework tool keeps its own size.
                let mut h = s.host.lock().unwrap();
                if h.active_tool().is_some() {
                    let _ = h.set_option("size", Value::Float(v as f64));
                }
            }
            Intent::SetStabilizer(k) => {
                self.edit_model(|m| m.stabilizer = k);
                let mut h = s.host.lock().unwrap();
                if h.active_tool().is_some() {
                    let _ = h.set_option("stabilizer", Value::String(tool::builtin::options::stabilizer_name(k).into()));
                }
            }
            Intent::SetBlurRadius(v) => self.edit_model(|m| m.blur_radius = v.clamp(1.0, 100.0)),
        }
        self.refresh();
    }

    /// Call once per rendered frame with the revision whose tiles were just handed to the GPU path, and the
    /// instant that pull started. An async op may be visible in a pull before its event is drained, so a pull
    /// that sees a newer revision than the one at dispatch counts as the commit moment.
    pub fn presented(&self, revision: u64, pull_started: Instant) {
        let now = Instant::now();
        let mut mt = self.0.metrics.lock().unwrap();
        let mut i = 0;
        while i < mt.pending.len() {
            let p = &mt.pending[i];
            let committed = match p.committed {
                Some((r, t)) => Some((r, t.min(pull_started))),
                None if p.is_async && revision > p.base_rev => Some((revision, pull_started)),
                None => None,
            };
            match committed {
                Some((r, t_commit)) if r <= revision => {
                    let p = mt.pending.remove(i);
                    mt.done.push(OpResult {
                        name: p.name,
                        engine_ms: t_commit.duration_since(p.t0).as_secs_f32() * 1000.0,
                        to_screen_ms: now.duration_since(t_commit).as_secs_f32() * 1000.0,
                    });
                }
                _ => i += 1,
            }
        }
    }
    /// Call once per rendered frame to record frame-time statistics.
    pub fn frame_tick(&self) {
        let now = Instant::now();
        let mut mt = self.0.metrics.lock().unwrap();
        mt.first_frame.get_or_insert(now);
        if let Some(prev) = mt.last_frame {
            let dt = now.duration_since(prev).as_secs_f32() * 1000.0;
            if mt.busy {
                mt.busy_frames.push(dt)
            } else {
                mt.idle_frames.push(dt)
            }
        }
        mt.last_frame = Some(now);
    }

    pub fn report(&self, title: &str) -> String {
        self.0.metrics.lock().unwrap().report(title)
    }

    /// Pulls display tiles; the engine only resends tiles whose version differs from `known`.
    fn render(&self, level: u8, region: Rect, known: &[TileVersion]) -> gimp_engine::Result<gimp_engine::render::RenderBatch> {
        self.0.engine.render_tiles(
            &RenderRequest {
                doc: self.0.doc,
                level,
                region,
                output: ColorSpace::SRGB,
                format: DisplayFormat::Bgra8,
                prefer_gpu: false,
                // Show an open stroke while it is being drawn; identical to the committed view when no transaction is open.
                include_pending: true,
            },
            known,
        )
    }
}

// ───────────────────────────── tile source ─────────────────────────────

#[derive(Clone)]
pub struct Tile {
    pub key: DisplayTileKey,
    pub width: u32,
    pub height: u32,
    pub version: u64,
    /// BGRA8, premultiplied alpha.
    pub data: Arc<[u8]>,
}

pub struct Frame {
    pub level: u8,
    pub revision: u64,
    /// Tiles whose version changed (new or modified): upload these.
    pub changed: Vec<Tile>,
    /// Keys of every tile covering the viewport (changed + unchanged): draw these.
    pub visible: Vec<DisplayTileKey>,
    /// When this pull started (pass to [`Session::presented`]).
    pub pulled_at: Instant,
}

/// One per consumer (UI thread or render thread). Remembers which tile versions the consumer already holds.
#[derive(Default)]
pub struct TileSource {
    known: HashMap<DisplayTileKey, u64>,
}

impl TileSource {
    pub fn forget(&mut self, key: &DisplayTileKey) {
        self.known.remove(key);
    }

    /// `vp` maps image px -> view px (device pixels); `view` is the view size in the same unit.
    pub fn pull(&mut self, s: &Session, vp: &Viewport, view: (f32, f32)) -> Option<Frame> {
        let level = vp.mip_level(s.max_level()) as u8;
        let (iw, ih) = s.image_size();
        let (x0, y0) = vp.screen_to_image(0.0, 0.0);
        let (x1, y1) = vp.screen_to_image(view.0, view.1);
        let (x0, y0) = (x0.floor().max(0.0), y0.floor().max(0.0));
        let (x1, y1) = (x1.ceil().min(iw as f32), y1.ceil().min(ih as f32));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let region = Rect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32);
        let known: Vec<TileVersion> = self.known.iter().map(|(k, v)| TileVersion { key: *k, version: *v }).collect();
        let t0 = Instant::now();
        let batch = s.render(level, region, &known).ok()?;
        if !batch.tiles.is_empty() {
            let mut mt = s.0.metrics.lock().unwrap();
            let ms = t0.elapsed().as_secs_f32() * 1000.0;
            mt.pulls.push((ms, batch.tiles.len()));
            let at = mt.first_frame.map_or(0.0, |f| f.elapsed().as_secs_f32());
            mt.timeline.push(format!("t={at:5.2}s level {level} rev {} tiles {:3} pull {ms:7.1} ms", batch.revision.0, batch.tiles.len()));
        }
        let mut visible: Vec<DisplayTileKey> = batch.unchanged.clone();
        let mut changed = Vec::with_capacity(batch.tiles.len());
        for t in batch.tiles {
            let TilePixels::Cpu(data) = t.pixels else { continue };
            visible.push(t.key);
            self.known.insert(t.key, t.version);
            changed.push(Tile { key: t.key, width: t.width, height: t.height, version: t.version, data });
        }
        Some(Frame { level, revision: batch.revision.0, changed, visible, pulled_at: t0 })
    }
}

// ───────────────────────────── tile worker ─────────────────────────────

/// Pulls tiles on a background thread so a slow composite never blocks the UI / render loop.
/// The consumer sets the current view and polls for finished frames; it keeps drawing whatever it already holds meanwhile.
pub struct TileWorker {
    shared: Arc<WorkerShared>,
}

struct WorkerShared {
    request: Mutex<Option<(Viewport, (f32, f32))>>,
    results: Mutex<Vec<Frame>>,
    forget: Mutex<Vec<DisplayTileKey>>,
    stop: std::sync::atomic::AtomicBool,
    wake: std::sync::Condvar,
}

impl TileWorker {
    pub fn spawn(session: Session) -> Self {
        let shared = Arc::new(WorkerShared {
            request: Mutex::new(None),
            results: Mutex::new(Vec::new()),
            forget: Mutex::new(Vec::new()),
            stop: std::sync::atomic::AtomicBool::new(false),
            wake: std::sync::Condvar::new(),
        });
        let weak = Arc::downgrade(&shared);
        session.on_activity(move || {
            if let Some(w) = weak.upgrade() {
                w.wake.notify_one();
            }
        });
        let w = shared.clone();
        std::thread::Builder::new()
            .name("tile-worker".into())
            .spawn(move || {
                let mut src = TileSource::default();
                let mut last_sent: Option<(u8, u64)> = None;
                while !w.stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let req = {
                        let g = w.request.lock().unwrap();
                        let (g, _) = w.wake.wait_timeout(g, std::time::Duration::from_millis(4)).unwrap();
                        *g
                    };
                    for k in w.forget.lock().unwrap().drain(..) {
                        src.forget(&k);
                    }
                    let Some((vp, view)) = req else { continue };
                    if let Some(frame) = src.pull(&session, &vp, view) {
                        // Only publish when something to upload, or the (level, revision) the consumer shows changed.
                        let key = (frame.level, frame.revision);
                        if !frame.changed.is_empty() || last_sent != Some(key) {
                            last_sent = Some(key);
                            w.results.lock().unwrap().push(frame);
                        }
                    }
                }
            })
            .expect("spawn tile worker");
        Self { shared }
    }

    /// Tell the worker what is on screen now. Cheap; call every frame.
    pub fn set_view(&self, vp: Viewport, view: (f32, f32)) {
        *self.shared.request.lock().unwrap() = Some((vp, view));
        self.shared.wake.notify_one();
    }

    /// The consumer dropped these tiles (e.g. evicted their textures); the worker must resend them if needed again.
    pub fn forget(&self, keys: impl IntoIterator<Item = DisplayTileKey>) {
        self.shared.forget.lock().unwrap().extend(keys);
    }

    /// Frames finished since the last call, oldest first.
    pub fn poll(&self) -> Vec<Frame> {
        std::mem::take(&mut *self.shared.results.lock().unwrap())
    }
}

impl Drop for TileWorker {
    fn drop(&mut self) {
        self.shared.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.shared.wake.notify_all();
    }
}
// ───────────────────────────── scenario ─────────────────────────────

/// Deterministic scripted interaction. Times are seconds since the scenario started.
pub struct Scenario {
    steps: Vec<(f32, Step)>,
    next: usize,
    pub duration: f32,
    pan: (f32, f32),
}

#[derive(Clone)]
enum Step {
    Do(Intent),
    /// A paint stroke through the active tool framework, as pointer events in image coordinates.
    Stroke(Vec<(f32, f32)>),
}

/// Press, move through every point, release: the raw points with a 24 px brush, one undo step.
fn paint_stroke(s: &Session, points: &[(f32, f32)]) {
    let (Some(first), Some(last)) = (points.first(), points.last()) else { return };
    s.set_tool(&tool::ToolId::new(tool::builtin::paint::PAINTBRUSH));
    s.set_tool_option("size", Value::Float(24.0));
    s.set_tool_option("stabilizer", Value::String(tool::builtin::options::stabilizer_name(StabilizerKind::Raw).into()));
    let at = |p: &(f32, f32), i: usize| tool::RawPointer::mouse(p.0, p.1, i as u64 * 8000);
    s.measure_commit("paint-stroke", || {
        s.pointer_down(&at(first, 0), tool::Button::Primary);
        for (i, p) in points.iter().enumerate().skip(1) {
            s.pointer_moved(&at(p, i));
        }
        s.pointer_up(&at(last, points.len()), tool::Button::Primary);
    });
}

impl Scenario {
    pub fn new(s: &Session) -> Self {
        let m = s.model();
        let find = |name: &str| m.layers.iter().find(|l| l.name == name).expect("layer").id;
        let (sketch, overlay) = (find("Sketch"), find("Overlay"));
        let (iw, ih) = s.image_size();
        let (fw, fh) = (iw as f32, ih as f32);
        let zigzag: Vec<(f32, f32)> = (0..300)
            .map(|i| {
                let t = i as f32 / 299.0;
                (fw * (0.08 + 0.84 * t), fh * (0.5 + 0.35 * (t * 25.0).sin()))
            })
            .collect();
        let steps = vec![
            (0.5, Step::Do(Intent::SelectLayer(sketch))),
            (1.0, Step::Do(Intent::ToggleVisible(overlay))),
            (1.5, Step::Do(Intent::ToggleVisible(overlay))),
            (2.0, Step::Do(Intent::SetOpacity(overlay, 0.8))),
            (2.5, Step::Stroke(zigzag)),
            (3.5, Step::Do(Intent::Blur)),
            (7.0, Step::Do(Intent::Undo)),
            (7.5, Step::Do(Intent::Redo)),
            (8.0, Step::Do(Intent::AddLayer)),
        ];
        Self { steps, next: 0, duration: 9.5, pan: (0.0, 0.0) }
    }

    /// Dispatches every step that is due at time `t`.
    pub fn run_due(&mut self, t: f32, s: &Session) {
        while self.next < self.steps.len() && self.steps[self.next].0 <= t {
            let step = self.steps[self.next].1.clone();
            self.next += 1;
            match step {
                Step::Do(intent) => s.dispatch(intent),
                Step::Stroke(points) => paint_stroke(s, &points),
            }
        }
    }

    /// Scripted viewport: fit view, except 3.5..6.5 s where it pans at 2x fit zoom (to show smoothness during the blur task).
    pub fn viewport(&mut self, t: f32, s: &Session, view: (f32, f32)) -> Viewport {
        let (iw, ih) = s.image_size();
        let fit = Viewport::fit(iw as f32, ih as f32, view.0, view.1);
        if !(3.5..6.5).contains(&t) {
            return fit;
        }
        let k = (t - 3.5) / 3.0;
        let mut v = fit;
        v.zoom *= 2.0;
        // Pan left-to-right across the image at 2x zoom.
        let span = iw as f32 * v.zoom - view.0;
        v.pan_x = -span * k;
        v.pan_y = (view.1 - ih as f32 * v.zoom) / 2.0;
        self.pan = (v.pan_x, v.pan_y);
        v
    }
}
