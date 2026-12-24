//! Foreground Select: draw around the object, paint over some of it (and some of what is not), Enter.
//!
//! Source: `app/tools/gimpforegroundselecttool.c` and `gimpforegroundselectoptions.c` (GPL-3.0-or-later): the outline
//! makes the unknown area, strokes mark foreground, background or unknown (`draw-mode`, `stroke-width` 10,
//! `engine` Levin, `iterations` 2 for Global). The pixels are worked out by the engine (`SelectionShape::Matting`).
//! The first Enter shows the mask (`gimp_foreground_select_tool_preview`), a new or undone stroke recomputes it, and
//! the second Enter makes the selection (`gimp_foreground_select_tool_commit`). The preview is an open transaction:
//! the selection plus Quick Mask, which tints what is not selected; applying turns Quick Mask off again.
//!
//! Not aligned: the outline is one free-hand drag (GIMP also takes polygon vertices); the preview is Quick Mask's red
//! (GIMP: `mask-color`, blue, and a grayscale `preview-mode`) and shows the result combined with the selection in
//! Add / Subtract / Intersect mode; no preview while Quick Mask is already on; the strokes are shown as thin lines;
//! a new or undone stroke cancels the
//! computation still running (when the stroke is released, not while it is drawn).

use gimp_engine::command::{MattingEngine, SelectionOp, SelectionShape, TrimapMark, TrimapStroke};
use gimp_engine::extension::ParamType;
use gimp_engine::{Command, LayerId, Value};

use super::options::spec;
use super::select::op_from_mods;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Key, KeyEvent, OptionChoice, OptionWidget, Overlay,
    OverlayShape, OverlayStyle, PointerEvent, PointerPhase, Tool, ToolEnv, ToolId, ToolInfo, ToolOutput,
    ToolTraits,
};

pub const FOREGROUND_SELECT: &str = "gimp:foreground-select";

pub fn foreground_info() -> ToolInfo {
    let modes = [("foreground", "Foreground"), ("background", "Background"), ("unknown", "Unknown")]
        .into_iter()
        .map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() })
        .collect();
    let engines = [("levin", "Matting Levin"), ("global", "Matting Global")]
        .into_iter()
        .map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() })
        .collect();
    ToolInfo {
        id: ToolId::new(FOREGROUND_SELECT),
        label: "Foreground Select".into(),
        group: "Select".into(),
        icon: "foreground-select".into(),
        shortcut: None,
        options: vec![
            spec("draw-mode", "Draw mode", ParamType::String, Value::String("foreground".into()), None, OptionWidget::Choice(modes), "Foreground Select"),
            spec("stroke-width", "Stroke width", ParamType::Float, Value::Float(10.0), Some((1.0, 6000.0)), OptionWidget::Slider, "Foreground Select"),
            spec("engine", "Engine", ParamType::String, Value::String("levin".into()), None, OptionWidget::Choice(engines), "Foreground Select"),
            spec("iterations", "Iterations", ParamType::Float, Value::Float(2.0), Some((1.0, 10.0)), OptionWidget::Slider, "Foreground Select"),
        ],
        traits: ToolTraits::default(),
    }
}

struct Pending {
    layer: LayerId,
    op: SelectionOp,
    outline: Vec<(f32, f32)>,
    strokes: Vec<TrimapStroke>,
}

pub struct ForegroundTool {
    info: ToolInfo,
    pending: Option<Pending>,
    /// The button is down, drawing the outline or a stroke.
    drawing: bool,
    /// The transaction that shows the mask is open.
    previewing: bool,
}

impl ForegroundTool {
    pub fn new() -> Self {
        Self { info: foreground_info(), pending: None, drawing: false, previewing: false }
    }

    fn overlay(&self) -> Overlay {
        let Some(p) = &self.pending else { return Overlay::empty() };
        let closed = !(self.drawing && p.strokes.is_empty());
        let mut shapes = vec![(OverlayStyle::Rubber, OverlayShape::Polyline { points: p.outline.clone(), closed })];
        shapes.extend(p.strokes.iter().map(|s| (OverlayStyle::Rubber, OverlayShape::Polyline { points: s.points.clone(), closed: false })));
        Overlay { shapes }
    }

    fn press(&mut self, e: &PointerEvent, env: &ToolEnv) -> Vec<Action> {
        let Some(p) = &mut self.pending else {
            let Some(layer) = env.active_layer else { return vec![Action::Message("No active layer".into())] };
            self.pending = Some(Pending { layer, op: op_from_mods(e.mods), outline: vec![e.pos], strokes: vec![] });
            self.drawing = true;
            return vec![];
        };
        let mark = match env.options.get("draw-mode") {
            Some(Value::String(s)) if s == "background" => TrimapMark::Background,
            Some(Value::String(s)) if s == "unknown" => TrimapMark::Unknown,
            _ => TrimapMark::Foreground,
        };
        let width = env.options.float("stroke-width").unwrap_or(10.0) as f32;
        p.strokes.push(TrimapStroke { mark, width, points: vec![e.pos] });
        self.drawing = true;
        vec![]
    }

