//! Gradient: drag from the start to the end of the gradient.
//!
//! Ported behaviour (GPL-3.0-or-later): `app/tools/gimpgradienttool.c` (a drag defines start and end, release
//! commits; the gradient is drawn in Normal mode over the selection), defaults from `gimpgradientoptions.c` (shape
//! linear, repeat none, offset 0, no reverse). Colours come from the active gradient (`FG to BG (RGB)` by default).
//!
//! The gradient stays editable after the drag, as in GIMP 3: a live preview, a handle on each end that can be dragged,
//! Enter (or leaving the tool) makes it one undo step, Escape drops it; changing an option updates the preview.
//!
//! Dithering (default on), adaptive supersampling (off; depth 3, threshold 0.2) and the three Shapeburst shapes are
//! the engine's.
//!
//! Stops on the line (`gimpgradienttool-editor.c`): a press on the line adds one, dragging moves it or a midpoint, a
//! stop dragged 30 screen pixels off the line is removed on release. The edited gradient is a copy that lives with the
//! pending gradient.
//!
//! The dialog of the editor (`gimp_gradient_tool_editor_gui`) is the tool's fields and commands: the position of the
//! selected stop or midpoint, "Stop color from FG" for a stop or an end, the blending function and coloring type of a
//! selected midpoint's segment, and "Save gradient" (a new user gradient "Custom").
//!
//! Each side of a stop can take the foreground colour or a colour type of its own, and Undo / Redo step through the
//! edits of the gradient and through drags of the line's ends (`gimpgradienttool-editor.c` keeps its own undo stack).
//!
//! *Recenter*, loading an end colour (neighbouring segment, other end, FG, BG or one of ten saved colours, then
//! blending across the range) and saving one are `gradient-editor-actions.c`; the saved colours start with GIMP's ten
//! and last for the session, as there.
//!
//! Not aligned: fixed colours come from the foreground colour (no colour dialog); no Shapeburst distance metric choice
//! (Euclidean).

use gimp_engine::command::{DistanceMetric, GradientBlendSpace, GradientOptions, GradientRepeat, GradientShape};
use gimp_engine::gradient::{EndColor, SegmentColor, SegmentType};
use gimp_engine::{Command, Gradient, Rgba, Value};

use super::options::gradient_options;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, HandleKind, Key, KeyEvent, Mods, Overlay, OverlayShape, OverlayStyle, PointerEvent,
    PointerPhase, ReleaseKind, Shortcut, Tool, ToolEnv, ToolEvent, ToolField, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const GRADIENT: &str = "gimp:gradient";

/// Shortcut from `gimpgradienttool.c` (G).
pub fn gradient_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(GRADIENT),
        label: "Gradient".into(),
        group: "Paint".into(),
        icon: "gradient".into(),
        shortcut: Some(Shortcut { key: Key::Char('g'), mods: Mods::default() }),
        options: gradient_options(),
        traits: ToolTraits::default(),
    }
}

/// The gradient being placed: the layer it is for and its two ends (image coordinates).
struct Pending {
    layer: gimp_engine::LayerId,
    start: (f32, f32),
    end: (f32, f32),
    edit: Option<Edit>,
    /// The line and the gradient as they were before each change, and the changes taken back.
    past: Vec<Snapshot>,
    future: Vec<Snapshot>,
}

#[derive(Clone, PartialEq)]
struct Snapshot {
    start: (f32, f32),
    end: (f32, f32),
    gradient: Option<Gradient>,
}

impl Pending {
    /// Remembers `before` as an undo step if something is no longer as it was; a gradient not yet copied for editing
    /// counts as unchanged.
    fn record(&mut self, before: Snapshot) {
        let gradient = self.edit.as_ref().map(|e| &e.gradient);
        if before.start != self.start || before.end != self.end || before.gradient.as_ref().zip(gradient).is_some_and(|(a, b)| a != b) {
            self.past.push(before);
            self.future.clear();
        }
    }

    /// The line as it is, with `gradient` as the gradient on it.
    fn snapshot(&self, gradient: Option<Gradient>) -> Snapshot {
        Snapshot { start: self.start, end: self.end, gradient }
    }

