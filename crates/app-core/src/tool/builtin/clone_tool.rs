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
//! Clone can paint a pattern instead (`clone-type`), and the source may be in another open image (read when the
//! stroke starts, keeping its precision).
//!
//! Perspective Clone (`app/tools/gimpperspectiveclonetool.c`, `app/paint/gimpperspectiveclone.c`): *Modify
//! Perspective* drags the four corners of a frame that starts on the image; *Perspective Clone* paints, reading each
//! pixel from `T(T⁻¹(p) + T⁻¹(source) − T⁻¹(start))`, where `T` takes the image rectangle to the frame.
//!
//! Not aligned: no symmetry painting, no stabilizer and no paint mode. Perspective Clone: Fixed alignment behaves as
//! None; the frame has no pivot and no diamond handles of its own (a corner drag changes the perspective).

use std::sync::{Arc, Mutex};

use gimp_engine::command::{BrushSettings, CloneSource, ExternalSource, SourceMap, StrokeSample};
use gimp_engine::extension::ParamType;
use gimp_engine::{Command, DocId, LayerId, Size};

use super::options::{clone_options, spec};
use super::quad_tool::homography;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, HandleKind, Key, KeyEvent, Mods, OptionChoice, OptionWidget, Overlay, OverlayShape, OverlayStyle,
    PointerEvent, PointerPhase, Shortcut, SourceHandle, Tool, ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const CLONE: &str = "gimp:clone";
pub const HEAL: &str = "gimp:heal";
pub const PERSPECTIVE_CLONE: &str = "gimp:perspective-clone";

pub fn clone_info() -> ToolInfo {
    info(CLONE, "Clone", "clone", 'c')
}

pub fn heal_info() -> ToolInfo {
    info(HEAL, "Heal", "heal", 'h')
}

pub fn perspective_info() -> ToolInfo {
    let mut info = info(PERSPECTIVE_CLONE, "Perspective Clone", "perspective-clone", 'c');
    info.shortcut = None;
    info.options = clone_options(true);
    let modes = [("adjust", "Modify Perspective"), ("clone", "Perspective Clone")]
        .into_iter()
        .map(|(v, l)| OptionChoice { value: gimp_engine::Value::String(v.into()), label: l.into() })
        .collect();
    info.options.insert(0, spec("clone-mode", "Mode", ParamType::String, gimp_engine::Value::String("adjust".into()), None, OptionWidget::Choice(modes), "Perspective"));
    info
}

/// The frame of Perspective Clone: the image size it was set for and its corners (top left, top right, bottom left,
/// bottom right).
pub type Frame = Arc<Mutex<Option<(Size, [(f32, f32); 4])>>>;

fn corners_of(size: Size) -> [(f32, f32); 4] {
    let (w, h) = (size.w as f32, size.h as f32);
    [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)]
}

type Matrix = [f64; 9];

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|i| (0..3).map(|k| a[i / 3 * 3 + k] * b[k * 3 + i % 3]).sum())
}

fn inverse(m: &Matrix) -> Option<Matrix> {
    let cofactor = |r: usize, c: usize| {
        let at = |dr: usize, dc: usize| m[(r + dr) % 3 * 3 + (c + dc) % 3];
        at(1, 1) * at(2, 2) - at(1, 2) * at(2, 1)
    };
    let det: f64 = (0..3).map(|c| m[c] * cofactor(0, c)).sum();
    (det.abs() > 1e-12).then(|| std::array::from_fn(|i| cofactor(i % 3, i / 3) / det))
}

fn apply(m: &Matrix, (x, y): (f64, f64)) -> Option<(f64, f64)> {
    let w = m[6] * x + m[7] * y + m[8];
    (w.abs() > 1e-12).then(|| ((m[0] * x + m[1] * y + m[2]) / w, (m[3] * x + m[4] * y + m[5]) / w))
}

/// The matrix taking the image rectangle to the frame.
fn frame_matrix(size: Size, corners: [(f32, f32); 4]) -> Option<Matrix> {
    let [a, b, c, d, tx, ty, g, h] = homography(corners_of(size), corners)?.map(f64::from);
    Some([a, c, tx, b, d, ty, g, h, 1.0])
}

/// What a drag in *Modify Perspective* holds (the parts of GIMP's transform grid).
#[derive(Clone, Copy)]
enum Held {
    Corner(usize),
    /// A side, by its two corners: moved along its normal (with Ctrl sheared along itself).
    Side(usize, usize),
    Move,
    Turn,
}

