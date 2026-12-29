//! N-Point Deformation: pin points on the layer and drag them; the layer bends around them.
//!
//! Source: `app/tools/gimpnpointdeformationtool.c` and `gimpnpointdeformationoptions.c` (GPL-3.0-or-later): a click
//! adds a control point on the nearest lattice point, a drag moves one, Backspace removes the last, Enter commits,
//! Escape drops. The model is [`super::npd`]; the pixels are made by the engine (`Command::MeshWarp`).
//!
//! Not aligned: points are moved one at a time (no rubber-band selection), and the lattice settles while the pointer
//! moves and on release instead of in a background thread.

use std::sync::Arc;

use gimp_engine::command::MeshQuad;
use gimp_engine::extension::ParamType;
use gimp_engine::{Command, LayerId, Value};

use super::npd::Model;
use super::options::spec;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, HandleKind, Key, KeyEvent, OptionWidget, Overlay, OverlayShape,
    OverlayStyle, PointerEvent, PointerPhase, Tool, ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const NPOINT_DEFORM: &str = "gimp:n-point-deformation";

const LABEL: &str = "N-Point Deformation";

pub fn npd_info() -> ToolInfo {
    let group = "N-Point Deformation";
    let flag = |name, label, on| spec(name, label, ParamType::Bool, Value::Bool(on), None, OptionWidget::Checkbox, group);
    let range = |name, label, value, min, max| spec(name, label, ParamType::Float, Value::Float(value), Some((min, max)), OptionWidget::Slider, group);
    ToolInfo {
        id: ToolId::new(NPOINT_DEFORM),
        label: LABEL.into(),
        group: "Transform".into(),
        icon: "n-point".into(),
        shortcut: None,
        options: vec![
            range("square-size", "Density", 20.0, 5.0, 1000.0),
            range("rigidity", "Rigidity", 100.0, 1.0, 10000.0),
            flag("asap-deformation", "As similar as possible", false),
            flag("mls-weights", "MLS weights", false),
            range("mls-weights-alpha", "MLS weights alpha", 1.0, 0.1, 2.0),
            flag("mesh-visible", "Show lattice", true),
        ],
        traits: ToolTraits::default(),
    }
}

struct Pending {
    layer: LayerId,
    /// The layer's place in the image.
    origin: (i32, i32),
    model: Model,
    /// The dragged control point, where the press was and where the point was.
    grab: Option<(usize, (f32, f32), (f32, f32))>,
    moved: bool,
    /// 目前的預覽是拖曳中的草稿,提交前要補算全解析度。
    draft: bool,
}

pub struct NpdTool {
    info: ToolInfo,
    pending: Option<Pending>,
}

fn flag(env: &ToolEnv, name: &str, default: bool) -> bool {
    match env.options.get(name) {
        Some(Value::Bool(b)) => *b,
        _ => default,
    }
}

fn mls(env: &ToolEnv) -> Option<f32> {
    flag(env, "mls-weights", false).then(|| env.options.float("mls-weights-alpha").unwrap_or(1.0) as f32)
}

impl NpdTool {
    pub fn new() -> Self {
        Self { info: npd_info(), pending: None }
    }

    fn start(&mut self, env: &ToolEnv) -> Result<(), &'static str> {
        let layer = env.active_layer.ok_or("No active layer")?;
        let handle = env.query.source_handle(layer).ok_or("The layer cannot be read.")?;
        let (pixels, origin) = (handle.read)(false).ok_or("The layer cannot be read.")?;
        let (w, h) = (pixels.size.w, pixels.size.h);
        let square = env.options.float("square-size").unwrap_or(20.0) as u32;
        let model = Model::new(w, h, square, |x, y| pixels.data[(y as usize * w as usize + x as usize) * 4 + 3] > 0);
        self.pending = Some(Pending { layer, origin: (origin.x, origin.y), model, grab: None, moved: false, draft: false });
        Ok(())
    }

    fn overlay(&self, env: &ToolEnv) -> Overlay {
        let Some(p) = &self.pending else { return Overlay::empty() };
        let place = |q: (f32, f32)| (q.0 + p.origin.0 as f32, q.1 + p.origin.1 as f32);
        let mut shapes = Vec::new();
        if flag(env, "mesh-visible", true) {
            // 相鄰格子共用的邊只畫一次。
            let mut drawn = std::collections::HashSet::new();
            for quad in &p.model.current {
                for i in 0..4 {
                    let (a, b) = (quad[i], quad[(i + 1) % 4]);
                    let key = |q: (f32, f32)| (q.0.to_bits(), q.1.to_bits());
                    if drawn.insert((key(a).min(key(b)), key(a).max(key(b)))) {
                        shapes.push((OverlayStyle::Mesh, OverlayShape::Polyline { points: vec![place(a), place(b)], closed: false }));
                    }
                }
            }
        }
        shapes.extend(p.model.controls.iter().map(|&(_, at)| (OverlayStyle::Rubber, OverlayShape::Handle { at: place(at), kind: HandleKind::Circle })));
        Overlay { shapes }
    }

    /// Settles the lattice and shows the layer bent by it.
    fn deform(&mut self, env: &ToolEnv, draft: bool) -> Vec<Action> {
        let Some(p) = &mut self.pending else { return vec![] };
        p.draft = draft;
        let rigidity = env.options.float("rigidity").unwrap_or(100.0) as u32;
        // 這段在 UI 執行緒:大網格每次少算幾輪,之後的事件接著收斂。
        let rigidity = rigidity.min(1_000_000 / p.model.current.len().max(1) as u32).max(1);
        p.model.deform(rigidity, flag(env, "asap-deformation", false));
        let quads = p.model.reference.iter().zip(&p.model.current).map(|(&from, &to)| MeshQuad { from, to }).collect();
        let command = Command::MeshWarp { doc: env.doc, layer: p.layer, quads: Arc::new(quads), draft };
        vec![Action::PreviewCommand { label: LABEL.into(), command: Some(command) }]
    }

    fn commit(&mut self, env: &ToolEnv) -> ToolOutput {
        let mut out = ToolOutput::none().with_overlay(Overlay::empty());
        // 拖曳到一半就套用(按住時按 Enter):先補算全解析度。
        if self.pending.as_ref().is_some_and(|p| p.draft) {
            out.actions = self.deform(env, false);
        }
        if self.pending.take().is_some_and(|p| p.moved) {
            out.actions.push(Action::CommitPreview);
        }
        out
    }

    fn discard(&mut self) -> ToolOutput {
        let mut out = ToolOutput::none().with_overlay(Overlay::empty());
        if self.pending.take().is_some_and(|p| p.moved) {
            out.actions.push(Action::PreviewCommand { label: LABEL.into(), command: None });
        }
        out
    }
}

