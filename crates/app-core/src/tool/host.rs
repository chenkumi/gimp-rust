//! The tool host: owns the active tool and connects it to the executor (docs/tool-trait-draft.md, "Session rules").
//!
//! - Routes pointer and key input to the active tool (through [`PointerSynth`]) and applies the [`ToolOutput`]s: actions
//!   go to the executor, the overlay and cursor are stored for the front end to read.
//! - Owns the *interaction* of the active tool: one per gesture, ended when the tool is idle again. Results are only
//!   routed to the interaction that issued the command; a stale result never reaches a newer tool.
//! - Implements the lifecycle: switching tools is `Commit` then `Halt` (GIMP `tool_manager_select_tool` /
//!   `tool_manager_active_tool_deactivated`), documents saving / closing, `on_dirty` declarations, failures.
//!
//! The host is driven by one thread (the front end's engine thread). It never waits for the document executor.

use super::RegionRequest;
use std::collections::HashMap;
use std::sync::Arc;

use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{Command, DocId, Engine, LayerId, Rect, Rgba, Size, Value};

use super::executor::{Completion, Executor, InteractionId};
use super::{
    Action, Button, ControlAction, ControlReason, CursorHint, DirtyKind, KeyEvent, ModifierChange, Overlay, OverlayShape, OverlayStyle,
    OptionScope, PointerEvent, PointerPhase, PointerSynth, RawPointer, Tool, ToolEnv, ToolEvent, ToolId, ToolOptionSpec,
    ToolOptions, ToolOutput, ToolQuery, ToolRegistry, ViewAction,
};
use crate::LayerRow;

/// The document facts a tool sees, captured per event.
#[derive(Clone, Debug)]
pub struct EnvData {
    pub doc: DocId,
    pub revision: u64,
    pub doc_size: Size,
    pub active_layer: Option<LayerId>,
    pub layers: Vec<LayerRow>,
    pub quick_mask: bool,
    pub selection_bounds: Option<Rect>,
    pub selection_gen: u64,
    pub path: Option<gimp_engine::PathInfo>,
    pub paths: Vec<gimp_engine::PathInfo>,
    pub guides: Vec<gimp_engine::Guide>,
    /// Visible top-level layers, as image rectangles (Snap to Bounding Boxes).
    pub boxes: Vec<(LayerId, Rect)>,
    pub grid: gimp_engine::Grid,
    pub unit: gimp_engine::Unit,
    pub resolution: gimp_engine::Resolution,
}

#[derive(Clone, Copy)]
enum SelectionDrag {
    Outline,
    Pixels { copy: bool },
}

pub trait EnvSource: Send + Sync {
    fn snapshot(&self) -> EnvData;
}

/// Reads the facts from an engine document. `selection_gen` comes from the caller (the session bumps it when the
/// selection changes).
pub struct EngineEnvSource {
    pub engine: Arc<dyn Engine>,
    pub doc: DocId,
    pub selection_gen: Arc<std::sync::atomic::AtomicU64>,
    pub selected: crate::LayerSelection,
}

impl EnvSource for EngineEnvSource {
    fn snapshot(&self) -> EnvData {
        let info = self.engine.document(self.doc).expect("document exists");
        EnvData {
            doc: self.doc,
            revision: info.revision.0,
            doc_size: info.size,
            active_layer: info.active_layer,
            layers: LayerRow::rows_of(&info, &self.selected.lock().unwrap()),
            quick_mask: info.quick_mask,
            selection_bounds: info.selection_bounds,
            selection_gen: self.selection_gen.load(std::sync::atomic::Ordering::SeqCst),
            path: info.active_path.and_then(|id| info.paths.iter().find(|p| p.id == id)).cloned(),
            paths: info.paths.clone(),
            guides: info.guides.clone(),
            boxes: info.layers.iter().filter(|l| l.visible).map(|l| (l.id, Rect { x: l.offset.x, y: l.offset.y, w: l.size.w, h: l.size.h })).collect(),
            grid: info.grid,
            unit: info.unit,
            resolution: info.resolution,
        }
    }
}

struct Active {
    tool: Box<dyn Tool>,
    id: ToolId,
    specs: Vec<ToolOptionSpec>,
}

/// `gimp_constrain_line` with square pixels: `end` moved onto the nearest of the lines through `start` that are
/// `180 / snap_lines` degrees apart, starting at `offset` degrees.
fn constrain_line(start: (f32, f32), end: (f32, f32), snap_lines: u32, offset: f32) -> (f32, f32) {
    let offset = (offset as f64).to_radians();
    let (dx, dy) = ((end.0 - start.0) as f64, (end.1 - start.1) as f64);
    let step = std::f64::consts::PI / snap_lines as f64;
    let angle = ((dy.atan2(dx) - offset) / step).round_ties_even() * step + offset;
    let (x, y) = (angle.cos(), angle.sin());
    let along = x * dx + y * dy;
    ((start.0 as f64 + x * along) as f32, (start.1 as f64 + y * along) as f32)
}

pub struct ToolHost {
    registry: ToolRegistry,
    executor: Executor,
    env: Arc<dyn EnvSource>,
    query: Arc<dyn ToolQuery + Send + Sync>,
    active: Option<Active>,
    /// `PerTool` and `Snapshot` option values, kept per tool for the whole session (tool switches do not reset them).
    options: HashMap<ToolId, ToolOptions>,
    /// `Shared(key)` values, by `(key, option name)`: the same value for every tool that names the key.
    shared: HashMap<(String, String), Value>,
    /// `Snapshot` options as they were at the press; they do not change under the tool until the interaction is over.
    frozen: HashMap<String, Value>,
    synth: PointerSynth,
    last_raw: RawPointer,
    /// Where the last stroke of a paint tool ended (`GimpPaintCore::last_coords`): Shift+click paints a straight line
    /// from there. Forgotten when the tool changes, as GIMP's tool instance is.
    line_end: Option<(DocId, (f32, f32))>,
    /// A Ctrl+press of a paint tool is picking a colour instead of painting.
    picking: bool,
    interaction: Option<InteractionId>,
    /// 對話框的濾鏡預覽:開著的交易所屬的互動,與一個尚未送出的更新(外層 `Some` = 有待送出,內層 `None` = 取消預覽)。
    filter_preview: (Option<(InteractionId, String)>, Option<Option<(String, Command)>>),
    view_scale: f32,
    fg: Rgba,
    bg: Rgba,
    gradient: Option<Arc<gimp_engine::Gradient>>,
    pattern: Option<Arc<gimp_engine::Pattern>>,
    font: String,
    /// Mirror symmetry for new paint strokes.
    mirror: gimp_engine::command::Mirror,
    view: super::ViewTurn,
    /// Guides are hidden (View > Show Guides off): the Move tool cannot grab them.
    hide_guides: bool,
    snap: super::guides::SnapTo,
    /// A guide drag is going (from the Move tool or from a ruler).
    guide_drag: Option<super::guides::GuideDrag>,
    /// 選取工具的 Alt 拖曳(起點、要做什麼)。
    selection_drag: Option<((f32, f32), SelectionDrag)>,
    overlay: Overlay,
    status: Option<&'static str>,
    overlay_gen: u64,
    /// The overlay as the tool drew it, without the composition guides.
    plain_overlay: Overlay,
    /// 覆蓋層尾端有幾條吸附指示線。
    indicators: usize,
    region: Option<RegionRequest>,
    cursor: CursorHint,
    view_actions: Vec<ViewAction>,
    messages: Vec<String>,
    info: Vec<(String, String)>,
    layer_request: Option<(LayerId, Vec<LayerId>)>,
    palette_request: Option<Rgba>,
    gradient_request: Option<gimp_engine::Gradient>,
    animation: Option<(LayerId, std::sync::Arc<gimp_engine::warp::WarpMap>, gimp_engine::Interpolation, u32)>,
}

impl ToolHost {
    pub fn new(registry: ToolRegistry, executor: Executor, env: Arc<dyn EnvSource>, query: Arc<dyn ToolQuery + Send + Sync>) -> Self {
        Self {
            registry,
            executor,
            env,
            query,
            active: None,
            options: HashMap::new(),
            shared: HashMap::new(),
            frozen: HashMap::new(),
            synth: PointerSynth::default(),
            line_end: None,
            picking: false,
            last_raw: RawPointer::mouse(0.0, 0.0, 0),
            interaction: None,
            filter_preview: (None, None),
            view_scale: 1.0,
            fg: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
            bg: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            gradient: None,
            pattern: None,
            font: "Sans-serif".into(),
            mirror: Default::default(),
            view: Default::default(),
            hide_guides: false,
            snap: Default::default(),
            guide_drag: None,
            selection_drag: None,
            overlay: Overlay::empty(),
            status: None,
            overlay_gen: 0,
            plain_overlay: Overlay::empty(),
            indicators: 0,
            region: None,
            cursor: CursorHint::Default,
            view_actions: Vec::new(),
            messages: Vec::new(),
            info: Vec::new(),
            layer_request: None,
            palette_request: None,
            gradient_request: None,
            animation: None,
        }
    }

    // ───────────── reading state ─────────────

    pub fn registry(&self) -> &ToolRegistry {
        &self.registry
    }

    pub fn executor(&self) -> &Executor {
        &self.executor
    }

    pub fn active_tool(&self) -> Option<&ToolId> {
        self.active.as_ref().map(|a| &a.id)
    }

    /// Whether the active tool has an interaction in progress (a stroke is open, a drag is going).
    pub fn busy(&self) -> bool {
        self.active.as_ref().is_some_and(|a| a.tool.busy())
    }

    /// Whether a pointer is down.
    pub fn is_pressed(&self) -> bool {
        self.synth.is_pressed()
    }

    /// The Cancel button for a command of the active tool.
    pub fn cancel_running(&mut self) {
        self.call(|t, env| t.cancel_running(env));
    }

    /// Leaves the host without a tool (the old tool gets `Commit` then `Halt`).
    pub fn clear_tool(&mut self) {
        if self.active.is_none() {
            return;
        }
        let cancel = self.synth.tool_changed(&self.last_raw);
        self.deliver(cancel);
        self.call(|t, env| t.control(ControlAction::Commit, ControlReason::ToolChanged, env));
        self.call(|t, env| t.control(ControlAction::Halt, ControlReason::ToolChanged, env));
        self.end_interaction();
        self.active = None;
        self.overlay = Overlay::empty();
        self.status = None;
        self.region = None;
        self.overlay_gen += 1;
    }

    pub fn overlay(&self) -> &Overlay {
        &self.overlay
    }

