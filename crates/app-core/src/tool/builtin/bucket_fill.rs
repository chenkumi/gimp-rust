//! Bucket fill: click to fill the area of similar colour (or the whole selection).
//!
//! Ported behaviour (GPL-3.0-or-later): `app/tools/gimpbucketfilltool.c` `gimp_bucket_fill_tool_button_press` /
//! `_release` (a cancelled button fills nothing) and `gimp_bucket_fill_tool_modifier_key` (Alt swaps FG / BG, Shift
//! swaps "similar colors" / "selection"); defaults from `gimpbucketfilloptions.c`.
//!
//! Not aligned: the fill happens on release, without the live preview, and dragging does not add further areas; no
//! Ctrl colour picking, line art, fill criterion (composite only) or paint modes. GIMP offers feathering only for line art fill; here it is also
//! available for similar colours, as in the selection tools.

use gimp_engine::{Command, Point, Value};

use super::options::{bucket_fill_options, wand_options};
use crate::tool::{
    Action, ControlAction, ControlReason, Key, KeyEvent, Mods, PointerEvent, PointerPhase, ReleaseKind, Shortcut, Tool,
    ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const BUCKET_FILL: &str = "gimp:bucket-fill";

/// Shortcut from `gimpbucketfilltool.c` (Shift+B).
pub fn bucket_fill_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(BUCKET_FILL),
        label: "Bucket Fill".into(),
        group: "Paint".into(),
        icon: "bucket-fill".into(),
        shortcut: Some(Shortcut { key: Key::Char('b'), mods: Mods { shift: true, ..Default::default() } }),
        options: bucket_fill_options(),
        traits: ToolTraits::default(),
    }
}

pub struct BucketFillTool {
    info: ToolInfo,
    /// Where the button went down.
    pressed: Option<(f32, f32)>,
}

impl BucketFillTool {
    pub fn new() -> Self {
        Self { info: bucket_fill_info(), pressed: None }
    }

    fn fill(&self, at: (f32, f32), mods: Mods, env: &ToolEnv) -> ToolOutput {
        let Some(layer) = env.active_layer else {
            return ToolOutput::action(Action::Message("No active layer".into()));
        };
        let is = |name: &str, value: &str| matches!(env.options.get(name), Some(Value::String(s)) if s == value);
        let color = if is("fill-mode", "bg") != mods.alt { env.bg } else { env.fg };
        let pattern = if is("fill-mode", "pattern") { env.pattern.cloned() } else { None };
        let at = (is("fill-area", "selection") == mods.shift)
            .then(|| Point { x: at.0.floor() as i32, y: at.1.floor() as i32 });
        let opacity = (env.options.float("opacity").unwrap_or(100.0) / 100.0) as f32;
        let options = wand_options(env.options, true);
        let mode = super::options::paint_mode(env.options);
        let command = match pattern {
            Some(pattern) => Command::PatternFill { doc: env.doc, layer, at, pattern, opacity, options, mode },
            None => Command::BucketFill { doc: env.doc, layer, at, color, opacity, options, mode },
        };
        ToolOutput::action(Action::Task { label: "Bucket Fill".into(), command })
    }
}

impl Default for BucketFillTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for BucketFillTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        self.pressed = None;
        ToolOutput::none()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => self.pressed = Some(e.pos),
            PointerPhase::Up => {
                if let Some(at) = self.pressed.take()
                    && e.release != Some(ReleaseKind::Cancel)
                {
                    return self.fill(at, e.mods, env);
                }
            }
            PointerPhase::Cancel => self.pressed = None,
            PointerPhase::Move | PointerPhase::Hover => {}
        }
        ToolOutput::none()
    }

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && self.pressed.take().is_some() {
            return ToolOutput { consumed: true, ..Default::default() };
        }
        ToolOutput::none()
    }
}
