//! Clone and Heal: Ctrl+click sets the source, a drag paints from it. One transaction from press to release.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimpclonetool.c` (shortcut C), `gimphealtool.c` (shortcut H),
//! `gimpsourcetool.c` (the toggle modifier, Ctrl, sets the source; a cross shows where the pixels come from),
//! `app/paint/gimpsourcecore.c` (`gimp_source_core_paint`: the four alignments) and `gimpsourceoptions.c`
//! (`align-mode` default none, `sample-merged` default off). The pixels are painted by the engine (`Command::CloneBegin`).
//!
//! Alignments: None takes the source point again for every stroke; Aligned keeps the offset of the first stroke after
//! the source was set; Registered takes the same coordinates in the source layer; Fixed takes the source point for every
//! dab.
//!
//! Clone can paint a pattern instead (`clone-type`), and the source may be in another open image (read in 8 bits when
//! the stroke starts).
//!
//! Not aligned: no symmetry painting, no stabilizer and no paint mode.

use std::sync::{Arc, Mutex};

use gimp_engine::command::{BrushSettings, CloneSource, ExternalSource, SourceMap, StrokeSample};
use gimp_engine::{Command, DocId, LayerId};

use super::options::clone_options;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Key, KeyEvent, Mods, Overlay, OverlayShape, OverlayStyle,
    PointerEvent, PointerPhase, Shortcut, SourceHandle, Tool, ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const CLONE: &str = "gimp:clone";
pub const HEAL: &str = "gimp:heal";

pub fn clone_info() -> ToolInfo {
    info(CLONE, "Clone", "clone", 'c')
}

pub fn heal_info() -> ToolInfo {
    info(HEAL, "Heal", "heal", 'h')
}

fn info(id: &str, label: &str, icon: &str, key: char) -> ToolInfo {
    ToolInfo {
        id: ToolId::new(id),
        label: label.into(),
        group: "Paint".into(),
        icon: icon.into(),
        shortcut: Some(Shortcut { key: Key::Char(key), mods: Mods::default() }),
        options: clone_options(id == CLONE),
        traits: ToolTraits::default(),
    }
}

/// The source the user set; it outlives the tool instance (GIMP keeps it in the tool options).
#[derive(Clone, Default)]
pub struct Source {
    set: Option<Point>,
    /// Aligned: the offset of the first stroke after the source was set.
    offset: Option<(i32, i32)>,
}

/// Where Ctrl+click set the source.
#[derive(Clone)]
struct Point {
    layer: LayerId,
    at: (i32, i32),
    handle: SourceHandle,
}

#[derive(Clone, Default)]
pub struct CloneSources {
    pub clone: Arc<Mutex<Source>>,
    pub heal: Arc<Mutex<Source>>,
}

impl CloneSources {
    pub fn copy_from(&self, other: &CloneSources) {
        for (to, from) in [(&self.clone, &other.clone), (&self.heal, &other.heal)] {
            if !Arc::ptr_eq(to, from) {
                let value = from.lock().unwrap().clone();
                *to.lock().unwrap() = value;
            }
        }
    }

    pub fn forget(&self, image: u64) {
        for source in [&self.clone, &self.heal] {
            let mut s = source.lock().unwrap();
            if s.set.as_ref().is_some_and(|p| p.handle.image == image) {
                *s = Source::default();
            }
        }
    }
}

struct Stroke {
    doc: DocId,
    map: SourceMap,
    start_us: u64,
}

pub struct CloneTool {
    info: ToolInfo,
    heal: bool,
    source: Arc<Mutex<Source>>,
    stroke: Option<Stroke>,
}

fn floor(p: (f32, f32)) -> (i32, i32) {
    (p.0.floor() as i32, p.1.floor() as i32)
}

impl CloneTool {
    pub fn new(heal: bool, source: Arc<Mutex<Source>>) -> Self {
        Self { info: if heal { heal_info() } else { clone_info() }, heal, source, stroke: None }
    }

    /// A cross where the pixels come from: for a stroke under way the point that goes with `pointer`.
    fn overlay(&self, pointer: Option<(f32, f32)>, image: u64) -> Overlay {
        let source = self.source.lock().unwrap();
        // A source in another image has nothing to show here.
        if source.set.as_ref().is_some_and(|p| p.handle.image != image) {
            return Overlay::empty();
        }
        let at = match (self.stroke.as_ref().map(|s| s.map), pointer) {
            (Some(SourceMap::Offset(dx, dy)), Some(p)) => Some((p.0 + dx as f32, p.1 + dy as f32)),
            _ => source.set.as_ref().map(|p| (p.at.0 as f32 + 0.5, p.at.1 as f32 + 0.5)),
        };
        at.map_or_else(Overlay::empty, |at| Overlay::single(OverlayStyle::Rubber, OverlayShape::Crosshair { at }))
    }

    fn sample(&self, e: &PointerEvent) -> Vec<Action> {
        let Some(s) = &self.stroke else { return vec![] };
        let at = |pos, pressure, tilt, time_us: u64| StrokeSample { pos, pressure, tilt, time_ms: (time_us.saturating_sub(s.start_us) / 1000) as u32 };
        let samples = e
            .coalesced
            .iter()
            .map(|c| at(c.pos, c.pressure, c.tilt, c.time_us))
            .chain(std::iter::once(at(e.pos, e.pressure, e.tilt, e.time_us)))
            .collect();
        vec![Action::TxExecute(Command::StrokeSegment { doc: s.doc, samples })]
    }

