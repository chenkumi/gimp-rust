//! Crop: crops the image to a frame that starts as the selection's bounds. The frame is made with the select tools; the
//! crop tool shows it with eight handles, darkens what will be cut off, and lets it be adjusted before cropping.
//!
//! Ported behaviour (GPL-3.0-or-later): `app/core/gimpimage-crop.c` (the engine's `Command::Crop`), `gimpcropoptions.c`
//! (`delete-pixels` FALSE; `highlight` TRUE with `highlight-opacity` 0.5, the darkened area; `layer-only` with `fill-type`) and `gimpcroptool.c`
//! `gimp_crop_tool_commit` (shortcut Shift+C; "Click or press Enter to crop"); `gimptoolrectangle.c` for the handles:
//! the eight handles and the sides resize, dragging inside moves, `PIXEL_BORDER` precision (every side is a pixel
//! border), the frame is kept inside the image, sides may cross (the frame flips).
//!
//! Not aligned, on purpose: GIMP's tool starts from its own drag-drawn rectangle; here the frame starts from the
//! selection's bounds (as *Image > Crop to Selection* does), so the select tools' options apply. Adjusting the frame does
//! not change the selection (it follows the crop). Leaving the tool does not crop (a selection is always there, GIMP's
//! pending rectangle is not); Esc puts the frame back on the selection.
//!
//! "Allow growing" (`gimp_crop_tool_get_constraint`: no constraint instead of the image), the fixed rule
//! (`gimp_tool_rectangle_apply_fixed_rule`, applied to the frame and while dragging) and the composition guides
//! (`gimpcanvasrectangleguides.c`) are ported. A fixed width / height is centred on the frame's centre; a side handle with
//! a fixed aspect ratio grows the other direction on both sides. "Selected layers only" resizes the
//! selected raster layers to the frame, "Fill with" (only there, as GIMP) fills what is new; its pattern and middle gray
//! are missing, and the frame is still limited to the image, not to the drawable. Missing: the "Number of lines" /
//! "Line spacing" guides (GIMP offers them for the rectangle but draws nothing).

use gimp_engine::{Command, Point, Rect, Rgba, Size, Value};

use super::options::crop_options;
use super::select::auto_shrink;
use crate::tool::guides::SnapBox;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, HandleKind, Key, KeyEvent, Mods, Overlay, OverlayShape, OverlayStyle,
    PointerEvent, PointerPhase, Shortcut, Tool, ToolEnv, ToolEvent, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const CROP: &str = "gimp:crop";

/// How close (screen pixels) a press has to be to a side or corner to grab it.
const REACH: f32 = 8.0;

pub fn crop_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(CROP),
        label: "Crop".into(),
        group: "Transform".into(),
        icon: "crop".into(),
        shortcut: Some(Shortcut { key: Key::Char('c'), mods: Mods { shift: true, ..Default::default() } }),
        options: crop_options(),
        // The frame follows the selection, so a changed selection is not a reason to stop.
        traits: ToolTraits { preserve: true, ..Default::default() },
    }
}

/// `[x0, y0, x1, y1]` in pixel borders.
pub(crate) type Sides = [i32; 4];

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Grab {
    /// Outside the frame: not ours.
    None,
    Move,
    /// A side or corner: each axis -1 (low side), 0 (not this axis) or 1 (high side).
    Resize(i8, i8),
}

struct Drag {
    grab: Grab,
    start: (f32, f32),
    from: Sides,
    moved: bool,
}

pub struct CropTool {
    info: ToolInfo,
    /// The frame: the selection's bounds, or what the user made of them.
    frame: Option<Sides>,
    /// The selection bounds the frame was taken from (`Some(None)`: there was no selection). A different selection takes
    /// a new frame; the same one keeps what the user adjusted. (`ToolEnv::selection_gen` is not updated by the session.)
    seeded: Option<Option<Rect>>,
    drag: Option<Drag>,
    /// A crop was sent at this document revision and has not shown up yet. The frame is closed meanwhile and stays
    /// closed afterwards: the selection that follows the crop is not a new selection to frame.
    cropping: Option<u64>,
}

