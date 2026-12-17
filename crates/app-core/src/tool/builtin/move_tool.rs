//! Move: drag a layer (or nudge it with the arrow keys).
//!
//! Ported behaviour (GPL-3.0-or-later): `app/tools/gimpmovetool.c` `gimp_move_tool_button_press` (pick the layer under
//! the pointer unless "move the active layer" is on), `app/core/gimpimage-pick-item.c` `gimp_image_pick_layer`,
//! `app/tools/gimpeditselectiontool.c` (Ctrl constrains to 45°, Shift + arrows move `25 / zoom` px, a held key is one
//! move) and `app/core/gimp-utils.c` `gimp_constrain_line`.
//!
//! Not aligned: only layers (no "selection" / "path" move type, no guides, no floating selection), one layer at a time;
//! "move the active layer" is on by default (GIMP picks the layer under the pointer); a plain arrow moves one *screen*
//! pixel when zoomed out (GIMP: always one image pixel, invisible on a large canvas); one undo step per key press and
//! release (GIMP also groups separate consecutive presses).

use gimp_engine::command::LayerPatch;
use gimp_engine::{Command, DocId, LayerId, Point, Value};

use super::options::move_options;
use crate::LayerRow;
use crate::tool::{
    Action, ControlAction, ControlReason, Dir, Key, KeyEvent, Mods, PointerEvent, PointerPhase, Shortcut, Tool, ToolEnv,
    ToolId, ToolInfo, ToolOutput, ToolTraits,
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
        traits: ToolTraits::default(),
    }
}

struct Drag {
    doc: DocId,
    layer: LayerId,
    start: (f32, f32),
    origin: Point,
    delta: (i32, i32),
    /// A transaction is open (the pointer has moved at least a pixel).
    open: bool,
}

/// An arrow key is held: its transaction stays open until the release.
struct Nudge {
    layer: LayerId,
    at: Point,
}

pub struct MoveTool {
    info: ToolInfo,
    drag: Option<Drag>,
    nudge: Option<Nudge>,
    /// Where the last drag or nudge put a layer, used while those commands are still queued (the environment is older).
    moved: Option<(LayerId, Point)>,
}

fn set_offset(doc: DocId, layer: LayerId, offset: Point) -> Action {
    Action::TxExecute(Command::SetLayer { doc, layer, patch: LayerPatch { offset: Some(offset), ..Default::default() } })
}

/// `gimp_constrain_line` with 45° steps: the movement projected on the nearest of the eight directions.
fn constrain_45(d: (f32, f32)) -> (f32, f32) {
    let step = std::f32::consts::FRAC_PI_4;
    let angle = (d.1.atan2(d.0) / step).round_ties_even() * step;
    let (sin, cos) = angle.sin_cos();
    let len = cos * d.0 + sin * d.1;
    (cos * len, sin * len)
}

impl MoveTool {
    pub fn new() -> Self {
        Self { info: move_info(), drag: None, nudge: None, moved: None }
    }

    fn finish(&mut self) -> Vec<Action> {
        match self.drag.take() {
            Some(d) if d.open && d.delta == (0, 0) => vec![Action::AbortTransaction],
            Some(d) if d.open => {
                self.moved = Some((d.layer, Point { x: d.origin.x + d.delta.0, y: d.origin.y + d.delta.1 }));
                vec![Action::CommitTransaction]
            }
            _ => vec![],
        }
    }

    fn finish_nudge(&mut self) -> Vec<Action> {
        let Some(n) = self.nudge.take() else { return vec![] };
        self.moved = Some((n.layer, n.at));
        vec![Action::CommitTransaction]
    }

    fn abort(&mut self) -> Vec<Action> {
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
        match self.moved {
            Some((layer, at)) if layer == row.id && env.in_flight > 0 => at,
            _ => row.offset,
        }
    }

    fn press(&mut self, e: &PointerEvent, env: &ToolEnv) -> Vec<Action> {
        if self.drag.is_some() {
            return vec![];
        }
        let move_active = !matches!(env.options.get("move-current"), Some(Value::Bool(false)));
        let layer = if move_active {
            env.active_layer
        } else {
            env.query.pick_layer((e.pos.0.floor() as i32, e.pos.1.floor() as i32))
        };
        // Nothing under the pointer: GIMP does nothing.
        let Some(row) = layer.and_then(|id| env.layers.iter().find(|l| l.id == id)) else { return vec![] };
        let mut out = Vec::new();
        if env.active_layer != Some(row.id) {
            out.push(Action::Execute(Command::SetActiveLayer { doc: env.doc, layer: row.id }));
        }
        if row.locked {
            out.push(Action::Message("The layer's position is locked".into()));
            return out;
        }
        self.drag = Some(Drag { doc: env.doc, layer: row.id, start: e.pos, origin: self.offset_of(row, env), delta: (0, 0), open: false });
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
        out.push(set_offset(d.doc, d.layer, Point { x: d.origin.x + delta.0, y: d.origin.y + delta.1 }));
        out
    }

    fn arrow(&mut self, dir: Dir, shift: bool, env: &ToolEnv) -> ToolOutput {
        let mut actions = Vec::new();
        let (layer, from) = match &self.nudge {
            Some(n) => (n.layer, n.at),
            None => {
                // While the last move is still queued the environment may not show its layer as the active one yet.
                let target = match self.moved {
                    Some((layer, _)) if env.in_flight > 0 => Some(layer),
                    _ => env.active_layer,
                };
                let Some(row) = target.and_then(|id| env.layers.iter().find(|l| l.id == id)) else {
                    return ToolOutput::none();
                };
                if row.locked {
                    return ToolOutput::action(Action::Message("The layer's position is locked".into()));
                }
                actions.push(Action::BeginTransaction { label: "Move Layer".into() });
                (row.id, self.offset_of(row, env))
            }
        };
        let screen = if shift { 25.0 } else { 1.0 };
        let step = (screen * env.image_per_screen).max(1.0).round() as i32;
        let at = match dir {
            Dir::Left => Point { x: from.x - step, y: from.y },
            Dir::Right => Point { x: from.x + step, y: from.y },
            Dir::Up => Point { x: from.x, y: from.y - step },
            Dir::Down => Point { x: from.x, y: from.y + step },
        };
        self.nudge = Some(Nudge { layer, at });
        actions.push(set_offset(env.doc, layer, at));
        ToolOutput { actions, consumed: true, ..Default::default() }
    }
}

impl Default for MoveTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for MoveTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn busy(&self) -> bool {
        self.drag.is_some() || self.nudge.is_some()
    }

    fn control(&mut self, action: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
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

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        match e.key {
            Key::Escape if e.pressed && (self.drag.is_some() || self.nudge.is_some()) => {
                ToolOutput { actions: self.abort(), consumed: true, ..Default::default() }
            }
            Key::Arrow(dir) if e.pressed && self.drag.is_none() => self.arrow(dir, e.mods.shift, env),
            Key::Arrow(_) if !e.pressed => {
                ToolOutput { actions: self.finish_nudge(), consumed: true, ..Default::default() }
            }
            _ => ToolOutput::none(),
        }
    }
}
