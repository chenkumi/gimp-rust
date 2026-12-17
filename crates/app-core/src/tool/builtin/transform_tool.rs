//! Rotate and Scale: drag on the canvas, Enter applies, Escape resets; switching tools applies (GIMP). The handles show
//! as soon as the tool is selected (GIMP waits for a click on the canvas).
//!
//! Ported behaviour (GPL-3.0-or-later): `app/tools/gimptransformgridtool.c` (`_control`: commit / halt),
//! `app/display/gimptooltransformgrid.c` `gimp_tool_transform_grid_motion` (rotation follows the pointer around the
//! pivot, 15° steps when constrained; the pivot can be dragged, the angle then turns around the new one; a corner keeps the opposite corner, with "keep aspect" it moves along the
//! diagonal; a side with "keep aspect" scales both axes about the opposite side), `gimptransformgridoptions.c`
//! (constrain-scale on, constrain-rotate off; Ctrl toggles), `gimptransformoptions.c` (linear interpolation).
//!
//! The typed values follow `gimprotatetool.c` `gimp_rotate_tool_dialog` (angle -180..180, centre) and
//! `gimpscaletool.c` `gimp_scale_tool_size_notify` (width / height from the top left corner, linked when keeping the
//! aspect). Away from the handles a scale drag takes the nearest corner (`gimp_tool_transform_get_area_handle`).
//!
//! Not aligned: only the active layer (a selection floats first, as in GIMP, see `gimp-engine-mem/src/float.rs`); the values
//! sit in the option bar, without units, percentages or a pivot selector; no scale from the pivot, clipping modes,
//! guides or pivot snapping.

use gimp_engine::{Affine, Command, Interpolation, LayerId, Rect, Value};

use super::options::transform_options;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, HandleKind, Key, KeyEvent, Mods, Overlay, OverlayShape,
    OverlayStyle, PointerEvent, PointerPhase, Shortcut, Tool, ToolEnv, ToolField, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const ROTATE: &str = "gimp:rotate";
pub const SCALE: &str = "gimp:scale";

/// How close (screen pixels) a press has to be to grab a handle.
const HANDLE_REACH: f32 = 8.0;

fn info(id: &str, label: &str, icon: &str, key: char, rotate: bool) -> ToolInfo {
    ToolInfo {
        id: ToolId::new(id),
        label: label.into(),
        group: "Transform".into(),
        icon: icon.into(),
        shortcut: Some(Shortcut { key: Key::Char(key), mods: Mods { shift: true, ..Default::default() } }),
        options: transform_options(rotate),
        traits: ToolTraits::default(),
    }
}

/// Shortcut from `gimprotatetool.c` (Shift+R).
pub fn rotate_info() -> ToolInfo {
    info(ROTATE, "Rotate", "rotate", 'r', true)
}

/// Shortcut from `gimpscaletool.c` (Shift+S).
pub fn scale_info() -> ToolInfo {
    info(SCALE, "Scale", "scale", 's', false)
}

/// Where the transformation stands: an angle in degrees around a pivot, or the rectangle `[x0, y0, x1, y1]` the area
/// is scaled to.
#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Rotate { angle: f32, pivot: (f32, f32) },
    Scale([f32; 4]),
}

#[derive(Clone, Copy)]
struct Drag {
    start: (f32, f32),
    from: State,
    /// Scale: the grabbed handle, each axis -1, 0 or 1 (`(0, 0)` moves). Rotate: `Some` drags the pivot, `None`
    /// turns.
    handle: Option<(i8, i8)>,
}

struct Pending {
    layer: LayerId,
    /// What is transformed, in document coordinates.
    area: Rect,
    /// The document revision the area was read at.
    revision: u64,
    state: State,
    drag: Option<Drag>,
    interpolation: Interpolation,
}

impl Pending {
    fn corners(area: Rect) -> [f32; 4] {
        [area.x as f32, area.y as f32, (area.x + area.w as i32) as f32, (area.y + area.h as i32) as f32]
    }

    fn matrix(&self) -> Affine {
        match self.state {
            State::Rotate { angle, pivot: (cx, cy) } => {
                let (sin, cos) = angle.to_radians().sin_cos();
                [cos, sin, -sin, cos, cx - cos * cx + sin * cy, cy - sin * cx - cos * cy]
            }
            State::Scale([x0, y0, x1, y1]) => {
                let [ax, ay, bx, by] = Self::corners(self.area);
                let (sx, sy) = ((x1 - x0) / (bx - ax), (y1 - y0) / (by - ay));
                [sx, 0.0, 0.0, sy, x0 - sx * ax, y0 - sy * ay]
            }
        }
    }

