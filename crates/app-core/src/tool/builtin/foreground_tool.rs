//! Foreground Select: draw around the object, paint over some of it (and some of what is not), Enter.
//!
//! Source: `app/tools/gimpforegroundselecttool.c` and `gimpforegroundselectoptions.c` (GPL-3.0-or-later): the outline
//! makes the unknown area, strokes mark foreground, background or unknown (`draw-mode`, `stroke-width` 10,
//! `engine` Levin, `iterations` 2 for Global). The pixels are worked out by the engine (`SelectionShape::Matting`).
//! The first Enter shows the mask (`gimp_foreground_select_tool_preview`), a new or undone stroke recomputes it, and
//! the second Enter makes the selection (`gimp_foreground_select_tool_commit`). The preview is an open transaction:
//! the selection plus Quick Mask, which tints what is not selected; applying turns Quick Mask off again.
//!
//! Not aligned: the outline is one free-hand drag (GIMP also takes polygon vertices); the preview is Quick Mask
//! drawn in the preview colour (or the mask as grayscale) and shows the result combined with the selection in
//! Add / Subtract / Intersect mode; no preview while Quick Mask is already on; the strokes are shown as thin lines;
//! a new or undone stroke cancels the
//! computation still running (when the stroke is released, not while it is drawn).

use gimp_engine::command::{MattingEngine, SelectionOp, SelectionShape, TrimapMark, TrimapStroke};
use gimp_engine::extension::ParamType;
use gimp_engine::{Command, LayerId, Rgba, Value};

use super::options::{shown_when, spec};
use super::select::op_from_mods;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Key, KeyEvent, OptionChoice, OptionWidget, Overlay,
    OverlayShape, OverlayStyle, PointerEvent, PointerPhase, Tool, ToolEnv, ToolId, ToolInfo, ToolOutput,
    ToolTraits,
};

pub const FOREGROUND_SELECT: &str = "gimp:foreground-select";

const PREVIEW_COLOR: Rgba = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 0.5 };

/// 預覽的畫法(引擎的 Quick Mask 樣式)。
fn preview_style(env: &ToolEnv) -> Command {
    let color = match env.options.get("preview-color") {
        Some(Value::Color(c)) => *c,
        _ => PREVIEW_COLOR,
    };
    let grayscale = matches!(env.options.get("preview-mode"), Some(Value::String(m)) if m == "grayscale");
    Command::SetQuickMaskStyle { doc: env.doc, color, grayscale }
}

pub fn foreground_info() -> ToolInfo {
    let previews = [("color", "On color"), ("grayscale", "Grayscale")]
        .into_iter()
        .map(|(value, label)| OptionChoice { value: Value::String(value.into()), label: label.into() })
        .collect();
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
            // `gimpforegroundselectoptions.c`:Levin 用 `levels` / `active-levels`,Global 用 `iterations`。
            shown_when(spec("levels", "Levels", ParamType::Float, Value::Float(2.0), Some((1.0, 10.0)), OptionWidget::Slider, "Foreground Select"), [("engine", vec![Value::String("levin".into())])]),
            shown_when(spec("active-levels", "Active levels", ParamType::Float, Value::Float(2.0), Some((1.0, 10.0)), OptionWidget::Slider, "Foreground Select"), [("engine", vec![Value::String("levin".into())])]),
            shown_when(spec("iterations", "Iterations", ParamType::Float, Value::Float(2.0), Some((1.0, 10.0)), OptionWidget::Slider, "Foreground Select"), [("engine", vec![Value::String("global".into())])]),
            // `gimpforegroundselectoptions.c`:`preview-mode` 預設 On color,`mask-color` 藍色 50%。
            spec("preview-mode", "Preview mode", ParamType::String, Value::String("color".into()), None, OptionWidget::Choice(previews), "Foreground Select"),
            spec("preview-color", "Preview color", ParamType::Color, Value::Color(PREVIEW_COLOR), None, OptionWidget::ColorPicker, "Foreground Select"),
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
        let count = |name: &str| env.options.float(name).unwrap_or(2.0).round() as u32;
        let (iterations, levels, active_levels) = (count("iterations"), count("levels"), count("active-levels"));
        let engine = match env.options.get("engine") {
            Some(Value::String(s)) if s == "global" => MattingEngine::Global,
            _ => MattingEngine::Levin,
        };
        let shape = SelectionShape::Matting { layer: p.layer, outline: p.outline.clone(), strokes: p.strokes.clone(), engine, iterations, levels, active_levels };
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
            out.push(Action::TxExecute(preview_style(env)));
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

    fn option_changed(&mut self, name: &str, _: &Value, env: &ToolEnv) -> ToolOutput {
        // 只改畫法:預覽開著就直接套,不必重算遮罩。
        if self.previewing && matches!(name, "preview-mode" | "preview-color") {
            return ToolOutput::action(Action::TxExecute(preview_style(env)));
        }
        ToolOutput::none()
    }

    fn pending(&self, _env: &ToolEnv) -> bool {
        self.pending.is_some()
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

    fn cancel_running(&mut self, env: &ToolEnv) -> ToolOutput {
        // 只放棄算到一半的遮罩;外框與筆劃留著,按 Enter 可以重算。
        if env.in_flight > 0 && std::mem::take(&mut self.previewing) {
            return ToolOutput::action(Action::AbortTransaction);
        }
        ToolOutput::none()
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