/// The corners after dragging `held` of `from` from `start` to `now`.
fn dragged(from: [(f32, f32); 4], held: Held, start: (f32, f32), now: (f32, f32), shear: bool, step: bool) -> [(f32, f32); 4] {
    let d = (now.0 - start.0, now.1 - start.1);
    let mut to = from;
    match held {
        Held::Corner(i) => to[i] = now,
        Held::Move => to = from.map(|p| (p.0 + d.0, p.1 + d.1)),
        Held::Side(a, b) => {
            let side = (from[b].0 - from[a].0, from[b].1 - from[a].1);
            let length = side.0.hypot(side.1).max(1e-6);
            let along = (side.0 / length, side.1 / length);
            let dot = d.0 * along.0 + d.1 * along.1;
            let by = if shear { (along.0 * dot, along.1 * dot) } else { (d.0 - along.0 * dot, d.1 - along.1 * dot) };
            for i in [a, b] {
                to[i] = (from[i].0 + by.0, from[i].1 + by.1);
            }
        }
        Held::Turn => {
            let centre = from.iter().fold((0.0, 0.0), |c, p| (c.0 + p.0 / 4.0, c.1 + p.1 / 4.0));
            let angle = |p: (f32, f32)| (p.1 - centre.1).atan2(p.0 - centre.0);
            let mut by = angle(now) - angle(start);
            if step {
                let fifteen = 15f32.to_radians();
                by = (by / fifteen).round() * fifteen;
            }
            let (sin, cos) = by.sin_cos();
            to = from.map(|p| {
                let (x, y) = (p.0 - centre.0, p.1 - centre.1);
                (centre.0 + cos * x - sin * y, centre.1 + sin * x + cos * y)
            });
        }
    }
    to
}

/// Inside the quadrilateral whose corners are top left, top right, bottom left, bottom right.
fn inside_frame([a, b, c, d]: [(f32, f32); 4], at: (f32, f32)) -> bool {
    let ring = [a, b, d, c];
    let mut inside = false;
    for i in 0..4 {
        let (p, q) = (ring[i], ring[(i + 1) % 4]);
        if (p.1 > at.1) != (q.1 > at.1) && at.0 < p.0 + (at.1 - p.1) / (q.1 - p.1) * (q.0 - p.0) {
            inside = !inside;
        }
    }
    inside
}

struct Perspective {
    frame: Frame,
    /// What is being dragged, with the press and the corners at that moment.
    grabbed: Option<(Held, (f32, f32), [(f32, f32); 4])>,
    /// Aligned: the offset (in the frame's front view) of the first stroke after the source was set.
    offset: Option<(f64, f64)>,
    offset_source: Option<(i32, i32)>,
}

impl Perspective {
    fn corners(&self, size: Size) -> [(f32, f32); 4] {
        match *self.frame.lock().unwrap() {
            Some((set_for, corners)) if set_for == size => corners,
            _ => corners_of(size),
        }
    }

    /// Where the pixels of a stroke starting at `start` come from.
    fn map(&mut self, size: Size, start: (f64, f64), source: (i32, i32), align: &str) -> Option<SourceMap> {
        let t = frame_matrix(size, self.corners(size))?;
        let back = inverse(&t)?;
        let (src, dest) = (apply(&back, (source.0 as f64, source.1 as f64))?, apply(&back, start)?);
        let this = (src.0 - dest.0, src.1 - dest.1);
        let (dx, dy) = match align {
            "registered" => (0.0, 0.0),
            "aligned" => {
                if self.offset_source != Some(source) {
                    (self.offset, self.offset_source) = (None, Some(source));
                }
                *self.offset.get_or_insert(this)
            }
            _ => this,
        };
        let shift = [1.0, 0.0, dx, 0.0, 1.0, dy, 0.0, 0.0, 1.0];
        Some(SourceMap::Projective(multiply(&t, &multiply(&shift, &back))))
    }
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
    perspective: Option<Perspective>,
}

fn floor(p: (f32, f32)) -> (i32, i32) {
    (p.0.floor() as i32, p.1.floor() as i32)
}

impl CloneTool {
    pub fn new(heal: bool, source: Arc<Mutex<Source>>) -> Self {
        Self { info: if heal { heal_info() } else { clone_info() }, heal, source, stroke: None, perspective: None }
    }

    pub fn perspective(source: Arc<Mutex<Source>>, frame: Frame) -> Self {
        let perspective = Perspective { frame, grabbed: None, offset: None, offset_source: None };
        Self { info: perspective_info(), heal: false, source, stroke: None, perspective: Some(perspective) }
    }

    fn adjusting(&self, env: &ToolEnv) -> bool {
        self.perspective.is_some() && !matches!(env.options.get("clone-mode"), Some(gimp_engine::Value::String(s)) if s == "clone")
    }

