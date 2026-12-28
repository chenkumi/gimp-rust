//! Seamless Clone: the clipboard is laid on the layer, matched to what is around it; drag to move it, Enter to keep it.
//!
//! Source: `app/tools/gimpseamlessclonetool.c` (GPL-3.0-or-later): the first press lays the paste centred on the
//! pointer, a drag inside its rectangle moves it, Enter or leaving the tool commits, Escape drops it. The pixels are
//! made by the engine (`Command::SeamlessClone`), live while dragging.

use gimp_engine::extension::{ParamSpec, ParamType};
use gimp_engine::{Command, Point, Value};

use crate::tool::{
    OptionScope, OptionWidget, ToolOptionSpec, Action, ControlAction, ControlReason, CursorHint, Key, KeyEvent, Overlay, OverlayShape, OverlayStyle,
    PointerEvent, PointerPhase, Tool, ToolEnv, ToolEvent, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const SEAMLESS_CLONE: &str = "gimp:seamless-clone";

const LABEL: &str = "Seamless Clone";

pub fn seamless_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(SEAMLESS_CLONE),
        label: LABEL.into(),
        group: "Paint".into(),
        icon: "seamless-clone".into(),
        shortcut: None,
        // `gimpseamlesscloneoptions.c`:max-refine-scale 0–50,預設 5。
        options: vec![ToolOptionSpec {
            param: ParamSpec { name: "max-refine-scale".into(), label: "Refinement scale".into(), ty: ParamType::Int, default: Some(Value::Int(5)), range: Some((0.0, 50.0)) },
            group: LABEL.into(),
            widget: OptionWidget::Slider,
            scope: OptionScope::PerTool,
            when: vec![],
        }],
        traits: ToolTraits::default(),
    }
}

pub struct SeamlessTool {
    info: ToolInfo,
    /// Where the paste lies: the layer it goes to and its centre.
    placed: Option<(gimp_engine::LayerId, (i32, i32))>,
    /// The press and the centre it started from.
    drag: Option<((f32, f32), (i32, i32))>,
    size: (u32, u32),
}

impl SeamlessTool {
    pub fn new() -> Self {
        Self { info: seamless_info(), placed: None, drag: None, size: (0, 0) }
    }

    fn overlay(&self) -> Overlay {
        let Some((_, (x, y))) = self.placed else { return Overlay::empty() };
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        let from = ((x - w / 2) as f32, (y - h / 2) as f32);
        Overlay::single(OverlayStyle::Rubber, OverlayShape::Rect { from, to: (from.0 + w as f32, from.1 + h as f32) })
    }

    fn preview(&self, env: &ToolEnv) -> Vec<Action> {
        let Some((layer, (x, y))) = self.placed else { return vec![] };
        let refine = env.options.int("max-refine-scale").map_or(5, |v| v.clamp(0, 50) as u32);
        let command = Command::SeamlessClone { doc: env.doc, layer, center: Point { x, y }, refine };
        vec![Action::PreviewCommand { label: LABEL.into(), command: Some(command) }]
    }

    fn commit(&mut self) -> ToolOutput {
        let mut out = ToolOutput::none().with_overlay(Overlay::empty());
        self.drag = None;
        if self.placed.take().is_some() {
            out.actions.push(Action::CommitPreview);
        }
        out
    }

    fn discard(&mut self) -> ToolOutput {
        let mut out = ToolOutput::none().with_overlay(Overlay::empty());
        self.drag = None;
        if self.placed.take().is_some() {
            out.actions.push(Action::PreviewCommand { label: LABEL.into(), command: None });
        }
        out
    }
}

impl Default for SeamlessTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for SeamlessTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let at = (e.pos.0.floor() as i32, e.pos.1.floor() as i32);
        let mut actions = vec![];
        match e.phase {
            PointerPhase::Down => {
                if self.placed.is_none() {
                    let Some(layer) = env.active_layer else { return ToolOutput::action(Action::Message("No active layer".into())) };
                    let Some(size) = gimp_engine_mem::clipboard_size() else {
                        return ToolOutput::action(Action::Message("There is no image data in the clipboard to paste.".into()));
                    };
                    (self.placed, self.size) = (Some((layer, at)), size);
                    actions = self.preview(env);
                }
                let (_, center) = self.placed.unwrap_or_else(|| unreachable!("placed above"));
                let (w, h) = (self.size.0 as i32, self.size.1 as i32);
                let inside = (at.0 - center.0 + w / 2) >= 0 && (at.0 - center.0 + w / 2) < w && (at.1 - center.1 + h / 2) >= 0 && (at.1 - center.1 + h / 2) < h;
                self.drag = inside.then_some((e.pos, center));
            }
            PointerPhase::Move | PointerPhase::Up | PointerPhase::Cancel => {
                if let (Some((press, start)), Some((_, center))) = (self.drag, self.placed.as_mut()) {
                    let moved = match e.phase {
                        PointerPhase::Cancel => start,
                        _ => (start.0 + (e.pos.0 - press.0) as i32, start.1 + (e.pos.1 - press.1) as i32),
                    };
                    let changed = moved != *center;
                    *center = moved;
                    if changed {
                        actions = self.preview(env);
                    }
                }
                if e.phase != PointerPhase::Move {
                    self.drag = None;
                }
            }
            PointerPhase::Hover => {}
        }
        ToolOutput { actions, overlay: Some(self.overlay()), cursor: Some(CursorHint::Crosshair), ..Default::default() }
    }

    fn pending(&self, _env: &ToolEnv) -> bool {
        self.placed.is_some()
    }

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        match e.key {
            Key::Enter if e.pressed && self.placed.is_some() => self.commit().consumed(),
            Key::Escape if e.pressed && self.placed.is_some() => self.discard().consumed(),
            _ => ToolOutput::none(),
        }
    }

    fn control(&mut self, action: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        match action {
            ControlAction::Commit => self.commit(),
            ControlAction::Halt => self.discard(),
        }
    }

    fn event(&mut self, e: &ToolEvent, _: &ToolEnv) -> ToolOutput {
        // Undo or another edit under the preview: the paste no longer fits it.
        if matches!(e, ToolEvent::DocumentChanged | ToolEvent::ActiveLayerChanged) && self.placed.is_some() {
            return self.discard();
        }
        ToolOutput::none()
    }
}
