//! Warp: drag to push, grow, shrink, swirl, erase or smooth the pixels under the brush; Enter commits.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimpwarptool.c` (`button_press`: a stroke is a new `gegl:warp` on the displacement
//! buffer, spacing fixed to 10 because the tool spaces the points itself; `motion`: a point every
//! `effect_size * stroke_spacing / 100` of cursor travel, path coordinates minus the layer offset; `button_release`;
//! `can_stroke` refusals; option names `effect-size` etc. are GIMP's, so the front end does not mistake the tool for a brush; `undo` / `redo` of whole strokes; Enter commits, Escape halts), `gimpwarpoptions.c` (defaults:
//! behavior Move, size 40, hardness 50, strength 50, stroke spacing 10, interpolation cubic). The displacement map and the
//! stroke algorithm are `gimp_engine::warp` (`gegl:warp`); committing is `Command::Warp` (`gegl:map-relative`).
//!
//! The Stroke options are GIMP's: `stroke-during-motion` (a point per step of cursor travel), `stroke-periodically` with
//! `stroke-periodically-rate` (a point at the last stepped position every `1000 / (20 * rate / 100)` ms, via `Tool::tick`;
//! not with Move while stroking during motion, as in `gimp_warp_tool_start_stroke_timer`); with neither, a press is refused
//! ("No stroke events selected.").
//!
//! `abyss-policy` (None, Clamp, Loop) rides on the map; "Create Animation" (`n-animation-frames`, `gimp_warp_tool_animate`) opens a new
//! document through `Action::Animate`. Warping the layer mask while it is being edited works on commit only (no live preview);
//! a channel as the edit target is not warped.
//!
//! "Real-time preview" (`gimp_warp_tool_stroke_append` updates the area synchronously): every state of the map is
//! rendered instead of only the newest one waiting. It still runs off the UI thread, so input is not held back as GIMP's is.
//!
//! "high quality preview" off draws the preview with nearest sampling, on with the chosen interpolation, as
//! `gimp_warp_tool_update_stroke` does; the map of a layer that is not inside the selection is not extended (GIMP too).

use std::sync::Arc;

use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, DirtyKind, Key, KeyEvent, Mods, OptionChoice, OptionScope, OptionWidget, Overlay,
    OverlayShape, OverlayStyle, PointerEvent, PointerPhase, Shortcut, Tool, ToolEnv, ToolId, ToolInfo, ToolOptionSpec, ToolOutput, ToolTraits,
};
use gimp_engine::extension::{ParamSpec, ParamType};
use gimp_engine::warp::{Abyss, WarpBehavior, WarpMap, WarpParams, WarpStroke};
use gimp_engine::{Command, Interpolation, LayerId, Point, Rect, Value};

pub const WARP: &str = "gimp:warp";