    /// Whether applying would change anything.
    fn changed(&self) -> bool {
        self.matrix() != [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
    }

    fn preview(&self) -> Action {
        Action::PreviewTransform(Some((self.layer, self.matrix(), self.interpolation)))
    }

    fn overlay(&self) -> Overlay {
        let m = self.matrix();
        let at = |x: f32, y: f32| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        let [x0, y0, x1, y1] = Self::corners(self.area);
        let points = vec![at(x0, y0), at(x1, y0), at(x1, y1), at(x0, y1)];
        let mut shapes = vec![(OverlayStyle::Guide, OverlayShape::Polyline { points, closed: true })];
        match self.state {
            State::Rotate { pivot, .. } => shapes.push((OverlayStyle::Handle, OverlayShape::Crosshair { at: pivot })),
            State::Scale(r) => shapes.extend(handles().map(|h| {
                (OverlayStyle::Handle, OverlayShape::Handle { at: handle_at(r, h), kind: HandleKind::Square })
            })),
        }
        Overlay { shapes }
    }
}

fn handles() -> impl Iterator<Item = (i8, i8)> {
    (-1..=1).flat_map(|y| (-1..=1).map(move |x| (x, y)))
}

fn handle_at([x0, y0, x1, y1]: [f32; 4], (hx, hy): (i8, i8)) -> (f32, f32) {
    let pick = |h: i8, a: f32, b: f32| match h {
        -1 => a,
        1 => b,
        _ => (a + b) / 2.0,
    };
    (pick(hx, x0, x1), pick(hy, y0, y1))
}

/// The rectangle after dragging `handle` of `from` by `d`.
fn scaled(from: [f32; 4], handle: (i8, i8), d: (f32, f32), keep_aspect: bool) -> [f32; 4] {
    let [x0, y0, x1, y1] = from;
    let (hx, hy) = handle;
    let (w, h) = (x1 - x0, y1 - y0);
    let mut r = from;
    if hx == 0 && hy == 0 {
        return [x0 + d.0, y0 + d.1, x1 + d.0, y1 + d.1];
    }
    if keep_aspect {
        // The fixed point: the opposite corner, or the middle of the opposite side.
        let fixed = handle_at(from, (-hx, -hy));
        let held = handle_at(from, handle);
        let diagonal = (held.0 - fixed.0, held.1 - fixed.1);
        let factor = 1.0 + (d.0 * diagonal.0 + d.1 * diagonal.1) / (diagonal.0 * diagonal.0 + diagonal.1 * diagonal.1);
        // Neither side may vanish.
        let least = (1.0 / w.abs()).max(1.0 / h.abs());
        let factor = if factor.abs() < least { least.copysign(factor) } else { factor };
        let map = |v: f32, c: f32| c + (v - c) * factor;
        return [map(x0, fixed.0), map(y0, fixed.1), map(x1, fixed.0), map(y1, fixed.1)];
    }
    match hx {
        -1 => r[0] += d.0,
        1 => r[2] += d.0,
        _ => {}
    }
    match hy {
        -1 => r[1] += d.1,
        1 => r[3] += d.1,
        _ => {}
    }
    for (a, b, moved_low) in [(0, 2, hx == -1), (1, 3, hy == -1)] {
        let size = r[b] - r[a];
        if size.abs() < 1.0 {
            let size = 1f32.copysign(size);
            if moved_low { r[a] = r[b] - size } else { r[b] = r[a] + size }
        }
    }
    r
}

pub struct TransformTool {
    info: ToolInfo,
    rotate: bool,
    pending: Option<Pending>,
}

impl TransformTool {
    pub fn rotate() -> Self {
        Self { info: rotate_info(), rotate: true, pending: None }
    }

    pub fn scale() -> Self {
        Self { info: scale_info(), rotate: false, pending: None }
    }

    /// Drops whatever is pending, on screen too.
    fn discard(&mut self) -> ToolOutput {
        self.pending = None;
        let mut out = ToolOutput::action(Action::PreviewTransform(None));
        out.overlay = Some(Overlay::empty());
        out
    }

    /// Back to the untransformed frame.
    fn reset(&mut self, env: &ToolEnv) -> ToolOutput {
        let mut out = self.discard();
        self.pending = self.begin(env).ok();
        out.overlay = Some(self.pending.as_ref().map_or_else(Overlay::empty, Pending::overlay));
        out
    }

