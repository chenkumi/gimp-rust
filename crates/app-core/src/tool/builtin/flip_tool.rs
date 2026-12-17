//! Flip: click the canvas (or press an arrow key) to mirror the active layer.
//!
//! Ported behaviour (GPL-3.0-or-later): `app/tools/gimpfliptool.c` `gimp_flip_tool_button_press` (a click anywhere
//! flips), `gimp_flip_tool_key_press` (Left/Right flip horizontally, Up/Down vertically, without changing the option),
//! `gimp_flip_tool_modifier_key` (Ctrl swaps the direction) and `gimpflipoptions.c` (default: horizontal).
//!
//! Not aligned: only the active layer (no "selection" / "path" / "image" flip type, no flipping at a guide, no clipping
//! option: the layer keeps its bounds anyway because the axis is its centre). A selection floats first, as in GIMP.

use gimp_engine::{Command, Value};

use super::options::flip_options;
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

fn flip(horizontal: bool, env: &ToolEnv) -> Vec<Action> {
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