pub fn warp_info() -> ToolInfo {
    let choice = |value: &str, label: &str| OptionChoice { value: Value::String(value.into()), label: label.into() };
    let spec = |name: &str, label: &str, ty, default, range, widget| ToolOptionSpec {
        param: ParamSpec { name: name.into(), label: label.into(), ty, default: Some(default), range },
        group: "Warp".into(),
        widget,
        scope: OptionScope::PerTool,
        when: vec![],
    };
    let behaviors = [
        ("move", "Move pixels"),
        ("grow", "Grow area"),
        ("shrink", "Shrink area"),
        ("swirl-cw", "Swirl clockwise"),
        ("swirl-ccw", "Swirl counter-clockwise"),
        ("erase", "Erase warping"),
        ("smooth", "Smooth warping"),
    ];
    let interpolations = [("none", "None"), ("linear", "Linear"), ("cubic", "Cubic"), ("nohalo", "NoHalo"), ("lohalo", "LoHalo")];
    ToolInfo {
        id: ToolId::new(WARP),
        label: "Warp Transform".into(),
        group: "Transform".into(),
        icon: "warp".into(),
        shortcut: Some(Shortcut { key: Key::Char('w'), mods: Mods::default() }),
        options: vec![
            spec("behavior", "Behavior", ParamType::String, Value::String("move".into()), None, OptionWidget::Choice(behaviors.iter().map(|(v, l)| choice(v, l)).collect())),
            spec("effect-size", "Size", ParamType::Float, Value::Float(40.0), Some((1.0, 10000.0)), OptionWidget::Slider),
            spec("effect-hardness", "Hardness", ParamType::Float, Value::Float(50.0), Some((0.0, 100.0)), OptionWidget::Slider),
            spec("effect-strength", "Strength", ParamType::Float, Value::Float(50.0), Some((1.0, 100.0)), OptionWidget::Slider),
            spec("stroke-spacing", "Spacing", ParamType::Float, Value::Float(10.0), Some((1.0, 100.0)), OptionWidget::Slider),
            spec("interpolation", "Interpolation", ParamType::String, Value::String("cubic".into()), None, OptionWidget::Choice(interpolations.iter().map(|(v, l)| choice(v, l)).collect())),
            spec("abyss-policy", "Abyss policy", ParamType::String, Value::String("none".into()), None, OptionWidget::Choice(vec![choice("none", "None"), choice("clamp", "Clamp"), choice("loop", "Loop")])),
            spec("high-quality-preview", "High quality preview", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox),
            spec("real-time-preview", "Real-time preview", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox),
            ToolOptionSpec { group: "Stroke".into(), ..spec("stroke-during-motion", "During motion", ParamType::Bool, Value::Bool(true), None, OptionWidget::Checkbox) },
            ToolOptionSpec { group: "Stroke".into(), ..spec("stroke-periodically", "Periodically", ParamType::Bool, Value::Bool(false), None, OptionWidget::Checkbox) },
            ToolOptionSpec { group: "Animate".into(), ..spec("n-animation-frames", "Frames", ParamType::Int, Value::Int(10), Some((3.0, 100.0)), OptionWidget::Slider) },
            ToolOptionSpec { group: "Stroke".into(), ..spec("stroke-periodically-rate", "Rate", ParamType::Float, Value::Float(50.0), Some((0.0, 100.0)), OptionWidget::Slider) },
        ],
        traits: ToolTraits {
            on_dirty: [DirtyKind::ImageSize, DirtyKind::ImageStructure, DirtyKind::LayerPixels, DirtyKind::ActiveLayer]
                .into_iter()
                .map(|k| (k, ControlAction::Halt))
                .collect(),
            ..Default::default()
        },
    }
}

fn params(env: &ToolEnv) -> (WarpParams, f64) {
    let f = |name: &str, default: f64| env.options.float(name).unwrap_or(default);
    let behavior = match env.options.get("behavior") {
        Some(Value::String(s)) => match s.as_str() {
            "grow" => WarpBehavior::Grow,
            "shrink" => WarpBehavior::Shrink,
            "swirl-cw" => WarpBehavior::SwirlCw,
            "swirl-ccw" => WarpBehavior::SwirlCcw,
            "erase" => WarpBehavior::Erase,
            "smooth" => WarpBehavior::Smooth,
            _ => WarpBehavior::Move,
        },
        _ => WarpBehavior::Move,
    };
    let size = f("effect-size", 40.0).clamp(1.0, 10000.0);
    // `spacing` 10: the tool spaces the points itself (see the header).
    let p = WarpParams { behavior, size, hardness: f("effect-hardness", 50.0).clamp(0.0, 100.0) / 100.0, strength: f("effect-strength", 50.0).clamp(1.0, 100.0), spacing: 10.0 };
    (p, size * f("stroke-spacing", 10.0).clamp(1.0, 100.0) / 100.0)
}

fn abyss(env: &ToolEnv) -> Abyss {
    match env.options.get("abyss-policy") {
        Some(Value::String(s)) if s == "clamp" => Abyss::Clamp,
        Some(Value::String(s)) if s == "loop" => Abyss::Loop,
        _ => Abyss::None,
    }
}

/// The map with the abyss policy of the options (`gegl:map-relative`'s `abyss-policy`).
fn with_abyss(map: &WarpMap, env: &ToolEnv) -> Arc<WarpMap> {
    let mut m = map.clone();
    m.abyss = abyss(env);
    Arc::new(m)
}