pub(crate) fn border(v: f32) -> i32 {
    v.round() as i32
}

/// What a press at `pos` takes hold of on a normalized frame (`gimptoolrectangle.c`): a corner or side within reach,
/// the inside, or nothing.
pub(crate) fn grab_sides([x0, y0, x1, y1]: Sides, pos: (f32, f32), per_screen: f32) -> Grab {
    let r = REACH * per_screen;
    let near = |v: f32, a: i32, b: i32| {
        let (da, db) = ((v - a as f32).abs(), (v - b as f32).abs());
        if da.min(db) > r {
            0
        } else if da <= db {
            -1
        } else {
            1
        }
    };
    if !(pos.0 >= x0 as f32 - r && pos.0 <= x1 as f32 + r && pos.1 >= y0 as f32 - r && pos.1 <= y1 as f32 + r) {
        return Grab::None;
    }
    let (hx, hy) = (near(pos.0, x0, x1), near(pos.1, y0, y1));
    if hx != 0 || hy != 0 { Grab::Resize(hx, hy) } else { Grab::Move }
}

/// `gimptoolrectangle.c` 的吸附位移:搬動整個框吸附它的邊與中心,拖邊角吸附那個角(指標按下時離角有一段距離)。
pub(crate) fn frame_snap_box(from: Sides, grab: Grab, start: (f32, f32)) -> Option<SnapBox> {
    let [x0, y0, x1, y1] = normalized(from);
    let off = |side: i8, low: i32, high: i32, at: f32| match side {
        -1 => low as f64 - at as f64,
        1 => high as f64 - at as f64,
        _ => 0.0,
    };
    match grab {
        Grab::None => None,
        Grab::Move => Some(SnapBox { dx: off(-1, x0, x1, start.0), dy: off(-1, y0, y1, start.1), w: (x1 - x0) as f64, h: (y1 - y0) as f64 }),
        Grab::Resize(hx, hy) => Some(SnapBox { dx: off(hx, x0, x1, start.0), dy: off(hy, y0, y1, start.1), w: 0.0, h: 0.0 }),
    }
}

/// The frame after dragging what was grabbed by `(dx, dy)`; sides may cross (normalize afterwards).
pub(crate) fn adjusted(from: Sides, grab: Grab, dx: i32, dy: i32) -> Sides {
    let mut s = from;
    match grab {
        Grab::Move => s = [s[0] + dx, s[1] + dy, s[2] + dx, s[3] + dy],
        Grab::Resize(hx, hy) => {
            match hx {
                -1 => s[0] += dx,
                1 => s[2] += dx,
                _ => {}
            }
            match hy {
                -1 => s[1] += dy,
                1 => s[3] += dy,
                _ => {}
            }
        }
        Grab::None => {}
    }
    s
}

