//! Move: drag a layer (or nudge it with the arrow keys).
//!
//! Ported behaviour (GPL-3.0-or-later): `app/tools/gimpmovetool.c` `gimp_move_tool_button_press` (pick the layer under
//! the pointer unless "move the active layer" is on), `app/core/gimpimage-pick-item.c` `gimp_image_pick_layer`,
//! `app/tools/gimpeditselectiontool.c` (Ctrl constrains to 45°, Shift + arrows move `25 / zoom` px, a held key is one
//! move) and `app/core/gimp-utils.c` `gimp_constrain_line`.
//!
//! Extension (GIMP has none): with a selection the tool moves the selected pixels and, like Rotate and Scale, only
//! edits the shared pending frame (`transform_frame.rs`): move, rotate and scale make one matrix, applied by Enter (or
//! by changing to another tool), resampled once, one undo step. GIMP's move tool floats the selection and moves it at
//! once. Without a selection the layer moves as described below.
//!
//! Move: Selection (`gimp_edit_selection_tool_translate`, `gimp_channel_translate`): only the selection moves, the
//! pixels stay; whole pixel steps (`SIGNED_ROUND`), what leaves the canvas is cut off for good, undo label
//! "Move Selection". The outline follows the pointer and the mask moves once on release; an arrow key is one step of the
//! transaction that lasts until the key is released (as for a layer).
//!
//! Move: Path drags the path under the pointer (or the active one) and the arrow keys move the active path.
//!
//! Not aligned: layers, the selection and the active path (no guides, no floating selection), the selected layers move together;
//! a plain arrow moves one *screen*
//! pixel when zoomed out (GIMP: always one image pixel, invisible on a large canvas); one undo step per key press and
//! release (GIMP also groups separate consecutive presses).

use gimp_engine::command::{LayerPatch, SelectionOp, SelectionShape};
use gimp_engine::{Command, DocId, LayerId, Point, Rect, Value};

use super::options::move_options;
use crate::tool::guides::SnapBox;
use super::transform_frame::{self as frame, Frame, Handles, Shared};
use crate::LayerRow;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Dir, Key, KeyEvent, Mods, Overlay, OverlayShape, OverlayStyle,
    PointerEvent, PointerPhase, Shortcut, Tool, ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const MOVE: &str = "gimp:move";

/// Shortcut from `gimpmovetool.c` ("M").
pub fn move_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(MOVE),
        label: "Move".into(),
        group: "Transform".into(),
        icon: "move".into(),
        shortcut: Some(Shortcut { key: Key::Char('m'), mods: Mods::default() }),
        options: move_options(),
        // With a selection the three transform tools share one pending frame, see `transform_frame.rs`.
        traits: ToolTraits { handoff_group: Some("transform"), ..Default::default() },
    }
}

/// A drag of the active path (Move: Path).
struct PathDrag {
    start: (f32, f32),
    strokes: Vec<gimp_engine::PathStroke>,
}

/// A drag of the selection's frame.
struct FrameDrag {
    start: (f32, f32),
    from: Frame,
}

/// A drag of the selection (Move: Selection).
struct SelDrag {
    start: (f32, f32),
    bounds: Rect,
    delta: (i32, i32),
}

struct Drag {
    doc: DocId,
    /// The layers that move and where they were.
    layers: Vec<(LayerId, Point)>,
    start: (f32, f32),
    delta: (i32, i32),
    /// The bounds of the layers that move, at the press (for snapping).
    bounds: Rect,
    /// A transaction is open (the pointer has moved at least a pixel).
    open: bool,
}

/// An arrow key is held: its transaction stays open until the release.
struct Nudge {
    layers: Vec<(LayerId, Point)>,
}

pub struct MoveTool {
    info: ToolInfo,
    drag: Option<Drag>,
    nudge: Option<Nudge>,
    /// Where the last drag or nudge put the layers, used while those commands are still queued (the environment is
    /// older).
    moved: Vec<(LayerId, Point)>,
    shared: Shared,
    frame_drag: Option<FrameDrag>,
    sel_drag: Option<SelDrag>,
    path_drag: Option<PathDrag>,
    /// An arrow key moves the selection: its transaction stays open until the release.
    sel_nudge: bool,
}

fn translate_selection(doc: DocId, dx: i32, dy: i32) -> Command {
    Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Translate { dx, dy } }
}

fn set_offset(doc: DocId, layer: LayerId, offset: Point) -> Action {
    Action::TxExecute(Command::SetLayer { doc, layer, patch: LayerPatch { offset: Some(offset), ..Default::default() } })
}