    fn apply(&mut self, env: &ToolEnv) -> ToolOutput {
        let Some(p) = self.pending.take() else { return ToolOutput::none() };
        if !p.changed() {
            return ToolOutput::none();
        }
        if p.revision != env.revision {
            return self.discard();
        }
        let matrix = p.matrix();
        let label = if self.rotate { "Rotate" } else { "Scale" };
        let command = Command::Transform { doc: env.doc, layer: p.layer, matrix, interpolation: p.interpolation };
        // The engine drops the preview when the command commits, so the old pixels do not flash in between.
        let mut out = ToolOutput::action(Action::Task { label: label.into(), command });
        out.overlay = Some(Overlay::empty());
        out
    }

    fn begin(&self, env: &ToolEnv) -> Result<Pending, &'static str> {
        let row = env.active_layer.and_then(|id| env.layers.iter().find(|l| l.id == id)).ok_or("No active layer")?;
        if row.locked || !row.visible {
            return Err("The active layer is locked or not visible");
        }
        let mut area = Rect::new(row.offset.x, row.offset.y, row.size.w, row.size.h);
        if let Some(s) = env.selection_bounds {
            let (x0, y0) = (area.x.max(s.x), area.y.max(s.y));
            let x1 = (area.x + area.w as i32).min(s.x + s.w as i32);
            let y1 = (area.y + area.h as i32).min(s.y + s.h as i32);
            if x1 <= x0 || y1 <= y0 {
                return Err("The selection does not intersect the layer");
            }
            area = Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
        }
        let [x0, y0, x1, y1] = Pending::corners(area);
        let state = if self.rotate {
            State::Rotate { angle: 0.0, pivot: ((x0 + x1) / 2.0, (y0 + y1) / 2.0) }
        } else {
            State::Scale([x0, y0, x1, y1])
        };
        Ok(Pending { layer: row.id, area, revision: env.revision, state, drag: None, interpolation: Interpolation::Linear })
    }

    fn press(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        if self.pending.as_ref().is_some_and(|p| p.revision != env.revision || Some(p.layer) != env.active_layer) {
            self.pending = None;
        }
        if self.pending.is_none() {
            match self.begin(env) {
                Ok(p) => self.pending = Some(p),
                Err(message) => return ToolOutput::action(Action::Message(message.into())),
            }
        }
        let p = self.pending.as_mut().expect("just set");
        let far = |at: (f32, f32)| (at.0 - e.pos.0).hypot(at.1 - e.pos.1);
        let reach = HANDLE_REACH * e.image_per_screen;
        let handle = match p.state {
            State::Scale(r) => {
                let nearest = |pick: fn(&(i8, i8)) -> bool| {
                    handles().filter(pick).min_by(|&a, &b| far(handle_at(r, a)).total_cmp(&far(handle_at(r, b))))
                };
                let on = nearest(|_| true).filter(|&h| far(handle_at(r, h)) <= reach);
                on.or_else(|| nearest(|h| h.0 != 0 && h.1 != 0))
            }
            State::Rotate { pivot, .. } => (far(pivot) <= reach).then_some((0, 0)),
        };
        p.drag = Some(Drag { start: e.pos, from: p.state, handle });
        self.drag_to(e, env)
    }

    fn drag_to(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let constrain = matches!(env.options.get("constrain"), Some(Value::Bool(true))) != e.mods.ctrl;
        let interpolation = match env.options.get("interpolation") {
            Some(Value::String(s)) if s == "none" => Interpolation::None,
            Some(Value::String(s)) if s == "cubic" => Interpolation::Cubic,
            _ => Interpolation::Linear,
        };
        let Some(p) = &mut self.pending else { return ToolOutput::none() };
        let Some(drag) = p.drag else { return ToolOutput::none() };
        p.interpolation = interpolation;
        let d = (e.pos.0 - drag.start.0, e.pos.1 - drag.start.1);
        p.state = match drag.from {
            State::Rotate { angle, pivot } if drag.handle.is_some() => {
                State::Rotate { angle, pivot: (pivot.0 + d.0, pivot.1 + d.1) }
            }
            State::Rotate { angle, pivot: c } => {
                let of = |q: (f32, f32)| (q.1 - c.1).atan2(q.0 - c.0).to_degrees();
                let mut by = of(e.pos) - of(drag.start);
                if constrain {
                    by = (by / 15.0).round() * 15.0;
                }
                // Kept in -180..180, the range of the angle field.
                let mut angle = angle + by;
                angle -= 360.0 * ((angle + 180.0) / 360.0).floor();
                State::Rotate { angle, pivot: c }
            }
            State::Scale(r) => State::Scale(scaled(r, drag.handle.unwrap_or((0, 0)), d, constrain)),
        };
        self.shown()
    }