/// The composition guides of `gimpcanvasrectangleguides.c`, as line segments.
pub(crate) fn guide_lines(kind: &str, x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<((f32, f32), (f32, f32))> {
    let (w, h) = (x1 - x0, y1 - y0);
    // Fractions of the width / height at which a vertical / horizontal line is drawn.
    let golden = 1.0 / (3.0 + 5.0f32.sqrt()) * 2.0;
    let at: Vec<f32> = match kind {
        "center-lines" => vec![0.5],
        "thirds" => vec![1.0 / 3.0, 2.0 / 3.0],
        "fifths" => (1..5).map(|i| i as f32 / 5.0).collect(),
        "golden" => vec![1.0 - golden, golden],
        // GIMP's rectangle always draws four (`gimp_tool_rectangle_update_int_rect`), the first on the frame's edge.
        "n-lines" => (0..4).map(|i| i as f32 / 4.0).collect(),
        "diagonals" => {
            let side = w.min(h);
            return vec![
                ((x0, y0), (x0 + side, y0 + side)),
                ((x1, y0), (x1 - side, y0 + side)),
                ((x0, y1), (x0 + side, y1 - side)),
                ((x1, y1), (x1 - side, y1 - side)),
            ];
        }
        _ => vec![],
    };
    at.iter()
        .flat_map(|t| [((x0, y0 + t * h), (x1, y0 + t * h)), ((x0 + t * w, y0), (x0 + t * w, y1))])
        .collect()
}

/// The eight handles of a frame.
pub(crate) fn handles([x0, y0, x1, y1]: Sides) -> impl Iterator<Item = (OverlayStyle, OverlayShape)> {
    let (x0, y0, x1, y1) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
    let (mx, my) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    [(x0, y0), (mx, y0), (x1, y0), (x0, my), (x1, my), (x0, y1), (mx, y1), (x1, y1)]
        .into_iter()
        .map(|at| (OverlayStyle::Handle, OverlayShape::Handle { at, kind: HandleKind::Square }))
}

pub(crate) fn normalized([x0, y0, x1, y1]: Sides) -> Sides {
    [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
}

pub(crate) fn sides_of(b: Rect) -> Sides {
    [b.x, b.y, b.x + b.w as i32, b.y + b.h as i32]
}

impl CropTool {
    pub fn new() -> Self {
        Self { info: crop_info(), frame: None, seeded: None, drag: None, cropping: None }
    }

    /// What the frame is constrained to (`gimp_crop_tool_update_option_defaults`): the image, or with "Crop selected
    /// layers only" the active layer.
    fn bounds(env: &ToolEnv) -> Sides {
        let layer = env.options.bool("layer-only").unwrap_or(false).then(|| env.layers.iter().find(|l| Some(l.id) == env.active_layer)).flatten();
        layer.map_or([0, 0, env.doc_size.w as i32, env.doc_size.h as i32], |l| {
            [l.offset.x, l.offset.y, l.offset.x + l.size.w as i32, l.offset.y + l.size.h as i32]
        })
    }

    fn clamp(env: &ToolEnv, x: i32, y: i32) -> (i32, i32) {
        let [x0, y0, x1, y1] = Self::bounds(env);
        (x.clamp(x0, x1), y.clamp(y0, y1))
    }

    fn grab_at(&self, pos: (f32, f32), per_screen: f32) -> Grab {
        self.frame.map_or(Grab::None, |f| grab_sides(normalized(f), pos, per_screen))
    }

    fn growing(env: &ToolEnv) -> bool {
        env.options.bool("allow-growing").unwrap_or(false)
    }

    /// The fixed rule, then the constraint to the image (unless growing is allowed).
    fn constrained(sides: Sides, grab: Grab, env: &ToolEnv) -> Sides {
        let s = normalized(sides);
        let (mut w, mut h) = ((s[2] - s[0]) as f32, (s[3] - s[1]) as f32);
        let option = |name: &str, default: f64| env.options.float(name).unwrap_or(default) as f32;
        let rule = match (env.options.bool("fixed-rule-active"), env.options.get("fixed-rule")) {
            (Some(true), Some(Value::String(r))) => r.as_str(),
            _ => "",
        };
        // Which side of each axis stays: -1 the high one moves, 1 the low one moves, 0 neither (grow about the centre).
        let (mut hx, mut hy) = match grab {
            Grab::Resize(x, y) => (x, y),
            _ => (0, 0),
        };
        let aspect = (option("aspect-numerator", 1.0) / option("aspect-denominator", 1.0))
            .clamp(1.0 / env.doc_size.h.max(1) as f32, env.doc_size.w.max(1) as f32);
        match rule {
            "aspect" if w > 0.0 || h > 0.0 => {
                // A side handle drives its own direction; otherwise the side that is too short grows.
                if (hx != 0 && hy == 0) || (!(hx == 0 && hy != 0) && w > h * aspect) {
                    h = w / aspect;
                } else {
                    w = h * aspect;
                }
            }
            "width" => (w, hx) = (option("fixed-width", 100.0), 0),
            "height" => (h, hy) = (option("fixed-height", 100.0), 0),
            "size" => (w, h, hx, hy) = (option("fixed-width", 100.0), option("fixed-height", 100.0), 0, 0),
            _ => {}
        }
        let [left, top, right, bottom] = Self::bounds(env);
        let (dw, dh) = ((right - left) as f32, (bottom - top) as f32);
        if !Self::growing(env) {
            if rule == "aspect" && (w > dw || h > dh) {
                let k = (dw / w).min(dh / h);
                (w, h) = (w * k, h * k);
            }
            (w, h) = (w.min(dw), h.min(dh));
        }
        let place = |lo: i32, hi: i32, len: f32, grabbed: i8, (min, limit): (i32, i32)| {
            let len = border(len);
            let mut at = match grabbed {
                -1 => hi - len,
                1 => lo,
                _ => border((lo + hi) as f32 / 2.0 - len as f32 / 2.0),
            };
            if !Self::growing(env) {
                at = at.clamp(min, (limit - len).max(min));
            }
            (at, at + len)
        };
        let (x0, x1) = place(s[0], s[2], w, hx, (left, right));
        let (y0, y1) = place(s[1], s[3], h, hy, (top, bottom));
        [x0, y0, x1, y1]
    }

    fn sides_for(d: &Drag, pos: (f32, f32), env: &ToolEnv) -> Sides {
        let (dx, dy) = (border(pos.0) - border(d.start.0), border(pos.1) - border(d.start.1));
        let [x0, y0, x1, y1] = d.from;
        match d.grab {
            Grab::Move => {
                let (w, h) = (x1 - x0, y1 - y0);
                let (mut nx, mut ny) = (x0 + dx, y0 + dy);
                if !Self::growing(env) {
                    let [left, top, right, bottom] = Self::bounds(env);
                    nx = nx.clamp(left, (right - w).max(left));
                    ny = ny.clamp(top, (bottom - h).max(top));
                }
                [nx, ny, nx + w, ny + h]
            }
            Grab::Resize(..) => {
                let mut s = adjusted(d.from, d.grab, dx, dy);
                if !Self::growing(env) {
                    let (a, b) = (Self::clamp(env, s[0], s[1]), Self::clamp(env, s[2], s[3]));
                    s = [a.0, a.1, b.0, b.1];
                }
                // Once the sides crossed, the dragged side is the other one.
                let grab = match d.grab {
                    Grab::Resize(x, y) => Grab::Resize(if s[0] > s[2] { -x } else { x }, if s[1] > s[3] { -y } else { y }),
                    g => g,
                };
                Self::constrained(s, grab, env)
            }
            Grab::None => d.from,
        }
    }

    fn overlay(&self, env: &ToolEnv) -> Overlay {
        let Some(s) = self.frame.map(normalized) else { return Overlay::empty() };
        let (x0, y0, x1, y1) = (s[0] as f32, s[1] as f32, s[2] as f32, s[3] as f32);
        let mut shapes = vec![(OverlayStyle::Rubber, OverlayShape::Rect { from: (x0, y0), to: (x1, y1) })];
        if env.options.bool("highlight").unwrap_or(true) {
            shapes.insert(0, (OverlayStyle::Guide, OverlayShape::Shade { keep: ((x0, y0), (x1, y1)), opacity: env.options.float("highlight-opacity").unwrap_or(0.5) as f32 }));
        }
        if let Some(Value::String(kind)) = env.options.get("guide") {
            shapes.extend(guide_lines(kind, x0, y0, x1, y1).into_iter().map(|(a, b)| {
                (OverlayStyle::Guide, OverlayShape::Polyline { points: vec![a, b], closed: false })
            }));
        }
        shapes.extend(handles(s));
        Overlay { shapes }
    }

    fn shown(&self, env: &ToolEnv) -> ToolOutput {
        ToolOutput { overlay: Some(self.overlay(env)), cursor: Some(CursorHint::Crosshair), ..Default::default() }
    }

    /// Takes a new frame from the selection when the selection is not the one the frame came from.
    fn sync(&mut self, env: &ToolEnv) -> ToolOutput {
        if let Some(at) = self.cropping {
            // Wait for the crop; once the document moved on, the selection it left is taken as it is, without a frame.
            if env.in_flight == 0 && env.revision != at {
                self.cropping = None;
                self.seeded = Some(env.selection_bounds);
            }
            return ToolOutput::none();
        }
        if self.drag.is_some() || self.seeded == Some(env.selection_bounds) {
            return ToolOutput::none();
        }
        self.seeded = Some(env.selection_bounds);
        self.frame = env.selection_bounds.filter(|b| b.w > 0 && b.h > 0).map(|b| Self::constrained(sides_of(b), Grab::None, env));
        self.shown(env)
    }

    /// Puts the frame back on the selection.
    fn reset(&mut self, env: &ToolEnv) -> ToolOutput {
        self.seeded = None;
        self.drag = None;
        self.sync(env)
    }

    /// `gimp_crop_tool_commit`: a frame with a width and a height crops the image.
    fn commit(&mut self, env: &ToolEnv) -> ToolOutput {
        let Some(s) = self.frame.map(normalized) else {
            return ToolOutput::action(Action::Message("There is no selection to crop.".into()));
        };
        let (w, h) = (s[2] - s[0], s[3] - s[1]);
        if w <= 0 || h <= 0 {
            return ToolOutput::action(Action::Message("The crop frame is empty.".into()));
        }
        let rect = Rect::new(s[0], s[1], w as u32, h as u32);
        if env.options.bool("layer-only").unwrap_or(false) {
            return self.commit_layers(rect, env);
        }
        let delete_pixels = matches!(env.options.get("delete-pixels"), Some(Value::Bool(true)));
        let label = if delete_pixels { "Crop Image" } else { "Resize Image" };
        // The frame closes with the crop.
        self.frame = None;
        self.drag = None;
        self.cropping = Some(env.revision);
        ToolOutput {
            actions: vec![Action::Task { label: label.into(), command: Command::Crop { doc: env.doc, rect, delete_pixels } }],
            overlay: Some(Overlay::empty()),
            ..Default::default()
        }
    }
}

impl CropTool {
    /// `gimp_crop_tool_commit` with `layer-only`: the selected layers become the frame (`gimp_item_resize`).
    fn commit_layers(&mut self, rect: Rect, env: &ToolEnv) -> ToolOutput {
        let selected: Vec<_> = env.layers.iter().filter(|l| l.selected || l.active).collect();
        if selected.is_empty() {
            return ToolOutput::action(Action::Message("There are no selected layers to crop.".into()));
        }
        if selected.iter().all(|l| l.locked) {
            return ToolOutput::action(Action::Message("All selected layers' pixels are locked.".into()));
        }
        let fill = match env.options.get("fill-type") {
            Some(Value::String(f)) if f == "foreground" => Some(env.fg),
            Some(Value::String(f)) if f == "background" => Some(env.bg),
            Some(Value::String(f)) if f == "white" => Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
            _ => None,
        };
        let label = if selected.len() == 1 { "Resize Layer".to_owned() } else { format!("Resize {} layers", selected.len()) };
        let mut actions = vec![Action::BeginTransaction { label }];
        let mut text_layers = false;
        for l in selected.iter().filter(|l| !l.locked) {
            // Non-raster layers are left alone.
            if l.text.is_some() {
                text_layers = true;
                continue;
            }
            let smaller = l.size.w < rect.w || l.size.h < rect.h;
            if Self::growing(env) && smaller && fill.is_none() && !l.has_alpha {
                actions.push(Action::TxExecute(Command::AddAlphaChannel { doc: env.doc, layer: l.id }));
            }
            let size = Size { w: rect.w, h: rect.h };
            let offset = Point { x: l.offset.x - rect.x, y: l.offset.y - rect.y };
            actions.push(Action::TxExecute(Command::ResizeLayer { doc: env.doc, layer: l.id, size, offset, fill }));
        }
        actions.push(Action::CommitTransaction);
        if text_layers {
            actions.push(Action::Message("Non-raster layers must be rasterized (Layer > Rasterize).".into()));
        }
        ToolOutput { actions, ..Default::default() }
    }
}

impl Default for CropTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for CropTool {
    fn snap_box(&self) -> Option<SnapBox> {
        self.drag.as_ref().and_then(|d| frame_snap_box(d.from, d.grab, d.start))
    }

    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn busy(&self) -> bool {
        self.drag.is_some()
    }

    fn activate(&mut self, env: &ToolEnv) -> ToolOutput {
        self.cropping = None;
        self.reset(env)
    }

    fn control(&mut self, action: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        self.drag = None;
        match action {
            // Nothing is pending: the selection stays what it is.
            ControlAction::Commit => ToolOutput::none(),
            ControlAction::Halt => {
                self.frame = None;
                self.seeded = None;
                ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() }
            }
        }
    }

    fn option_changed(&mut self, _: &str, _: &Value, env: &ToolEnv) -> ToolOutput {
        let Some(f) = self.frame else { return ToolOutput::none() };
        self.frame = Some(Self::constrained(f, Grab::None, env));
        self.shown(env)
    }

    fn refresh(&mut self, env: &ToolEnv) -> ToolOutput {
        self.sync(env)
    }

    /// "Auto shrink" (`gimp_tool_rectangle_auto_shrink`): the frame closes in on what it holds, in the active layer or,
    /// with "Shrink merged", in the image as shown.
    fn command(&mut self, name: &str, env: &ToolEnv) -> ToolOutput {
        let merged = env.options.bool("shrink-merged").unwrap_or(false);
        let (true, Some(frame)) = (name == "auto-shrink", self.frame) else { return ToolOutput::none() };
        let Some((pixels, at)) = env.active_layer.and_then(|l| env.query.source_handle(l)).and_then(|h| (h.read)(merged)) else {
            return ToolOutput::none();
        };
        let [x0, y0, x1, y1] = normalized(frame);
        let rect = Rect::new(x0 - at.x, y0 - at.y, (x1 - x0) as u32, (y1 - y0) as u32);
        let Some(r) = auto_shrink(&pixels.data, pixels.size.w as i32, pixels.size.h as i32, rect) else { return ToolOutput::none() };
        self.frame = Some(sides_of(Rect::new(r.x + at.x, r.y + at.y, r.w, r.h)));
        self.shown(env)
    }

    fn event(&mut self, e: &ToolEvent, env: &ToolEnv) -> ToolOutput {
        if matches!(e, ToolEvent::ActionFailed { .. }) && self.cropping.take().is_some() {
            // The crop did not happen: the frame comes back.
            self.seeded = None;
        }
        self.sync(env)
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => {
                if self.frame.is_none() {
                    return ToolOutput::action(Action::Message("There is no selection to crop.".into()));
                }
                let grab = self.grab_at(e.pos, e.image_per_screen);
                let from = self.frame.map(normalized).unwrap_or([0; 4]);
                self.drag = (grab != Grab::None).then_some(Drag { grab, start: e.pos, from, moved: false });
                ToolOutput::none()
            }
            PointerPhase::Move | PointerPhase::Up => {
                let Some(d) = &mut self.drag else { return ToolOutput::none() };
                if (border(e.pos.0), border(e.pos.1)) != (border(d.start.0), border(d.start.1)) {
                    d.moved = true;
                }
                let d = self.drag.as_ref().expect("checked");
                let (grab, moved) = (d.grab, d.moved);
                if moved {
                    self.frame = Some(Self::sides_for(d, e.pos, env));
                }
                if e.phase == PointerPhase::Up {
                    self.drag = None;
                    // A click on the inside confirms; on a handle it does nothing.
                    if !moved && grab == Grab::Move {
                        return self.commit(env);
                    }
                }
                self.shown(env)
            }
            PointerPhase::Cancel => {
                let Some(d) = self.drag.take() else { return ToolOutput::none() };
                self.frame = Some(d.from);
                self.shown(env)
            }
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    fn pending(&self, _env: &ToolEnv) -> bool {
        self.frame.is_some()
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if !e.pressed || self.frame.is_none() {
            return ToolOutput::none();
        }
        match e.key {
            Key::Enter => ToolOutput { consumed: true, ..self.commit(env) },
            Key::Escape => {
                let changed = self.frame.map(normalized) != env.selection_bounds.map(sides_of);
                let out = self.reset(env);
                ToolOutput { consumed: changed, ..out }
            }
            _ => ToolOutput::none(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_are_normalized_so_a_frame_can_be_flipped() {
        assert_eq!(normalized([10, 20, 3, 4]), [3, 4, 10, 20]);
    }
}