/// `gimp_constrain_line` with 45° steps: the movement projected on the nearest of the eight directions.
/// 指標是否在某段貝茲曲線 `reach` 之內(每段取 32 點)。
pub(super) fn path_near(strokes: &[gimp_engine::PathStroke], at: (f32, f32), reach: f32) -> bool {
    strokes.iter().any(|s| {
        let n = s.nodes.len();
        let segments = if s.closed { n } else { n.saturating_sub(1) };
        (0..segments).any(|i| {
            let (a, b) = (&s.nodes[i], &s.nodes[(i + 1) % n]);
            (0..=32).any(|k| {
                let t = k as f32 / 32.0;
                let u = 1.0 - t;
                let f = |p0: f32, p1: f32, p2: f32, p3: f32| u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3;
                let x = f(a.pos.0, a.handle_out.0, b.handle_in.0, b.pos.0);
                let y = f(a.pos.1, a.handle_out.1, b.handle_in.1, b.pos.1);
                (x - at.0).hypot(y - at.1) <= reach
            })
        })
    })
}

fn constrain_45(d: (f32, f32)) -> (f32, f32) {
    let step = std::f32::consts::FRAC_PI_4;
    let angle = (d.1.atan2(d.0) / step).round_ties_even() * step;
    let (sin, cos) = angle.sin_cos();
    let len = cos * d.0 + sin * d.1;
    (cos * len, sin * len)
}

impl MoveTool {
    pub fn new(shared: Shared) -> Self {
        Self { info: move_info(), drag: None, nudge: None, moved: Vec::new(), shared, frame_drag: None, sel_drag: None, path_drag: None, sel_nudge: false }
    }

    /// Move: Selection is chosen (the option, or Alt held, `gimp_move_tool_modifier_key`).
    fn selection_mode(env: &ToolEnv, alt: bool) -> bool {
        alt || matches!(env.options.get("move-type"), Some(Value::String(s)) if s == "selection")
    }

    /// The path's outline moved by `by`.
    fn path_overlay(strokes: &[gimp_engine::PathStroke], by: (f32, f32)) -> Overlay {
        let line = |s: &gimp_engine::PathStroke| {
            let points = s.flatten().into_iter().map(|p| (p.0 + by.0, p.1 + by.1)).collect();
            (OverlayStyle::Rubber, OverlayShape::Polyline { points, closed: s.closed })
        };
        Overlay { shapes: strokes.iter().map(line).collect() }
    }

    /// `gimp_move_tool` with move type Path: the active path follows the pointer (Ctrl: 45° steps) and moves once on release.
    fn path_pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let shift = |start: (f32, f32)| {
            let by = (e.pos.0 - start.0, e.pos.1 - start.1);
            let by = if e.mods.ctrl { constrain_45(by) } else { by };
            (by.0.round(), by.1.round())
        };
        match e.phase {
            PointerPhase::Down => {
                let reach = 5.0 * e.image_per_screen;
                // 指標下的可見路徑優先(`gimp_image_pick_path`),沒有才拖作用中的路徑。
                let under = env.paths.iter().find(|p| p.visible && path_near(&p.strokes, e.pos, reach));
                let Some(path) = under.or(env.path) else {
                    return ToolOutput::action(Action::Message("There is no path to move.".into()));
                };
                let pick = (env.path.map(|p| p.id) != Some(path.id)).then(|| Action::Execute(Command::SetActivePath { doc: env.doc, path: Some(path.id) }));
                self.path_drag = Some(PathDrag { start: e.pos, strokes: path.strokes.clone() });
                ToolOutput { actions: pick.into_iter().collect(), ..Default::default() }
            }
            PointerPhase::Move => match &self.path_drag {
                Some(d) => ToolOutput { overlay: Some(Self::path_overlay(&d.strokes, shift(d.start))), ..Default::default() },
                None => ToolOutput::none(),
            },
            PointerPhase::Up => {
                let Some(d) = self.path_drag.take() else { return ToolOutput::none() };
                let (dx, dy) = shift(d.start);
                let actions = if (dx, dy) == (0.0, 0.0) {
                    vec![]
                } else {
                    vec![Action::Execute(Command::TransformPath { doc: env.doc, matrix: gimp_engine::projective([1.0, 0.0, 0.0, 1.0, dx, dy]) })]
                };
                ToolOutput { actions, overlay: Some(Overlay::empty()), ..Default::default() }
            }
            PointerPhase::Cancel => {
                self.path_drag = None;
                ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() }
            }
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    fn sel_overlay(by: (i32, i32)) -> Overlay {
        Overlay::single(OverlayStyle::Rubber, OverlayShape::ShiftSelection { by: (by.0 as f32, by.1 as f32) })
    }

