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
//! Extension (GIMP has none): with a selection the pending transformation is shared with Move and Scale / Rotate, so
//! move, then rotate, then scale make one matrix, one resample and one undo step (`transform_frame.rs`). The frame is
//! a rectangle moved, rotated and scaled in its own axes, so a scale after a rotation does not shear. Without a
//! selection switching tools applies, as in GIMP.
//!
//! Several selected layers transform together (only the outline previews them).
//!
//! Not aligned: several layers with a selection (a selection floats first, as in GIMP, see `gimp-engine-mem/src/float.rs`); the values
//! sit in the option bar, without units, percentages or a pivot selector; no scale from the pivot, clipping modes,
//! guides or pivot snapping.

use gimp_engine::{Interpolation, Value};

use super::options::{preview_options, shown_when, target_option, transform_options, PREVIEW_OPTIONS};
use super::transform_frame::{self as frame, handle_at, handle_grid, Frame, Handles, Shared};
use crate::tool::{
    Action, ControlAction, ControlReason, Key, KeyEvent, Mods, Overlay, PointerEvent, PointerPhase,
    Shortcut, Tool, ToolEnv, ToolField, ToolId, ToolInfo, ToolOptionSpec, ToolOutput, ToolTraits,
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
        options: options(rotate),
        // With a selection the three transform tools (move, rotate, scale) share one pending frame, see `transform_frame.rs`.
        traits: ToolTraits { handoff_group: Some("transform"), ..Default::default() },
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

/// The shared options plus GIMP's *Transform:* selector; clipping only applies to a layer.
fn options(rotate: bool) -> Vec<ToolOptionSpec> {
    let layer = Value::String("layer".into());
    let mut all = vec![target_option()];
    all.extend(transform_options(rotate).into_iter().map(|s| match s.param.name.as_str() {
        "clip" => shown_when(s, [("transform-type", vec![layer.clone(), Value::String("image".into())])]),
        _ => s,
    }));
    all.extend(preview_options());
    all
}

struct Drag {
    start: (f32, f32),
    from: Frame,
    /// Scale: the grabbed handle, each axis -1, 0 or 1 (`(0, 0)` moves). Rotate: `Some` drags the pivot, `None`
    /// turns.
    handle: Option<(i8, i8)>,
}

/// The rectangle after dragging `handle` of `from` by `d`. With `around_center` the middle stays where it is and the
/// opposite side moves the other way (GIMP `frompivot-scale`, `gimptooltransformgrid.c`).
fn scaled(from: [f32; 4], handle: (i8, i8), d: (f32, f32), keep_aspect: bool, around_center: bool) -> [f32; 4] {
    let [x0, y0, x1, y1] = from;
    let (hx, hy) = handle;
    let (w, h) = (x1 - x0, y1 - y0);
    let mut r = from;
    if hx == 0 && hy == 0 {
        return [x0 + d.0, y0 + d.1, x1 + d.0, y1 + d.1];
    }
    if keep_aspect {
        // The fixed point: the opposite corner, or the middle of the opposite side.
        let fixed = if around_center { handle_at(from, (0, 0)) } else { handle_at(from, (-hx, -hy)) };
        let held = handle_at(from, handle);
        let diagonal = (held.0 - fixed.0, held.1 - fixed.1);
        let factor = 1.0 + (d.0 * diagonal.0 + d.1 * diagonal.1) / (diagonal.0 * diagonal.0 + diagonal.1 * diagonal.1);
        // Neither side may vanish.
        let least = (1.0 / w.abs()).max(1.0 / h.abs());
        let factor = if factor.abs() < least { least.copysign(factor) } else { factor };
        let map = |v: f32, c: f32| c + (v - c) * factor;
        return [map(x0, fixed.0), map(y0, fixed.1), map(x1, fixed.0), map(y1, fixed.1)];
    }
    let opposite = if around_center { -1.0 } else { 0.0 };
    match hx {
        -1 => {
            r[0] += d.0;
            r[2] += opposite * d.0;
        }
        1 => {
            r[2] += d.0;
            r[0] += opposite * d.0;
        }
        _ => {}
    }
    match hy {
        -1 => {
            r[1] += d.1;
            r[3] += opposite * d.1;
        }
        1 => {
            r[3] += d.1;
            r[1] += opposite * d.1;
        }
        _ => {}
    }
    for (a, b, moved_low) in [(0, 2, hx == -1), (1, 3, hy == -1)] {
        let size = r[b] - r[a];
        if size.abs() < 1.0 {
            let size = 1f32.copysign(size);
            if around_center {
                let mid = (from[a] + from[b]) / 2.0;
                (r[a], r[b]) = (mid - size / 2.0, mid + size / 2.0);
            } else if moved_low {
                r[a] = r[b] - size
            } else {
                r[b] = r[a] + size
            }
        }
    }
    r
}

pub struct TransformTool {
    info: ToolInfo,
    rotate: bool,
    shared: Shared,
    drag: Option<Drag>,
}

impl TransformTool {
    pub fn rotate(shared: Shared) -> Self {
        Self { info: rotate_info(), rotate: true, shared, drag: None }
    }

    pub fn scale(shared: Shared) -> Self {
        Self { info: scale_info(), rotate: false, shared, drag: None }
    }

    fn handles(&self) -> Handles {
        if self.rotate { Handles::Rotate } else { Handles::Scale }
    }

    fn label(&self) -> &'static str {
        if self.rotate { "Rotate" } else { "Scale" }
    }

    fn current(&self) -> Option<Frame> {
        self.shared.lock().unwrap().clone()
    }

    fn store(&self, f: Frame) {
        *self.shared.lock().unwrap() = Some(f);
    }

    fn changed(&self) -> bool {
        self.current().is_some_and(|f| f.changed())
    }

    fn apply(&mut self, env: &ToolEnv) -> ToolOutput {
        self.drag = None;
        frame::apply(&self.shared, env, self.label())
    }

    fn press(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        if let Err(message) = frame::ensure(&self.shared, env) {
            return ToolOutput::action(Action::Message(message.into()));
        }
        let f = self.current().expect("just ensured");
        let far = |at: (f32, f32)| (at.0 - e.pos.0).hypot(at.1 - e.pos.1);
        let reach = HANDLE_REACH * e.image_per_screen;
        let handle = if self.rotate {
            (far(f.pivot_or_center()) <= reach).then_some((0, 0))
        } else {
            let r = f.local_rect();
            let spot = |h: (i8, i8)| f.to_doc(handle_at(r, h));
            let nearest = |pick: fn(&(i8, i8)) -> bool| {
                handle_grid().filter(pick).min_by(|&a, &b| far(spot(a)).total_cmp(&far(spot(b))))
            };
            let on = nearest(|_| true).filter(|&h| far(spot(h)) <= reach);
            on.or_else(|| nearest(|h| h.0 != 0 && h.1 != 0))
        };
        self.drag = Some(Drag { start: e.pos, from: f, handle });
        self.drag_to(e, env)
    }

    fn drag_to(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let on = |name: &str| matches!(env.options.get(name), Some(Value::Bool(true)));
        // Rotate: Ctrl toggles the 15° steps. Scale (GIMP `gimptooltransformgrid.c`): Shift toggles keep aspect, Ctrl
        // toggles around center.
        let (constrain, around) = if self.rotate {
            (on("constrain") != e.mods.ctrl, false)
        } else {
            (on("constrain") != e.mods.shift, on("frompivot") != e.mods.ctrl)
        };
        let interpolation = interpolation(env);
        let Some(drag) = &self.drag else { return ToolOutput::none() };
        let from = &drag.from;
        let d = (e.pos.0 - drag.start.0, e.pos.1 - drag.start.1);
        let mut next = if self.rotate {
            match drag.handle {
                // The pivot moves; the angle stays.
                Some(_) => Frame { pivot: Some((from.pivot_or_center().0 + d.0, from.pivot_or_center().1 + d.1)), ..from.clone() },
                None => {
                    let c = from.pivot_or_center();
                    let of = |q: (f32, f32)| (q.1 - c.1).atan2(q.0 - c.0).to_degrees();
                    let mut by = of(e.pos) - of(drag.start);
                    if constrain {
                        by = (by / 15.0).round() * 15.0;
                    }
                    from.rotated(by, c)
                }
            }
        } else {
            // The drag in the frame's own axes: a scale after a rotation scales along the rotated sides.
            from.with_local_rect(scaled(from.local_rect(), drag.handle.unwrap_or((0, 0)), from.to_local(d), constrain, around))
        };
        next.interpolation = interpolation;
        let out = next.shown(self.handles());
        self.store(next);
        out
    }
}