fn interpolation(env: &ToolEnv) -> Interpolation {
    match env.options.get("interpolation") {
        Some(Value::String(s)) if s == "none" => Interpolation::None,
        Some(Value::String(s)) if s == "linear" => Interpolation::Linear,
        Some(Value::String(s)) if s == "nohalo" => Interpolation::NoHalo,
        Some(Value::String(s)) if s == "lohalo" => Interpolation::LoHalo,
        _ => Interpolation::Cubic,
    }
}

/// The preview's interpolation: nearest unless "high quality preview" (`gimp_warp_tool_update_stroke`).
fn preview_interpolation(env: &ToolEnv) -> Interpolation {
    if env.options.bool("high-quality-preview") == Some(true) { interpolation(env) } else { Interpolation::None }
}

/// The map being drawn: one snapshot per finished stroke so a stroke can be undone (the tiles are shared, so a
/// snapshot costs only the tiles the next stroke touches).
struct Session {
    layer: LayerId,
    offset: Point,
    map: WarpMap,
    undo: Vec<WarpMap>,
    redo: Vec<WarpMap>,
}

struct Drag {
    stroke: WarpStroke,
    last: (f32, f32),
    /// `wt->last_pos`: where the last point was (or would be) put.
    last_pos: (f32, f32),
    total: f64,
    /// The clock of the previous periodic point (`None` until the first tick after the press).
    timer: Option<u64>,
}

pub struct WarpTool {
    info: ToolInfo,
    session: Option<Session>,
    drag: Option<Drag>,
}

impl WarpTool {
    pub fn new() -> Self {
        Self { info: warp_info(), session: None, drag: None }
    }

    /// The brush outline: a circle of the effect size at `at`.
    fn outline(env: &ToolEnv, at: (f32, f32)) -> Overlay {
        let r = params(env).0.size as f32 / 2.0;
        Overlay::single(OverlayStyle::Rubber, OverlayShape::Ellipse { from: (at.0 - r, at.1 - r), to: (at.0 + r, at.1 + r) })
    }

    fn preview(&self, env: &ToolEnv) -> Action {
        let every = env.options.bool("real-time-preview") == Some(true);
        Action::PreviewWarp(self.session.as_ref().filter(|s| !s.map.is_blank()).map(|s| (s.layer, with_abyss(&s.map, env), preview_interpolation(env))), every)
    }

    fn discard(&mut self) -> ToolOutput {
        let had = self.session.take().is_some_and(|s| !s.map.is_blank() || !s.undo.is_empty());
        self.drag = None;
        let mut out = ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() };
        if had {
            out.actions.push(Action::PreviewWarp(None, false));
        }
        out
    }

    fn commit(&mut self, env: &ToolEnv) -> ToolOutput {
        let Some(s) = self.session.take().filter(|s| !s.map.is_blank()) else { return self.discard() };
        self.drag = None;
        ToolOutput {
            actions: vec![Action::PreviewWarp(None, false), Action::Execute(Command::Warp { doc: env.doc, layer: s.layer, map: with_abyss(&s.map, env), interpolation: interpolation(env) })],
            overlay: Some(Overlay::empty()),
            ..Default::default()
        }
    }

    /// `gimp_warp_tool_can_stroke`: why the active layer cannot be warped, if it cannot.
    fn refusal(env: &ToolEnv) -> Option<&'static str> {
        let Some(layer) = env.active_layer.and_then(|id| env.layers.iter().find(|l| l.id == id)) else { return Some("No active drawables.") };
        if layer.group {
            Some("Cannot warp layer groups.")
        } else if layer.locked {
            Some("The selected item's pixels are locked.")
        } else if !layer.visible {
            Some("The selected item is not visible.")
        } else if !env.options.bool("stroke-during-motion").unwrap_or(true) && !env.options.bool("stroke-periodically").unwrap_or(false) {
            Some("No stroke events selected.")
        } else {
            None
        }
    }
}

