//! Align: click layers on the canvas, then press an align or distribute button. The layers are moved by the engine
//! (`Command::AlignLayers`), one undo step.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimpaligntool.c` (shortcut Q) and `gimpalignoptions.c` (`align-reference`
//! default image, `align-contents` TRUE, `pivot-x` / `pivot-y` 0.5).
//!
//! The targets are the layers selected in the layers panel; a click on the canvas selects one, Shift+click adds or
//! removes. With "Picked object" as the reference a plain click picks the reference instead: a guide under the pointer
//! comes before a layer (`gimp_align_tool_button_release`). Guides and paths under the pointer are objects to align
//! too (Shift adds them), and a drag selects the layers inside the box.

use gimp_engine::command::{AlignKind, AlignReference};
use gimp_engine::{Command, DocId, GuideId, LayerId, Orientation, Value};

use super::options::align_options;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Key, Mods, Overlay, OverlayShape, OverlayStyle, PointerEvent,
    PointerPhase, Shortcut, Tool, ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const ALIGN: &str = "gimp:align";

/// Screen pixels around a guide that pick it (`snap-distance`).
const GUIDE_REACH: f64 = 8.0;

pub fn align_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(ALIGN),
        label: "Align".into(),
        group: "Transform".into(),
        icon: "align".into(),
        shortcut: Some(Shortcut { key: Key::Char('q'), mods: Mods::default() }),
        options: align_options(),
        // The picked reference survives the edits this tool makes itself.
        traits: ToolTraits { preserve: true, ..Default::default() },
    }
}

pub struct AlignTool {
    info: ToolInfo,
    doc: Option<DocId>,
    reference: Option<AlignReference>,
    shown: (Overlay, Vec<(String, String)>),
    /// 除了面板上選的圖層外,一起移動的參考線與路徑。
    guides: Vec<GuideId>,
    paths: Vec<gimp_engine::PathId>,
    /// 按下的位置;拖得夠遠就是框選。
    press: Option<(f32, f32)>,
}

impl Default for AlignTool {
    fn default() -> Self {
        Self::new()
    }
}

impl AlignTool {
    pub fn new() -> Self {
        Self { info: align_info(), doc: None, reference: None, shown: Default::default(), guides: Vec::new(), paths: Vec::new(), press: None }
    }

    /// Forgets layers that are gone (or belong to another document).
    fn prune(&mut self, env: &ToolEnv) {
        if self.doc != Some(env.doc) {
            (self.doc, self.reference) = (Some(env.doc), None);
            (self.guides, self.paths) = (Vec::new(), Vec::new());
        }
        self.guides.retain(|&id| Self::guide(env, id).is_some());
        self.paths.retain(|&id| env.paths.iter().any(|p| p.id == id));
        self.reference = self.reference.filter(|r| match r {
            AlignReference::Layer(id) => env.layers.iter().any(|l| l.id == *id),
            AlignReference::Guide(id) => Self::guide(env, *id).is_some(),
            AlignReference::Image | AlignReference::Selection => true,
        });
    }