    /// The preview and outline of what is pending.
    fn shown(&self) -> ToolOutput {
        let Some(p) = &self.pending else { return ToolOutput::none() };
        ToolOutput {
            actions: vec![p.preview()],
            overlay: Some(p.overlay()),
            cursor: Some(CursorHint::Crosshair),
            ..Default::default()
        }
    }
}

impl Tool for TransformTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn busy(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.drag.is_some())
    }

    fn control(&mut self, action: ControlAction, reason: ControlReason, env: &ToolEnv) -> ToolOutput {
        match action {
            ControlAction::Commit => self.apply(env),
            ControlAction::Halt if self.pending.as_ref().is_some_and(Pending::changed) || reason == ControlReason::ExecutionFailed => {
                self.discard()
            }
            ControlAction::Halt => {
                self.pending = None;
                ToolOutput::none()
            }
        }
    }

    fn refresh(&mut self, env: &ToolEnv) -> ToolOutput {
        let current = |p: &Pending| p.drag.is_some() || (p.revision == env.revision && Some(p.layer) == env.active_layer);
        if self.pending.as_ref().is_some_and(current) {
            return ToolOutput::none();
        }
        let had = self.pending.is_some();
        self.pending = self.begin(env).ok();
        let overlay = match &self.pending {
            Some(p) => Some(p.overlay()),
            None => had.then(Overlay::empty),
        };
        ToolOutput { overlay, ..Default::default() }
    }

    fn fields(&self) -> Vec<ToolField> {
        let Some(p) = &self.pending else { return Vec::new() };
        // Two decimals, so that a typed value is handed back unchanged.
        let field = |name, label, v: f32, min, max| {
            ToolField { name, label, value: (v as f64 * 100.0).round() / 100.0, min, max }
        };
        match p.state {
            State::Rotate { angle, pivot } => vec![
                field("angle", "Angle", angle, -180.0, 180.0),
                field("center-x", "Center X", pivot.0, -1e6, 1e6),
                field("center-y", "Center Y", pivot.1, -1e6, 1e6),
            ],
            State::Scale([x0, y0, x1, y1]) => vec![
                field("width", "Width", x1 - x0, 1.0, 1e5),
                field("height", "Height", y1 - y0, 1.0, 1e5),
            ],
        }
    }

    fn set_field(&mut self, name: &str, value: f64, env: &ToolEnv) -> ToolOutput {
        let keep_aspect = matches!(env.options.get("constrain"), Some(Value::Bool(true)));
        let Some(p) = &mut self.pending else { return ToolOutput::none() };
        let v = value as f32;
        if p.revision != env.revision || !v.is_finite() {
            return ToolOutput::none();
        }
        match (&mut p.state, name) {
            (State::Rotate { angle, .. }, "angle") => *angle = v,
            (State::Rotate { pivot, .. }, "center-x") => pivot.0 = v,
            (State::Rotate { pivot, .. }, "center-y") => pivot.1 = v,
            (State::Scale([x0, y0, x1, y1]), "width" | "height") if v > 0.0 => {
                let (w, h) = (*x1 - *x0, *y1 - *y0);
                let (w, h) = match name {
                    "width" => (v, if keep_aspect { h * v / w } else { h }),
                    _ => (if keep_aspect { w * v / h } else { w }, v),
                };
                (*x1, *y1) = (*x0 + w, *y0 + h);
            }
            _ => return ToolOutput::none(),
        }
        self.shown()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => self.press(e, env),
            PointerPhase::Move => self.drag_to(e, env),
            PointerPhase::Up => {
                let out = self.drag_to(e, env);
                if let Some(p) = &mut self.pending {
                    p.drag = None;
                }
                out
            }
            PointerPhase::Cancel => {
                let Some(p) = &mut self.pending else { return ToolOutput::none() };
                let Some(drag) = p.drag.take() else { return ToolOutput::none() };
                p.state = drag.from;
                ToolOutput { actions: vec![p.preview()], overlay: Some(p.overlay()), ..Default::default() }
            }
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if !e.pressed || !self.pending.as_ref().is_some_and(Pending::changed) {
            return ToolOutput::none();
        }
        let out = match e.key {
            Key::Enter => self.apply(env),
            Key::Escape => self.reset(env),
            _ => return ToolOutput::none(),
        };
        ToolOutput { consumed: true, ..out }
    }

    /// Undo while something is pending only drops it (GIMP's transform tool keeps its own undo).
    fn undo(&mut self, env: &ToolEnv) -> Option<ToolOutput> {
        self.pending.as_ref().is_some_and(Pending::changed).then(|| self.reset(env))
    }
}
