//! Text: click on the canvas to put a text layer there; its content is edited in the tool's panel.
//!
//! Ported behaviour (GPL-3.0-or-later): `app/tools/gimptexttool.c` (a click outside the active text layer starts a new
//! text at that point; a click on the active text layer keeps editing it) and the defaults of `gimptext.c` / `gimptextoptions.c`
//! (size 24 px, antialias on, left justified, no extra spacing). The colour is the foreground colour.
//!
//! A click on another text layer picks it (`gimp_image_pick_text_layer`); changing the foreground colour while a text layer
//! is active recolours it.
//!
//! Not aligned: no on-canvas editor with a selection, markup and style box; the text is typed on the canvas (keys go to the
//! active text layer, see `Session::text_key`) or in the tool panel; a click starts a layer with the text "Text"; picking
//! a layer does not load its font and size into the tool options; no box mode, indentation, hinting, outline or text
//! along a path.

use gimp_engine::{Command, Point, Rgba, TextJustify, TextParams, Value};

use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Key, KeyEvent, Mods, PointerEvent, PointerPhase, ReleaseKind, Shortcut,
    Tool, ToolEnv, ToolId, ToolInfo, ToolOptions, ToolOutput, ToolTraits,
};

use super::options::text_options;

pub const TEXT: &str = "gimp:text";

/// Shortcut from `gimptexttool.c` (T).
pub fn text_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(TEXT),
        label: "Text".into(),
        group: "Text".into(),
        icon: "text".into(),
        shortcut: Some(Shortcut { key: Key::Char('t'), mods: Mods::default() }),
        options: text_options(),
        traits: ToolTraits::default(),
    }
}

/// The text parameters the tool options describe, for `text` in `font` with `color`.
pub fn params_from(options: &ToolOptions, text: String, font: &str, color: Rgba) -> TextParams {
    let justify = match options.get("justify") {
        Some(Value::String(s)) if s == "right" => TextJustify::Right,
        Some(Value::String(s)) if s == "center" => TextJustify::Center,
        _ => TextJustify::Left,
    };
    TextParams {
        text,
        font: font.to_owned(),
        size: options.float("font-size").unwrap_or(24.0) as f32,
        color,
        antialias: options.bool("antialias").unwrap_or(true),
        justify,
        line_spacing: options.float("line-spacing").unwrap_or(0.0) as f32,
        letter_spacing: options.float("letter-spacing").unwrap_or(0.0) as f32,
        ..Default::default()
    }
}

pub struct TextTool {
    info: ToolInfo,
    pressed: Option<(f32, f32)>,
}

impl TextTool {
    pub fn new() -> Self {
        Self { info: text_info(), pressed: None }
    }
}

impl Default for TextTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for TextTool {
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
                let Some(at) = self.pressed.take() else { return ToolOutput::none() };
                if e.release == Some(ReleaseKind::Cancel) {
                    return ToolOutput::none();
                }
                let at = Point { x: at.0.floor() as i32, y: at.1.floor() as i32 };
                // A click on the active text layer keeps editing it.
                let inside = env.layers.iter().any(|l| {
                    l.active && l.text.is_some() && at.x >= l.offset.x && at.y >= l.offset.y && at.x < l.offset.x + l.size.w as i32 && at.y < l.offset.y + l.size.h as i32
                });
                if inside {
                    return ToolOutput::none();
                }
                // A click on another text layer picks it (`gimp_image_pick_text_layer`: the topmost visible text layer whose
                // bounds hold the point).
                let hit = env.layers.iter().find(|l| {
                    l.visible && l.text.is_some() && at.x >= l.offset.x && at.y >= l.offset.y && at.x < l.offset.x + l.size.w as i32 && at.y < l.offset.y + l.size.h as i32
                });
                if let Some(l) = hit {
                    return ToolOutput::action(Action::Execute(Command::SetActiveLayer { doc: env.doc, layer: l.id }));
                }
                let text = params_from(env.options, "Text".into(), env.font, env.fg);
                return ToolOutput::action(Action::Execute(Command::AddTextLayer { doc: env.doc, text, at }));
            }
            PointerPhase::Cancel => self.pressed = None,
            PointerPhase::Hover => return ToolOutput { cursor: Some(CursorHint::Crosshair), ..Default::default() },
            PointerPhase::Move => {}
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