    /// The active tool's status-bar hint.
    pub fn status(&self) -> Option<&'static str> {
        self.status
    }

    /// The region the active tool wants outlined.
    pub fn region_preview(&self) -> Option<&RegionRequest> {
        self.region.as_ref()
    }

    /// Bumps whenever the overlay was replaced, so the renderer re-reads it only when needed.
    pub fn overlay_gen(&self) -> u64 {
        self.overlay_gen
    }

    pub fn cursor(&self) -> CursorHint {
        self.cursor
    }

    /// 目前的漸層;`None` = 前景到背景。
    pub fn gradient(&self) -> Option<Arc<gimp_engine::Gradient>> {
        self.gradient.clone()
    }

    pub fn foreground(&self) -> Rgba {
        self.fg
    }

    pub fn background(&self) -> Rgba {
        self.bg
    }

    pub fn options(&self, id: &ToolId) -> Option<&ToolOptions> {
        self.options.get(id)
    }

    /// The active tool, the colours and every option value as `key=value` entries (see `work_state`).
    pub fn state(&self) -> crate::work_state::State {
        use crate::work_state::encode;
        let mut out = crate::work_state::State::new();
        let mut put = |key: String, value: &Value| {
            if let Some(text) = encode(value) {
                out.insert(key, text);
            }
        };
        put("fg".into(), &Value::Color(self.fg));
        put("bg".into(), &Value::Color(self.bg));
        if let Some(a) = &self.active {
            put("tool".into(), &Value::String(a.id.0.clone()));
        }
        for (tool, options) in &self.options {
            options.iter().for_each(|(name, v)| put(format!("opt.{}.{name}", tool.0), v));
        }
        for ((key, name), v) in &self.shared {
            put(format!("shared.{key}.{name}"), v);
        }
        out
    }

    /// The other way; entries that do not read back are skipped.
    pub fn restore_state(&mut self, state: &crate::work_state::State) {
        let values = state.iter().filter_map(|(k, v)| Some((k.as_str(), crate::work_state::decode(v)?)));
        let mut tool = None;
        for (key, value) in values {
            match (key.split_once('.'), value) {
                (None, Value::Color(c)) if key == "fg" => self.fg = c,
                (None, Value::Color(c)) if key == "bg" => self.bg = c,
                (None, Value::String(id)) if key == "tool" => tool = Some(ToolId(id)),
                (Some((kind, rest)), value) => {
                    let Some((owner, name)) = rest.rsplit_once('.') else { continue };
                    match kind {
                        "opt" => self.options.entry(ToolId(owner.to_owned())).or_default().set(name, value),
                        "shared" => {
                            self.shared.insert((owner.to_owned(), name.to_owned()), value);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        if let Some(id) = tool {
            // An unknown tool (removed since it was saved) keeps the current one.
            let _ = self.set_tool(&id);
        }
    }

    /// View actions the front end has to perform on its viewport.
    pub fn take_view_actions(&mut self) -> Vec<ViewAction> {
        std::mem::take(&mut self.view_actions)
    }

    /// Messages for the user (errors, hints).
    /// The animation the Warp tool asked for (taken once).
    pub fn take_animation(&mut self) -> Option<(LayerId, std::sync::Arc<gimp_engine::warp::WarpMap>, gimp_engine::Interpolation, u32)> {
        self.animation.take()
    }

    /// The rows of the active tool's info window.
    /// The layer selection a tool asked for since the last call.
    pub fn take_layer_selection(&mut self) -> Option<(LayerId, Vec<LayerId>)> {
        self.layer_request.take()
    }

    /// The colour a tool asked to add to the palette since the last call.
    pub fn take_palette_color(&mut self) -> Option<Rgba> {
        self.palette_request.take()
    }

    /// The gradient a tool asked to save since the last call.
    pub fn take_saved_gradient(&mut self) -> Option<gimp_engine::Gradient> {
        self.gradient_request.take()
    }

    pub fn info(&self) -> &[(String, String)] {
        &self.info
    }

    pub fn take_messages(&mut self) -> Vec<String> {
        std::mem::take(&mut self.messages)
    }

    // ───────────── calling the tool ─────────────

    /// Runs `f` on the active tool with a fresh environment snapshot.
    fn with_tool<R>(&mut self, f: impl FnOnce(&mut dyn Tool, &ToolEnv) -> R) -> Option<R> {
        let id = self.active.as_ref()?.id.clone();
        // 先讀佇列長度再讀文件:反過來的話,命令在兩者之間完成會讓工具以為舊快照是最新的。
        let in_flight = self.executor.in_flight();
        let data = self.env.snapshot();
        let (fg, bg) = (self.fg, self.bg);
        let effective = self.effective_options(&id);
        let options = &effective;
        let query: &dyn ToolQuery = &*self.query;
        // Bucket Fill's *Stroke borders* paints with the pencil or the paintbrush (`line-art-stroke-tool`).
        let brush = matches!(options.get("line-art-stroke-tool"), Some(Value::String(s)) if s == "paintbrush");
        let stroke_tool = if brush { super::builtin::paint::PAINTBRUSH } else { super::builtin::paint::PENCIL };
        let pencil = self.options(&ToolId::new(stroke_tool)).cloned();
        let env = ToolEnv {
            view: self.view,
            doc: data.doc,
            revision: data.revision,
            doc_size: data.doc_size,
            active_layer: data.active_layer,
            layers: &data.layers,
            quick_mask: data.quick_mask,
            selection_bounds: data.selection_bounds,
            selection_gen: data.selection_gen,
            path: data.path.as_ref(),
            paths: &data.paths,
            guides: &data.guides,
            pencil: pencil.as_ref(),
            gradient: self.gradient.as_ref(),
            pattern: self.pattern.as_ref(),
            font: &self.font,
            in_flight,
            image_per_screen: self.view_scale,
            fg,
            bg,
            options,
            unit: data.unit,
            resolution: data.resolution,
            query,
        };
        let tool = &mut self.active.as_mut()?.tool;
        Some(f(&mut **tool, &env))
    }

    /// What the tool reads: its own values, overlaid with the shared ones and, during an interaction, the values
    /// frozen at the press.
    fn effective_options(&self, id: &ToolId) -> ToolOptions {
        let mut eff = self.options.get(id).cloned().unwrap_or_default();
        if let Some(a) = self.active.as_ref().filter(|a| &a.id == id) {
            for s in &a.specs {
                match &s.scope {
                    OptionScope::Shared(key) => {
                        if let Some(v) = self.shared.get(&(key.clone(), s.param.name.clone())) {
                            eff.set(&s.param.name, v.clone());
                        }
                    }
                    OptionScope::Snapshot => {
                        if let Some(v) = self.frozen.get(&s.param.name) {
                            eff.set(&s.param.name, v.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
        eff
    }

    /// The active tool's option specs with their current values, for the option bar.
    pub fn option_values(&self) -> Option<(&[ToolOptionSpec], ToolOptions)> {
        let a = self.active.as_ref()?;
        // The bar shows the live values, not the frozen ones.
        let mut eff = self.options.get(&a.id).cloned().unwrap_or_default();
        for s in &a.specs {
            if let OptionScope::Shared(key) = &s.scope
                && let Some(v) = self.shared.get(&(key.clone(), s.param.name.clone()))
            {
                eff.set(&s.param.name, v.clone());
            }
        }
        Some((&a.specs, eff))
    }

    fn call(&mut self, f: impl FnOnce(&mut dyn Tool, &ToolEnv) -> ToolOutput) -> bool {
        match self.with_tool(f) {
            Some(out) => {
                let consumed = out.consumed;
                self.apply(out);
                self.settle();
                consumed
            }
            None => false,
        }
    }

    fn ensure_interaction(&mut self) -> InteractionId {
        if let Some(i) = self.interaction {
            return i;
        }
        let i = self.executor.new_interaction();
        self.interaction = Some(i);
        i
    }

    /// Ends the interaction once the tool is idle again (not mid-drag and not holding state).
    fn settle(&mut self) {
        let busy = self.active.as_ref().is_some_and(|a| a.tool.busy());
        if !busy && !self.synth.is_pressed() {
            self.frozen.clear();
            self.end_interaction();
        }
    }

    fn end_interaction(&mut self) {
        if let Some(i) = self.interaction.take() {
            self.executor.end_interaction(i);
        }
    }

    fn apply(&mut self, out: ToolOutput) {
        if let Some(s) = out.status {
            self.status = s;
        }
        if let Some(o) = out.overlay {
            self.plain_overlay = o.clone();
            self.overlay = self.composed(o);
            self.indicators = 0;
            self.overlay_gen += 1;
        }
        if let Some(c) = out.cursor {
            self.cursor = c;
        }
        if let Some(r) = out.region {
            self.region = r;
        }
        for a in out.actions {
            match a {
                Action::Execute(c) => {
                    let i = self.ensure_interaction();
                    self.executor.execute(i, "Edit", c);
                }
                Action::Task { label, command } => {
                    let i = self.ensure_interaction();
                    self.executor.execute(i, &label, command);
                }
                Action::Undo => {
                    let i = self.ensure_interaction();
                    self.executor.undo(i);
                }
                Action::BeginTransaction { label } => {
                    let i = self.ensure_interaction();
                    self.executor.begin_transaction(i, &label);
                }
                Action::TxExecute(mut c) => {
                    if let Command::StrokeBegin { brush, .. } | Command::CloneBegin { brush, .. } | Command::InkBegin { brush, .. } | Command::MyPaintBegin { brush, .. } | Command::RetouchBegin { brush, .. } = &mut c {
                        brush.mirror = self.mirror;
                    }
                    let i = self.ensure_interaction();
                    self.executor.tx_execute(i, c);
                }
                Action::TxTask { label, command } => {
                    let i = self.ensure_interaction();
                    self.executor.tx_task(i, &label, command);
                }
                Action::CommitTransaction => {
                    let i = self.ensure_interaction();
                    self.executor.commit_transaction(i);
                }
                Action::AbortTransaction => {
                    let i = self.ensure_interaction();
                    self.executor.abort_transaction(i);
                }
                Action::PreviewCommand { label, command } => self.preview_filter(&label, command),
                Action::CommitPreview => self.commit_filter_preview(),
                Action::PreviewTransform(t) => {
                    let options = self.option_values().map(|(_, o)| o);
                    let option = |name: &str| options.as_ref().and_then(|o| o.get(name)).cloned();
                    let t = t.filter(|_| option("show-preview") != Some(Value::Bool(false))).map(|(layer, m, interpolation)| {
                        let back = options.as_ref().is_some_and(crate::tool::builtin::transform_frame::backward);
                        (layer, if back { crate::tool::builtin::transform_frame::inverse(m) } else { m }, interpolation)
                    });
                    // 沒有這個選項的工具(移動)照原本的做法合成在圖層堆疊裡。
                    let on_top = option("composited-preview") == Some(Value::Bool(false));
                    let opacity = match option("preview-opacity") {
                        Some(Value::Float(v)) if on_top => (v / 100.0) as f32,
                        _ => 1.0,
                    };
                    let i = self.ensure_interaction();
                    self.executor.preview_transform(i, t, (on_top, opacity));
                }
                Action::PreviewWarp(w, every) => {
                    let i = self.ensure_interaction();
                    self.executor.preview_warp(i, w, every);
                }
                Action::SetForeground(c) => self.fg = c,
                Action::AddPaletteColor(c) => self.palette_request = Some(c),
                Action::SaveGradient(g) => self.gradient_request = Some(*g),
                Action::ModifyGradient(g) => {
                    match crate::resources::overwrite_gradient(&g) {
                        Ok(()) => self.gradient = crate::resources::gradient(&g.name),
                        Err(e) => self.messages.push(e),
                    }
                }
                Action::SetBackground(c) => self.bg = c,
                Action::View(v) => self.view_actions.push(v),
                Action::Message(m) => self.messages.push(m),
                Action::Info(rows) => self.info = rows,
                Action::SelectLayers { primary, layers } => self.layer_request = Some((primary, layers)),
                Action::Animate(l, m, i, n) => self.animation = Some((l, m, i, n)),
            }
        }
    }

    fn deliver(&mut self, events: Vec<PointerEvent>) {
        for e in events {
            if self.guide_event(&e) {
                continue;
            }
            if self.selection_move_event(&e) {
                continue;
            }
            if self.pick_event(&e) {
                continue;
            }
            let (e, lines) = self.snapped(e);
            // 上一次的指示線先拿掉,工具處理完這個事件再加上新的。
            if self.indicators > 0 {
                let keep = self.overlay.shapes.len().saturating_sub(self.indicators);
                self.overlay.shapes.truncate(keep);
                (self.indicators, self.overlay_gen) = (0, self.overlay_gen + 1);
            }
            if e.phase == PointerPhase::Down {
                self.freeze_snapshot_options();
            }
            for e in self.straight_line(e) {
                self.call(|t, env| t.pointer(&e, env));
            }
            if !lines.is_empty() {
                self.indicators = lines.len();
                self.overlay.shapes.extend(lines.into_iter().map(|l| {
                    (crate::tool::OverlayStyle::Rubber, crate::tool::OverlayShape::Polyline { points: l.to_vec(), closed: false })
                }));
                self.overlay_gen += 1;
            }
        }
    }

    // ───────────── paint tool gestures ─────────────

    /// `gimp_paint_tool_oper_update` / `gimp_color_tool_button_press`: Ctrl alone turns a paint tool into the colour
    /// picker for the press, with the Color Picker's own sampling options; the eraser picks the background colour.
    fn pick_event(&mut self, e: &PointerEvent) -> bool {
        use super::builtin::{color_picker::COLOR_PICKER, mypaint_tool::MYPAINT, paint::{AIRBRUSH, ERASER, INK, PAINTBRUSH, PENCIL}, retouch_tool::SMUDGE};
        let Some(id) = self.active.as_ref().map(|a| a.id.0.clone()) else { return false };
        if e.phase == PointerPhase::Down {
            let ctrl = e.mods.ctrl && !e.mods.shift && !e.mods.alt;
            self.picking = ctrl && [PAINTBRUSH, PENCIL, AIRBRUSH, INK, ERASER, MYPAINT, SMUDGE].contains(&id.as_str());
        }
        if !self.picking {
            return false;
        }
        match e.phase {
            PointerPhase::Down | PointerPhase::Move => {
                let options = self.effective_options(&ToolId::new(COLOR_PICKER));
                let radius = if options.bool("sample_average").unwrap_or(false) { options.float("average_radius").unwrap_or(3.0).floor() as u32 } else { 0 };
                let at = (e.pos.0.floor() as i32, e.pos.1.floor() as i32);
                if let Some(color) = self.query.sample_pixel(at, options.bool("sample_merged").unwrap_or(true), radius) {
                    let color = Rgba { a: 1.0, ..color };
                    let set = if id == ERASER { Action::SetBackground(color) } else { Action::SetForeground(color) };
                    self.apply(ToolOutput::action(set));
                }
            }
            PointerPhase::Up | PointerPhase::Cancel => self.picking = false,
            PointerPhase::Hover => {}
        }
        true
    }

    /// `gimp_paint_tool_paint_start` with `draw_line`: a Shift+press paints from where the last stroke ended to the
    /// pointer (the tool gets a press there and a motion here); Ctrl constrains the line to 15° steps of the view
    /// (`gimp_paint_core_round_line`, `gimp_constrain_line`). The pencil's ends sit on pixel centres. Also remembers
    /// where each stroke ends.
    /// Not aligned: no preview line while Shift is held before the press; pixels are taken as square (GIMP's
    /// dot-for-dot).
    fn straight_line(&mut self, e: PointerEvent) -> Vec<PointerEvent> {
        use super::builtin::{clone_tool::{CLONE, HEAL, PERSPECTIVE_CLONE}, mypaint_tool::MYPAINT, paint::{AIRBRUSH, ERASER, INK, PAINTBRUSH, PENCIL}, retouch_tool::{CONVOLVE, DODGE_BURN, SMUDGE}};
        let Some(id) = self.active.as_ref().map(|a| a.id.0.as_str()) else { return vec![e] };
        if ![PAINTBRUSH, PENCIL, AIRBRUSH, INK, ERASER, MYPAINT, CLONE, HEAL, PERSPECTIVE_CLONE, SMUDGE, CONVOLVE, DODGE_BURN].contains(&id) {
            return vec![e];
        }
        let hard = id == PENCIL;
        match e.phase {
            PointerPhase::Down if e.mods.shift => {
                let doc = self.env.snapshot().doc;
                let Some((_, mut from)) = self.line_end.filter(|l| l.0 == doc) else {
                    self.line_end = Some((doc, e.pos));
                    return vec![e];
                };
                let mut to = e.pos;
                if hard {
                    let centre = |p: (f32, f32)| (p.0.floor() + 0.5, p.1.floor() + 0.5);
                    (from, to) = (centre(from), centre(to));
                }
                if e.mods.ctrl {
                    let offset = if self.view.flip_h ^ self.view.flip_v { self.view.angle } else { -self.view.angle };
                    to = constrain_line(from, to, 12, offset);
                }
                let down = PointerEvent { pos: from, coalesced: Vec::new(), ..e.clone() };
                let motion = PointerEvent { phase: PointerPhase::Move, pos: to, coalesced: Vec::new(), click_count: 0, ..e };
                self.line_end = Some((doc, to));
                vec![down, motion]
            }
            PointerPhase::Down | PointerPhase::Move => {
                self.line_end = Some((self.env.snapshot().doc, e.pos));
                vec![e]
            }
            _ => vec![e],
        }
    }

    // ───────────── guides ─────────────

    /// `gimp_display_shell_snap_coords`: the pointer (and its merged samples) jumps to a guide within the snap distance,
    /// unless the active tool turns snapping off.
    /// 回傳吸附後的事件,以及移動圖層時要畫的吸附指示線。
    fn snapped(&self, mut e: PointerEvent) -> (PointerEvent, Vec<[(f32, f32); 2]>) {
        use super::builtin::{color_picker::COLOR_PICKER, flip_tool::FLIP, magnify::MAGNIFY, move_tool::MOVE};
        let dragged = self.active.as_ref().and_then(|a| a.tool.snap_box());
        let off = self.active.as_ref().is_none_or(|a| [MOVE, FLIP, COLOR_PICKER, MAGNIFY].contains(&a.id.0.as_str()));
        let none = super::guides::SnapTo { guides: false, grid: false, canvas: false, path: false, bbox: false, equidistance: false };
        if (off && dragged.is_none()) || self.snap == none {
            return (e, Vec::new());
        }
        let data = self.env.snapshot();
        let eps = snap_pixels() * e.image_per_screen as f64;
        // The grid that is drawn (see `grid_multiplier`) is the one that snaps.
        let zoom = 1.0 / (e.image_per_screen as f64).max(1e-6);
        let mut grid = data.grid;
        grid.xspacing *= super::guides::grid_multiplier(grid.xspacing, zoom, super::guides::GRID_MIN_PX) as f64;
        grid.yspacing *= super::guides::grid_multiplier(grid.yspacing, zoom, super::guides::GRID_MIN_PX) as f64;
        // 矩形吸附不算自己:搬動中的是已選取的圖層。
        let carries_layers = self.active.as_ref().is_some_and(|a| a.id.0 == MOVE);
        let moving = |id: LayerId| carries_layers && dragged.is_some() && data.layers.iter().any(|l| l.id == id && (l.selected || l.active));
        let boxes: Vec<Rect> = data.boxes.iter().filter(|b| !moving(b.0)).map(|b| b.1).collect();
        let candidates = super::guides::SnapData {
            guides: &data.guides,
            grid: &grid,
            size: data.doc_size,
            path: data.path.as_ref().map_or(&[], |p| &p.strokes),
            boxes: &boxes,
        };
        if let Some(b) = dragged {
            let shift = |p: (f32, f32)| {
                let from = (p.0 as f64 + b.dx, p.1 as f64 + b.dy);
                let to = super::guides::snap_rect(&candidates, self.snap, from, (from.0 + b.w, from.1 + b.h), eps);
                ((to.0 - b.dx) as f32, (to.1 - b.dy) as f32)
            };
            e.pos = shift(e.pos);
            for c in &mut e.coalesced {
                c.pos = shift(c.pos);
            }
            let lines = match e.phase {
                PointerPhase::Down | PointerPhase::Move if carries_layers => {
                    super::guides::snap_lines(&boxes, self.snap, (e.pos.0 as f64 + b.dx, e.pos.1 as f64 + b.dy), (b.w, b.h))
                }
                _ => Vec::new(),
            };
            return (e, lines);
        }
        let snap = |p: (f32, f32)| {
            let (x, y, _) = super::guides::snap_point(&candidates, self.snap, p.0 as f64, p.1 as f64, eps, eps);
            (x as f32, y as f32)
        };
        e.pos = snap(e.pos);
        for c in &mut e.coalesced {
            c.pos = snap(c.pos);
        }
        (e, Vec::new())
    }

    pub fn set_snap(&mut self, on: super::guides::SnapTo) {
        self.snap = on;
    }

    /// The Move tool in layer mode grabs the guides near the pointer before it picks a layer
    /// (`gimp_move_tool_button_press`); a drag in progress takes every pointer event. Returns whether the event was used.
    /// `gimpselectiontool.c`:選取工具在已有選取時,Alt 拖曳移動選取框;Ctrl+Alt 移動選取的像素、
    /// Shift+Alt 搬一份副本(兩者都在選取裡按下才算,GIMP 看的是像素,這裡看外框)。
    fn selection_move_event(&mut self, e: &PointerEvent) -> bool {
        use super::builtin::{foreground_tool::FOREGROUND_SELECT, free_select::FREE_SELECT, iscissors::ISCISSORS, select::{BY_COLOR_SELECT, ELLIPSE_SELECT, FUZZY_SELECT, RECT_SELECT}};
        if self.selection_drag.is_none() {
            let selecting = self.active.as_ref().is_some_and(|a| [RECT_SELECT, ELLIPSE_SELECT, FREE_SELECT, FUZZY_SELECT, BY_COLOR_SELECT, ISCISSORS, FOREGROUND_SELECT].contains(&a.id.0.as_str()));
            if e.phase != PointerPhase::Down || e.button != Some(Button::Primary) || !e.mods.alt || !selecting {
                return false;
            }
            let Some(b) = self.env.snapshot().selection_bounds else { return false };
            let inside = e.pos.0 >= b.x as f32 && e.pos.1 >= b.y as f32 && e.pos.0 < (b.x + b.w as i32) as f32 && e.pos.1 < (b.y + b.h as i32) as f32;
            let what = match (e.mods.ctrl, e.mods.shift) {
                (true, false) if inside => SelectionDrag::Pixels { copy: false },
                (false, true) if inside => SelectionDrag::Pixels { copy: true },
                _ => SelectionDrag::Outline,
            };
            self.selection_drag = Some((e.pos, what));
            return true;
        }
        let (start, what) = self.selection_drag.expect("checked");
        let offset = gimp_engine::Point { x: (e.pos.0 - start.0).round() as i32, y: (e.pos.1 - start.1).round() as i32 };
        let data = self.env.snapshot();
        match e.phase {
            // 拖曳中畫出選取外框會移到哪裡。
            PointerPhase::Move => {
                if let Some(b) = data.selection_bounds {
                    let from = ((b.x + offset.x) as f32, (b.y + offset.y) as f32);
                    let to = (from.0 + b.w as f32, from.1 + b.h as f32);
                    let frame = Overlay { shapes: vec![(OverlayStyle::Rubber, OverlayShape::Rect { from, to })], ..Overlay::empty() };
                    self.apply(ToolOutput { overlay: Some(frame), ..Default::default() });
                }
            }
            PointerPhase::Up => {
                self.selection_drag = None;
                self.apply(ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() });
                if (offset.x, offset.y) != (0, 0) {
                    let doc = data.doc;
                    let command = match (what, data.active_layer) {
                        (SelectionDrag::Pixels { copy }, Some(layer)) => Command::MoveSelectedPixels { doc, layer, offset, copy },
                        _ => {
                            let matrix = [1.0, 0.0, 0.0, 1.0, offset.x as f32, offset.y as f32, 0.0, 0.0];
                            Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Transform { matrix, interpolation: gimp_engine::Interpolation::None } }
                        }
                    };
                    self.edit("Move Selection", command);
                }
            }
            PointerPhase::Cancel => {
                self.selection_drag = None;
                self.apply(ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() });
            }
            _ => {}
        }
        true
    }

    fn guide_event(&mut self, e: &PointerEvent) -> bool {
        if self.guide_drag.is_some() {
            match e.phase {
                PointerPhase::Move => self.guide_update(e.pos),
                PointerPhase::Up => self.guide_end(e.pos),
                PointerPhase::Cancel => self.guide_cancel(),
                _ => {}
            }
            return true;
        }
        let move_id = ToolId::new(super::builtin::move_tool::MOVE);
        let on_move = self.active.as_ref().is_some_and(|a| a.id == move_id);
        let layer_mode = on_move && !matches!(self.effective_options(&move_id).get("move-type"), Some(Value::String(s)) if s == "selection") && !e.mods.alt;
        if e.phase != PointerPhase::Down || e.button != Some(Button::Primary) || self.hide_guides || !on_move || !layer_mode {
            return false;
        }
        let data = self.env.snapshot();
        let eps = snap_pixels() * e.image_per_screen as f64;
        let picked = super::guides::pick_both(&data.guides, e.pos.0 as f64, e.pos.1 as f64, eps);
        if picked.is_empty() {
            return false;
        }
        let items = picked
            .into_iter()
            .filter_map(|id| data.guides.iter().find(|g| g.id == id))
            .map(|g| super::guides::DragItem { id: Some(g.id), orientation: g.orientation, position: Some(g.position), old: Some(g.position), mirror: g.style == gimp_engine::GuideStyle::Mirror })
            .collect();
        self.guide_drag = Some(super::guides::GuideDrag { items });
        self.guide_show();
        true
    }

    /// Starts a new guide that follows the pointer (dragged out of a ruler); `Session` feeds it with `guide_update`.
    pub fn guide_begin(&mut self, orientation: gimp_engine::Orientation) {
        if self.guide_drag.is_none() && !self.hide_guides {
            let item = super::guides::DragItem { id: None, orientation, position: None, old: None, mirror: false };
            self.guide_drag = Some(super::guides::GuideDrag { items: vec![item] });
            self.guide_show();
        }
    }

    pub fn guide_update(&mut self, pos: (f32, f32)) {
        let size = self.env.snapshot().doc_size;
        let Some(d) = &mut self.guide_drag else { return };
        let before: Vec<_> = d.items.iter().map(|i| i.position).collect();
        d.update(pos, size);
        // A mirror axis follows the pointer right away (it is not an undo step, so nothing waits for the release).
        let doc = self.env.snapshot().doc;
        let moves: Vec<Command> = d
            .items
            .iter()
            .zip(before)
            .filter_map(|(i, was)| match (i.mirror, i.id, i.position) {
                (true, Some(guide), Some(position)) if was != Some(position) => Some(Command::MoveGuide { doc, guide, position }),
                _ => None,
            })
            .collect();
        for c in moves {
            self.edit("Edit", c);
        }
        self.guide_show();
    }

    pub fn guide_end(&mut self, pos: (f32, f32)) {
        self.guide_update(pos);
        let Some(drag) = self.guide_drag.take() else { return };
        let doc = self.env.snapshot().doc;
        if let Some((label, mut cmds)) = drag.finish(doc) {
            if cmds.len() == 1 {
                let c = cmds.remove(0);
                self.edit("Edit", c);
            } else {
                self.edit_many(&label, cmds);
            }
        }
        self.guide_clear();
    }

    pub fn guide_cancel(&mut self) {
        if let Some(d) = self.guide_drag.take() {
            // The mirror axes were moved live: put them back.
            let doc = self.env.snapshot().doc;
            for i in d.items.iter().filter(|i| i.mirror) {
                if let (Some(guide), Some(position)) = (i.id, i.old) {
                    self.edit("Edit", Command::MoveGuide { doc, guide, position });
                }
            }
            self.guide_clear();
        }
    }

    /// The guides a drag is holding (the front end draws them from the overlay instead of the document).
    pub fn dragged_guides(&self) -> Vec<gimp_engine::GuideId> {
        self.guide_drag.as_ref().map(|d| d.items.iter().filter_map(|i| i.id).collect()).unwrap_or_default()
    }

    pub fn set_hide_guides(&mut self, hide: bool) {
        self.hide_guides = hide;
        if hide {
            self.guide_cancel();
        }
    }

    fn guide_show(&mut self) {
        let size = self.env.snapshot().doc_size;
        let Some(d) = &self.guide_drag else { return };
        let mut shapes = Vec::new();
        for it in &d.items {
            let Some(p) = it.position else { continue };
            let p = p as f32;
            let points = match it.orientation {
                gimp_engine::Orientation::Horizontal => vec![(0.0, p), (size.w as f32, p)],
                gimp_engine::Orientation::Vertical => vec![(p, 0.0), (p, size.h as f32)],
            };
            shapes.push((OverlayStyle::Guide, OverlayShape::Polyline { points, closed: false }));
        }
        self.overlay = Overlay { shapes };
        self.overlay_gen += 1;
    }

    fn guide_clear(&mut self) {
        self.overlay = Overlay::empty();
        self.overlay_gen += 1;
        self.refresh_tool();
    }

    /// One undo step for several commands (a transaction).
    pub fn edit_many(&mut self, label: &str, commands: Vec<Command>) {
        let i = self.executor.new_interaction();
        self.executor.begin_transaction(i, label);
        for c in commands {
            self.executor.tx_execute(i, c);
        }
        self.executor.commit_transaction(i);
        self.executor.end_interaction(i);
    }

    fn freeze_snapshot_options(&mut self) {
        self.frozen.clear();
        let Some(a) = &self.active else { return };
        let own = self.options.get(&a.id);
        for s in &a.specs {
            if s.scope == OptionScope::Snapshot
                && let Some(v) = own.and_then(|o| o.get(&s.param.name))
            {
                self.frozen.insert(s.param.name.clone(), v.clone());
            }
        }
    }

    // ───────────── colours (GIMP context: foreground black, background white by default) ─────────────

    pub fn set_view_turn(&mut self, view: super::ViewTurn) {
        self.view = view;
    }

    pub fn set_mirror(&mut self, m: gimp_engine::command::Mirror) {
        self.mirror = m;
    }

    pub fn set_foreground(&mut self, c: Rgba) {
        self.fg = c;
    }

    pub fn set_background(&mut self, c: Rgba) {
        self.bg = c;
    }

    /// The gradient the Gradient tool draws and the pattern Bucket Fill's pattern mode fills with.
    pub fn set_gradient(&mut self, g: Option<Arc<gimp_engine::Gradient>>) {
        self.gradient = g;
    }

    pub fn set_pattern(&mut self, p: Option<Arc<gimp_engine::Pattern>>) {
        self.pattern = p;
    }

    pub fn set_font(&mut self, font: &str) {
        self.font = font.to_owned();
    }

    pub fn font_name(&self) -> String {
        self.font.clone()
    }

    /// GIMP's "swap colors" (X).
    pub fn swap_colors(&mut self) {
        std::mem::swap(&mut self.fg, &mut self.bg);
    }

    /// GIMP's "default colors" (D): black on white.
    pub fn reset_colors(&mut self) {
        self.fg = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
        self.bg = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    }

    // ───────────── switching tools ─────────────

    /// Switches the tool. The old tool gets `Cancel` for a drag in progress, then `Commit`, then `Halt`; the new tool is
    /// created fresh with the options it had (or its defaults). Selecting the active tool again does nothing.
    pub fn set_tool(&mut self, id: &ToolId) -> Result<(), String> {
        if self.active.as_ref().is_some_and(|a| &a.id == id) {
            return Ok(());
        }
        let new = self.registry.create(id)?;
        self.line_end = None;
        if self.active.is_some() {
            let cancel = self.synth.tool_changed(&self.last_raw);
            self.deliver(cancel);
            // Tools of one handoff group may keep what they hold for the next one.
            let handoff = self.active.as_ref().and_then(|a| a.tool.info().traits.handoff_group).is_some_and(|g| {
                new.info().traits.handoff_group == Some(g)
            });
            let reason = if handoff { ControlReason::ToolHandoff } else { ControlReason::ToolChanged };
            self.call(|t, env| t.control(ControlAction::Commit, reason, env));
            self.call(|t, env| t.control(ControlAction::Halt, reason, env));
            self.end_interaction();
            self.overlay = Overlay::empty();
            self.region = None;
            self.overlay_gen += 1;
        }
        let info = new.info().clone();
        self.options.entry(id.clone()).or_insert_with(|| ToolOptions::defaults(&info.options));
        for s in &info.options {
            // The first tool to name a shared option decides its starting value.
            if let (OptionScope::Shared(key), Some(v)) = (&s.scope, &s.param.default) {
                self.shared.entry((key.clone(), s.param.name.clone())).or_insert_with(|| v.clone());
            }
        }
        self.synth.set_wants_click(info.traits.wants_click);
        self.active = Some(Active { tool: new, id: id.clone(), specs: info.options.clone() });
        self.cursor = CursorHint::Default;
        self.call(|t, env| t.activate(env));
        self.refresh_tool();
        Ok(())
    }

    // ───────────── input ─────────────

    /// A press (touch path).
    pub fn down(&mut self, raw: &RawPointer, button: Button) {
        self.last_raw = raw.clone();
        self.view_scale = raw.image_per_screen;
        let ev = self.synth.down(raw, button);
        self.deliver(ev);
    }

    pub fn moved(&mut self, raw: &RawPointer) {
        self.last_raw = raw.clone();
        self.view_scale = raw.image_per_screen;
        let ev = self.synth.moved(raw);
        self.deliver(ev);
    }

    pub fn up(&mut self, raw: &RawPointer, button: Button) {
        self.last_raw = raw.clone();
        self.view_scale = raw.image_per_screen;
        let ev = self.synth.up(raw, button);
        self.deliver(ev);
    }

    pub fn hover(&mut self, raw: &RawPointer) {
        self.last_raw = raw.clone();
        self.view_scale = raw.image_per_screen;
        let ev = self.synth.hover(raw);
        self.deliver(ev);
    }

    /// Capture or focus lost.
    pub fn pointer_lost(&mut self, raw: &RawPointer) {
        self.last_raw = raw.clone();
        self.view_scale = raw.image_per_screen;
        let ev = self.synth.lost(raw);
        self.deliver(ev);
    }

    /// Mouse-event path (front ends without a press event).
    pub fn mouse_pressed_move(&mut self, raw: &RawPointer, button: Button) {
        self.last_raw = raw.clone();
        self.view_scale = raw.image_per_screen;
        let ev = self.synth.mouse_pressed_move(raw, button);
        self.deliver(ev);
    }

    pub fn mouse_released(&mut self, raw: &RawPointer, button: Button) {
        self.last_raw = raw.clone();
        self.view_scale = raw.image_per_screen;
        let ev = self.synth.mouse_released(raw, button);
        self.deliver(ev);
    }

    /// Image pixels per screen pixel; the front end reports it before key events.
    pub fn set_view_scale(&mut self, image_per_screen: f32) {
        self.view_scale = image_per_screen;
    }

    /// Returns whether the tool consumed the key.
    pub fn key(&mut self, e: &KeyEvent) -> bool {
        self.call(|t, env| t.key(e, env))
    }

    /// A button of the active tool's option bar.
    pub fn command(&mut self, name: &str) {
        self.call(|t, env| t.command(name, env));
    }

    /// Drives the timers of the active tool; true when the tool is mid-interaction (so the caller may want to call again).
    pub fn tick(&mut self, now_ms: u64) -> bool {
        if !self.active.as_ref().is_some_and(|a| a.tool.busy()) {
            return false;
        }
        self.call(|t, env| t.tick(now_ms, env));
        true
    }

    pub fn modifiers_changed(&mut self, c: &ModifierChange) {
        self.call(|t, env| t.modifiers_changed(c, env));
    }

    /// Sets an option of the active tool. The value is checked against the spec (type, range, choices). Where it is
    /// stored depends on the scope: per tool, shared by key, or per tool but not seen by the tool before the next press
    /// (`Snapshot`).
    /// A resource list behind a tool's choices changed: takes the new description, also for the active tool.
    pub fn update_tool_info(&mut self, info: crate::tool::ToolInfo) {
        if let Some(a) = self.active.as_mut().filter(|a| a.id == info.id) {
            a.specs = info.options.clone();
        }
        self.registry.update_info(info);
    }

    /// `overlay` plus the composition guides of a transform frame (the closed four-cornered outline), laid out in the
    /// frame's perspective (`gimp_canvas_transform_guides`).
    fn composed(&self, mut overlay: Overlay) -> Overlay {
        let Some((_, options)) = self.option_values() else { return overlay };
        let Some(Value::String(kind)) = options.get("guide") else { return overlay };
        let frame = overlay.shapes.iter().find_map(|s| match s {
            (OverlayStyle::Guide, OverlayShape::Polyline { points, closed: true }) if points.len() == 4 => Some([points[0], points[1], points[3], points[2]]),
            _ => None,
        });
        // The frame's corners run around it; the lines are laid out on a square and mapped onto it.
        const SIDE: f32 = 1000.0;
        let square = [(0.0, 0.0), (SIDE, 0.0), (0.0, SIDE), (SIDE, SIDE)];
        let Some(m) = frame.and_then(|f| crate::tool::builtin::quad_tool::homography(square, f)) else { return overlay };
        let map = |(x, y): (f32, f32)| {
            let w = m[6] * x + m[7] * y + 1.0;
            ((m[0] * x + m[2] * y + m[4]) / w, (m[1] * x + m[3] * y + m[5]) / w)
        };
        let lines = crate::tool::builtin::crop_tool::guide_lines(kind, 0.0, 0.0, SIDE, SIDE);
        overlay.shapes.extend(lines.into_iter().map(|(a, b)| (OverlayStyle::Guide, OverlayShape::Polyline { points: vec![map(a), map(b)], closed: false })));
        overlay
    }

    /// Tool Options 的重設(`gimp_tool_options_reset`):目前工具,`all` 時是全部工具,回到預設值。
    pub fn reset_options(&mut self, all: bool) {
        if all {
            self.options.clear();
            self.shared.clear();
        }
        let Some(a) = &self.active else { return };
        self.options.insert(a.id.clone(), ToolOptions::defaults(&a.specs));
        for s in &a.specs {
            if let (OptionScope::Shared(key), Some(v)) = (&s.scope, &s.param.default) {
                self.shared.insert((key.clone(), s.param.name.clone()), v.clone());
            }
        }
    }

    pub fn set_option(&mut self, name: &str, value: Value) -> Result<(), String> {
        let a = self.active.as_ref().ok_or_else(|| "no active tool".to_string())?;
        let spec = a.specs.iter().find(|s| s.param.name == name).ok_or_else(|| format!("unknown option: {name}"))?;
        let value = spec.coerce(&value)?;
        match &spec.scope {
            OptionScope::Shared(key) => {
                self.shared.insert((key.clone(), name.to_string()), value.clone());
            }
            OptionScope::Session => return Err(format!("option {name}: session values are set through the colour API")),
            OptionScope::PerTool | OptionScope::Snapshot => {
                let id = a.id.clone();
                let others = a.tool.option_defaults(name, &value);
                let store = self.options.entry(id).or_default();
                store.set(name, value.clone());
                // `gimptransformgridoptions.c`:換方向時,Corrective 預設不顯示預覽(看原圖)。
                if name == "direction" {
                    store.set("show-preview", Value::Bool(value != Value::String("backward".into())));
                }
                for (name, value) in others {
                    store.set(&name, value);
                }
            }
        }
        // A frozen value stays frozen until the interaction is over; the tool is told only about live changes.
        if !self.frozen.contains_key(name) {
            self.call(|t, env| t.option_changed(name, &value, env));
        }
        if name == "guide" {
            self.overlay = self.composed(self.plain_overlay.clone());
            self.overlay_gen += 1;
        }
        Ok(())
    }

    // ───────────── document lifecycle ─────────────

    /// A part of the document changed. The tool is told, and the action it declared in `on_dirty` runs (unless it asked
    /// to be preserved).
    pub fn document_changed(&mut self, kind: DirtyKind) {
        let ev = match kind {
            DirtyKind::Selection => ToolEvent::SelectionChanged,
            DirtyKind::ActiveLayer => ToolEvent::ActiveLayerChanged,
            _ => ToolEvent::DocumentChanged,
        };
        self.call(|t, env| t.event(&ev, env));
        let action = self.active.as_ref().and_then(|a| {
            let tr = &a.tool.info().traits;
            if tr.preserve {
                return None;
            }
            tr.on_dirty.iter().find(|(k, _)| *k == kind).map(|(_, act)| *act)
        });
        if let Some(act) = action {
            self.call(|t, env| t.control(act, ControlReason::Dirty(kind), env));
        }
    }

    /// The document is about to be saved: tools apply what they hold (GIMP `tool_manager_image_saving`).
    pub fn document_saving(&mut self) {
        if self.active.as_ref().is_some_and(|a| !a.tool.info().traits.preserve) {
            self.call(|t, env| t.control(ControlAction::Commit, ControlReason::DocumentSaving, env));
        }
    }

    pub fn document_closed(&mut self) {
        let cancel = self.synth.tool_changed(&self.last_raw);
        self.deliver(cancel);
        self.call(|t, env| t.control(ControlAction::Halt, ControlReason::DocumentClosed, env));
        self.end_interaction();
    }

    /// Lets the tool show what it has for the current document (see [`Tool::refresh`]).
    pub fn refresh_tool(&mut self) {
        if self.executor.in_flight() > 0 || self.synth.is_pressed() {
            return;
        }
        if let Some(out) = self.with_tool(|t, env| t.refresh(env)) {
            self.apply(out);
        }
    }

    /// The active tool holds something for Enter to apply ([`super::Tool::pending`]).
    pub fn pending(&mut self) -> bool {
        self.with_tool(|t, env| t.pending(env)).unwrap_or(false)
    }

    /// See [`super::Tool::unclosed`].
    pub fn unclosed(&mut self) -> Option<bool> {
        self.with_tool(|t, env| t.unclosed(env)).flatten()
    }

    pub fn close_shape(&mut self) {
        if let Some(out) = self.with_tool(|t, env| t.close_shape(env)) {
            self.apply(out);
            self.settle();
        }
    }

    /// The active tool's typed values.
    pub fn fields(&self) -> Vec<super::ToolField> {
        self.active.as_ref().map(|a| a.tool.fields()).unwrap_or_default()
    }

    pub fn set_field(&mut self, name: &str, value: f64) {
        if let Some(out) = self.with_tool(|t, env| t.set_field(name, value, env)) {
            self.apply(out);
            self.settle();
        }
    }

    /// A rotation gesture; `false` when the active tool has nothing to turn.
    pub fn turn(&mut self, clockwise: f32) -> bool {
        let Some(Some(out)) = self.with_tool(|t, env| t.turn(clockwise, env)) else { return false };
        self.apply(out);
        self.settle();
        true
    }

    /// Undo / Redo: the tool gets the first chance (e.g. remove the last polygon vertex).
    pub fn undo(&mut self) {
        if let Some(Some(out)) = self.with_tool(|t, env| t.undo(env)) {
            self.apply(out);
            self.settle();
            return;
        }
        let i = self.executor.new_interaction();
        self.executor.undo(i);
        self.executor.end_interaction(i);
    }

    /// Undo History panel: jump to any state. A pending tool operation is dropped first, like for Undo.
    pub fn goto_history(&mut self, state: gimp_engine::HistoryId) {
        let i = self.executor.new_interaction();
        self.executor.goto_history(i, state);
        self.executor.end_interaction(i);
    }

    pub fn redo(&mut self) {
        if let Some(Some(out)) = self.with_tool(|t, env| t.redo(env)) {
            self.apply(out);
            self.settle();
            return;
        }
        let i = self.executor.new_interaction();
        self.executor.redo(i);
        self.executor.end_interaction(i);
    }

    /// A document edit that does not come from a tool (menu / button): one command on the same queue, so it runs in
    /// the order it was asked for.
    pub fn edit(&mut self, label: &str, command: Command) {
        let i = self.executor.new_interaction();
        self.executor.execute(i, label, command);
        self.executor.end_interaction(i);
    }

    // ───────────── 對話框的濾鏡預覽 ─────────────

    /// 預覽 `command`(`None` = 取消預覽):在一個交易裡執行,畫面走 `include_pending`;每次更新讓交易退回起點再重算,
    /// 算好之前畫面保留上一次的結果。
    /// 背景還在算上一次時只記下最新的一份,等閒下來再送(`pump`),拖曳時不會堆出一長串工作。
    pub fn preview_filter(&mut self, label: &str, command: Option<Command>) {
        self.filter_preview.1 = Some(command.map(|c| (label.to_owned(), c)));
        self.flush_filter_preview(false);
    }

    /// 立刻取消預覽(不等背景算完;回復排在已送出的工作之後),接著的編輯才拿得到文件。
    pub fn clear_filter_preview(&mut self) {
        self.filter_preview.1 = Some(None);
        self.flush_filter_preview(true);
    }

    /// 有預覽開著(或等著送出)。
    pub fn filter_previewing(&self) -> bool {
        self.filter_preview.0.is_some() || matches!(self.filter_preview.1, Some(Some(_)))
    }

    /// 把目前的預覽提交成一個 Undo 步驟(沒有預覽就什麼都不做)。
    pub fn commit_filter_preview(&mut self) {
        self.flush_filter_preview(true);
        if let Some((i, _)) = self.filter_preview.0.take() {
            self.executor.commit_transaction(i);
            self.executor.end_interaction(i);
        }
    }

    fn flush_filter_preview(&mut self, force: bool) {
        if self.filter_preview.1.is_none() || (!force && self.executor.in_flight() > 0) {
            return;
        }
        let update = self.filter_preview.1.take().expect("checked");
        match (self.filter_preview.0.take(), update) {
            (Some((i, open)), Some((label, command))) if open == label => {
                self.executor.tx_restart(i);
                self.executor.tx_execute_labelled(i, &label, command);
                self.filter_preview.0 = Some((i, open));
            }
            (old, update) => {
                if let Some((i, _)) = old {
                    self.executor.abort_transaction(i);
                    self.executor.end_interaction(i);
                }
                if let Some((label, command)) = update {
                    let i = self.executor.new_interaction();
                    self.executor.begin_transaction(i, &label);
                    self.executor.tx_execute_labelled(i, &label, command);
                    self.filter_preview.0 = Some((i, label));
                }
            }
        }
    }

    // ───────────── results ─────────────

    /// Routes finished commands to the tool. Returns whether anything the front end shows may have changed.
    pub fn pump(&mut self) -> bool {
        self.flush_filter_preview(false);
        let done = self.executor.poll();
        let changed = !done.is_empty();
        for c in done {
            self.completed(c);
        }
        changed
    }

    fn completed(&mut self, c: Completion) {
        let current = self.interaction == Some(c.interaction);
        match c.result {
            Ok(()) => {
                if current {
                    self.call(|t, env| t.event(&ToolEvent::CommandFinished, env));
                }
            }
            Err(message) => {
                // The user always hears about a failure; the tool only if it is still in that interaction.
                self.messages.push(message.clone());
                // 預覽失敗:交易已回復,下一次更新要開新的。
                if self.filter_preview.0.as_ref().is_some_and(|(i, _)| *i == c.interaction) {
                    self.filter_preview.0 = None;
                    self.executor.end_interaction(c.interaction);
                }
                if current {
                    // The executor already rolled the transaction back and dropped the interaction's queue.
                    self.synth.abandon();
                    self.call(|t, env| t.event(&ToolEvent::ActionFailed { message: message.clone() }, env));
                    self.call(|t, env| t.control(ControlAction::Halt, ControlReason::ExecutionFailed, env));
                    self.end_interaction();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;
    use std::sync::Mutex;

    use gimp_engine::command::{BrushSettings, LayerPosition, SelectionOp, SelectionShape, StrokeSample};
    use gimp_engine::{BlendSpace, ColorSpace, Command, LayerKind, PixelFormat};
    use gimp_engine_mem::MemEngine;

    use super::*;
    use crate::tool::{ActiveModifiers, CoordPrecision, Key, Mods, PointerPhase, ReleaseKind, ToolInfo, ToolTraits};

    type Log = Arc<Mutex<Vec<String>>>;

    struct NoQuery;
    impl ToolQuery for NoQuery {
        fn sample_pixel(&self, _: (i32, i32), _: bool, _: u32) -> Option<Rgba> {
            None
        }
    }

    fn info(id: &str, traits: ToolTraits) -> ToolInfo {
        ToolInfo { id: ToolId::new(id), label: id.into(), group: "Test".into(), icon: String::new(), shortcut: None, options: vec![], traits }
    }

    /// A brush-like tool: a transaction from press to release.
    struct Paint {
        info: ToolInfo,
        log: Log,
        down: bool,
        use_bad_layer: bool,
        undo_handled: bool,
    }

    impl Paint {
        fn seg(doc: DocId, x: f32) -> Command {
            Command::StrokeSegment { doc, samples: vec![StrokeSample { pos: (x, 10.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: 0 }] }
        }
    }

    impl Tool for Paint {
        fn info(&self) -> &ToolInfo {
            &self.info
        }
        fn busy(&self) -> bool {
            self.down
        }
        fn control(&mut self, a: ControlAction, r: ControlReason, _: &ToolEnv) -> ToolOutput {
            self.log.lock().unwrap().push(format!("control:{a:?}:{r:?}"));
            if a == ControlAction::Halt && self.down {
                self.down = false;
                return ToolOutput::action(Action::AbortTransaction);
            }
            self.down = false;
            ToolOutput::none()
        }
        fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
            self.log.lock().unwrap().push(format!("pointer:{:?}", e.phase));
            match e.phase {
                PointerPhase::Down => {
                    let Some(layer) = env.active_layer else { return ToolOutput::action(Action::Message("No active layer".into())) };
                    let layer = if self.use_bad_layer { LayerId(9_999) } else { layer };
                    self.down = true;
                    let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size: 4.0, hardness: 0.8, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color: env.fg, erase: false };
                    ToolOutput {
                        actions: vec![
                            Action::BeginTransaction { label: "Paint Stroke".into() },
                            Action::TxExecute(Command::StrokeBegin { doc: env.doc, layer, brush }),
                            Action::TxExecute(Paint::seg(env.doc, e.pos.0)),
                        ],
                        ..Default::default()
                    }
                }
                PointerPhase::Move if self.down => ToolOutput::action(Action::TxExecute(Paint::seg(env.doc, e.pos.0))),
                PointerPhase::Up if self.down => {
                    self.down = false;
                    ToolOutput {
                        actions: vec![Action::TxExecute(Command::StrokeEnd { doc: env.doc }), Action::CommitTransaction],
                        ..Default::default()
                    }
                }
                PointerPhase::Cancel if self.down => {
                    self.down = false;
                    ToolOutput::action(Action::AbortTransaction)
                }
                _ => ToolOutput::none(),
            }
        }
        fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
            self.log.lock().unwrap().push(format!("key:{:?}", e.key));
            if e.key == Key::Escape && self.down {
                self.down = false;
                return ToolOutput::action(Action::AbortTransaction).consumed();
            }
            ToolOutput::none()
        }
        fn event(&mut self, e: &ToolEvent, _: &ToolEnv) -> ToolOutput {
            if !matches!(e, ToolEvent::CommandFinished) {
                self.log.lock().unwrap().push(format!("event:{e:?}"));
            }
            ToolOutput::none()
        }
        fn option_changed(&mut self, name: &str, v: &Value, _: &ToolEnv) -> ToolOutput {
            self.log.lock().unwrap().push(format!("option:{name}={v:?}"));
            ToolOutput::none()
        }
        fn undo(&mut self, _: &ToolEnv) -> Option<ToolOutput> {
            self.undo_handled.then(|| ToolOutput::action(Action::Message("tool undo".into())))
        }
    }

    /// A rectangle-select-like tool: wants clicks, commits when the selection changes.
    struct Rect2 {
        info: ToolInfo,
        log: Log,
    }

    impl Tool for Rect2 {
        fn info(&self) -> &ToolInfo {
            &self.info
        }
        fn control(&mut self, a: ControlAction, r: ControlReason, _: &ToolEnv) -> ToolOutput {
            self.log.lock().unwrap().push(format!("control:{a:?}:{r:?}"));
            ToolOutput::none()
        }
        fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
            self.log.lock().unwrap().push(format!("pointer:{:?}:{:?}", e.phase, e.release));
            if e.phase != PointerPhase::Up {
                return ToolOutput::none();
            }
            let shape = match e.release {
                Some(ReleaseKind::Click) => SelectionShape::None,
                _ => SelectionShape::All,
            };
            ToolOutput::action(Action::Execute(Command::Select { doc: env.doc, op: SelectionOp::Replace, shape }))
        }
    }

    struct Fixture {
        engine: Arc<MemEngine>,
        doc: DocId,
        log: Log,
    }

    fn fixture() -> Fixture {
        let engine = Arc::new(MemEngine::new());
        let doc = engine
            .execute(Command::NewDocument {
                size: Size { w: 64, h: 64 },
                format: PixelFormat::RGBA8,
                color_space: ColorSpace::SRGB,
                blend_space: BlendSpace::Perceptual,
                background: None,
                resolution: Default::default(),
                unit: Default::default(),
                icc_profile: None,
            })
            .unwrap()
            .created_docs[0];
        let layer = engine
            .execute(Command::AddLayer { doc, name: "L".into(), kind: LayerKind::Raster, at: LayerPosition::Top })
            .unwrap()
            .created_layers[0];
        engine.execute(Command::SetActiveLayer { doc, layer }).unwrap();
        Fixture { engine, doc, log: Arc::new(Mutex::new(Vec::new())) }
    }

    impl Fixture {
        fn host(&self, threaded: bool, bad_layer: bool) -> ToolHost {
            let e: Arc<dyn Engine> = self.engine.clone();
            let executor = if threaded { Executor::threaded(e.clone(), self.doc) } else { Executor::inline(e.clone(), self.doc) };
            let mut reg = ToolRegistry::new();
            let log = self.log.clone();
            let i = info("t:paint", ToolTraits { precision: CoordPrecision::Subpixel, ..Default::default() });
            let i2 = i.clone();
            reg.register(i, Box::new(move || Box::new(Paint { info: i2.clone(), log: log.clone(), down: false, use_bad_layer: bad_layer, undo_handled: false }))).unwrap();
            let log = self.log.clone();
            let traits = ToolTraits {
                wants_click: true,
                active_modifiers: ActiveModifiers::Separate,
                on_dirty: vec![(DirtyKind::Selection, ControlAction::Commit)],
                ..Default::default()
            };
            let i = info("t:rect", traits);
            let i2 = i.clone();
            reg.register(i, Box::new(move || Box::new(Rect2 { info: i2.clone(), log: log.clone() }))).unwrap();
            let log = self.log.clone();
            let i = info("t:picker", ToolTraits { preserve: true, on_dirty: vec![(DirtyKind::Selection, ControlAction::Halt)], ..Default::default() });
            let i2 = i.clone();
            reg.register(i, Box::new(move || Box::new(Rect2 { info: i2.clone(), log: log.clone() }))).unwrap();
            let src = EngineEnvSource { engine: e, doc: self.doc, selection_gen: Arc::new(AtomicU64::new(0)), selected: Default::default() };
            let mut host = ToolHost::new(reg, executor, Arc::new(src), Arc::new(NoQuery));
            host.set_tool(&ToolId::new("t:paint")).unwrap();
            self.log.lock().unwrap().clear();
            host
        }

        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }

        fn steps(&self) -> usize {
            self.engine.undo_state(self.doc).unwrap().current
        }
    }

    fn at(x: f32, t_ms: u64) -> RawPointer {
        RawPointer::mouse(x, 10.0, t_ms * 1000)
    }

    fn drain(h: &mut ToolHost) {
        h.executor().flush();
        h.pump();
    }

    #[test]
    fn a_drag_is_one_interaction_and_one_undo_step() {
        let f = fixture();
        for threaded in [false, true] {
            let before = f.steps();
            let mut h = f.host(threaded, false);
            h.down(&at(5.0, 0), Button::Primary);
            h.moved(&at(15.0, 8));
            h.moved(&at(25.0, 16));
            h.up(&at(25.0, 24), Button::Primary);
            drain(&mut h);
            assert_eq!(f.steps(), before + 1, "threaded={threaded}");
            assert!(h.take_messages().is_empty());
            assert_eq!(h.executor().in_flight(), 0);
            f.engine.undo(f.doc).unwrap();
        }
    }

    #[test]
    fn a_failing_command_halts_the_tool_and_swallows_the_rest_of_the_drag() {
        let f = fixture();
        let before = f.steps();
        let mut h = f.host(false, true);
        h.down(&at(5.0, 0), Button::Primary); // inline: the failure is already waiting in the executor
        h.pump();
        h.moved(&at(15.0, 8));
        h.up(&at(15.0, 16), Button::Primary);
        drain(&mut h);
        let log = f.log();
        assert!(log.contains(&"event:ActionFailed { message: \"LayerNotFound(DocId(1), LayerId(9999))\" }".to_string()) || log.iter().any(|l| l.starts_with("event:ActionFailed")), "{log:?}");
        assert!(log.contains(&"control:Halt:ExecutionFailed".to_string()), "{log:?}");
        // No Move / Up reached the tool after the failure.
        let after: Vec<_> = log.iter().skip_while(|l| !l.starts_with("control:Halt")).collect();
        assert!(after.iter().all(|l| !l.starts_with("pointer:")), "{log:?}");
        let msgs = h.take_messages();
        assert_eq!(msgs.len(), 1, "{msgs:?}");
        assert_eq!(f.steps(), before);
        // The document is usable again (no transaction left open).
        assert!(f.engine.transaction(f.doc, "x").is_ok());
    }

    #[test]
    fn switching_tools_mid_drag_cancels_commits_and_halts_the_old_tool_in_that_order() {
        let f = fixture();
        let before = f.steps();
        let mut h = f.host(false, false);
        h.down(&at(5.0, 0), Button::Primary);
        h.moved(&at(15.0, 8));
        f.log.lock().unwrap().clear();
        h.set_tool(&ToolId::new("t:rect")).unwrap();
        assert_eq!(f.log(), ["pointer:Cancel", "control:Commit:ToolChanged", "control:Halt:ToolChanged"]);
        // The stale release never reaches the new tool.
        f.log.lock().unwrap().clear();
        h.up(&at(15.0, 16), Button::Primary);
        drain(&mut h);
        assert!(f.log().is_empty(), "{:?}", f.log());
        assert_eq!(f.steps(), before, "the stroke was rolled back");
        assert!(f.engine.transaction(f.doc, "x").is_ok());
        assert_eq!(h.active_tool(), Some(&ToolId::new("t:rect")));
    }

    #[test]
    fn selecting_the_active_tool_again_does_nothing() {
        let f = fixture();
        let mut h = f.host(false, false);
        h.set_tool(&ToolId::new("t:paint")).unwrap();
        assert!(f.log().is_empty());
        assert_eq!(h.set_tool(&ToolId::new("t:nope")), Err("unknown tool: t:nope".to_string()));
        assert_eq!(h.active_tool(), Some(&ToolId::new("t:paint")));
    }

    #[test]
    fn escape_is_routed_to_the_tool_and_reports_whether_it_was_consumed() {
        let f = fixture();
        let before = f.steps();
        let mut h = f.host(false, false);
        let esc = KeyEvent { key: Key::Escape, mods: Mods::default(), pressed: true };
        assert!(!h.key(&esc), "nothing to cancel: not consumed");
        h.down(&at(5.0, 0), Button::Primary);
        assert!(h.key(&esc));
        drain(&mut h);
        assert_eq!(f.steps(), before);
        assert!(f.engine.transaction(f.doc, "x").is_ok());
    }

    #[test]
    fn a_click_reaches_a_wants_click_tool_as_a_click_and_runs_the_command() {
        let f = fixture();
        let mut h = f.host(false, false);
        h.set_tool(&ToolId::new("t:rect")).unwrap();
        f.log.lock().unwrap().clear();
        h.mouse_released(&at(7.0, 0), Button::Primary);
        drain(&mut h);
        assert_eq!(f.log(), ["pointer:Down:None", "pointer:Up:Some(Click)"]);
        assert!(f.engine.document(f.doc).unwrap().selection_bounds.is_none());
    }

    #[test]
    fn on_dirty_runs_the_declared_action_unless_the_tool_is_preserved() {
        let f = fixture();
        let mut h = f.host(false, false);
        h.set_tool(&ToolId::new("t:rect")).unwrap();
        f.log.lock().unwrap().clear();
        h.document_changed(DirtyKind::Selection);
        assert_eq!(f.log(), ["control:Commit:Dirty(Selection)"]);
        h.document_changed(DirtyKind::LayerPixels); // not declared
        assert_eq!(f.log().len(), 1);

        h.set_tool(&ToolId::new("t:picker")).unwrap();
        f.log.lock().unwrap().clear();
        h.document_changed(DirtyKind::Selection);
        assert!(f.log().is_empty(), "preserve: {:?}", f.log());
    }

    #[test]
    fn saving_commits_and_closing_halts() {
        let f = fixture();
        let mut h = f.host(false, false);
        h.document_saving();
        h.document_closed();
        assert_eq!(f.log(), ["control:Commit:DocumentSaving", "control:Halt:DocumentClosed"]);
        // A preserved tool is not asked to commit when saving.
        h.set_tool(&ToolId::new("t:picker")).unwrap();
        f.log.lock().unwrap().clear();
        h.document_saving();
        assert!(f.log().is_empty());
    }

    #[test]
    fn undo_goes_to_the_tool_first_and_to_the_document_otherwise() {
        let f = fixture();
        let mut h = f.host(false, false);
        let steps = f.steps();
        // A tool that does not handle undo: the document is undone.
        h.undo();
        drain(&mut h);
        assert_eq!(f.steps(), steps - 1);
        h.redo();
        drain(&mut h);
        assert_eq!(f.steps(), steps);
    }

    #[test]
    fn options_are_kept_per_tool_across_switches_and_reach_the_tool() {
        let f = fixture();
        let mut h = f.host(false, false);
        // The fixture tools declare no options, so the host refuses an unknown one.
        assert_eq!(h.set_option("size", Value::Int(40)), Err("unknown option: size".to_string()));
        assert!(f.log().is_empty());
        h.set_tool(&ToolId::new("t:rect")).unwrap();
        h.set_tool(&ToolId::new("t:paint")).unwrap();
        assert!(h.options(&ToolId::new("t:paint")).is_some());
    }

    #[test]
    fn colour_view_and_message_actions_land_in_the_host() {
        struct Misc(ToolInfo);
        impl Tool for Misc {
            fn info(&self) -> &ToolInfo {
                &self.0
            }
            fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
                ToolOutput::none()
            }
            fn pointer(&mut self, e: &PointerEvent, _: &ToolEnv) -> ToolOutput {
                if e.phase != PointerPhase::Down {
                    return ToolOutput::none();
                }
                ToolOutput {
                    status: None,
                    region: None,
                    actions: vec![
                        Action::SetForeground(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }),
                        Action::View(ViewAction::FitImage),
                        Action::Message("picked".into()),
                    ],
                    overlay: Some(Overlay::single(crate::tool::OverlayStyle::Guide, crate::tool::OverlayShape::Crosshair { at: (1.0, 2.0) })),
                    cursor: Some(CursorHint::Crosshair),
                    consumed: false,
                }
            }
        }
        let f = fixture();
        let e: Arc<dyn Engine> = f.engine.clone();
        let mut reg = ToolRegistry::new();
        let i = info("t:misc", ToolTraits::default());
        let i2 = i.clone();
        reg.register(i, Box::new(move || Box::new(Misc(i2.clone())))).unwrap();
        let src = EngineEnvSource { engine: e.clone(), doc: f.doc, selection_gen: Arc::new(AtomicU64::new(0)), selected: Default::default() };
        let mut h = ToolHost::new(reg, Executor::inline(e, f.doc), Arc::new(src), Arc::new(NoQuery));
        h.set_tool(&ToolId::new("t:misc")).unwrap();
        let gen0 = h.overlay_gen();
        h.down(&at(1.0, 0), Button::Primary);
        assert_eq!(h.foreground().r, 1.0);
        assert_eq!(h.take_view_actions(), [ViewAction::FitImage]);
        assert_eq!(h.take_messages(), ["picked"]);
        assert_eq!(h.cursor(), CursorHint::Crosshair);
        assert!(h.overlay_gen() > gen0 && !h.overlay().is_empty());
        // No command was needed, so no interaction was opened.
        assert_eq!(h.executor().in_flight(), 0);
    }

    #[test]
    fn a_failure_after_the_tool_is_idle_is_only_a_message() {
        // Rect2 issues one command on release and is idle at once; if that command fails later the tool hears nothing.
        let f = fixture();
        let mut h = f.host(false, false);
        h.set_tool(&ToolId::new("t:rect")).unwrap();
        f.log.lock().unwrap().clear();
        let i = h.executor().new_interaction();
        h.executor().execute(i, "Bad", Command::RemoveLayer { doc: f.doc, layer: LayerId(9_999) });
        drain(&mut h);
        assert_eq!(h.take_messages().len(), 1);
        assert!(f.log().is_empty(), "{:?}", f.log());
    }

    // ───────────── option scopes ─────────────

    use gimp_engine::extension::{ParamSpec, ParamType};

    use crate::tool::{OptionChoice, OptionWidget, ToolOptionSpec};

    fn opt(name: &str, default: Value, scope: OptionScope) -> ToolOptionSpec {
        ToolOptionSpec {
            param: ParamSpec { name: name.into(), label: name.into(), ty: ParamType::Float, default: Some(default), range: Some((1.0, 100.0)) },
            group: String::new(),
            widget: OptionWidget::Slider,
            scope,
            when: vec![],
        }
    }

    /// Logs the value of "size" it sees on every pointer event and every `option_changed`.
    struct OptTool {
        info: ToolInfo,
        log: Log,
        down: bool,
    }

    impl Tool for OptTool {
        fn info(&self) -> &ToolInfo {
            &self.info
        }
        fn busy(&self) -> bool {
            self.down
        }
        fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
            self.down = false;
            ToolOutput::none()
        }
        fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
            match e.phase {
                PointerPhase::Down => self.down = true,
                PointerPhase::Up | PointerPhase::Cancel => self.down = false,
                _ => {}
            }
            self.log.lock().unwrap().push(format!("{:?}:size={:?}", e.phase, env.options.float("size")));
            ToolOutput::none()
        }
        fn option_changed(&mut self, name: &str, v: &Value, _: &ToolEnv) -> ToolOutput {
            self.log.lock().unwrap().push(format!("changed:{name}={v:?}"));
            ToolOutput::none()
        }
    }

    fn opt_host(f: &Fixture, specs: Vec<(&str, Vec<ToolOptionSpec>)>) -> ToolHost {
        let e: Arc<dyn Engine> = f.engine.clone();
        let mut reg = ToolRegistry::new();
        for (id, options) in specs {
            let mut i = info(id, ToolTraits::default());
            i.options = options;
            let i2 = i.clone();
            let log = f.log.clone();
            reg.register(i, Box::new(move || Box::new(OptTool { info: i2.clone(), log: log.clone(), down: false }))).unwrap();
        }
        let src = EngineEnvSource { engine: e.clone(), doc: f.doc, selection_gen: Arc::new(AtomicU64::new(0)), selected: Default::default() };
        ToolHost::new(reg, Executor::inline(e, f.doc), Arc::new(src), Arc::new(NoQuery))
    }

    #[test]
    fn per_tool_options_start_at_their_defaults_and_survive_a_switch() {
        let f = fixture();
        let mut h = opt_host(&f, vec![("t:a", vec![opt("size", Value::Float(20.0), OptionScope::PerTool)]), ("t:b", vec![opt("size", Value::Float(5.0), OptionScope::PerTool)])]);
        h.set_tool(&ToolId::new("t:a")).unwrap();
        h.set_option("size", Value::Float(40.0)).unwrap();
        h.set_tool(&ToolId::new("t:b")).unwrap();
        h.mouse_released(&at(1.0, 0), Button::Primary);
        h.set_tool(&ToolId::new("t:a")).unwrap();
        h.mouse_released(&at(1.0, 1000), Button::Primary);
        let log = f.log();
        assert!(log.contains(&"changed:size=Float(40.0)".to_string()), "{log:?}");
        assert!(log.contains(&"Down:size=Some(5.0)".to_string()), "tool b keeps its own default: {log:?}");
        assert!(log.contains(&"Down:size=Some(40.0)".to_string()), "tool a kept its value: {log:?}");
    }

    #[test]
    fn a_shared_option_has_one_value_for_every_tool_naming_the_key() {
        let f = fixture();
        let shared = |d| opt("size", Value::Float(d), OptionScope::Shared("brush".into()));
        let mut h = opt_host(&f, vec![("t:a", vec![shared(20.0)]), ("t:b", vec![shared(5.0)])]);
        h.set_tool(&ToolId::new("t:a")).unwrap();
        h.set_option("size", Value::Float(33.0)).unwrap();
        h.set_tool(&ToolId::new("t:b")).unwrap();
        h.mouse_released(&at(1.0, 0), Button::Primary);
        assert!(f.log().contains(&"Down:size=Some(33.0)".to_string()), "{:?}", f.log());
        // The option bar shows the shared value too.
        assert_eq!(h.option_values().unwrap().1.float("size"), Some(33.0));
        // And the first tool to name the key decided the start value, not the second.
        h.set_option("size", Value::Float(7.0)).unwrap();
        h.set_tool(&ToolId::new("t:a")).unwrap();
        h.mouse_released(&at(1.0, 1000), Button::Primary);
        assert!(f.log().contains(&"Down:size=Some(7.0)".to_string()));
    }

    #[test]
    fn a_snapshot_option_does_not_change_under_the_tool_during_an_interaction() {
        let f = fixture();
        let mut h = opt_host(&f, vec![("t:a", vec![opt("size", Value::Float(20.0), OptionScope::Snapshot)])]);
        h.set_tool(&ToolId::new("t:a")).unwrap();
        h.down(&at(1.0, 0), Button::Primary);
        h.set_option("size", Value::Float(60.0)).unwrap(); // user drags the slider mid-stroke
        h.moved(&at(5.0, 8));
        h.up(&at(5.0, 16), Button::Primary);
        h.mouse_released(&at(1.0, 1000), Button::Primary); // the next interaction
        let log = f.log();
        assert_eq!(log[0], "Down:size=Some(20.0)");
        assert_eq!(log[1], "Move:size=Some(20.0)", "still the value from the press: {log:?}");
        assert_eq!(log[2], "Up:size=Some(20.0)");
        assert!(!log.iter().any(|l| l.starts_with("changed:")), "frozen changes are not announced: {log:?}");
        assert!(log.contains(&"Down:size=Some(60.0)".to_string()), "{log:?}");
        // The option bar showed the live value all along.
        assert_eq!(h.option_values().unwrap().1.float("size"), Some(60.0));
    }

    #[test]
    fn set_option_validates_against_the_spec() {
        let f = fixture();
        let choice = ToolOptionSpec {
            widget: OptionWidget::Choice(vec![OptionChoice { value: Value::Float(1.0), label: "One".into() }, OptionChoice { value: Value::Float(2.0), label: "Two".into() }]),
            ..opt("mode", Value::Float(1.0), OptionScope::PerTool)
        };
        let mut h = opt_host(&f, vec![("t:a", vec![opt("size", Value::Float(20.0), OptionScope::PerTool), choice])]);
        assert_eq!(h.set_option("size", Value::Float(1.0)), Err("no active tool".to_string()));
        h.set_tool(&ToolId::new("t:a")).unwrap();
        assert_eq!(h.set_option("nope", Value::Float(1.0)), Err("unknown option: nope".to_string()));
        assert_eq!(h.set_option("size", Value::Bool(true)), Err("option size: wrong type".to_string()));
        assert_eq!(h.set_option("mode", Value::Float(3.0)), Err("option mode: not one of the choices".to_string()));
        h.set_option("size", Value::Float(500.0)).unwrap(); // clamped to the range
        assert_eq!(h.option_values().unwrap().1.float("size"), Some(100.0));
        assert!(f.log().contains(&"changed:size=Float(100.0)".to_string()));
    }

    #[test]
    fn colours_start_black_on_white_and_swap_and_reset_like_gimp() {
        let f = fixture();
        let mut h = opt_host(&f, vec![]);
        let (black, white) = (Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 });
        assert_eq!((h.foreground(), h.background()), (black, white));
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        h.set_foreground(red);
        h.swap_colors();
        assert_eq!((h.foreground(), h.background()), (white, red));
        h.reset_colors();
        assert_eq!((h.foreground(), h.background()), (black, white));
    }
}

/// Preferences > Snapping 的 `snap-distance`(螢幕像素,GIMP 預設 8)。
fn snap_pixels() -> f64 {
    crate::prefs::get("snap-distance").and_then(|v| v.parse::<f64>().ok()).unwrap_or(8.0).clamp(1.0, 255.0)
}
