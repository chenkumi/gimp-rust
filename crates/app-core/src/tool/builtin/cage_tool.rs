//! Cage Transform: draw a cage around part of the layer, then drag its vertices and the inside follows.
//!
//! Source: `app/tools/gimpcagetool.c` and `gimpcageoptions.c` (GPL-3.0-or-later): clicks place the vertices, a click
//! on the first one closes the cage; *Deform* drags the vertices, *Create or adjust* moves the cage itself;
//! `fill-plain-color` off; Enter commits, Escape drops. The pixels are made by the engine (`Command::CageTransform`).
//!
//! Not aligned: the mode starts at *Deform* (GIMP switches to it when the cage closes), vertices are moved one at a
//! time, and none are added or removed once the cage is closed.

use gimp_engine::extension::ParamType;
use gimp_engine::{Command, LayerId, Value};

use super::options::spec;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, HandleKind, Key, KeyEvent, OptionChoice, OptionWidget, Overlay,
    OverlayShape, OverlayStyle, PointerEvent, PointerPhase, Tool, ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const CAGE: &str = "gimp:cage";

const LABEL: &str = "Cage Transform";

pub fn cage_info() -> ToolInfo {
    let modes = [("adjust", "Create or adjust the cage"), ("deform", "Deform the cage")]
        .into_iter()
        .map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() })
        .collect();
    ToolInfo {
        id: ToolId::new(CAGE),
        label: LABEL.into(),
        group: "Transform".into(),
        icon: "cage".into(),
        shortcut: Some(crate::tool::Shortcut { key: crate::tool::Key::Char('g'), mods: crate::tool::Mods { shift: true, ..Default::default() } }),
        options: vec![
            spec("cage-mode", "Mode", ParamType::String, Value::String("deform".into()), None, OptionWidget::Choice(modes), LABEL),
            spec("fill-plain-color", "Fill the original position with a color", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox, LABEL),
        ],
        traits: ToolTraits::default(),
    }
}

struct Pending {
    layer: LayerId,
    origin: (i32, i32),
    /// Vertices in layer coordinates: where the cage was drawn and where it is now.
    source: Vec<(f32, f32)>,
    dest: Vec<(f32, f32)>,
    closed: bool,
    /// The dragged vertex, where the press was, and its two positions then.
    grab: Option<(usize, (f32, f32), (f32, f32), (f32, f32))>,
    deformed: bool,
    /// 目前的預覽是拖曳中的草稿,提交前要補算全解析度。
    draft: bool,
}

pub struct CageTool {
    info: ToolInfo,
    pending: Option<Pending>,
}

impl CageTool {
    pub fn new() -> Self {
        Self { info: cage_info(), pending: None }
    }

    fn overlay(&self) -> Overlay {
        let Some(p) = &self.pending else { return Overlay::empty() };
        let place = |q: &(f32, f32)| (q.0 + p.origin.0 as f32, q.1 + p.origin.1 as f32);
        let points: Vec<_> = p.dest.iter().map(place).collect();
        let mut shapes = vec![(OverlayStyle::Rubber, OverlayShape::Polyline { points: points.clone(), closed: p.closed })];
        shapes.extend(points.into_iter().map(|at| (OverlayStyle::Rubber, OverlayShape::Handle { at, kind: HandleKind::Square })));
        Overlay { shapes }
    }

    fn preview(&mut self, env: &ToolEnv, draft: bool) -> Vec<Action> {
        let Some(p) = &mut self.pending else { return vec![] };
        p.deformed = true;
        p.draft = draft;
        let fill = matches!(env.options.get("fill-plain-color"), Some(Value::Bool(true)));
        let command = Command::CageTransform { doc: env.doc, layer: p.layer, source: p.source.clone(), dest: p.dest.clone(), fill, draft };
        vec![Action::PreviewCommand { label: LABEL.into(), command: Some(command) }]
    }

    fn press(&mut self, e: &PointerEvent, env: &ToolEnv) -> Vec<Action> {
        if self.pending.is_none() {
            let Some(layer) = env.active_layer else { return vec![Action::Message("No active layer".into())] };
            let Some(row) = env.layers.iter().find(|l| l.id == layer) else { return vec![] };
            let origin = (row.offset.x, row.offset.y);
            self.pending = Some(Pending { layer, origin, source: vec![], dest: vec![], closed: false, grab: None, deformed: false, draft: false });
        }
        let Some(p) = &mut self.pending else { return vec![] };
        let at = (e.pos.0 - p.origin.0 as f32, e.pos.1 - p.origin.1 as f32);
        let reach = 8.0 * env.image_per_screen;
        let hit = p.dest.iter().position(|q| (q.0 - at.0).hypot(q.1 - at.1) <= reach);
        if !p.closed {
            match hit {
                Some(0) if p.source.len() >= 3 => p.closed = true,
                Some(_) => {}
                None => {
                    p.source.push(at);
                    p.dest.push(at);
                }
            }
        } else if let Some(i) = hit {
            p.grab = Some((i, at, p.source[i], p.dest[i]));
        }
        vec![]
    }