    /// One step back (`redo`: forward); `false` when there is none.
    fn step(&mut self, redo: bool) -> bool {
        let Some(to) = (if redo { self.future.pop() } else { self.past.pop() }) else { return false };
        let now = self.snapshot(self.edit.as_ref().map(|e| e.gradient.clone()));
        (self.start, self.end) = (to.start, to.end);
        if let (Some(edit), Some(gradient)) = (self.edit.as_mut(), to.gradient) {
            edit.gradient = gradient;
            edit.selected = None;
        }
        if redo { self.past.push(now) } else { self.future.push(now) }
        true
    }
}

/// The stops as edited on the canvas: the gradient they started from, and the copy that is drawn.
struct Edit {
    source: std::sync::Arc<Gradient>,
    gradient: Gradient,
    selected: Option<Selected>,
}

/// What the fields and commands act on.
#[derive(Clone, Copy, PartialEq)]
enum Selected {
    /// The stop between segment `i` and `i + 1`.
    Stop(usize),
    /// The midpoint of segment `i`.
    Middle(usize),
    /// An end of the line: the first (`false`) or last (`true`) colour.
    End(bool),
}

/// 漸層編輯器對一段片段的指令;不是這類指令時回 `false`。
fn range_command(g: &mut Gradient, name: &str, (first, last): (usize, usize), env: &ToolEnv) -> bool {
    let number = |prefix: &str| name.strip_prefix(prefix).and_then(|n| n.parse::<usize>().ok()).filter(|n| (2..=20).contains(n));
    match name {
        "flip" => g.flip(first, last),
        "split-midpoint" => g.split_midpoints(first, last, env.fg, env.bg),
        "redistribute" => g.redistribute(first, last),
        "recenter" => g.recenter(first, last),
        "blend-colors" => g.blend(first, last, true),
        "blend-opacity" => g.blend(first, last, false),
        _ => match (number("replicate-"), number("split-uniform-")) {
            (Some(times), _) => g.replicate(first, last, times),
            (_, Some(parts)) => g.split_uniform(first, last, parts, env.fg, env.bg),
            _ => return false,
        },
    }
    true
}

/// `gimp_gradient_editor_init`'s saved colours: black, gray, white, clear, red, yellow, green, cyan, blue, magenta.
fn default_saved_colors() -> [Rgba; 10] {
    let gray = 128.0 / 255.0;
    [[0.0, 0.0, 0.0, 1.0], [gray, gray, gray, 1.0], [1.0, 1.0, 1.0, 1.0], [0.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 1.0], [1.0, 1.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0], [0.0, 1.0, 1.0, 1.0], [0.0, 0.0, 1.0, 1.0], [1.0, 0.0, 1.0, 1.0]]
        .map(|[r, g, b, a]| Rgba { r, g, b, a })
}

/// `load-<side>-<source>`: the side and the source (`neighbor`, `other`, `fg`, `bg` or a saved colour's number).
fn load_command(g: &mut Gradient, name: &str, (first, last): (usize, usize), saved: &[Rgba; 10], env: &ToolEnv) -> bool {
    let Some((side, source)) = name.strip_prefix("load-").and_then(|n| n.split_once('-')) else { return false };
    let right = match side {
        "left" => false,
        "right" => true,
        _ => return false,
    };
    let (color, kind) = match source {
        "neighbor" => g.neighbor_end(first, last, right),
        "other" => g.other_end(first, last, right),
        "fg" => (env.fg, EndColor::Fixed),
        "bg" => (env.bg, EndColor::Fixed),
        slot => match slot.parse::<usize>().ok().and_then(|i| saved.get(i)) {
            Some(&color) => (color, EndColor::Fixed),
            None => return false,
        },
    };
    g.load_end(first, last, right, color, kind);
    true
}

/// Which side of the selected stop a command changes.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Both,
    Left,
    Right,
}

/// `color-left` / `color-right` / `stop-color` (the foreground colour) and `type-<side>-<colour type>`: the colour type
/// to set (`None` = the foreground colour, fixed) and the side.
/// `#rrggbb` 或 `#rrggbbaa`(`#` 可省略)。
fn parse_hex(text: &str) -> Option<Rgba> {
    let text = text.trim().trim_start_matches('#');
    if !matches!(text.len(), 6 | 8) || !text.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok().map(|v| f32::from(v) / 255.0);
    Some(Rgba { r: byte(0)?, g: byte(1)?, b: byte(2)?, a: if text.len() == 8 { byte(3)? } else { 1.0 } })
}