    fn sel_pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => {
                let Some(bounds) = env.selection_bounds else {
                    return ToolOutput::action(Action::Message("There is no selection to move.".into()));
                };
                self.sel_drag = Some(SelDrag { start: e.pos, bounds, delta: (0, 0) });
                ToolOutput::none()
            }
            PointerPhase::Move | PointerPhase::Up => {
                let Some(d) = &mut self.sel_drag else { return ToolOutput::none() };
                let mut by = (e.pos.0 - d.start.0, e.pos.1 - d.start.1);
                if e.mods.ctrl {
                    by = constrain_45(by);
                }
                d.delta = (by.0.round() as i32, by.1.round() as i32);
                if e.phase == PointerPhase::Up {
                    let d = self.sel_drag.take().expect("checked");
                    // GIMP moves whether or not there was movement; a zero step leaves no history here.
                    return ToolOutput {
                        actions: vec![Action::Execute(translate_selection(env.doc, d.delta.0, d.delta.1))],
                        overlay: Some(Overlay::empty()),
                        ..Default::default()
                    };
                }
                ToolOutput { overlay: Some(Self::sel_overlay(d.delta)), ..Default::default() }
            }
            PointerPhase::Cancel => {
                self.sel_drag = None;
                ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() }
            }
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    fn sel_arrow(&mut self, dir: Dir, shift: bool, env: &ToolEnv) -> ToolOutput {
        if env.selection_bounds.is_none() {
            return ToolOutput::action(Action::Message("There is no selection to move.".into()));
        }
        let mut actions = Vec::new();
        if !self.sel_nudge {
            self.sel_nudge = true;
            actions.push(Action::BeginTransaction { label: "Move Selection".into() });
        }
        let step = ((if shift { 25.0 } else { 1.0 }) * env.image_per_screen).max(1.0).round() as i32;
        let (dx, dy) = match dir {
            Dir::Left => (-step, 0),
            Dir::Right => (step, 0),
            Dir::Up => (0, -step),
            Dir::Down => (0, step),
        };
        actions.push(Action::TxExecute(translate_selection(env.doc, dx, dy)));
        ToolOutput { actions, consumed: true, ..Default::default() }
    }

    fn current(&self) -> Option<Frame> {
        self.shared.lock().unwrap().clone()
    }

    fn store(&self, f: Frame) {
        *self.shared.lock().unwrap() = Some(f);
    }

    fn changed(&self) -> bool {
        self.current().is_some_and(|f| f.changed())
    }

    /// With a selection the tool edits the shared frame instead of moving the layer.
    fn framed(&self, env: &ToolEnv) -> bool {
        env.selection_bounds.is_some() && !Self::selection_mode(env, false)
    }

    fn frame_pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => {
                if let Err(message) = frame::ensure(&self.shared, env) {
                    return ToolOutput::action(Action::Message(message.into()));
                }
                let from = self.current().expect("just ensured");
                self.frame_drag = Some(FrameDrag { start: e.pos, from });
                ToolOutput { cursor: Some(CursorHint::Crosshair), ..Default::default() }
            }
            PointerPhase::Move | PointerPhase::Up => {
                let Some(d) = &self.frame_drag else { return ToolOutput::none() };
                let mut by = (e.pos.0 - d.start.0, e.pos.1 - d.start.1);
                if e.mods.ctrl {
                    by = constrain_45(by);
                }
                let next = d.from.translated(by);
                let out = next.shown(Handles::None);
                self.store(next);
                if e.phase == PointerPhase::Up {
                    self.frame_drag = None;
                }
                out
            }
            PointerPhase::Cancel => {
                let Some(d) = self.frame_drag.take() else { return ToolOutput::none() };
                let out = ToolOutput {
                    actions: vec![d.from.preview()],
                    overlay: Some(d.from.overlay(Handles::None)),
                    ..Default::default()
                };
                self.store(d.from);
                out
            }
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    /// An arrow key moves the frame by a screen pixel (25 with Shift), as it moves a layer.
    fn frame_arrow(&mut self, dir: Dir, shift: bool, env: &ToolEnv) -> ToolOutput {
        if let Err(message) = frame::ensure(&self.shared, env) {
            return ToolOutput::action(Action::Message(message.into()));
        }
        let step = ((if shift { 25.0 } else { 1.0 }) * env.image_per_screen).max(1.0).round();
        let by = match dir {
            Dir::Left => (-step, 0.0),
            Dir::Right => (step, 0.0),
            Dir::Up => (0.0, -step),
            Dir::Down => (0.0, step),
        };
        let next = self.current().expect("just ensured").translated(by);
        let out = next.shown(Handles::None);
        self.store(next);
        ToolOutput { consumed: true, ..out }
    }

    fn finish(&mut self) -> Vec<Action> {
        match self.drag.take() {
            Some(d) if d.open && d.delta == (0, 0) => vec![Action::AbortTransaction],
            Some(d) if d.open => {
                self.moved = d.layers.iter().map(|&(id, at)| (id, Point { x: at.x + d.delta.0, y: at.y + d.delta.1 })).collect();
                vec![Action::CommitTransaction]
            }
            _ => vec![],
        }
    }

    fn finish_nudge(&mut self) -> Vec<Action> {
        if std::mem::take(&mut self.sel_nudge) {
            return vec![Action::CommitTransaction];
        }
        let Some(n) = self.nudge.take() else { return vec![] };
        self.moved = n.layers;
        vec![Action::CommitTransaction]
    }

    fn abort(&mut self) -> Vec<Action> {
        self.sel_drag = None;
        self.path_drag = None;
        if std::mem::take(&mut self.sel_nudge) {
            return vec![Action::AbortTransaction];
        }
        if self.nudge.take().is_some() {
            return vec![Action::AbortTransaction];
        }
        match self.drag.take() {
            Some(d) if d.open => vec![Action::AbortTransaction],
            _ => vec![],
        }
    }

    /// The layer's position, counting commands that have not finished yet.
    fn offset_of(&self, row: &LayerRow, env: &ToolEnv) -> Point {
        match self.moved.iter().find(|&&(layer, _)| layer == row.id) {
            Some(&(_, at)) if env.in_flight > 0 => at,
            _ => row.offset,
        }
    }

    /// What moving `row` moves: all selected layers when it is one of them, else just it. `None` = one is locked.
    fn movers(&self, row: &LayerRow, env: &ToolEnv) -> Option<Vec<(LayerId, Point)>> {
        let rows = if row.selected { crate::selected_roots(env.layers) } else { vec![row] };
        rows.iter().all(|l| !l.locked).then(|| rows.iter().map(|l| (l.id, self.offset_of(l, env))).collect())
    }

    fn press(&mut self, e: &PointerEvent, env: &ToolEnv) -> Vec<Action> {
        if self.drag.is_some() {
            return vec![];
        }
        let move_active = matches!(env.options.get("move-current"), Some(Value::Bool(true)));
        let layer = if move_active {
            env.active_layer
        } else {
            env.query.pick_layer((e.pos.0.floor() as i32, e.pos.1.floor() as i32))
        };
        // Nothing under the pointer: GIMP does nothing.
        let Some(row) = layer.and_then(|id| env.layers.iter().find(|l| l.id == id)) else { return vec![] };
        let mut out = Vec::new();
        // A selected layer keeps the selection; picking another one selects it alone.
        if env.active_layer != Some(row.id) && !row.selected {
            out.push(Action::Execute(Command::SetActiveLayer { doc: env.doc, layer: row.id }));
        }
        let Some(layers) = self.movers(row, env) else {
            out.push(Action::Message("The layer's position is locked".into()));
            return out;
        };
        let rects = layers.iter().filter_map(|&(id, at)| {
            let size = env.layers.iter().find(|l| l.id == id)?.size;
            Some((at.x, at.y, at.x + size.w as i32, at.y + size.h as i32))
        });
        let (x0, y0, x1, y1) = rects.reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))).unwrap_or_default();
        let bounds = Rect { x: x0, y: y0, w: (x1 - x0) as u32, h: (y1 - y0) as u32 };
        self.drag = Some(Drag { doc: env.doc, layers, start: e.pos, delta: (0, 0), bounds, open: false });
        out
    }

    fn drag_to(&mut self, e: &PointerEvent) -> Vec<Action> {
        let Some(d) = &mut self.drag else { return vec![] };
        let mut by = (e.pos.0 - d.start.0, e.pos.1 - d.start.1);
        if e.mods.ctrl {
            by = constrain_45(by);
        }
        let delta = (by.0.round() as i32, by.1.round() as i32);
        if delta == d.delta {
            return vec![];
        }
        d.delta = delta;
        let mut out = Vec::new();
        if !d.open {
            d.open = true;
            out.push(Action::BeginTransaction { label: "Move Layer".into() });
        }
        out.extend(d.layers.iter().map(|&(id, at)| set_offset(d.doc, id, Point { x: at.x + delta.0, y: at.y + delta.1 })));
        out
    }

    fn arrow(&mut self, dir: Dir, shift: bool, env: &ToolEnv) -> ToolOutput {
        let mut actions = Vec::new();
        let from = match &self.nudge {
            Some(n) => n.layers.clone(),
            None => {
                // While the last move is still queued the environment may not show its layer as the active one yet.
                let target = match self.moved.first() {
                    Some(&(layer, _)) if env.in_flight > 0 => Some(layer),
                    _ => env.active_layer,
                };
                let Some(row) = target.and_then(|id| env.layers.iter().find(|l| l.id == id)) else {
                    return ToolOutput::none();
                };
                let Some(layers) = self.movers(row, env) else {
                    return ToolOutput::action(Action::Message("The layer's position is locked".into()));
                };
                actions.push(Action::BeginTransaction { label: "Move Layer".into() });
                layers
            }
        };
        let screen = if shift { 25.0 } else { 1.0 };
        let step = (screen * env.image_per_screen).max(1.0).round() as i32;
        let (dx, dy) = match dir {
            Dir::Left => (-step, 0),
            Dir::Right => (step, 0),
            Dir::Up => (0, -step),
            Dir::Down => (0, step),
        };
        let layers: Vec<(LayerId, Point)> = from.iter().map(|&(id, at)| (id, Point { x: at.x + dx, y: at.y + dy })).collect();
        actions.extend(layers.iter().map(|&(id, at)| set_offset(env.doc, id, at)));
        self.nudge = Some(Nudge { layers });
        ToolOutput { actions, consumed: true, ..Default::default() }
    }
}