    fn drag(&mut self, e: &PointerEvent, env: &ToolEnv) -> Vec<Action> {
        let adjust = matches!(env.options.get("cage-mode"), Some(Value::String(s)) if s == "adjust");
        let Some(p) = &mut self.pending else { return vec![] };
        let Some((i, press, source, dest)) = p.grab else { return vec![] };
        let delta = match e.phase {
            PointerPhase::Cancel => (0.0, 0.0),
            _ => (e.pos.0 - p.origin.0 as f32 - press.0, e.pos.1 - p.origin.1 as f32 - press.1),
        };
        let to = (dest.0 + delta.0, dest.1 + delta.1);
        let changed = p.dest[i] != to;
        p.dest[i] = to;
        if adjust {
            p.source[i] = (source.0 + delta.0, source.1 + delta.1);
        }
        if e.phase != PointerPhase::Move {
            p.grab = None;
        }
        // 只調整籠子而還沒變形過時,影像不會變。放開時草稿要補成全解析度。
        let draft = e.phase == PointerPhase::Move;
        if (changed && (!adjust || p.deformed)) || (!draft && p.draft) { self.preview(env, draft) } else { vec![] }
    }

    fn commit(&mut self, env: &ToolEnv) -> ToolOutput {
        let mut out = ToolOutput::none().with_overlay(Overlay::empty());
        // 拖曳到一半就套用(按住時按 Enter):先補算全解析度。
        if self.pending.as_ref().is_some_and(|p| p.draft) {
            out.actions = self.preview(env, false);
        }
        if self.pending.take().is_some_and(|p| p.deformed) {
            out.actions.push(Action::CommitPreview);
        }
        out
    }

    fn discard(&mut self) -> ToolOutput {
        let mut out = ToolOutput::none().with_overlay(Overlay::empty());
        if self.pending.take().is_some_and(|p| p.deformed) {
            out.actions.push(Action::PreviewCommand { label: LABEL.into(), command: None });
        }
        out
    }
}

impl Default for CageTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for CageTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let actions = match e.phase {
            PointerPhase::Down => self.press(e, env),
            PointerPhase::Move | PointerPhase::Up | PointerPhase::Cancel => self.drag(e, env),
            PointerPhase::Hover => vec![],
        };
        ToolOutput { actions, overlay: Some(self.overlay()), cursor: Some(CursorHint::Crosshair), ..Default::default() }
    }

    fn option_changed(&mut self, name: &str, _: &Value, env: &ToolEnv) -> ToolOutput {
        if name == "fill-plain-color" && self.pending.as_ref().is_some_and(|p| p.deformed) {
            return ToolOutput { actions: self.preview(env, false), ..Default::default() };
        }
        ToolOutput::none()
    }

    fn pending(&self, _env: &ToolEnv) -> bool {
        self.pending.is_some()
    }

    fn unclosed(&self, _env: &ToolEnv) -> Option<bool> {
        self.pending.as_ref().filter(|p| !p.closed).map(|p| p.source.len() >= 3)
    }

    /// 和點第一個頂點一樣。
    fn close_shape(&mut self, _env: &ToolEnv) -> ToolOutput {
        if let Some(p) = self.pending.as_mut().filter(|p| p.source.len() >= 3) {
            p.closed = true;
        }
        ToolOutput::none().with_overlay(self.overlay())
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if !e.pressed || self.pending.is_none() {
            return ToolOutput::none();
        }
        match e.key {
            // 還沒封閉時 Enter 是完成圈選,不是丟掉畫到一半的籠子。
            Key::Enter if self.unclosed(env).is_some() => self.close_shape(env).consumed(),
            Key::Enter => self.commit(env).consumed(),
            Key::Escape => self.discard().consumed(),
            Key::Backspace => {
                if let Some(p) = self.pending.as_mut().filter(|p| !p.closed) {
                    p.source.pop();
                    p.dest.pop();
                }
                ToolOutput::none().with_overlay(self.overlay()).consumed()
            }
            _ => ToolOutput::none(),
        }
    }

    fn control(&mut self, action: ControlAction, _: ControlReason, env: &ToolEnv) -> ToolOutput {
        match action {
            ControlAction::Commit => self.commit(env),
            ControlAction::Halt => self.discard(),
        }
    }
}