    /// Dragging the perspective frame: a corner, a side, the inside (move) or outside (rotate).
    fn adjust(&mut self, e: &PointerEvent, env: &ToolEnv) {
        let Some(p) = &mut self.perspective else { return };
        let mut corners = p.corners(env.doc_size);
        match e.phase {
            PointerPhase::Down => {
                let reach = 12.0 * env.image_per_screen;
                let distance = |c: (f32, f32)| (c.0 - e.pos.0).hypot(c.1 - e.pos.1);
                let corner = (0..4).min_by(|&a, &b| distance(corners[a]).total_cmp(&distance(corners[b]))).filter(|&i| distance(corners[i]) <= reach);
                let middle = |(a, b): (usize, usize)| ((corners[a].0 + corners[b].0) / 2.0, (corners[a].1 + corners[b].1) / 2.0);
                let side = [(0, 1), (2, 3), (0, 2), (1, 3)].into_iter().find(|&s| distance(middle(s)) <= reach);
                let held = match (corner, side) {
                    (Some(i), _) => Held::Corner(i),
                    (None, Some((a, b))) => Held::Side(a, b),
                    _ if inside_frame(corners, e.pos) => Held::Move,
                    _ => Held::Turn,
                };
                p.grabbed = Some((held, e.pos, corners));
            }
            PointerPhase::Move | PointerPhase::Up => {
                if let Some((held, start, from)) = p.grabbed {
                    corners = dragged(from, held, start, e.pos, e.mods.ctrl, e.mods.shift);
                    // A frame that cannot be a perspective is not taken.
                    if frame_matrix(env.doc_size, corners).is_some() {
                        *p.frame.lock().unwrap() = Some((env.doc_size, corners));
                    }
                }
                if e.phase == PointerPhase::Up {
                    p.grabbed = None;
                }
            }
            PointerPhase::Cancel => p.grabbed = None,
            PointerPhase::Hover => {}
        }
    }

    fn frame_overlay(&self, env: &ToolEnv) -> Overlay {
        let Some(p) = &self.perspective else { return Overlay::empty() };
        let [a, b, c, d] = p.corners(env.doc_size);
        let mut shapes = vec![(OverlayStyle::Rubber, OverlayShape::Polyline { points: vec![a, b, d, c], closed: true })];
        if self.adjusting(env) {
            let middle = |p: (f32, f32), q: (f32, f32)| ((p.0 + q.0) / 2.0, (p.1 + q.1) / 2.0);
            shapes.extend([a, b, c, d, middle(a, b), middle(c, d), middle(a, c), middle(b, d)].map(|at| (OverlayStyle::Rubber, OverlayShape::Handle { at, kind: HandleKind::Square })));
        }
        Overlay { shapes }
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
        let align = match env.options.get("align-mode") {
            Some(gimp_engine::Value::String(m)) => m.clone(),
            _ => "none".into(),
        };
        let projective = match &mut self.perspective {
            Some(p) => match p.map(env.doc_size, (e.pos.0 as f64, e.pos.1 as f64), from, &align) {
                Some(map) => Some(map),
                None => return vec![Action::Message("The perspective cannot be inverted.".into())],
            },
            None => None,
        };
        let map = match env.options.get("align-mode") {
            _ if projective.is_some() => projective.unwrap_or(SourceMap::Offset(0, 0)),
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
        let (jitter, force) = super::options::jitter_force(env.options);
        let brush = BrushSettings { view_zoom: 1.0, fade: super::options::fade(env.options), expand: None,
            mode: super::options::paint_mode(env.options),
            dynamics: super::options::dynamics(env.options),
            mirror: Default::default(), reflect: false, jitter, force, ramp: None,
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
            hard: env.options.bool("hard") == Some(true),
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
        if self.adjusting(env) {
            self.adjust(e, env);
            return ToolOutput { overlay: Some(self.frame_overlay(env)), cursor: Some(CursorHint::Crosshair), ..Default::default() };
        }
        let actions = match e.phase {
            PointerPhase::Down if self.stroke.is_none() => self.press(e, env),
            PointerPhase::Move => self.sample(e),
            PointerPhase::Up => self.finish(),
            PointerPhase::Cancel => self.abort(),
            PointerPhase::Down | PointerPhase::Hover => vec![],
        };
        let mut overlay = self.overlay(Some(e.pos), env.query.image_key());
        overlay.shapes.extend(self.frame_overlay(env).shapes);
        ToolOutput { actions, overlay: Some(overlay), cursor: Some(CursorHint::Crosshair), ..Default::default() }
    }

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && self.stroke.is_some() {
            return ToolOutput { actions: self.abort(), consumed: true, ..Default::default() };
        }
        ToolOutput::none()
    }
}