/// GIMP `gimptransformoptions.c` `interpolation`, linear by default.
pub(super) fn interpolation(env: &ToolEnv) -> Interpolation {
    match env.options.get("interpolation") {
        Some(Value::String(s)) if s == "none" => Interpolation::None,
        Some(Value::String(s)) if s == "cubic" => Interpolation::Cubic,
        Some(Value::String(s)) if s == "nohalo" => Interpolation::NoHalo,
        Some(Value::String(s)) if s == "lohalo" => Interpolation::LoHalo,
        _ => Interpolation::Linear,
    }
}

impl Tool for TransformTool {
    /// `gimptooltransformgrid.c`:拖控制點(或旋轉軸)時吸附的是控制點,不是指標。
    fn snap_box(&self) -> Option<crate::tool::guides::SnapBox> {
        let drag = self.drag.as_ref()?;
        let handle = drag.handle?;
        let at = if self.rotate { drag.from.pivot_or_center() } else { drag.from.to_doc(handle_at(drag.from.local_rect(), handle)) };
        Some(crate::tool::guides::SnapBox { dx: (at.0 - drag.start.0) as f64, dy: (at.1 - drag.start.1) as f64, w: 0.0, h: 0.0 })
    }

    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn busy(&self) -> bool {
        self.drag.is_some()
    }