fn side_command(name: &str) -> Option<(Option<EndColor>, Side)> {
    let side = |s: &str| match s {
        "both" => Some(Side::Both),
        "left" => Some(Side::Left),
        "right" => Some(Side::Right),
        _ => None,
    };
    if name == "stop-color" {
        return Some((None, Side::Both));
    }
    if let Some(s) = name.strip_prefix("color-") {
        return Some((None, side(s)?));
    }
    let (s, kind) = name.strip_prefix("type-")?.split_once('-')?;
    let kind = match kind {
        "fixed" => EndColor::Fixed,
        "foreground" => EndColor::Foreground,
        "foreground-transparent" => EndColor::ForegroundTransparent,
        "background" => EndColor::Background,
        "background-transparent" => EndColor::BackgroundTransparent,
        _ => return None,
    };
    Some((Some(kind), side(s)?))
}

/// What a drag moves.
#[derive(Clone, Copy, PartialEq)]
enum Grab {
    Start,
    End,
    /// Between segment `i` and `i + 1`; `added`: by this press, `off`: dragged far enough to be removed.
    Stop { i: usize, added: bool, off: bool },
    Middle(usize),
}

/// Screen pixels off the line beyond which a dragged stop is torn off (`SLIDER_TEAR_DISTANCE`).
const TEAR_PX: f32 = 30.0;

/// Screen pixels around an end that grab it.
const GRAB_PX: f32 = 8.0;

pub struct GradientTool {
    info: ToolInfo,
    pending: Option<Pending>,
    grab: Option<Grab>,
    /// The gradient before the stop grabbed by this press was added.
    before_add: Option<Gradient>,
    /// The line and gradient before this press, for the undo step the drag makes.
    before_drag: Option<Snapshot>,
    /// The editor's ten saved colours.
    saved: [Rgba; 10],
}

impl GradientTool {
    pub fn new() -> Self {
        Self { info: gradient_info(), pending: None, grab: None, before_add: None, before_drag: None, saved: default_saved_colors() }
    }

    /// The line with a handle on each end, the stops and the midpoints.
    fn overlay(&self, env: &ToolEnv) -> Overlay {
        let Some(p) = &self.pending else { return Overlay::empty() };
        let mut shapes = vec![
            (OverlayStyle::Rubber, OverlayShape::Polyline { points: vec![p.start, p.end], closed: false }),
            (OverlayStyle::Rubber, OverlayShape::Handle { at: p.start, kind: HandleKind::Circle }),
            (OverlayStyle::Rubber, OverlayShape::Handle { at: p.end, kind: HandleKind::Square }),
        ];
        let handle = |at, kind| (OverlayStyle::Rubber, OverlayShape::Handle { at, kind });
        if let Some(g) = Self::drawn(p, env).filter(|_| p.start != p.end) {
            let selected = p.edit.as_ref().and_then(|e| e.selected);
            for (i, s) in g.segments.iter().enumerate() {
                if s.right - s.left > 1e-9 {
                    let kind = if selected == Some(Selected::Middle(i)) { HandleKind::Selected } else { HandleKind::Circle };
                    shapes.push(handle(at_value(p, env, s.middle), kind));
                }
                if i + 1 < g.segments.len() {
                    shapes.push(handle(at_value(p, env, s.right), if selected == Some(Selected::Stop(i)) { HandleKind::Selected } else { HandleKind::Square }));
                }
            }
        }
        Overlay { shapes }
    }

    /// The gradient being drawn: the edited copy, unless another gradient was chosen since.
    fn drawn<'a>(p: &'a Pending, env: &'a ToolEnv) -> Option<&'a Gradient> {
        let active = env.gradient?;
        Some(p.edit.as_ref().filter(|e| e.source == *active).map_or(&**active, |e| &e.gradient))
    }

