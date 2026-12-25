//! Flip: click the canvas (or press an arrow key) to mirror the active layer, the selection or the active path
//! (*Transform:*). A selection or a path flips about the middle of the frame, see `transform_frame.rs`.
//!
//! Ported behaviour (GPL-3.0-or-later): `app/tools/gimpfliptool.c` `gimp_flip_tool_button_press` (a click anywhere
//! flips), `gimp_flip_tool_key_press` (Left/Right flip horizontally, Up/Down vertically, without changing the option),
//! `gimp_flip_tool_modifier_key` (Ctrl swaps the direction) and `gimpflipoptions.c` (default: horizontal).
//!
//! Several selected layers flip together.
//!
//! Not aligned: (no "image" flip type, no flipping at a guide, no clipping
//! option: the layer keeps its bounds anyway because the axis is its centre). A selection floats first, as in GIMP.

use gimp_engine::command::LayerPatch;
use gimp_engine::{projective, Command, Interpolation, Point, Value};

use super::options::flip_options;
use super::transform_frame::{self as frame, bounds, targets, Frame, Target};
use crate::LayerRow;
use crate::tool::{
    Action, ControlAction, ControlReason, Dir, Key, KeyEvent, PointerEvent, PointerPhase, Shortcut, Tool, ToolEnv,
    ToolId, ToolInfo, ToolOutput, ToolTraits, Mods,
};

pub const FLIP: &str = "gimp:flip";

/// Shortcut from `gimpfliptool.c` (Shift+F).
pub fn flip_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(FLIP),
        label: "Flip".into(),
        group: "Transform".into(),
        icon: "flip".into(),
        shortcut: Some(Shortcut { key: Key::Char('f'), mods: Mods { shift: true, ..Default::default() } }),
        options: flip_options(),
        traits: ToolTraits::default(),
    }
}

pub struct FlipTool {
    info: ToolInfo,
}

impl FlipTool {
    pub fn new() -> Self {
        Self { info: flip_info() }
    }
}

impl Default for FlipTool {
    fn default() -> Self {
        Self::new()
    }
}

/// Several layers flip about the middle of the box around them (`gimp_flip_tool_transform`): each one about its own
/// middle, then moved to the mirrored place.
fn flip_all(rows: &[&LayerRow], horizontal: bool, env: &ToolEnv) -> Vec<Action> {
    if env.selection_bounds.is_some() {
        return vec![Action::Message("Select only one layer".into())];
    }
    let all = bounds(rows);
    let mut actions = vec![Action::BeginTransaction { label: "Flip".into() }];
    for l in rows {
        let offset = if horizontal {
            Point { x: 2 * all.x + all.w as i32 - l.offset.x - l.size.w as i32, y: l.offset.y }
        } else {
            Point { x: l.offset.x, y: 2 * all.y + all.h as i32 - l.offset.y - l.size.h as i32 }
        };
        actions.push(Action::TxExecute(Command::FlipLayer { doc: env.doc, layer: l.id, horizontal }));
        actions.push(Action::TxExecute(Command::SetLayer { doc: env.doc, layer: l.id, patch: LayerPatch { offset: Some(offset), ..Default::default() } }));
    }
    actions.push(Action::CommitTransaction);
    actions
}

/// The selection or the path mirrored about the middle of its frame.
fn flip_outline(horizontal: bool, env: &ToolEnv) -> Vec<Action> {
    let mut outline = match Frame::begin(env) {
        Ok(f) => f,
        Err(message) => return vec![Action::Message(message.into())],
    };
    // A mirror moves whole pixels.
    outline.interpolation = Interpolation::None;
    let a = outline.area;
    let matrix = if horizontal {
        [-1.0, 0.0, 0.0, 1.0, (2 * a.x + a.w as i32) as f32, 0.0]
    } else {
        [1.0, 0.0, 0.0, -1.0, 0.0, (2 * a.y + a.h as i32) as f32]
    };
    frame::commit(&outline, projective(matrix), env, "Flip").actions
}

fn flip(horizontal: bool, env: &ToolEnv) -> Vec<Action> {
    if Target::of(env) != Target::Layer {
        return flip_outline(horizontal, env);
    }
    let rows = targets(env);
    if rows.len() > 1 {
        return flip_all(&rows, horizontal, env);
    }
    match env.active_layer {
        Some(layer) => vec![Action::Execute(Command::Flip { doc: env.doc, layer, horizontal })],
        None => vec![],
    }
}

impl Tool for FlipTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn busy(&self) -> bool {
        false
    }

    fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        ToolOutput::none()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        if e.phase != PointerPhase::Down {
            return ToolOutput::none();
        }
        let vertical = matches!(env.options.get("flip-type"), Some(Value::String(s)) if s == "vertical");
        ToolOutput { actions: flip(vertical == e.mods.ctrl, env), ..Default::default() }
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        match e.key {
            Key::Arrow(dir) if e.pressed => {
                let horizontal = matches!(dir, Dir::Left | Dir::Right);
                ToolOutput { actions: flip(horizontal, env), consumed: true, ..Default::default() }
            }
            _ => ToolOutput::none(),
        }
    }
}