    /// A frame handed over from Move, Rotate or Scale is shown again (the host cleared the overlay with the old tool).
    fn activate(&mut self, env: &ToolEnv) -> ToolOutput {
        match self.current() {
            Some(f) if f.selection && frame::valid(&f, env) => f.shown(self.handles()),
            _ => ToolOutput::none(),
        }
    }

    fn control(&mut self, action: ControlAction, reason: ControlReason, env: &ToolEnv) -> ToolOutput {
        let selection_frame = self.current().is_some_and(|f| f.selection);
        if reason == ControlReason::ToolHandoff && selection_frame {
            // Move, rotate and scale share the pending frame with a selection: the next of them carries on.
            self.drag = None;
            return ToolOutput::none();
        }
        match action {
            ControlAction::Commit => self.apply(env),
            ControlAction::Halt if self.changed() || reason == ControlReason::ExecutionFailed => {
                self.drag = None;
                frame::discard(&self.shared)
            }
            ControlAction::Halt => {
                self.drag = None;
                *self.shared.lock().unwrap() = None;
                ToolOutput::none()
            }
        }
    }

    /// `readjust x y`(Rotate):GIMP 的 Readjust 把控制點移回視野中央、整體變形不變(`gimp_rotate_tool_readjust`),
    /// 這裡就是把軸心移到 (x, y)。其他變形工具的控制點就是圖層的角,沒有做 Readjust。
    fn command(&mut self, name: &str, env: &ToolEnv) -> ToolOutput {
        let mut words = name.split(' ');
        let (Some("readjust"), Some(x), Some(y)) = (words.next(), words.next().and_then(|v| v.parse().ok()), words.next().and_then(|v| v.parse().ok())) else {
            return ToolOutput::none();
        };
        let handles = self.handles();
        let mut shared = self.shared.lock().unwrap();
        let Some(f) = shared.as_mut().filter(|f| frame::valid(f, env)) else { return ToolOutput::none() };
        f.pivot = Some((x, y));
        f.shown(handles)
    }

    fn option_changed(&mut self, name: &str, _: &Value, env: &ToolEnv) -> ToolOutput {
        if PREVIEW_OPTIONS.contains(&name) {
            return self.current().map_or_else(ToolOutput::none, |f| f.shown(self.handles()));
        }
        if name != "transform-type" {
            return ToolOutput::none();
        }
        // Another target: drop what was pending and frame it.
        self.drag = None;
        frame::reset(&self.shared, env, self.handles())
    }

    fn refresh(&mut self, env: &ToolEnv) -> ToolOutput {
        let valid = self.current().is_some_and(|f| frame::valid(&f, env));
        if self.drag.is_some() || valid {
            return ToolOutput::none();
        }
        let had = self.current().is_some();
        let fresh = Frame::begin(env).ok();
        let overlay = match &fresh {
            Some(f) => Some(f.overlay(self.handles())),
            None => had.then(Overlay::empty),
        };
        *self.shared.lock().unwrap() = fresh;
        ToolOutput { overlay, ..Default::default() }
    }

    fn fields(&self) -> Vec<ToolField> {
        let Some(f) = self.current() else { return Vec::new() };
        // Two decimals, so that a typed value is handed back unchanged.
        let field = |name, label, v: f32, min, max| {
            ToolField { name, label, value: (v as f64 * 100.0).round() / 100.0, min, max }
        };
        if self.rotate {
            let p = f.pivot_or_center();
            vec![
                field("angle", "Angle", f.angle, -180.0, 180.0),
                field("center-x", "Center X", p.0, -1e6, 1e6),
                field("center-y", "Center Y", p.1, -1e6, 1e6),
            ]
        } else {
            let percent = |now: f32, was: u32| now.abs() / was.max(1) as f32 * 100.0;
            vec![
                field("width", "Width", f.size.0.abs(), 1.0, 1e5),
                field("height", "Height", f.size.1.abs(), 1.0, 1e5),
                field("width-percent", "Width %", percent(f.size.0, f.area.w), 0.1, 1e5),
                field("height-percent", "Height %", percent(f.size.1, f.area.h), 0.1, 1e5),
            ]
        }
    }