    /// The copy to edit, made from the active gradient when there is none yet.
    fn edit<'a>(p: &'a mut Pending, env: &ToolEnv) -> Option<&'a mut Edit> {
        // 「Modify active gradient」開著時,內建(唯讀)的漸層不能編輯(`gimp_gradient_tool_editor_is_gradient_editable`)。
        if env.options.bool("modify-active") == Some(true) && !env.gradient.is_some_and(|g| crate::resources::writable_gradient(&g.name)) {
            return None;
        }
        let active = env.gradient?;
        if p.edit.as_ref().is_none_or(|e| e.source != *active) {
            p.edit = Some(Edit { source: active.clone(), gradient: (**active).clone(), selected: None });
        }
        p.edit.as_mut()
    }

    /// What a press on the pending gradient's line takes hold of: a stop, a midpoint, or a new stop on the line.
    fn grab_line(&mut self, pos: (f32, f32), env: &ToolEnv) -> Option<Grab> {
        let p = self.pending.as_mut()?;
        let reach = GRAB_PX * env.image_per_screen;
        let near = |a: (f32, f32)| (a.0 - pos.0).hypot(a.1 - pos.1) <= reach;
        let g = Self::drawn(p, env)?.clone();
        let stop = (0..g.segments.len() - 1).find(|&i| near(at_value(p, env, g.segments[i].right)));
        if let Some(i) = stop {
            Self::edit(p, env)?.selected = Some(Selected::Stop(i));
            return Some(Grab::Stop { i, added: false, off: false });
        }
        if let Some(i) = (0..g.segments.len()).find(|&i| near(at_value(p, env, g.segments[i].middle))) {
            Self::edit(p, env)?.selected = Some(Selected::Middle(i));
            return Some(Grab::Middle(i));
        }
        let (t, off) = project(p, pos);
        let value = value_at(env, t)?;
        if off > reach || !(0.0..=1.0).contains(&t) {
            return None;
        }
        let edit = Self::edit(p, env)?;
        self.before_add = Some(edit.gradient.clone());
        let i = edit.gradient.split_at(value, env.fg, env.bg);
        edit.selected = Some(Selected::Stop(i));
        Some(Grab::Stop { i, added: true, off: false })
    }

    fn draw_command(&self, env: &ToolEnv) -> Option<Command> {
        let p = self.pending.as_ref().filter(|p| p.start != p.end)?;
        Some(Command::Gradient {
            doc: env.doc,
            layer: p.layer,
            gradient: std::sync::Arc::new(Self::drawn(p, env)?.clone()),
            start: (p.start.0 as f64, p.start.1 as f64),
            end: (p.end.0 as f64, p.end.1 as f64),
            options: options_of(env),
            fg: env.fg,
            bg: env.bg,
            opacity: (env.options.float("opacity").unwrap_or(100.0) / 100.0) as f32,
            mode: super::options::paint_mode(env.options),
        })
    }

    /// The live preview of the gradient as it stands (nothing to show before the end is away from the start).
    fn preview(&self, env: &ToolEnv) -> ToolOutput {
        let mut actions = Vec::new();
        // 「Modify active gradient」:一次編輯做完(拖曳放開、指令、復原)就寫回作用中的漸層。
        if let Some(edit) = self.pending.as_ref().and_then(|p| p.edit.as_ref())
            && self.grab.is_none()
            && env.options.bool("modify-active") == Some(true)
            && env.gradient.is_some_and(|active| **active != edit.gradient)
        {
            actions.push(Action::ModifyGradient(Box::new(edit.gradient.clone())));
        }
        actions.push(Action::PreviewCommand { label: "Gradient".into(), command: self.draw_command(env) });
        ToolOutput {
            actions,
            overlay: Some(self.overlay(env)),
            cursor: Some(CursorHint::Crosshair),
            ..Default::default()
        }
    }

    /// Makes the gradient (Enter, or leaving the tool): one undo step.
    fn commit(&mut self, env: &ToolEnv) -> ToolOutput {
        let drawn = self.draw_command(env).is_some();
        self.pending = None;
        self.grab = None;
        let mut out = ToolOutput::none().with_overlay(Overlay::empty());
        if drawn {
            out.actions.push(Action::CommitPreview);
        }
        out
    }

    /// Drops the gradient and its preview.
    fn discard(&mut self) -> ToolOutput {
        let had = self.pending.take().is_some();
        self.grab = None;
        let mut out = ToolOutput::none().with_overlay(Overlay::empty());
        if had {
            out.actions.push(Action::PreviewCommand { label: "Gradient".into(), command: None });
        }
        out
    }
}