impl Default for NpdTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for NpdTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    /// 選了工具就顯示網格,不必先點一下。
    fn activate(&mut self, env: &ToolEnv) -> ToolOutput {
        let _ = self.start(env);
        ToolOutput { overlay: Some(self.overlay(env)), ..Default::default() }
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        // 網格是照某個圖層建的:還沒拖過就換了圖層時重建。
        let stale = self.pending.as_ref().is_some_and(|p| !p.moved && env.active_layer != Some(p.layer));
        if e.phase == PointerPhase::Down && (self.pending.is_none() || stale) {
            if let Err(why) = self.start(env) {
                return ToolOutput::action(Action::Message(why.into()));
            }
        }
        let mut actions = vec![];
        if let Some(p) = &mut self.pending {
            let at = (e.pos.0 - p.origin.0 as f32, e.pos.1 - p.origin.1 as f32);
            match e.phase {
                // 按在空白處:在最近的格點放控制點,同一次拖曳就能移動它。
                PointerPhase::Down => {
                    if let Some(i) = p.model.control_at(at).or_else(|| p.model.add_control(at, mls(env))) {
                        p.grab = Some((i, at, p.model.controls[i].1));
                    }
                }
                PointerPhase::Move | PointerPhase::Up | PointerPhase::Cancel => {
                    if let Some((i, press, start)) = p.grab {
                        let to = if e.phase == PointerPhase::Cancel { start } else { (start.0 + at.0 - press.0, start.1 + at.1 - press.1) };
                        let draft = e.phase == PointerPhase::Move;
                        if p.model.controls[i].1 != to || (!draft && p.draft) {
                            p.model.controls[i].1 = to;
                            p.moved = true;
                            actions = self.deform(env, draft);
                        }
                    }
                    if e.phase != PointerPhase::Move {
                        if let Some(p) = &mut self.pending {
                            p.grab = None;
                        }
                    }
                }
                PointerPhase::Hover => {}
            }
        }
        ToolOutput { actions, overlay: Some(self.overlay(env)), cursor: Some(CursorHint::Crosshair), ..Default::default() }
    }

    fn option_changed(&mut self, name: &str, _: &Value, env: &ToolEnv) -> ToolOutput {
        // 網格大小只在開始時讀取(GIMP 在變形進行中停用該欄位)。
        let shown = name == "mesh-visible" && self.pending.is_some();
        ToolOutput { overlay: shown.then(|| self.overlay(env)), ..Default::default() }
    }

    fn pending(&self, _env: &ToolEnv) -> bool {
        // 只有網格、還沒放控制點時沒有東西可套用。
        self.pending.as_ref().is_some_and(|p| !p.model.controls.is_empty())
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if !e.pressed || self.pending.is_none() {
            return ToolOutput::none();
        }
        match e.key {
            Key::Enter => self.commit(env).consumed(),
            Key::Escape => {
                let mut out = self.discard().consumed();
                // 取消後回到剛選工具的樣子:空白網格。
                if self.start(env).is_ok() {
                    out.overlay = Some(self.overlay(env));
                }
                out
            }
            Key::Backspace => {
                let mut actions = vec![];
                if let Some(p) = &mut self.pending {
                    p.model.remove_last(mls(env));
                    if p.moved {
                        actions = self.deform(env, false);
                    }
                }
                let mut out = ToolOutput::none().with_overlay(self.overlay(env)).consumed();
                out.actions = actions;
                out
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