    fn set_field(&mut self, name: &str, value: f64, env: &ToolEnv) -> ToolOutput {
        let keep_aspect = matches!(env.options.get("constrain"), Some(Value::Bool(true)));
        let Some(f) = self.current() else { return ToolOutput::none() };
        let v = value as f32;
        if f.revision != env.revision || !v.is_finite() {
            return ToolOutput::none();
        }
        let (name, v) = match name {
            "width-percent" => ("width", f.area.w as f32 * v / 100.0),
            "height-percent" => ("height", f.area.h as f32 * v / 100.0),
            _ => (name, v),
        };
        let mut next = match name {
            "angle" if self.rotate => f.rotated(v - f.angle, f.pivot_or_center()),
            "center-x" if self.rotate => Frame { pivot: Some((v, f.pivot_or_center().1)), ..f },
            "center-y" if self.rotate => Frame { pivot: Some((f.pivot_or_center().0, v)), ..f },
            // 軸心選擇器(`GimpPivotSelector`):九宮格由左到右、由上到下編號 0..9。
            "pivot" if self.rotate && (0.0..9.0).contains(&v) => {
                let n = v as i8;
                let at = f.to_doc(handle_at(f.local_rect(), (n % 3 - 1, n / 3 - 1)));
                Frame { pivot: Some(at), ..f }
            }
            "width" | "height" if !self.rotate && v > 0.0 => {
                let (w, h) = (f.size.0.abs(), f.size.1.abs());
                let (w, h) = match name {
                    "width" => (v, if keep_aspect { h * v / w } else { h }),
                    _ => (if keep_aspect { w * v / h } else { w }, v),
                };
                // Around center the middle stays; otherwise the top left corner stays where it is.
                let r = f.local_rect();
                if matches!(env.options.get("frompivot"), Some(Value::Bool(true))) {
                    f.with_local_rect([-w / 2.0, -h / 2.0, w / 2.0, h / 2.0])
                } else {
                    f.with_local_rect([r[0], r[1], r[0] + w, r[1] + h])
                }
            }
            _ => return ToolOutput::none(),
        };
        next.interpolation = interpolation(env);
        let out = next.shown(self.handles());
        self.store(next);
        out
    }

    /// Only the Rotate tool takes the rotation gesture (not in GIMP, where it turns the view).
    fn turn(&mut self, clockwise: f32, env: &ToolEnv) -> Option<ToolOutput> {
        let f = self.current().filter(|f| self.rotate && frame::valid(f, env))?;
        if self.drag.is_some() {
            return Some(ToolOutput::none());
        }
        let mut next = f.rotated(clockwise, f.pivot_or_center());
        next.interpolation = interpolation(env);
        let out = next.shown(self.handles());
        self.store(next);
        Some(out)
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => self.press(e, env),
            PointerPhase::Move => self.drag_to(e, env),
            PointerPhase::Up => {
                let out = self.drag_to(e, env);
                self.drag = None;
                out
            }
            PointerPhase::Cancel => {
                let Some(drag) = self.drag.take() else { return ToolOutput::none() };
                let out = ToolOutput {
                    actions: vec![drag.from.preview()],
                    overlay: Some(drag.from.overlay(self.handles())),
                    ..Default::default()
                };
                self.store(drag.from);
                out
            }
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    fn pending(&self, _env: &ToolEnv) -> bool {
        self.changed()
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if !e.pressed || !self.changed() {
            return ToolOutput::none();
        }
        let out = match e.key {
            Key::Enter => self.apply(env),
            Key::Escape => {
                self.drag = None;
                frame::reset(&self.shared, env, self.handles())
            }
            _ => return ToolOutput::none(),
        };
        ToolOutput { consumed: true, ..out }
    }

    /// Undo while something is pending only drops it (GIMP's transform tool keeps its own undo).
    fn undo(&mut self, env: &ToolEnv) -> Option<ToolOutput> {
        self.changed().then(|| {
            self.drag = None;
            frame::reset(&self.shared, env, self.handles())
        })
    }
}