    fn finish(&mut self) -> Vec<Action> {
        let Some(s) = self.stroke.take() else { return vec![] };
        vec![Action::TxExecute(Command::StrokeEnd { doc: s.doc }), Action::CommitTransaction]
    }

    fn abort(&mut self) -> Vec<Action> {
        if self.stroke.take().is_some() { vec![Action::AbortTransaction] } else { vec![] }
    }

    fn press(&mut self, e: &PointerEvent, env: &ToolEnv) -> Vec<Action> {
        let Some(layer) = env.active_layer else { return vec![Action::Message("No active layer".into())] };
        let at = floor(e.pos);
        let mut source = self.source.lock().unwrap();
        if e.mods.ctrl {
            if let Some(handle) = env.query.source_handle(layer) {
                *source = Source { set: Some(Point { layer, at, handle }), offset: None };
            }
            return vec![];
        }
        let pattern = (!self.heal && matches!(env.options.get("clone-type"), Some(gimp_engine::Value::String(s)) if s == "pattern"))
            .then(|| env.pattern.cloned());
        let (from_layer, from, handle) = match (&source.set, &pattern) {
            (Some(p), _) => (p.layer, p.at, Some(p.handle.clone())),
            // A pattern needs no source point: GIMP's `src-x` / `src-y` start at 0.
            (None, Some(_)) => (layer, (0, 0), None),
            (None, None) => return vec![Action::Message("Set a source image first (Ctrl+click).".into())],
        };
        let to_source = (from.0 - at.0, from.1 - at.1);
        let map = match env.options.get("align-mode") {
            Some(gimp_engine::Value::String(m)) if m == "aligned" => {
                let (dx, dy) = *source.offset.get_or_insert(to_source);
                SourceMap::Offset(dx, dy)
            }
            Some(gimp_engine::Value::String(m)) if m == "registered" => SourceMap::Offset(0, 0),
            Some(gimp_engine::Value::String(m)) if m == "fixed" => SourceMap::Fixed(from.0, from.1),
            _ => SourceMap::Offset(to_source.0, to_source.1),
        };
        drop(source);

        let float = |name: &str, default: f64| env.options.float(name).unwrap_or(default) as f32;
        let mut size = float("size", 20.0);
        if matches!(env.options.get("lock-to-view"), Some(gimp_engine::Value::Bool(true))) {
            size = (size * e.image_per_screen).min(10_000.0);
        }
        let brush = BrushSettings {
            mode: super::options::paint_mode(env.options),
            dynamics: super::options::dynamics(env.options),
            mirror: Default::default(),
            aspect_ratio: float("aspect-ratio", 0.0),
            angle: float("angle", 0.0),
            brush: match env.options.get("brush") {
                Some(gimp_engine::Value::String(n)) => n.clone(),
                _ => "round".into(),
            },
            size,
            hardness: float("hardness", 0.5),
            spacing: float("spacing", 0.1),
            opacity: float("opacity", 1.0),
            incremental: false,
            hard: false,
            color: env.fg,
            erase: false,
        };
        let from = CloneSource {
            layer: from_layer,
            map,
            sample_merged: matches!(env.options.get("sample-merged"), Some(gimp_engine::Value::Bool(true))),
            heal: self.heal,
        };
        let external = match (pattern, handle) {
            (Some(Some(p)), _) => Some(ExternalSource::Pattern(p)),
            (Some(None), _) => return vec![Action::Message("No patterns available for use with this tool.".into())],
            (None, Some(handle)) if handle.image != env.query.image_key() => match (handle.read)(from.sample_merged) {
                Some((pixels, origin)) => Some(ExternalSource::Image { pixels: Arc::new(pixels), origin }),
                None => return vec![Action::Message("The source image cannot be read.".into())],
            },
            _ => None,
        };
        self.stroke = Some(Stroke { doc: env.doc, map, start_us: e.time_us });
        let mut actions = vec![
            Action::BeginTransaction { label: if self.heal { "Heal" } else { "Clone" }.into() },
            Action::TxExecute(Command::CloneBegin { doc: env.doc, layer, brush, source: from, external }),
        ];
        actions.extend(self.sample(e));
        actions
    }
}

impl Tool for CloneTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn busy(&self) -> bool {
        self.stroke.is_some()
    }

    fn control(&mut self, action: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        let actions = match action {
            ControlAction::Commit => self.finish(),
            ControlAction::Halt => self.abort(),
        };
        ToolOutput { actions, ..Default::default() }
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let actions = match e.phase {
            PointerPhase::Down if self.stroke.is_none() => self.press(e, env),
            PointerPhase::Move => self.sample(e),
            PointerPhase::Up => self.finish(),
            PointerPhase::Cancel => self.abort(),
            PointerPhase::Down | PointerPhase::Hover => vec![],
        };
        ToolOutput { actions, overlay: Some(self.overlay(Some(e.pos), env.query.image_key())), cursor: Some(CursorHint::Crosshair), ..Default::default() }
    }

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && self.stroke.is_some() {
            return ToolOutput { actions: self.abort(), consumed: true, ..Default::default() };
        }
        ToolOutput::none()
    }
}