    fn guide<'a>(env: &'a ToolEnv, id: GuideId) -> Option<&'a gimp_engine::Guide> {
        env.guides.iter().find(|g| g.id == id)
    }

    fn targets(env: &ToolEnv) -> Vec<LayerId> {
        crate::selected_roots(env.layers).iter().map(|l| l.id).collect()
    }

    fn picked_reference(env: &ToolEnv) -> bool {
        matches!(env.options.get("relative-to"), Some(Value::String(s)) if s == "picked")
    }

    /// Outlines and the list of names, only when they changed.
    fn show(&mut self, env: &ToolEnv) -> ToolOutput {
        self.prune(env);
        let row = |id: LayerId| env.layers.iter().find(|l| l.id == id);
        let mut overlay = Overlay::empty();
        let mut outline = |id: LayerId, style| {
            if let Some(l) = row(id) {
                let from = (l.offset.x as f32, l.offset.y as f32);
                let to = (from.0 + l.size.w as f32, from.1 + l.size.h as f32);
                overlay.shapes.push((style, OverlayShape::Rect { from, to }));
            }
        };
        let targets = Self::targets(env);
        for &id in &targets {
            outline(id, OverlayStyle::Rubber);
        }
        let reference = self.reference.filter(|_| Self::picked_reference(env));
        match reference {
            Some(AlignReference::Layer(id)) => outline(id, OverlayStyle::Rubber),
            Some(AlignReference::Guide(id)) => {
                if let Some(g) = Self::guide(env, id) {
                    overlay.shapes.push((OverlayStyle::Rubber, guide_line(g, env)));
                }
            }
            _ => {}
        }
        for &id in &self.guides {
            if let Some(g) = Self::guide(env, id) {
                overlay.shapes.push((OverlayStyle::Rubber, guide_line(g, env)));
            }
        }
        for p in env.paths.iter().filter(|p| self.paths.contains(&p.id)) {
            for stroke in &p.strokes {
                let points = stroke.nodes.iter().map(|n| n.pos).collect();
                overlay.shapes.push((OverlayStyle::Rubber, OverlayShape::Polyline { points, closed: stroke.closed }));
            }
        }
        let name = |id: LayerId| row(id).map(|l| l.name.clone()).unwrap_or_default();
        let mut info = vec![("Layers".to_string(), targets.iter().map(|&id| name(id)).collect::<Vec<_>>().join(", "))];
        if !self.guides.is_empty() || !self.paths.is_empty() {
            let guides = (!self.guides.is_empty()).then(|| format!("{} guide(s)", self.guides.len()));
            let paths = env.paths.iter().filter(|p| self.paths.contains(&p.id)).map(|p| p.name.clone());
            info.push(("Also".into(), guides.into_iter().chain(paths).collect::<Vec<_>>().join(", ")));
        }
        if Self::picked_reference(env) {
            let shown = match reference {
                Some(AlignReference::Layer(id)) => name(id),
                Some(AlignReference::Guide(id)) => Self::guide(env, id).map_or_else(String::new, |g| {
                    let way = if g.orientation == Orientation::Vertical { "Vertical" } else { "Horizontal" };
                    format!("{way} guide at {}", g.position)
                }),
                _ => "Click a layer or a guide".into(),
            };
            info.push(("Reference".into(), shown));
        }
        if (&overlay, &info) == (&self.shown.0, &self.shown.1) {
            return ToolOutput::none();
        }
        self.shown = (overlay.clone(), info.clone());
        ToolOutput { overlay: Some(overlay), actions: vec![Action::Info(info)], ..Default::default() }
    }

    fn arrange(&mut self, kind: AlignKind, env: &ToolEnv) -> ToolOutput {
        self.prune(env);
        let layers = Self::targets(env);
        let distribute = matches!(
            kind,
            AlignKind::DistributeHorizontally | AlignKind::DistributeVertically | AlignKind::HorizontalGap | AlignKind::VerticalGap
        );
        if distribute && layers.len() + self.guides.len() + self.paths.len() < 3 {
            return ToolOutput::action(Action::Message("Pick at least three layers to distribute.".into()));
        }
        let choice = |name: &str| match env.options.get(name) {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        };
        let reference = match choice("relative-to").as_str() {
            "selection" => AlignReference::Selection,
            "picked" => match self.reference {
                Some(reference) => reference,
                None if distribute => AlignReference::Image,
                None => return ToolOutput::action(Action::Message("Click the reference layer or guide first.".into())),
            },
            _ => AlignReference::Image,
        };
        let part = |name: &str| match choice(name).as_str() {
            "start" => 0.0,
            "end" => 1.0,
            _ => 0.5,
        };
        ToolOutput::action(Action::Execute(Command::AlignLayers {
            doc: env.doc,
            layers,
            guides: self.guides.clone(),
            paths: self.paths.clone(),
            kind,
            reference,
            anchor: (part("anchor-x"), part("anchor-y")),
            contents: env.options.bool("align-contents").unwrap_or(true),
        }))
    }
}

fn guide_line(g: &gimp_engine::Guide, env: &ToolEnv) -> OverlayShape {
    let at = g.position as f32;
    let points = match g.orientation {
        Orientation::Vertical => vec![(at, 0.0), (at, env.doc_size.h as f32)],
        Orientation::Horizontal => vec![(0.0, at), (env.doc_size.w as f32, at)],
    };
    OverlayShape::Polyline { points, closed: false }
}

/// Shift 加入或移除;沒按 Shift 就只剩這一個。
fn toggle<T: PartialEq>(set: &mut Vec<T>, item: T, add: bool) {
    match set.iter().position(|v| *v == item) {
        Some(i) if add => {
            set.remove(i);
        }
        _ => {
            if !add {
                set.clear();
            }
            set.push(item);
        }
    }
}