impl Default for GradientTool {
    fn default() -> Self {
        Self::new()
    }
}

/// Where the gradient position `value` (0..1) sits on the line (`gimp_gradient_tool_editor_update_sliders`: reverse,
/// then the offset).
fn at_value(p: &Pending, env: &ToolEnv, value: f64) -> (f32, f32) {
    let offset = env.options.float("offset").unwrap_or(0.0) / 100.0;
    let v = if env.options.bool("reverse").unwrap_or(false) { 1.0 - value } else { value };
    let t = ((1.0 - offset) * v + offset) as f32;
    (p.start.0 + (p.end.0 - p.start.0) * t, p.start.1 + (p.end.1 - p.start.1) * t)
}

/// The inverse of [`at_value`] for a parameter `t` along the line; `None` when the offset leaves no room.
fn value_at(env: &ToolEnv, t: f32) -> Option<f64> {
    let offset = env.options.float("offset").unwrap_or(0.0) / 100.0;
    if offset >= 1.0 {
        return None;
    }
    let v = ((t as f64 - offset) / (1.0 - offset)).clamp(0.0, 1.0);
    Some(if env.options.bool("reverse").unwrap_or(false) { 1.0 - v } else { v })
}

/// `pos` against the line: the parameter of its foot and its distance.
fn project(p: &Pending, pos: (f32, f32)) -> (f32, f32) {
    let d = (p.end.0 - p.start.0, p.end.1 - p.start.1);
    let len2 = (d.0 * d.0 + d.1 * d.1).max(1e-6);
    let t = ((pos.0 - p.start.0) * d.0 + (pos.1 - p.start.1) * d.1) / len2;
    (t, (pos.0 - p.start.0 - d.0 * t).hypot(pos.1 - p.start.1 - d.1 * t))
}

/// The tool options as the engine's [`GradientOptions`].
pub fn options_of(env: &ToolEnv) -> GradientOptions {
    let is = |name: &str, value: &str| matches!(env.options.get(name), Some(Value::String(s)) if s == value);
    let shape = [
        ("linear", GradientShape::Linear),
        ("bilinear", GradientShape::BiLinear),
        ("radial", GradientShape::Radial),
        ("square", GradientShape::Square),
        ("conical-symmetric", GradientShape::ConicalSymmetric),
        ("conical-asymmetric", GradientShape::ConicalAsymmetric),
        ("spiral-clockwise", GradientShape::SpiralClockwise),
        ("spiral-anticlockwise", GradientShape::SpiralAnticlockwise),
        ("shapeburst-angular", GradientShape::ShapeburstAngular),
        ("shapeburst-spherical", GradientShape::ShapeburstSpherical),
        ("shapeburst-dimpled", GradientShape::ShapeburstDimpled),
    ]
    .into_iter()
    .find(|(n, _)| is("shape", n))
    .map_or(GradientShape::Linear, |(_, s)| s);
    let repeat = [("sawtooth", GradientRepeat::Sawtooth), ("triangular", GradientRepeat::Triangular), ("truncate", GradientRepeat::Truncate)]
        .into_iter()
        .find(|(n, _)| is("repeat", n))
        .map_or(GradientRepeat::None, |(_, r)| r);
    let supersample = env.options.bool("supersample").unwrap_or(false).then(|| {
        (env.options.float("supersample-depth").unwrap_or(3.0).round() as u8, env.options.float("supersample-threshold").unwrap_or(0.2))
    });
    let blend_space = [("linear", GradientBlendSpace::Linear), ("cie-lab", GradientBlendSpace::CieLab)]
        .into_iter()
        .find(|(n, _)| is("blend-color-space", n))
        .map_or(GradientBlendSpace::Perceptual, |(_, s)| s);
    GradientOptions {
        blend_space,
        shape,
        repeat,
        reverse: env.options.bool("reverse").unwrap_or(false),
        offset: env.options.float("offset").unwrap_or(0.0),
        dither: env.options.bool("dither").unwrap_or(true),
        supersample,
        metric: if is("distance-metric", "manhattan") {
            DistanceMetric::Manhattan
        } else if is("distance-metric", "chebyshev") {
            DistanceMetric::Chebyshev
        } else {
            DistanceMetric::Euclidean
        },
    }
}