    fn select(&self, env: &ToolEnv) -> Option<Command> {
        let p = self.pending.as_ref().filter(|p| !p.strokes.is_empty())?;
        let iterations = env.options.float("iterations").unwrap_or(2.0) as u32;
        let engine = match env.options.get("engine") {
            Some(Value::String(s)) if s == "global" => MattingEngine::Global,
            _ => MattingEngine::Levin,
        };
        let shape = SelectionShape::Matting { layer: p.layer, outline: p.outline.clone(), strokes: p.strokes.clone(), engine, iterations };
        Some(Command::Select { doc: env.doc, op: p.op, shape })
    }

    /// (Re)computes the shown mask; without a stroke the preview is closed.
    fn preview(&mut self, env: &ToolEnv) -> Vec<Action> {
        let mut out = Vec::new();
        if std::mem::take(&mut self.previewing) {
            out.push(Action::AbortTransaction);
        }
        if let Some(command) = self.select(env) {
            self.previewing = true;
            out.push(Action::BeginTransaction { label: "Foreground Select".into() });
            out.push(Action::TxTask { label: "Foreground Select".into(), command });
            out.push(Action::TxExecute(Command::SetQuickMask { doc: env.doc, enabled: true }));
        }
        out
    }

    /// The second Enter, or leaving the tool. Without a stroke there is nothing to work from.
    fn commit(&mut self, env: &ToolEnv) -> ToolOutput {
        self.drawing = false;
        let mut out = ToolOutput::none().with_overlay(Overlay::empty());
        if std::mem::take(&mut self.previewing) {
            out.actions = vec![Action::TxExecute(Command::SetQuickMask { doc: env.doc, enabled: false }), Action::CommitTransaction];
        } else if let Some(command) = self.select(env) {
            out.actions.push(Action::Task { label: "Foreground Select".into(), command });
        }
        self.pending = None;
        out
    }

    fn discard(&mut self) -> ToolOutput {
        let mut out = ToolOutput::none().with_overlay(Overlay::empty());
        if std::mem::take(&mut self.previewing) {
            out.actions.push(Action::AbortTransaction);
        }
        self.pending = None;
        self.drawing = false;
        out
    }

    /// Takes the last stroke back and, while the mask is shown, computes it again.
    fn unstroke(&mut self, env: &ToolEnv) -> Option<ToolOutput> {
        self.pending.as_mut()?.strokes.pop()?;
        let actions = if self.previewing { self.preview(env) } else { vec![] };
        Some(ToolOutput { actions, overlay: Some(self.overlay()), consumed: true, ..Default::default() })
    }
}

impl Default for ForegroundTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for ForegroundTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let actions = match e.phase {
            PointerPhase::Down => self.press(e, env),
            PointerPhase::Move | PointerPhase::Up if self.drawing => {
                if let Some(p) = &mut self.pending {
                    match p.strokes.last_mut() {
                        Some(s) => s.points.push(e.pos),
                        None => p.outline.push(e.pos),
                    }
                }
                if e.phase == PointerPhase::Up {
                    self.drawing = false;
                    // An outline of fewer than three points is a click, not a shape.
                    if self.pending.as_ref().is_some_and(|p| p.strokes.is_empty() && p.outline.len() < 3) {
                        self.pending = None;
                    }
                    if self.previewing { self.preview(env) } else { vec![] }
                } else {
                    vec![]
                }
            }
            PointerPhase::Cancel if self.drawing => {
                self.drawing = false;
                if let Some(p) = &mut self.pending {
                    if p.strokes.pop().is_none() {
                        self.pending = None;
                    }
                }
                vec![]
            }
            _ => vec![],
        };
        ToolOutput { actions, overlay: Some(self.overlay()), cursor: Some(CursorHint::Crosshair), ..Default::default() }
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if !e.pressed || self.pending.is_none() {
            return ToolOutput::none();
        }
        match e.key {
            // Quick Mask already on: turning it off again would lose what the user painted, so apply at once.
            Key::Enter if !self.previewing && !env.quick_mask && self.select(env).is_some() => {
                let actions = self.preview(env);
                ToolOutput { actions, ..Default::default() }.consumed()
            }
            Key::Enter => self.commit(env).consumed(),
            Key::Escape => self.discard().consumed(),
            Key::Backspace => self.unstroke(env).unwrap_or_else(|| ToolOutput::none().consumed()),
            _ => ToolOutput::none(),
        }
    }

    fn undo(&mut self, env: &ToolEnv) -> Option<ToolOutput> {
        self.unstroke(env)
    }

    fn busy(&self) -> bool {
        self.previewing
    }

    fn control(&mut self, action: ControlAction, reason: ControlReason, env: &ToolEnv) -> ToolOutput {
        // A failed command already rolled the transaction back.
        if reason == ControlReason::ExecutionFailed {
            self.previewing = false;
        }
        match action {
            ControlAction::Commit => self.commit(env),
            ControlAction::Halt => self.discard(),
        }
    }
}