impl Tool for AlignTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        self.shown = Default::default();
        ToolOutput { overlay: Some(Overlay::empty()), actions: vec![Action::Info(Vec::new())], ..Default::default() }
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let crosshair = |out| ToolOutput { cursor: Some(CursorHint::Crosshair), ..out };
        if e.phase == PointerPhase::Up {
            // 框選:整個落在框內的圖層(`gimp_align_tool_button_release` 的 rubber band)。
            let Some(from) = self.press.take() else { return crosshair(ToolOutput::none()) };
            if (e.pos.0 - from.0).hypot(e.pos.1 - from.1) <= 4.0 * e.image_per_screen {
                return crosshair(ToolOutput::none());
            }
            let (x0, x1, y0, y1) = (from.0.min(e.pos.0), from.0.max(e.pos.0), from.1.min(e.pos.1), from.1.max(e.pos.1));
            let inside = |l: &&crate::LayerRow| {
                let (x, y) = (l.offset.x as f32, l.offset.y as f32);
                l.visible && x >= x0 && y >= y0 && x + l.size.w as f32 <= x1 && y + l.size.h as f32 <= y1
            };
            let layers: Vec<LayerId> = env.layers.iter().filter(inside).map(|l| l.id).collect();
            let out = self.show(env);
            let Some(&primary) = layers.first() else { return crosshair(out) };
            return crosshair(ToolOutput { actions: vec![Action::SelectLayers { primary, layers }], overlay: out.overlay.or_else(|| Some(self.shown.0.clone())), ..Default::default() });
        }
        if e.phase == PointerPhase::Move {
            let Some(from) = self.press else { return crosshair(ToolOutput::none()) };
            let mut overlay = self.shown.0.clone();
            overlay.shapes.push((OverlayStyle::Rubber, OverlayShape::Rect { from, to: e.pos }));
            return crosshair(ToolOutput { overlay: Some(overlay), ..Default::default() });
        }
        if e.phase != PointerPhase::Down {
            self.press = None;
            return crosshair(ToolOutput::none());
        }
        self.press = Some(e.pos);
        self.prune(env);
        let reach = GUIDE_REACH * e.image_per_screen as f64;
        let guide = crate::tool::guides::pick(env.guides, e.pos.0 as f64, e.pos.1 as f64, reach, reach, None);
        if let Some(guide) = guide {
            if Self::picked_reference(env) && !e.mods.shift {
                self.reference = Some(AlignReference::Guide(guide));
            } else {
                toggle(&mut self.guides, guide, e.mods.shift);
            }
            return crosshair(self.show(env));
        }
        let path = env.paths.iter().find(|p| p.visible && super::move_tool::path_near(&p.strokes, e.pos, reach as f32));
        if let Some(path) = path {
            toggle(&mut self.paths, path.id, e.mods.shift);
            return crosshair(self.show(env));
        }
        if !e.mods.shift {
            self.guides.clear();
            self.paths.clear();
        }
        let Some(id) = env.query.pick_layer((e.pos.0.floor() as i32, e.pos.1.floor() as i32)) else {
            return ToolOutput::none();
        };
        let mut layers: Vec<LayerId> = env.layers.iter().filter(|l| l.selected).map(|l| l.id).collect();
        let primary = if e.mods.shift {
            match layers.iter().position(|&t| t == id) {
                Some(_) if layers.len() == 1 => return ToolOutput::none(),
                Some(i) => {
                    layers.remove(i);
                    env.active_layer.filter(|&a| a != id).unwrap_or(layers[0])
                }
                None => {
                    layers.push(id);
                    id
                }
            }
        } else if Self::picked_reference(env) {
            self.reference = Some(AlignReference::Layer(id));
            return ToolOutput { cursor: Some(CursorHint::Crosshair), ..self.show(env) };
        } else {
            layers = vec![id];
            id
        };
        ToolOutput { cursor: Some(CursorHint::Crosshair), actions: vec![Action::SelectLayers { primary, layers }], ..Default::default() }
    }

    fn command(&mut self, name: &str, env: &ToolEnv) -> ToolOutput {
        use AlignKind as K;
        let kind = match name {
            "align-left" => K::Left,
            "align-center" => K::HCenter,
            "align-right" => K::Right,
            "align-top" => K::Top,
            "align-middle" => K::VCenter,
            "align-bottom" => K::Bottom,
            "distribute-horizontally" => K::DistributeHorizontally,
            "distribute-vertically" => K::DistributeVertically,
            "gap-horizontally" => K::HorizontalGap,
            "gap-vertically" => K::VerticalGap,
            _ => return ToolOutput::none(),
        };
        self.arrange(kind, env)
    }

    fn refresh(&mut self, env: &ToolEnv) -> ToolOutput {
        self.show(env)
    }
}