impl Tool for GradientTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    /// Leaving the tool or saving makes the gradient; anything else drops it.
    fn control(&mut self, action: ControlAction, _: ControlReason, env: &ToolEnv) -> ToolOutput {
        match action {
            ControlAction::Commit => self.commit(env),
            ControlAction::Halt => self.discard(),
        }
    }

    fn option_changed(&mut self, _: &str, _: &Value, env: &ToolEnv) -> ToolOutput {
        if self.pending.is_some() { self.preview(env) } else { ToolOutput::none() }
    }

    fn event(&mut self, e: &ToolEvent, _: &ToolEnv) -> ToolOutput {
        // The document changed under the preview (Undo, another edit): the gradient no longer fits it.
        if matches!(e, ToolEvent::DocumentChanged | ToolEvent::ActiveLayerChanged) && self.pending.is_some() {
            return self.discard();
        }
        ToolOutput::none()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => {
                let Some(layer) = env.active_layer else {
                    return ToolOutput::action(Action::Message("No active layer".into()));
                };
                self.before_drag = self.pending.as_ref().map(|p| p.snapshot(Self::drawn(p, env).cloned()));
                let reach = GRAB_PX * env.image_per_screen;
                let near = |a: (f32, f32)| (a.0 - e.pos.0).hypot(a.1 - e.pos.1) <= reach;
                // A press on the gradient in place moves an end, a stop or a midpoint, or adds a stop on the line;
                // anywhere else starts a new gradient.
                let ends = match &self.pending {
                    Some(p) if p.layer == layer && near(p.end) => Some(Grab::End),
                    Some(p) if p.layer == layer && near(p.start) => Some(Grab::Start),
                    Some(p) if p.layer == layer => self.grab_line(e.pos, env),
                    _ => None,
                };
                if let (Some(Grab::Start | Grab::End), Some(p)) = (ends, self.pending.as_mut())
                    && let Some(edit) = Self::edit(p, env)
                {
                    // `reverse` swaps which colour sits on which end of the line.
                    let reverse = env.options.bool("reverse").unwrap_or(false);
                    edit.selected = Some(Selected::End((ends == Some(Grab::End)) != reverse));
                }
                self.grab = ends.or_else(|| {
                    self.before_drag = None;
                    self.pending = Some(Pending { layer, start: e.pos, end: e.pos, edit: None, past: Vec::new(), future: Vec::new() });
                    Some(Grab::End)
                });
                self.preview(env)
            }
            PointerPhase::Move => {
                let (Some(p), Some(grab)) = (self.pending.as_mut(), self.grab) else { return ToolOutput::none() };
                let (t, off_line) = project(p, e.pos);
                let value = value_at(env, t);
                match grab {
                    Grab::Start => p.start = e.pos,
                    Grab::End => p.end = e.pos,
                    Grab::Middle(i) => {
                        if let (Some(v), Some(edit)) = (value, Self::edit(p, env)) {
                            edit.gradient.set_middle(i, v);
                        }
                    }
                    Grab::Stop { i, added, .. } => {
                        let off = off_line > TEAR_PX * e.image_per_screen;
                        if let (Some(v), Some(edit), false) = (value, Self::edit(p, env), off) {
                            edit.gradient.move_stop(i, v);
                        }
                        self.grab = Some(Grab::Stop { i, added, off });
                    }
                }
                self.preview(env)
            }
            PointerPhase::Up => {
                let Some(grab) = self.grab.take() else { return ToolOutput::none() };
                let before_add = self.before_add.take();
                if let Grab::Stop { i, added, off: true } = grab
                    && let Some(edit) = self.pending.as_mut().and_then(|p| p.edit.as_mut()) {
                        // A stop added by this very press leaves the gradient as it was.
                        match before_add.filter(|_| added) {
                            Some(g) => edit.gradient = g,
                            None => edit.gradient.remove_stop(i),
                        }
                        edit.selected = None;
                    }
                if let (Some(before), Some(p)) = (self.before_drag.take(), self.pending.as_mut()) {
                    p.record(before);
                }
                if e.release == Some(ReleaseKind::Cancel) {
                    return self.discard();
                }
                // A click without a drag draws nothing (GIMP waits for the end point).
                if self.pending.as_ref().is_some_and(|p| p.start == p.end) {
                    return self.discard();
                }
                let mut out = self.preview(env);
                // Instant mode:放開就畫上去。
                if env.options.bool("instant") == Some(true) {
                    out.actions.extend(self.commit(env).actions);
                    out.overlay = Some(Overlay::empty());
                }
                out
            }
            PointerPhase::Cancel => self.discard(),
            PointerPhase::Hover => ToolOutput { cursor: Some(CursorHint::Crosshair), ..Default::default() },
        }
    }

    fn fields(&self) -> Vec<ToolField> {
        let Some(edit) = self.pending.as_ref().and_then(|p| p.edit.as_ref()) else { return Vec::new() };
        let segments = &edit.gradient.segments;
        let field = |name, value: f64, min: f64, max: f64| vec![ToolField { name, label: "Position %", value: value * 100.0, min: min * 100.0, max: max * 100.0 }];
        match edit.selected {
            Some(Selected::Stop(i)) if i + 1 < segments.len() => field("position", segments[i].right, segments[i].left, segments[i + 1].right),
            Some(Selected::Middle(i)) if i < segments.len() => field("middle-position", segments[i].middle, segments[i].left, segments[i].right),
            _ => Vec::new(),
        }
    }

    fn set_field(&mut self, name: &str, value: f64, env: &ToolEnv) -> ToolOutput {
        let Some(p) = self.pending.as_mut() else { return ToolOutput::none() };
        let before = p.snapshot(p.edit.as_ref().map(|e| e.gradient.clone()));
        let Some(edit) = p.edit.as_mut() else { return ToolOutput::none() };
        match (name, edit.selected) {
            ("position", Some(Selected::Stop(i))) => edit.gradient.move_stop(i, value / 100.0),
            ("middle-position", Some(Selected::Middle(i))) => edit.gradient.set_middle(i, value / 100.0),
            _ => return ToolOutput::none(),
        }
        p.record(before);
        self.preview(env)
    }

    fn undo(&mut self, env: &ToolEnv) -> Option<ToolOutput> {
        self.pending.as_mut()?.step(false).then(|| self.preview(env))
    }

    fn redo(&mut self, env: &ToolEnv) -> Option<ToolOutput> {
        self.pending.as_mut()?.step(true).then(|| self.preview(env))
    }

    fn command(&mut self, name: &str, env: &ToolEnv) -> ToolOutput {
        // 顏色指令後面可以帶輸入的固定色(`color-left #rrggbb[aa]`);沒帶就取前景色。
        let (name, typed) = match name.split_once(' ') {
            Some((command, hex)) => match parse_hex(hex) {
                Some(color) => (command, Some(color)),
                None => return ToolOutput::none(),
            },
            None => (name, None),
        };
        let picked = typed.unwrap_or(env.fg);
        let Some(p) = self.pending.as_mut() else { return ToolOutput::none() };
        if name == "save-gradient" {
            let Some(g) = Self::drawn(p, env) else { return ToolOutput::none() };
            return ToolOutput::action(Action::SaveGradient(Box::new(g.clone())));
        }
        let before = p.snapshot(p.edit.as_ref().map(|e| e.gradient.clone()));
        let Some(edit) = p.edit.as_mut() else { return ToolOutput::none() };
        // 整段的操作:選了中點就只做那個片段,否則整條(GIMP 的「選取全部」)。
        let (first, last) = match edit.selected {
            Some(Selected::Middle(i)) => (i, i),
            _ => (0, edit.gradient.segments.len() - 1),
        };
        if let Some((side, slot)) = name.strip_prefix("save-").and_then(|n| n.split_once('-')) {
            let segment = &edit.gradient.segments[if side == "right" { last } else { first }];
            let color = if side == "right" { segment.right_color } else { segment.left_color };
            if let Some(to) = slot.parse::<usize>().ok().and_then(|i| self.saved.get_mut(i)) {
                *to = color;
            }
            return ToolOutput::none();
        }
        if range_command(&mut edit.gradient, name, (first, last), env) || load_command(&mut edit.gradient, name, (first, last), &self.saved, env) {
            // 片段的編號可能變了。
            edit.selected = None;
            p.record(before);
            return self.preview(env);
        }
        match edit.selected {
            Some(Selected::Stop(i)) if name == "stop-color" => edit.gradient.set_stop_color(i, picked),
            // An end has one side only.
            Some(selected @ (Selected::Stop(_) | Selected::End(_))) => {
                let Some((what, side)) = side_command(name) else { return ToolOutput::none() };
                let last = edit.gradient.segments.len() - 1;
                // (segment, its right end) for each side the command names.
                let ends = match selected {
                    Selected::Stop(i) if i < last => [(side != Side::Right).then_some((i, true)), (side != Side::Left).then_some((i + 1, false))],
                    Selected::End(end) => [Some((if end { last } else { 0 }, end)), None],
                    _ => return ToolOutput::none(),
                };
                for (i, right) in ends.into_iter().flatten() {
                    let s = &mut edit.gradient.segments[i];
                    let (color, kind) = if right { (&mut s.right_color, &mut s.right_type) } else { (&mut s.left_color, &mut s.left_type) };
                    match what {
                        Some(to) => *kind = to,
                        None => (*color, *kind) = (picked, EndColor::Fixed),
                    }
                }
            }
            Some(Selected::Middle(i)) if i < edit.gradient.segments.len() => {
                let s = &mut edit.gradient.segments[i];
                match name {
                    "blend-linear" => s.kind = SegmentType::Linear,
                    "blend-curved" => s.kind = SegmentType::Curved,
                    "blend-sine" => s.kind = SegmentType::Sine,
                    "blend-sphere-increasing" => s.kind = SegmentType::SphereIncreasing,
                    "blend-sphere-decreasing" => s.kind = SegmentType::SphereDecreasing,
                    "blend-step" => s.kind = SegmentType::Step,
                    "color-rgb" => s.color = SegmentColor::Rgb,
                    "color-hsv-ccw" => s.color = SegmentColor::HsvCcw,
                    "color-hsv-cw" => s.color = SegmentColor::HsvCw,
                    _ => return ToolOutput::none(),
                }
            }
            _ => return ToolOutput::none(),
        }
        p.record(before);
        self.preview(env)
    }

    fn pending(&self, _env: &ToolEnv) -> bool {
        self.pending.is_some()
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if !e.pressed || self.pending.is_none() {
            return ToolOutput::none();
        }
        match e.key {
            Key::Enter => self.commit(env).consumed(),
            Key::Escape => self.discard().consumed(),
            _ => ToolOutput::none(),
        }
    }
}

#[cfg(test)]
mod hex_tests {
    use super::parse_hex;

    #[test]
    fn typed_stop_colours_are_hex_with_optional_alpha() {
        let c = parse_hex("#ff000080").unwrap();
        assert_eq!((c.r, c.g, c.b, (c.a * 255.0).round()), (1.0, 0.0, 0.0, 128.0));
        assert_eq!(parse_hex("00ff00").unwrap().a, 1.0);
        assert!(parse_hex("#12345").is_none() && parse_hex("zzzzzz").is_none());
    }
}

#[cfg(test)]
mod undo_tests {
    use super::*;

    #[test]
    fn moving_an_end_can_be_undone_and_redone() {
        let mut p = Pending { layer: gimp_engine::LayerId(1), start: (0.0, 0.0), end: (10.0, 0.0), edit: None, past: Vec::new(), future: Vec::new() };
        // 按了端點沒有移動:不留步驟。
        p.record(p.snapshot(None));
        assert!(!p.step(false));
        let before = p.snapshot(None);
        p.end = (10.0, 5.0);
        p.record(before);
        assert!(p.step(false) && p.end == (10.0, 0.0));
        assert!(p.step(true) && p.end == (10.0, 5.0));
        assert!(!p.step(true));
    }
}