impl Default for WarpTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for WarpTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn busy(&self) -> bool {
        self.drag.is_some()
    }

    fn control(&mut self, action: ControlAction, _: ControlReason, env: &ToolEnv) -> ToolOutput {
        match action {
            ControlAction::Commit => self.commit(env),
            ControlAction::Halt => self.discard(),
        }
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let at = e.pos;
        let mut out = match e.phase {
            PointerPhase::Down => {
                if let Some(why) = Self::refusal(env) {
                    return ToolOutput::action(Action::Message(why.into()));
                }
                let layer = env.layers.iter().find(|l| Some(l.id) == env.active_layer).expect("checked by refusal");
                // A press on another layer ends the pending warp (`gimp_tool_control (HALT)` for another display).
                if self.session.as_ref().is_some_and(|s| s.layer != layer.id) {
                    self.session = None;
                }
                let (p, _) = params(env);
                if self.session.is_none() {
                    // The map covers the layer inside the selection (`gimp_item_mask_intersect`).
                    let layer_rect = Rect::new(layer.offset.x, layer.offset.y, layer.size.w, layer.size.h);
                    let area = env.selection_bounds.map_or(layer_rect, |b| intersect(layer_rect, b));
                    if area.is_empty() {
                        return ToolOutput::action(Action::Message("The selection does not intersect the layer.".into()));
                    }
                    let bounds = Rect::new(area.x - layer.offset.x, area.y - layer.offset.y, area.w, area.h);
                    self.session = Some(Session { layer: layer.id, offset: layer.offset, map: WarpMap::new(bounds), undo: Vec::new(), redo: Vec::new() });
                }
                let s = self.session.as_mut().expect("just created");
                if matches!(p.behavior, WarpBehavior::Erase | WarpBehavior::Smooth) && s.map.is_blank() {
                    let what = if p.behavior == WarpBehavior::Erase { "No warp to erase." } else { "No warp to smooth." };
                    return ToolOutput::action(Action::Message(what.into()));
                }
                s.undo.push(s.map.clone());
                s.redo.clear();
                let mut stroke = WarpStroke::new(p);
                s.map.stroke(&mut stroke, &[(at.0 as f64 - s.offset.x as f64, at.1 as f64 - s.offset.y as f64)]);
                self.drag = Some(Drag { stroke, last: at, last_pos: at, total: 0.0, timer: None });
                ToolOutput { cursor: Some(CursorHint::Brush), ..Default::default() }
            }
            PointerPhase::Move => {
                let (Some(drag), Some(s)) = (self.drag.as_mut(), self.session.as_mut()) else { return ToolOutput::none() };
                let step = params(env).1;
                // `gimp_warp_tool_motion`: a point every `step` of travel along the cursor path.
                let (mut from, mut dist) = (drag.last, ((at.0 - drag.last.0).powi(2) + (at.1 - drag.last.1).powi(2)).sqrt() as f64);
                let mut points = Vec::new();
                while drag.total + dist >= step && dist > 0.0 {
                    let diff = step - drag.total;
                    let k = (diff / dist) as f32;
                    from = (from.0 + (at.0 - from.0) * k, from.1 + (at.1 - from.1) * k);
                    dist -= diff;
                    drag.total = 0.0;
                    drag.last_pos = from;
                    points.push((from.0 as f64 - s.offset.x as f64, from.1 as f64 - s.offset.y as f64));
                }
                if env.options.bool("stroke-during-motion") == Some(false) {
                    points.clear();
                }
                drag.total += dist;
                drag.last = at;
                if !points.is_empty() {
                    s.map.stroke(&mut drag.stroke, &points);
                }
                ToolOutput::none()
            }
            PointerPhase::Up => {
                // A refused press started no stroke, so there is nothing to announce.
                match self.drag.take() {
                    Some(_) => ToolOutput::action(Action::Message("Press ENTER to commit the transform".into())),
                    None => ToolOutput::none(),
                }
            }
            PointerPhase::Cancel => {
                // `gimp_warp_tool_button_release (CANCEL)`: the stroke is undone and does not reach the redo stack.
                self.drag = None;
                if let Some(s) = self.session.as_mut() {
                    if let Some(before) = s.undo.pop() {
                        s.map = before;
                    }
                }
                ToolOutput::none()
            }
            PointerPhase::Hover => ToolOutput::none(),
        };
        if e.phase != PointerPhase::Down || self.drag.is_some() {
            out.overlay = Some(Self::outline(env, at));
        }
        if matches!(e.phase, PointerPhase::Down | PointerPhase::Move | PointerPhase::Cancel) && self.session.is_some() && !out.actions.iter().any(|a| matches!(a, Action::Message(_))) {
            out.actions.push(self.preview(env));
        }
        out
    }

    /// "Create Animation" (`gimp_warp_tool_animate`): needs at least one stroke.
    fn command(&mut self, name: &str, env: &ToolEnv) -> ToolOutput {
        if name != "animate" {
            return ToolOutput::none();
        }
        let Some(s) = self.session.as_ref().filter(|s| !s.map.is_blank()) else {
            return ToolOutput::action(Action::Message("Please add some warp strokes first.".into()));
        };
        let frames = match env.options.get("n-animation-frames") {
            Some(Value::Int(n)) => (*n).clamp(3, 1000) as u32,
            Some(Value::Float(n)) => n.clamp(3.0, 1000.0) as u32,
            _ => 10,
        };
        ToolOutput::action(Action::Animate(s.layer, with_abyss(&s.map, env), interpolation(env), frames))
    }

    /// `gimp_warp_tool_stroke_timer`: a point at the last stepped position every `1000 / fps` ms.
    fn tick(&mut self, now_ms: u64, env: &ToolEnv) -> ToolOutput {
        let (Some(drag), Some(s)) = (self.drag.as_mut(), self.session.as_mut()) else { return ToolOutput::none() };
        let rate = env.options.float("stroke-periodically-rate").unwrap_or(50.0);
        let during_motion = env.options.bool("stroke-during-motion").unwrap_or(true);
        let move_only = matches!(env.options.get("behavior"), Some(Value::String(b)) if b == "move" ) && during_motion;
        if env.options.bool("stroke-periodically") != Some(true) || rate <= 0.0 || move_only {
            return ToolOutput::none();
        }
        let interval = (1000.0 / (20.0 * rate / 100.0)) as u64;
        let last = *drag.timer.get_or_insert(now_ms);
        if now_ms < last + interval {
            return ToolOutput::none();
        }
        drag.timer = Some(now_ms);
        let p = (drag.last_pos.0 as f64 - s.offset.x as f64, drag.last_pos.1 as f64 - s.offset.y as f64);
        s.map.stroke(&mut drag.stroke, &[p]);
        let _ = (drag, s);
        ToolOutput::action(self.preview(env))
    }

    fn pending(&self, _env: &ToolEnv) -> bool {
        self.session.as_ref().is_some_and(|s| !s.map.is_blank() || !s.undo.is_empty())
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if !e.pressed || self.session.is_none() {
            return ToolOutput::none();
        }
        match e.key {
            Key::Enter => self.commit(env).consumed(),
            Key::Escape => self.discard().consumed(),
            Key::Backspace => ToolOutput::none().consumed(),
            _ => ToolOutput::none(),
        }
    }

    /// Undo / redo remove and restore the last stroke (`gimp_warp_tool_undo` / `redo`).
    fn undo(&mut self, env: &ToolEnv) -> Option<ToolOutput> {
        let s = self.session.as_mut()?;
        let before = s.undo.pop()?;
        s.redo.push(std::mem::replace(&mut s.map, before));
        Some(ToolOutput::action(self.preview(env)))
    }

    fn redo(&mut self, env: &ToolEnv) -> Option<ToolOutput> {
        let s = self.session.as_mut()?;
        let after = s.redo.pop()?;
        s.undo.push(std::mem::replace(&mut s.map, after));
        Some(ToolOutput::action(self.preview(env)))
    }
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = ((a.x + a.w as i32).min(b.x + b.w as i32), (a.y + a.h as i32).min(b.y + b.h as i32));
    Rect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
}