impl Tool for MoveTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn snap_box(&self) -> Option<SnapBox> {
        let (bounds, start) = self.drag.as_ref().map(|d| (d.bounds, d.start)).or_else(|| self.sel_drag.as_ref().map(|d| (d.bounds, d.start)))?;
        Some(SnapBox { dx: bounds.x as f64 - start.0 as f64, dy: bounds.y as f64 - start.1 as f64, w: bounds.w as f64, h: bounds.h as f64 })
    }

    fn busy(&self) -> bool {
        self.drag.is_some() || self.nudge.is_some() || self.frame_drag.is_some() || self.sel_drag.is_some() || self.path_drag.is_some() || self.sel_nudge
    }

    /// A frame handed over from Rotate or Scale is shown again (the host cleared the overlay with the old tool).
    fn activate(&mut self, env: &ToolEnv) -> ToolOutput {
        match self.current() {
            Some(f) if f.selection && frame::valid(&f, env) => f.shown(Handles::None),
            _ => ToolOutput::none(),
        }
    }

    fn refresh(&mut self, env: &ToolEnv) -> ToolOutput {
        // 選取消失後(Select > None 等)舊的框不能留在畫面上;已拖動未套用的預覽一併丟棄。
        if env.selection_bounds.is_none() && self.frame_drag.is_none() && self.current().is_some_and(|f| f.selection) {
            if self.changed() {
                return frame::discard(&self.shared);
            }
            *self.shared.lock().unwrap() = None;
            return ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() };
        }
        if !self.framed(env) {
            return ToolOutput::none();
        }
        let valid = self.current().is_some_and(|f| frame::valid(&f, env));
        if self.frame_drag.is_some() || valid {
            return ToolOutput::none();
        }
        let fresh = Frame::begin(env).ok();
        let overlay = Some(fresh.as_ref().map_or_else(Overlay::empty, |f| f.overlay(Handles::None)));
        *self.shared.lock().unwrap() = fresh;
        ToolOutput { overlay, ..Default::default() }
    }

    fn control(&mut self, action: ControlAction, reason: ControlReason, env: &ToolEnv) -> ToolOutput {
        let frame_pending = self.current().is_some_and(|f| f.selection);
        if frame_pending {
            self.frame_drag = None;
            if reason == ControlReason::ToolHandoff {
                return ToolOutput::none(); // the next of move, rotate and scale carries on
            }
            return match action {
                ControlAction::Commit => frame::apply(&self.shared, env, "Move"),
                ControlAction::Halt if self.changed() => frame::discard(&self.shared),
                ControlAction::Halt => {
                    *self.shared.lock().unwrap() = None;
                    ToolOutput::none()
                }
            };
        }
        let actions = match action {
            ControlAction::Commit => {
                let mut a = self.finish_nudge();
                a.extend(self.finish());
                a
            }
            ControlAction::Halt => self.abort(),
        };
        ToolOutput { actions, ..Default::default() }
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let path_mode = matches!(env.options.get("move-type"), Some(Value::String(s)) if s == "path") && !e.mods.alt;
        if self.path_drag.is_some() || (e.phase == PointerPhase::Down && self.drag.is_none() && self.frame_drag.is_none() && path_mode) {
            return self.path_pointer(e, env);
        }
        if self.sel_drag.is_some() || (e.phase == PointerPhase::Down && self.frame_drag.is_none() && Self::selection_mode(env, e.mods.alt)) {
            return self.sel_pointer(e, env);
        }
        if self.frame_drag.is_some() || (e.phase == PointerPhase::Down && self.framed(env)) {
            return self.frame_pointer(e, env);
        }
        let actions = match e.phase {
            // A lost key release must not leave the arrow's transaction open.
            PointerPhase::Down => {
                let mut a = self.finish_nudge();
                a.extend(self.press(e, env));
                a
            }
            PointerPhase::Move => self.drag_to(e),
            PointerPhase::Up => self.finish(),
            PointerPhase::Cancel => self.abort(),
            PointerPhase::Hover => vec![],
        };
        ToolOutput { actions, ..Default::default() }
    }

    /// Undo while a frame is pending only drops it.
    fn undo(&mut self, env: &ToolEnv) -> Option<ToolOutput> {
        self.changed().then(|| {
            self.frame_drag = None;
            frame::reset(&self.shared, env, Handles::None)
        })
    }

    fn pending(&self, env: &ToolEnv) -> bool {
        self.framed(env) && self.changed()
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        // Move: Path 的方向鍵移動作用中路徑(`gimp_edit_selection_tool_key_press`)。
        let path_mode = matches!(env.options.get("move-type"), Some(Value::String(s)) if s == "path") && !e.mods.alt;
        if e.pressed && path_mode && self.path_drag.is_none() && env.path.is_some() {
            if let Key::Arrow(dir) = e.key {
                let step = ((if e.mods.shift { 25.0 } else { 1.0 }) * env.image_per_screen).max(1.0).round();
                let (dx, dy) = match dir {
                    Dir::Left => (-step, 0.0),
                    Dir::Right => (step, 0.0),
                    Dir::Up => (0.0, -step),
                    Dir::Down => (0.0, step),
                };
                let matrix = gimp_engine::projective([1.0, 0.0, 0.0, 1.0, dx, dy]);
                return ToolOutput { actions: vec![Action::Execute(Command::TransformPath { doc: env.doc, matrix })], consumed: true, ..Default::default() };
            }
        }
        if e.pressed && self.drag.is_none() && self.nudge.is_none() && self.sel_drag.is_none() && Self::selection_mode(env, e.mods.alt) {
            if let Key::Arrow(dir) = e.key {
                return self.sel_arrow(dir, e.mods.shift, env);
            }
        }
        if e.pressed && self.framed(env) {
            match e.key {
                Key::Arrow(dir) if self.frame_drag.is_none() => return self.frame_arrow(dir, e.mods.shift, env),
                Key::Enter if self.changed() => {
                    self.frame_drag = None;
                    return ToolOutput { consumed: true, ..frame::apply(&self.shared, env, "Move") };
                }
                Key::Escape if self.changed() => {
                    self.frame_drag = None;
                    return ToolOutput { consumed: true, ..frame::reset(&self.shared, env, Handles::None) };
                }
                _ => {}
            }
        }
        match e.key {
            Key::Escape if e.pressed && (self.drag.is_some() || self.nudge.is_some() || self.sel_drag.is_some() || self.sel_nudge) => {
                let overlay = self.sel_drag.is_some().then(Overlay::empty);
                ToolOutput { actions: self.abort(), consumed: true, overlay, ..Default::default() }
            }
            Key::Arrow(dir) if e.pressed && self.drag.is_none() => self.arrow(dir, e.mods.shift, env),
            // Only a release that ends an arrow nudge is ours; any other release goes on to the other handlers.
            Key::Arrow(_) if !e.pressed => {
                let actions = self.finish_nudge();
                ToolOutput { consumed: !actions.is_empty(), actions, ..Default::default() }
            }
            _ => ToolOutput::none(),
        }
    }
}
