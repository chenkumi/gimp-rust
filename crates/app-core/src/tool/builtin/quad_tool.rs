//! Shear, Perspective, Unified Transform and Handle Transform: all four move points, and the transformation is the
//! homography that takes where the points were to where they are.
//!
//! Ported behaviour (GPL-3.0-or-later):
//! - `app/core/gimp-transform-utils.c`: `gimp_transform_matrix_shear`, `gimp_transform_matrix_generic`.
//! - `app/display/gimptoolsheargrid.c` `gimp_tool_shear_grid_motion` (the first move of more than 5 pixels picks the
//!   direction; which half of the frame the pointer is in gives the sign).
//! - `app/display/gimptooltransformgrid.c` `gimp_tool_transform_get_area_handle` (Perspective moves the corner nearest
//!   to the press, inside or outside the frame).
//! - `app/display/gimptoolhandlegrid.c` `_button_press`, `_motion` (1 handle moves, 2 rotate and scale about the first,
//!   3 shear and scale, 4 are a perspective), `calc_lineintersect_ratio`; `gimphandletransformoptions.c` (handle mode,
//!   add / transform by default).
//!
//! Enter applies, Escape resets, switching tools applies (GIMP).
//!
//! "Constrain handles" and "Around center" of Perspective and Unified Transform (`gimptooltransformgrid.c`,
//! perspective handles; Shift and Ctrl toggle them) and the Shear magnitude X / Y fields (`gimpsheartool.c`) are ported.
//!
//! Extension (GIMP has none): with a selection the pending transformation is shared with Move, Rotate and Scale
//! (`transform_frame.rs`).
//!
//! Not aligned: the other constrain / around-center toggles of Unified Transform, no matrix readout for Perspective, and
//! the handles of Unified Transform sit at different places (perspective handles just inside the corners, shear handles a
//! quarter along each side).

use gimp_engine::{Interpolation, Projective, Rect, Value};
use gimp_engine::extension::{ParamSpec, ParamType};

use super::options::{shown_when, target_option, transform_options};
use super::transform3d::Three;
use super::transform_frame::{self as frame, Frame, Shared};
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, HandleKind, Key, KeyEvent, Mods, OptionChoice, OptionScope, OptionWidget, Overlay,
    OverlayShape, OverlayStyle, PointerEvent, PointerPhase, Shortcut, Tool, ToolEnv, ToolField, ToolId, ToolInfo, ToolOptionSpec, ToolOutput, ToolTraits,
};

pub const SHEAR: &str = "gimp:shear";
pub const PERSPECTIVE: &str = "gimp:perspective";
pub const UNIFIED: &str = "gimp:unified-transform";
pub const HANDLE: &str = "gimp:handle-transform";
pub const TRANSFORM_3D: &str = "gimp:transform-3d";

/// How close (screen pixels) a press has to be to grab a handle.
const REACH: f32 = 8.0;

type P = (f32, f32);

fn add(a: P, b: P) -> P {
    (a.0 + b.0, a.1 + b.1)
}

fn sub(a: P, b: P) -> P {
    (a.0 - b.0, a.1 - b.1)
}

fn mul(a: P, k: f32) -> P {
    (a.0 * k, a.1 * k)
}

fn length(a: P) -> f32 {
    a.0.hypot(a.1)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Shear,
    Perspective,
    Unified,
    Handle,
    /// 3D Transform(`transform3d.rs`)。
    Depth,
}

pub fn info(kind: Kind) -> ToolInfo {
    let (id, label, icon, key) = match kind {
        Kind::Shear => (SHEAR, "Shear", "shear", 'h'),
        Kind::Perspective => (PERSPECTIVE, "Perspective", "perspective", 'p'),
        Kind::Unified => (UNIFIED, "Unified Transform", "unified", 't'),
        Kind::Handle => (HANDLE, "Handle Transform", "handle", 'l'),
        Kind::Depth => (TRANSFORM_3D, "3D Transform", "transform-3d", 'w'),
    };
    let mut options: Vec<ToolOptionSpec> = transform_options(true).into_iter().filter(|o| o.param.name == "interpolation" || o.param.name == "clip").collect();
    {
        // GIMP's *Transform:* selector; clipping only applies to a layer.
        options = options.into_iter().map(|s| match s.param.name.as_str() {
            "clip" => shown_when(s, [("transform-type", vec![Value::String("layer".into()), Value::String("image".into())])]),
            _ => s,
        }).collect();
        options.insert(0, target_option());
        options.extend(super::options::preview_options());
    }
    if kind == Kind::Handle {
        let choices = [("add", "Add / Transform"), ("move", "Move"), ("remove", "Remove")];
        options.push(ToolOptionSpec {
            param: ParamSpec { name: "handle-mode".into(), label: "Handle mode".into(), ty: ParamType::String, default: Some(Value::String("add".into())), range: None },
            scope: OptionScope::Snapshot,
            widget: OptionWidget::Choice(choices.iter().map(|(v, l)| OptionChoice { value: Value::String((*v).into()), label: (*l).into() }).collect()),
            group: "Transform".into(),
            when: vec![],
        });
    }
    if kind == Kind::Depth {
        let choices = ROTATION_ORDERS.iter().map(|(v, l)| OptionChoice { value: Value::String((*v).into()), label: (*l).into() }).collect();
        let option = |name: &str, label: &str, ty, default, widget| ToolOptionSpec {
            param: ParamSpec { name: name.into(), label: label.into(), ty, default: Some(default), range: None },
            scope: OptionScope::Snapshot,
            widget,
            group: "Transform".into(),
            when: vec![],
        };
        // `gimptransform3doptions.c` `unified` and the mode it replaces. On by default here (GIMP: off).
        options.push(option("unified", "Unified interaction", ParamType::Bool, Value::Bool(true), OptionWidget::Checkbox));
        let modes = [("camera", "Camera"), ("move", "Move"), ("rotate", "Rotate")].into_iter().map(|(v, l)| OptionChoice { value: Value::String(v.into()), label: l.into() }).collect();
        options.push(shown_when(option("mode-3d", "Mode", ParamType::String, Value::String("rotate".into()), OptionWidget::Choice(modes)), [("unified", vec![Value::Bool(false)])]));
        options.push(option("constrain-axis", "Constrain axis", ParamType::Bool, Value::Bool(false), OptionWidget::Checkbox));
        options.push(option("rotation-order", "Rotation order", ParamType::String, Value::String("xyz".into()), OptionWidget::Choice(choices)));
        options.push(option("local-frame", "Local frame", ParamType::Bool, Value::Bool(false), OptionWidget::Checkbox));
        let choices = PIVOTS.iter().map(|(v, l, _)| OptionChoice { value: Value::String((*v).into()), label: (*l).into() }).collect();
        options.push(option("pivot", "Pivot", ParamType::String, Value::String("center".into()), OptionWidget::Choice(choices)));
    }
    if kind == Kind::Unified {
        for (name, label) in [("constrain-move", "Constrain move"), ("constrain-scale", "Constrain scale"), ("constrain-rotate", "Constrain rotate"), ("constrain-shear", "Constrain shear")] {
            options.push(ToolOptionSpec {
                param: ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Bool, default: Some(Value::Bool(false)), range: None },
                scope: OptionScope::Snapshot,
                widget: OptionWidget::Checkbox,
                group: "Transform".into(),
                when: vec![],
            });
        }
        options.push(ToolOptionSpec {
            param: ParamSpec { name: "frompivot-scale".into(), label: "Scale around pivot".into(), ty: ParamType::Bool, default: Some(Value::Bool(false)), range: None },
            scope: OptionScope::Snapshot,
            widget: OptionWidget::Checkbox,
            group: "Transform".into(),
            when: vec![],
        });
    }
    if matches!(kind, Kind::Perspective | Kind::Unified) {
        for (name, label) in [("constrain-perspective", "Constrain handles"), ("frompivot-perspective", "Around center")] {
            options.push(ToolOptionSpec {
                param: ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Bool, default: Some(Value::Bool(false)), range: None },
                scope: OptionScope::Snapshot,
                widget: OptionWidget::Checkbox,
                group: "Transform".into(),
                when: vec![],
            });
        }
    }
    ToolInfo {
        id: ToolId::new(id),
        label: label.into(),
        group: "Transform".into(),
        icon: icon.into(),
        shortcut: Some(Shortcut { key: Key::Char(key), mods: Mods { shift: true, ..Default::default() } }),
        options,
        traits: ToolTraits { handoff_group: Some("transform"), ..Default::default() },
    }
}

/// `gimp_transform_matrix_generic`: the homography that takes `from[i]` to `to[i]`, `None` when there is none or when
/// it would put all of the points behind the horizon (the engine clips the part behind it, as GIMP does).
pub fn homography(from: [P; 4], to: [P; 4]) -> Option<Projective> {
    let mut m = [[0.0f64; 9]; 8];
    for i in 0..4 {
        let (x, y) = (from[i].0 as f64, from[i].1 as f64);
        let (u, v) = (to[i].0 as f64, to[i].1 as f64);
        m[i] = [x, y, 1.0, 0.0, 0.0, 0.0, -x * u, -y * u, u];
        m[i + 4] = [0.0, 0.0, 0.0, x, y, 1.0, -x * v, -y * v, v];
    }
    for col in 0..8 {
        let pivot = (col..8).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))?;
        if m[pivot][col].abs() < 1e-9 {
            return None;
        }
        m.swap(col, pivot);
        for row in (0..8).filter(|&r| r != col) {
            let k = m[row][col] / m[col][col];
            for c in col..9 {
                m[row][c] -= k * m[col][c];
            }
        }
    }
    let s: [f64; 8] = std::array::from_fn(|i| m[i][8] / m[i][i]);
    let [a, c, tx, b, d, ty, g, h] = s;
    if from.iter().all(|p| g * p.0 as f64 + h * p.1 as f64 + 1.0 <= 1e-6) {
        return None;
    }
    // 解聯立方程的尾數誤差要收掉,否則仿射變形會被當成透視。
    let tidy = |v: f64| if v.abs() < 1e-9 { 0.0 } else { v as f32 };
    Some([tidy(a), tidy(b), tidy(c), tidy(d), tidy(tx), tidy(ty), tidy(g), tidy(h)])
}

/// The pending points. Corners are in the order top left, top right, bottom left, bottom right.
#[derive(Clone, Debug)]
struct State {
    base: Frame,
    from: [P; 4],
    to: [P; 4],
    pivot: Option<P>,
    /// Shear: horizontal or vertical once the drag has shown which.
    horizontal: Option<bool>,
    shear: f32,
    /// 3D Transform: the corners it works on and its parameters.
    start: [P; 4],
    three: Option<Three>,
    /// Handle Transform: how many of the points are the user's handles (the others follow them).
    handles: usize,
}

impl State {
    fn new(base: Frame) -> State {
        let a = base.area;
        let (x0, y0) = (a.x as f32, a.y as f32);
        let (x1, y1) = (x0 + a.w as f32, y0 + a.h as f32);
        let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)];
        State { base, from: corners, to: corners, pivot: None, horizontal: None, shear: 0.0, start: corners, three: None, handles: 0 }
    }

    /// The state that carries on a frame shared by Move, Rotate and Scale (or left by another tool of this file).
    fn from_frame(f: &Frame) -> State {
        let area = f.warp.map_or(f.area, |(area, _)| area);
        let mut s = State::new(Frame { area, warp: None, ..f.clone() });
        let m = f.total();
        s.to = s.from.map(|(x, y)| {
            let w = m[6] * x + m[7] * y + 1.0;
            ((m[0] * x + m[2] * y + m[4]) / w, (m[1] * x + m[3] * y + m[5]) / w)
        });
        s.start = s.to;
        s
    }

    /// The middle and size of the box around the corners 3D Transform works on (GIMP's pivot and lens reference).
    fn start_box(&self) -> (P, (f32, f32)) {
        let (xs, ys) = (self.start.map(|p| p.0), self.start.map(|p| p.1));
        let min = |v: [f32; 4]| v.into_iter().fold(f32::MAX, f32::min);
        let max = |v: [f32; 4]| v.into_iter().fold(f32::MIN, f32::max);
        (((min(xs) + max(xs)) / 2.0, (min(ys) + max(ys)) / 2.0), (max(xs) - min(xs), max(ys) - min(ys)))
    }

    fn three(&self) -> Three {
        self.three.unwrap_or_else(|| Three::new(self.start_box().0))
    }

    /// [`Self::three`] restated for the "Rotation order" and "Pivot" options; the shape stays.
    fn three_for(&self, env: &ToolEnv) -> Three {
        let (min, size) = self.start_corner();
        self.three().reordered(rotation_order(env)).pivoted(pivot_anchor(env), min, size)
    }

    /// The top left corner and size of [`Self::start_box`].
    fn start_corner(&self) -> (P, (f32, f32)) {
        let (middle, size) = self.start_box();
        ((middle.0 - size.0 / 2.0, middle.1 - size.1 / 2.0), size)
    }

    /// Moves the corners to where `three` puts them; refused (unchanged) when one would be behind the camera.
    fn set_three(&mut self, three: Three) {
        let (min, size) = self.start_corner();
        let pivot = three.pivot(min, size);
        let to = self.start.map(|p| three.project(p, pivot, size));
        if to.iter().all(Option::is_some) {
            (self.three, self.to) = (Some(three), to.map(|p| p.unwrap_or_default()));
        }
    }

    /// The frame Move, Rotate and Scale carry on with: the box around the points, over the matrix that made them.
    fn to_frame(&self) -> Option<Frame> {
        let m = self.matrix()?;
        let (xs, ys) = (self.to.map(|p| p.0), self.to.map(|p| p.1));
        let min = |v: [f32; 4]| v.into_iter().fold(f32::MAX, f32::min).floor();
        let max = |v: [f32; 4]| v.into_iter().fold(f32::MIN, f32::max).ceil();
        let area = Rect::new(min(xs) as i32, min(ys) as i32, (max(xs) - min(xs)).max(1.0) as u32, (max(ys) - min(ys)).max(1.0) as u32);
        let center = (area.x as f32 + area.w as f32 / 2.0, area.y as f32 + area.h as f32 / 2.0);
        let size = (area.w as f32, area.h as f32);
        Some(Frame { area, center, size, angle: 0.0, pivot: None, warp: Some((self.base.area, m)), ..self.base.clone() })
    }

    fn matrix(&self) -> Option<Projective> {
        homography(self.from, self.to)
    }

    fn changed(&self) -> bool {
        let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
        self.matrix().is_some_and(|m| m.iter().zip(identity).any(|(m, i)| (m - i).abs() > 1e-4))
    }

    fn middle(&self) -> P {
        mul(self.to.iter().fold((0.0, 0.0), |a, &p| add(a, p)), 0.25)
    }

    fn preview(&self) -> Action {
        let matrix = self.matrix().filter(|_| self.changed() && self.base.others.is_empty());
        let pixels = self.base.target == frame::Target::Layer;
        Action::PreviewTransform(matrix.filter(|_| pixels).map(|m| (self.base.layer, m, self.base.interpolation)))
    }

    fn overlay(&self, kind: Kind, image_per_screen: f32) -> Overlay {
        let [a, b, c, d] = self.to;
        let mut shapes = vec![(OverlayStyle::Guide, OverlayShape::Polyline { points: vec![a, b, d, c], closed: true })];
        let mut handle = |at: P, kind: HandleKind| shapes.push((OverlayStyle::Handle, OverlayShape::Handle { at, kind }));
        match kind {
            Kind::Shear => {}
            // The vanishing point.
            Kind::Depth => {
                let c = self.three().camera;
                handle((c.0 as f32, c.1 as f32), HandleKind::Circle);
            }
            Kind::Perspective => self.to.iter().for_each(|&p| handle(p, HandleKind::Square)),
            Kind::Unified => {
                for spot in unified_spots(self, image_per_screen) {
                    match spot {
                        (Part::Scale(_) | Part::Side(_), at) => handle(at, HandleKind::Square),
                        (Part::Perspective(_), at) => handle(at, HandleKind::Circle),
                        (Part::Shear(_), at) => handle(at, HandleKind::Selected),
                        _ => {}
                    }
                }
                shapes.push((OverlayStyle::Handle, OverlayShape::Crosshair { at: self.pivot.unwrap_or_else(|| self.middle()) }));
            }
            Kind::Handle => self.to[..self.handles].iter().for_each(|&p| handle(p, HandleKind::Circle)),
        }
        Overlay { shapes }
    }
}

/// What a press on the Unified Transform frame takes hold of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Pivot,
    Scale(usize),
    Perspective(usize),
    /// The side from the first corner to the second.
    Side((usize, usize)),
    Shear((usize, usize)),
    Move,
    Rotate,
}

const SIDES: [(usize, usize); 4] = [(0, 1), (2, 3), (0, 2), (1, 3)];

fn unified_spots(s: &State, image_per_screen: f32) -> Vec<(Part, P)> {
    let to = s.to;
    let mut out = vec![(Part::Pivot, s.pivot.unwrap_or_else(|| s.middle()))];
    for (i, &at) in to.iter().enumerate() {
        out.push((Part::Scale(i), at));
        // 對角線方向往內 14 個螢幕像素。
        let inward = sub(to[i ^ 3], at);
        let step = (14.0 * image_per_screen / length(inward).max(1e-6)).min(0.3);
        out.push((Part::Perspective(i), add(at, mul(inward, step))));
    }
    for (a, b) in SIDES {
        out.push((Part::Side((a, b)), mul(add(to[a], to[b]), 0.5)));
        out.push((Part::Shear((a, b)), add(to[a], mul(sub(to[b], to[a]), 0.25))));
    }
    out
}

fn inside(quad: [P; 4], p: P) -> bool {
    let [a, b, c, d] = quad;
    let ring = [a, b, d, c];
    let mut odd = false;
    for i in 0..4 {
        let (u, v) = (ring[i], ring[(i + 1) % 4]);
        if (u.1 > p.1) != (v.1 > p.1) && p.0 < u.0 + (p.1 - u.1) / (v.1 - u.1) * (v.0 - u.0) {
            odd = !odd;
        }
    }
    odd
}

/// `p = α u + β v`.
fn in_basis(u: P, v: P, p: P) -> Option<P> {
    let det = u.0 * v.1 - u.1 * v.0;
    (det.abs() > 1e-6).then(|| ((p.0 * v.1 - p.1 * v.0) / det, (u.0 * p.1 - u.1 * p.0) / det))
}

/// Every point scaled by `(fx, fy)` along the axes `u`, `v` through `origin`.
fn scale_about(points: [P; 4], origin: P, u: P, v: P, (fx, fy): P) -> [P; 4] {
    points.map(|p| match in_basis(u, v, sub(p, origin)) {
        Some((a, b)) => add(origin, add(mul(u, a * fx), mul(v, b * fy))),
        None => p,
    })
}

/// A perspective handle drag of corner `i` by `d` (`gimptooltransformgrid.c`, "perspective transform").
/// `constrain`: only along a side of the corner or the diagonal through it, whichever is nearest. `around`: the pivot
/// stays where it is (`get_pivot_delta`).
fn perspective(from: &State, i: usize, d: P, constrain: bool, around: bool) -> State {
    let mut d = d;
    if constrain {
        let project = |along: P| {
            let n = along.0 * along.0 + along.1 * along.1;
            mul(along, if n > 0.0 { (d.0 * along.0 + d.1 * along.1) / n } else { 0.0 })
        };
        d = (0..4)
            .filter(|&k| k != i)
            .map(|k| project(sub(from.to[i], from.to[k])))
            .min_by(|a, b| length(sub(d, *a)).total_cmp(&length(sub(d, *b))))
            .expect("three other corners");
    }
    let mut s = from.clone();
    s.to[i] = add(from.to[i], d);
    if around {
        keep_pivot(from, &mut s);
    }
    s
}

/// Shifts `s` so that the point under the pivot stays where it was (`get_pivot_delta`).
fn keep_pivot(from: &State, s: &mut State) {
    let pivot = from.pivot.unwrap_or_else(|| from.middle());
    let (Some(before), Some(after)) = (from.matrix(), s.matrix()) else { return };
    let Some((x, y)) = invert_point(before, pivot) else { return };
    let w = after[6] * x + after[7] * y + 1.0;
    let moved = ((after[0] * x + after[2] * y + after[4]) / w, (after[1] * x + after[3] * y + after[5]) / w);
    s.to = s.to.map(|p| sub(p, sub(moved, pivot)));
}

/// A Unified Transform drag of `part` from `start` to `now`.
fn unified(from: &State, part: Part, start: P, now: P, constrain: bool) -> State {
    let d = sub(now, start);
    let mut s = from.clone();
    let pivot = from.pivot.unwrap_or_else(|| from.middle());
    match part {
        Part::Pivot => s.pivot = Some(add(pivot, d)),
        Part::Move => {
            let d = if constrain { snap_45(d) } else { d };
            s.to = from.to.map(|p| add(p, d));
            s.pivot = from.pivot.map(|p| add(p, d));
        }
        Part::Rotate => {
            let angle = |p: P| (p.1 - pivot.1).atan2(p.0 - pivot.0);
            let mut by = angle(now) - angle(start);
            if constrain {
                let step = 15f32.to_radians();
                by = (by / step).round() * step;
            }
            let (sin, cos) = by.sin_cos();
            s.to = from.to.map(|p| {
                let (x, y) = sub(p, pivot);
                add(pivot, (cos * x - sin * y, sin * x + cos * y))
            });
        }
        Part::Perspective(i) => s.to[i] = add(from.to[i], d),
        Part::Scale(i) => {
            let fixed = from.to[i ^ 3];
            let (u, v) = (sub(from.to[i ^ 3 ^ 1], fixed), sub(from.to[i ^ 3 ^ 2], fixed));
            let held = sub(from.to[i], fixed);
            if let (Some((a, b)), Some((a2, b2))) = (in_basis(u, v, held), in_basis(u, v, add(held, d))) {
                let mut f = (if a.abs() > 1e-6 { a2 / a } else { 1.0 }, if b.abs() > 1e-6 { b2 / b } else { 1.0 });
                if constrain {
                    let k = 1.0 + (d.0 * held.0 + d.1 * held.1) / (held.0 * held.0 + held.1 * held.1);
                    f = (k, k);
                }
                s.to = scale_about(from.to, fixed, u, v, f);
            }
        }
        Part::Side((a, b)) => {
            let other = |i: usize| if (a, b) == (0, 1) || (a, b) == (2, 3) { i ^ 2 } else { i ^ 1 };
            let origin = mul(add(from.to[other(a)], from.to[other(b)]), 0.5);
            let u = sub(mul(add(from.to[a], from.to[b]), 0.5), origin);
            let v = sub(from.to[b], from.to[a]);
            if let Some((along, _)) = in_basis(u, v, d) {
                s.to = scale_about(from.to, origin, u, v, (1.0 + along, 1.0));
            }
        }
        Part::Shear((a, b)) => {
            let side = sub(from.to[b], from.to[a]);
            let dir = mul(side, 1.0 / length(side).max(1e-6));
            let along = if constrain { mul(dir, d.0 * dir.0 + d.1 * dir.1) } else { d };
            s.to[a] = add(from.to[a], along);
            s.to[b] = add(from.to[b], along);
        }
    }
    s
}

/// The matrix of the pending transform, one row per line, and where the four corners are now.
fn matrix_info(s: &State) -> Vec<(String, String)> {
    let Some([a, b, c, d, tx, ty, g, h]) = s.matrix() else { return Vec::new() };
    let row = |x: f32, y: f32, z: f32| format!("{x:.4}  {y:.4}  {z:.4}");
    let mut info = vec![("Matrix".to_string(), row(a, c, tx)), (String::new(), row(b, d, ty)), (" ".to_string(), row(g, h, 1.0))];
    let corners = ["Top left", "Top right", "Bottom left", "Bottom right"];
    info.extend(corners.into_iter().zip(s.to).map(|(name, p)| (name.to_string(), format!("{:.1}, {:.1}", p.0, p.1))));
    info
}

/// `constrain-move`: the drag snaps to the nearest 45° direction (`gimptooltransformgrid.c`).
fn snap_45(d: P) -> P {
    let k = ((d.1.atan2(d.0) / std::f32::consts::FRAC_PI_4).round() as i32).rem_euclid(8);
    let each = d.0.hypot(d.1) / 2f32.sqrt();
    match k {
        0 | 4 => (d.0, 0.0),
        2 | 6 => (0.0, d.1),
        _ => (each.copysign(d.0), each.copysign(d.1)),
    }
}

/// `gimp_tool_shear_grid_motion`: one step of a shear drag from `last` to `now`; false while the direction is open.
fn shear(s: &mut State, last: P, now: P) -> bool {
    let d = sub(now, last);
    let horizontal = match s.horizontal {
        Some(h) => h,
        None if d.0.abs() > 5.0 || d.1.abs() > 5.0 => {
            s.horizontal = Some(d.0.abs() > d.1.abs());
            d.0.abs() > d.1.abs()
        }
        None => return false,
    };
    let [a, b, c, _] = s.to;
    if horizontal {
        s.shear += if now.1 > (a.1 + c.1) / 2.0 { d.0 } else { -d.0 };
    } else {
        s.shear += if now.0 > (a.0 + b.0) / 2.0 { d.1 } else { -d.1 };
    }
    set_shear(s, horizontal, s.shear);
    true
}

/// The frame sheared by `k` pixels along one direction (`gimp_transform_matrix_shear`), about the area's centre.
fn set_shear(s: &mut State, horizontal: bool, k: f32) {
    (s.horizontal, s.shear) = (Some(horizontal), k);
    let area = s.base.area;
    let (w, h) = (area.w.max(1) as f32, area.h.max(1) as f32);
    let (cx, cy) = (area.x as f32 + w / 2.0, area.y as f32 + h / 2.0);
    s.to = s.from.map(|p| if horizontal { (p.0 + k / h * (p.1 - cy), p.1) } else { (p.0, p.1 + k / w * (p.0 - cx)) });
}

/// `calc_lineintersect_ratio`: where the line `p1`–`p2` meets `q1`–`q2`, as the factor `p1` follows `p2` by.
fn intersect_ratio(p1: P, p2: P, q1: P, q2: P) -> f32 {
    let denom = (q2.1 - q1.1) * (p2.0 - p1.0) - (q2.0 - q1.0) * (p2.1 - p1.1);
    if denom == 0.0 {
        return 1.0;
    }
    let u = ((q2.1 - q1.1) * (q1.0 - p1.0) - (q1.1 - p1.1) * (q2.0 - q1.0)) / denom;
    u / (u - 1.0)
}

/// Handle Transform's *Add / Transform* drag: the handle `active` moves by `d` and the other points follow.
fn drag_handle(to: [P; 4], handles: usize, active: usize, d: P) -> [P; 4] {
    let moved = add(to[active], d);
    let mut new = to;
    new[active] = moved;
    match handles {
        1 => new = to.map(|p| add(p, d)),
        2 => {
            // 繞另一個控制點旋轉並等比縮放(複數除法)。
            let fixed = to[1 - active];
            let (a, b) = (sub(to[active], fixed), sub(moved, fixed));
            let n = a.0 * a.0 + a.1 * a.1;
            if n > 1e-9 {
                let z = ((b.0 * a.0 + b.1 * a.1) / n, (b.1 * a.0 - b.0 * a.1) / n);
                for i in 2..4 {
                    let p = sub(to[i], fixed);
                    new[i] = add(fixed, (z.0 * p.0 - z.1 * p.1, z.0 * p.1 + z.1 * p.0));
                }
            }
        }
        3 => {
            let fixed: Vec<P> = (0..3).filter(|&i| i != active).map(|i| to[i]).collect();
            let k = intersect_ratio(to[3], to[active], fixed[0], fixed[1]);
            new[3] = add(to[3], mul(d, k));
        }
        _ => {}
    }
    new
}

fn invert_point(m: Projective, p: P) -> Option<P> {
    let [a, b, c, d, tx, ty, g, h] = m.map(f64::from);
    let (x, y) = (p.0 as f64, p.1 as f64);
    // 解 (a − x g) X + (c − x h) Y = x − tx 與 (b − y g) X + (d − y h) Y = y − ty。
    let (m00, m01, m10, m11) = (a - x * g, c - x * h, b - y * g, d - y * h);
    let det = m00 * m11 - m01 * m10;
    (det.abs() > 1e-12).then(|| ((((x - tx) * m11 - m01 * (y - ty)) / det) as f32, ((m00 * (y - ty) - (x - tx) * m10) / det) as f32))
}

#[derive(Clone, Copy, Debug)]
enum Grab {
    Shear,
    Corner(usize),
    Unified(Part),
    /// 3D Transform: the vanishing point, moving (inside the frame) or rotating (outside).
    Camera,
    Slide,
    Turn,
    /// The handle, and whether it is only being relocated (*Move* mode).
    Handle(usize, bool),
}

struct Drag {
    start: P,
    last: P,
    from: State,
    grab: Grab,
    /// The axis a constrained 3D drag keeps to, once it has moved far enough to tell: `true` = horizontal.
    axis: Option<bool>,
}

/// `rotation_order` of the "Rotation order" option.
fn rotation_order(env: &ToolEnv) -> u8 {
    match env.options.get("rotation-order") {
        Some(Value::String(s)) => ROTATION_ORDERS.iter().position(|o| o.0 == s).unwrap_or(0) as u8,
        _ => 0,
    }
}

/// The nine places of GIMP's pivot selector, as fractions of the box.
const PIVOTS: [(&str, &str, (f64, f64)); 9] = [
    ("top-left", "Top left", (0.0, 0.0)),
    ("top", "Top", (0.5, 0.0)),
    ("top-right", "Top right", (1.0, 0.0)),
    ("left", "Left", (0.0, 0.5)),
    ("center", "Center", (0.5, 0.5)),
    ("right", "Right", (1.0, 0.5)),
    ("bottom-left", "Bottom left", (0.0, 1.0)),
    ("bottom", "Bottom", (0.5, 1.0)),
    ("bottom-right", "Bottom right", (1.0, 1.0)),
];

fn pivot_anchor(env: &ToolEnv) -> (f64, f64) {
    match env.options.get("pivot") {
        Some(Value::String(s)) => PIVOTS.iter().find(|p| p.0 == s).map_or((0.5, 0.5), |p| p.2),
        _ => (0.5, 0.5),
    }
}

/// In the order of GIMP's `rotation_order` numbers.
const ROTATION_ORDERS: [(&str, &str); 6] = [("xyz", "X, Y, Z"), ("zyx", "Z, Y, X"), ("yzx", "Y, Z, X"), ("xzy", "X, Z, Y"), ("zxy", "Z, X, Y"), ("yxz", "Y, X, Z")];

/// `CONSTRAINT_MIN_DIST`: screen pixels before a constrained drag picks its axis.
const CONSTRAINT_MIN_DIST: f32 = 8.0;

pub struct QuadTool {
    info: ToolInfo,
    kind: Kind,
    state: Option<State>,
    drag: Option<Drag>,
    image_per_screen: f32,
    shared: Shared,
}

fn interpolation(env: &ToolEnv) -> Interpolation {
    match env.options.get("interpolation") {
        Some(Value::String(s)) if s == "none" => Interpolation::None,
        Some(Value::String(s)) if s == "cubic" => Interpolation::Cubic,
        Some(Value::String(s)) if s == "nohalo" => Interpolation::NoHalo,
        Some(Value::String(s)) if s == "lohalo" => Interpolation::LoHalo,
        _ => Interpolation::Linear,
    }
}

impl QuadTool {
    pub fn new(kind: Kind, shared: Shared) -> Self {
        Self { info: info(kind), kind, state: None, drag: None, image_per_screen: 1.0, shared }
    }

    /// Takes over a pending frame left by another transform tool (only with a selection, see `control`).
    fn take_over(&mut self, env: &ToolEnv) -> bool {
        let mut slot = self.shared.lock().unwrap();
        if !slot.as_ref().is_some_and(|f| f.selection && frame::valid(f, env)) {
            return false;
        }
        self.state = slot.take().map(|f| State::from_frame(&f));
        true
    }

    fn shown(&self, s: &State) -> ToolOutput {
        let mut actions = vec![s.preview()];
        if matches!(self.kind, Kind::Perspective | Kind::Unified) {
            actions.push(Action::Info(matrix_info(s)));
        }
        ToolOutput {
            actions,
            overlay: Some(s.overlay(self.kind, self.image_per_screen)),
            cursor: Some(CursorHint::Crosshair),
            ..Default::default()
        }
    }

    fn discard(&mut self) -> ToolOutput {
        self.drag = None;
        self.state = None;
        let mut out = ToolOutput::action(Action::PreviewTransform(None));
        out.overlay = Some(Overlay::empty());
        out
    }

    fn reset(&mut self, env: &ToolEnv) -> ToolOutput {
        let mut out = self.discard();
        self.state = Frame::begin(env).ok().map(State::new);
        if let Some(s) = &self.state {
            out.overlay = Some(s.overlay(self.kind, self.image_per_screen));
        }
        out
    }

    fn apply(&mut self, env: &ToolEnv) -> ToolOutput {
        self.drag = None;
        let Some(s) = self.state.take() else { return ToolOutput::none() };
        let Some(matrix) = s.matrix().filter(|_| s.changed()) else { return ToolOutput::none() };
        if s.base.revision != env.revision {
            return self.discard();
        }
        frame::commit(&s.base, matrix, env, &self.info.label)
    }

    fn press(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        self.image_per_screen = e.image_per_screen;
        if !self.state.as_ref().is_some_and(|s| frame::valid(&s.base, env)) && !self.take_over(env) {
            match Frame::begin(env) {
                Ok(f) => self.state = Some(State::new(f)),
                Err(message) => return ToolOutput::action(Action::Message(message.into())),
            }
        }
        let reach = REACH * e.image_per_screen;
        let kind = self.kind;
        let Some(s) = self.state.as_mut() else { return ToolOutput::none() };
        s.base.interpolation = interpolation(env);
        let far = |p: P| length(sub(p, e.pos));
        let from = s.clone();
        let grab = match kind {
            Kind::Shear => Some(Grab::Shear),
            Kind::Depth => {
                let c = s.three().camera;
                // Without unified interaction every drag does what the mode says.
                let fixed = (env.options.bool("unified") == Some(false)).then(|| match env.options.get("mode-3d") {
                    Some(Value::String(m)) if m == "camera" => Grab::Camera,
                    Some(Value::String(m)) if m == "move" => Grab::Slide,
                    _ => Grab::Turn,
                });
                Some(if let Some(grab) = fixed {
                    grab
                } else if far((c.0 as f32, c.1 as f32)) <= reach {
                    Grab::Camera
                } else if inside(s.to, e.pos) {
                    Grab::Slide
                } else {
                    Grab::Turn
                })
            }
            Kind::Perspective => (0..4).min_by(|&a, &b| far(s.to[a]).total_cmp(&far(s.to[b]))).map(Grab::Corner),
            Kind::Unified => {
                let on = unified_spots(s, e.image_per_screen).into_iter().filter(|&(_, at)| far(at) <= reach).min_by(|a, b| far(a.1).total_cmp(&far(b.1)));
                Some(Grab::Unified(match on {
                    Some((part, _)) => part,
                    None if inside(s.to, e.pos) => Part::Move,
                    None => Part::Rotate,
                }))
            }
            Kind::Handle => {
                let mode = match env.options.get("handle-mode") {
                    Some(Value::String(m)) => m.as_str(),
                    _ => "add",
                };
                let on = (0..s.handles).filter(|&i| far(s.to[i]) <= reach).min_by(|&a, &b| far(s.to[a]).total_cmp(&far(s.to[b])));
                match (mode, on) {
                    ("remove", Some(i)) => {
                        // 移掉的點排到使用者控制點之後,繼續跟著其他點。
                        s.from[i..s.handles].rotate_left(1);
                        s.to[i..s.handles].rotate_left(1);
                        s.handles -= 1;
                        None
                    }
                    ("move", Some(i)) => Some(Grab::Handle(i, true)),
                    ("add", Some(i)) => Some(Grab::Handle(i, false)),
                    ("add", None) if s.handles < 4 => {
                        let n = s.handles;
                        match s.matrix().and_then(|m| invert_point(m, e.pos)) {
                            Some(origin) => {
                                let mut next = s.clone();
                                (next.from[n], next.to[n], next.handles) = (origin, e.pos, n + 1);
                                if next.matrix().is_some() {
                                    *s = next;
                                    Some(Grab::Handle(n, false))
                                } else {
                                    None
                                }
                            }
                            None => None,
                        }
                    }
                    _ => None,
                }
            }
        };
        let from = if matches!(grab, Some(Grab::Handle(..))) { s.clone() } else { from };
        let shown = s.clone();
        self.drag = grab.map(|grab| Drag { start: e.pos, last: e.pos, from, grab, axis: None });
        self.shown(&shown)
    }

    fn drag_to(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        self.image_per_screen = e.image_per_screen;
        let (Some(drag), Some(current)) = (self.drag.as_mut(), self.state.as_ref()) else { return ToolOutput::none() };
        let d = sub(e.pos, drag.start);
        let next = match drag.grab {
            Grab::Shear => {
                let mut next = current.clone();
                // 方向未定時起點不動,讓小幅移動累積。
                if shear(&mut next, drag.last, e.pos) {
                    drag.last = e.pos;
                }
                next
            }
            Grab::Corner(i) | Grab::Unified(Part::Perspective(i)) => {
                let on = |name: &str| env.options.bool(name).unwrap_or(false);
                perspective(&drag.from, i, d, on("constrain-perspective") != e.mods.shift, on("frompivot-perspective") != e.mods.ctrl)
            }
            // Scaling: Shift keeps the aspect, Ctrl flips "Scale around pivot" (`gimptooltransformgrid.c`).
            Grab::Unified(part @ (Part::Scale(_) | Part::Side(_))) => {
                let constrain = env.options.bool("constrain-scale").unwrap_or(false) != e.mods.shift;
                let mut next = unified(&drag.from, part, drag.start, e.pos, constrain);
                if env.options.bool("frompivot-scale").unwrap_or(false) != e.mods.ctrl {
                    keep_pivot(&drag.from, &mut next);
                }
                next
            }
            // Shift flips each "constrain" switch; Ctrl also constrains a rotation.
            Grab::Unified(part) => {
                let on = |name: &str, key: bool| env.options.bool(name).unwrap_or(false) != key;
                let constrain = match part {
                    Part::Move => on("constrain-move", e.mods.shift),
                    Part::Rotate => on("constrain-rotate", e.mods.shift || e.mods.ctrl),
                    Part::Shear(_) => on("constrain-shear", e.mods.shift),
                    _ => false,
                };
                unified(&drag.from, part, drag.start, e.pos, constrain)
            }
            Grab::Camera | Grab::Slide | Grab::Turn => {
                let mut next = drag.from.clone();
                let three = next.three_for(env);
                // "Constrain axis" (Shift flips it) keeps the drag to one direction; not along the Z axis (Ctrl).
                let constrain = env.options.bool("constrain-axis").unwrap_or(false) != e.mods.shift;
                let constrain = constrain && !(e.mods.ctrl && !matches!(drag.grab, Grab::Camera));
                // "Local frame" (Alt flips it). Rotation only uses it for a constrained or Z drag, as in GIMP.
                let local = env.options.bool("local-frame").unwrap_or(false) != e.mods.alt;
                let local = match drag.grab {
                    Grab::Slide => local,
                    Grab::Turn => local && (constrain || e.mods.ctrl),
                    _ => false,
                };
                if constrain && drag.axis.is_none() && !local && d.0.hypot(d.1) >= CONSTRAINT_MIN_DIST * e.image_per_screen {
                    drag.axis = Some(d.0.abs() >= d.1.abs());
                }
                let pos = match drag.axis.filter(|_| constrain && !local) {
                    Some(true) => (e.pos.0, drag.start.1),
                    Some(false) => (drag.start.0, e.pos.1),
                    None if constrain && !local => drag.start,
                    None => e.pos,
                };
                // In the local frame the constraint is on the plane's own axes.
                let mut keep = |v: (f64, f64)| {
                    if !constrain {
                        return Some(v);
                    }
                    if drag.axis.is_none() && d.0.hypot(d.1) >= CONSTRAINT_MIN_DIST * e.image_per_screen {
                        drag.axis = Some(v.0.abs() >= v.1.abs());
                    }
                    drag.axis.map(|x| if x { (v.0, 0.0) } else { (0.0, v.1) })
                };
                let (min, size) = next.start_corner();
                let pivot = three.pivot(min, size);
                let screen = 1.0 / e.image_per_screen;
                let three = match drag.grab {
                    Grab::Camera => {
                        let d = sub(pos, drag.start);
                        Three { camera: (three.camera.0 + d.0 as f64, three.camera.1 + d.1 as f64), ..three }
                    }
                    Grab::Slide if local && e.mods.ctrl => three.moved_along_normal((pos.0 - drag.start.0) as f64),
                    Grab::Slide if local => match three.local_delta(drag.start, pos, pivot, size).and_then(&mut keep) {
                        Some(delta) => three.moved_local(delta),
                        None => three,
                    },
                    Grab::Slide => three.moved(drag.start, pos, e.mods.ctrl),
                    _ => {
                        let Some(center) = three.project(pivot, pivot, size) else { return ToolOutput::none() };
                        if local && e.mods.ctrl {
                            let angle = |p: P| ((p.1 - center.1) as f64).atan2((p.0 - center.0) as f64);
                            let mut turn = angle(pos) - angle(drag.start);
                            turn -= (turn / std::f64::consts::TAU).round() * std::f64::consts::TAU;
                            three.turned_local([0.0, 0.0, -turn * three.facing(pivot, size)])
                        } else if local {
                            match three.local_turn(drag.start, pos, pivot, size, screen).and_then(&mut keep) {
                                Some((x, y)) => three.turned_local([x, y, 0.0]),
                                None => three,
                            }
                        } else {
                            three.rotated(drag.start, pos, center, screen, e.mods.ctrl)
                        }
                    }
                };
                next.set_three(three);
                next
            }
            Grab::Handle(i, relocate) => {
                let mut next = drag.from.clone();
                if relocate {
                    next.to[i] = add(next.to[i], d);
                } else {
                    next.to = drag_handle(next.to, next.handles, i, d);
                }
                next
            }
        };
        // *Move* 模式拖曳中控制點暫時離開原本的對應;放開時才依拖曳前的矩陣重算它的原位置,所以矩陣不變。
        if let Grab::Handle(i, true) = drag.grab {
            let mut shown = next.clone();
            if e.phase == PointerPhase::Up {
                if let Some(origin) = drag.from.matrix().and_then(|m| invert_point(m, shown.to[i])) {
                    shown.from[i] = origin;
                }
                if shown.matrix().is_none() {
                    shown = drag.from.clone();
                }
                self.state = Some(shown.clone());
                return self.shown(&shown);
            }
            self.state = Some(shown.clone());
            return ToolOutput { overlay: Some(shown.overlay(self.kind, self.image_per_screen)), ..Default::default() };
        }
        // 退化或整塊越過地平線的形狀不接受,停在上一個。
        if next.matrix().is_none() {
            return ToolOutput::none();
        }
        let mut next = next;
        next.base.interpolation = interpolation(env);
        let out = self.shown(&next);
        self.state = Some(next);
        out
    }
}

impl Tool for QuadTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn busy(&self) -> bool {
        self.drag.is_some()
    }

    fn activate(&mut self, env: &ToolEnv) -> ToolOutput {
        self.image_per_screen = env.image_per_screen;
        if !self.take_over(env) {
            return ToolOutput::none();
        }
        self.state.as_ref().map_or_else(ToolOutput::none, |s| self.shown(s))
    }

    /// A new rotation order or pivot restates the angles and offset; the shape stays.
    fn option_changed(&mut self, name: &str, _: &Value, env: &ToolEnv) -> ToolOutput {
        if name == "transform-type" {
            // Another target: drop what was pending and frame it.
            return self.reset(env);
        }
        if super::options::PREVIEW_OPTIONS.contains(&name) {
            let shown = self.state.clone();
            return shown.map_or_else(ToolOutput::none, |s| self.shown(&s));
        }
        if name == "interpolation" {
            let Some(s) = self.state.as_mut() else { return ToolOutput::none() };
            s.base.interpolation = interpolation(env);
            let shown = s.clone();
            return self.shown(&shown);
        }
        let Some(s) = self.state.as_mut().filter(|_| matches!(name, "rotation-order" | "pivot")) else { return ToolOutput::none() };
        s.set_three(s.three_for(env));
        let shown = s.clone();
        self.shown(&shown)
    }

    /// The rotation gesture for a pending 3D or Unified Transform (not in GIMP, where it turns the view).
    fn turn(&mut self, clockwise: f32, env: &ToolEnv) -> Option<ToolOutput> {
        let takes = matches!(self.kind, Kind::Depth | Kind::Unified);
        let s = self.state.as_mut().filter(|s| takes && frame::valid(&s.base, env))?;
        if self.drag.is_some() {
            return Some(ToolOutput::none());
        }
        if self.kind == Kind::Depth {
            let mut t = s.three_for(env);
            // Angle Z grows counter-clockwise.
            t.angle[2] = (t.angle[2] - f64::from(clockwise).to_radians() + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
            s.set_three(t);
        } else {
            let pivot = s.pivot.unwrap_or_else(|| s.middle());
            let (sin, cos) = clockwise.to_radians().sin_cos();
            s.to = s.to.map(|p| {
                let (x, y) = sub(p, pivot);
                add(pivot, (cos * x - sin * y, sin * x + cos * y))
            });
        }
        s.base.interpolation = interpolation(env);
        let shown = s.clone();
        Some(self.shown(&shown))
    }

    fn fields(&self) -> Vec<ToolField> {
        if let Some(s) = self.state.as_ref().filter(|_| self.kind == Kind::Depth) {
            let t = s.three();
            let field = |name, label, value, limit: f64| ToolField { name, label, value, min: -limit, max: limit };
            return vec![
                field("angle-x", "Angle X", t.angle[0].to_degrees(), 180.0),
                field("angle-y", "Angle Y", t.angle[1].to_degrees(), 180.0),
                field("angle-z", "Angle Z", t.angle[2].to_degrees(), 180.0),
                field("offset-x", "Offset X", t.offset[0], 65536.0),
                field("offset-y", "Offset Y", t.offset[1], 65536.0),
                field("offset-z", "Offset Z", t.offset[2], 65536.0),
                ToolField { name: "view", label: "Angle of view", value: t.view.to_degrees(), min: 0.0, max: 179.0 },
            ];
        }
        let Some(s) = self.state.as_ref().filter(|_| self.kind == Kind::Shear) else { return vec![] };
        let value = |horizontal: bool| if s.horizontal == Some(horizontal) { f64::from(s.shear) } else { 0.0 };
        let field = |name, label, value| ToolField { name, label, value, min: -65536.0, max: 65536.0 };
        vec![field("shear-x", "Shear X", value(true)), field("shear-y", "Shear Y", value(false))]
    }

    /// `shear_x_mag_changed` / `shear_y_mag_changed`: one direction at a time.
    fn set_field(&mut self, name: &str, value: f64, env: &ToolEnv) -> ToolOutput {
        let Some(s) = self.state.as_mut().filter(|s| frame::valid(&s.base, env)) else { return ToolOutput::none() };
        if self.kind == Kind::Depth {
            let mut t = s.three_for(env);
            match name {
                "angle-x" => t.angle[0] = value.to_radians(),
                "angle-y" => t.angle[1] = value.to_radians(),
                "angle-z" => t.angle[2] = value.to_radians(),
                "offset-x" => t.offset[0] = value,
                "offset-y" => t.offset[1] = value,
                "offset-z" => t.offset[2] = value,
                "view" => t.view = value.clamp(0.0, 179.0).to_radians(),
                _ => return ToolOutput::none(),
            }
            s.set_three(t);
        } else {
            set_shear(s, name == "shear-x", value as f32);
        }
        s.base.interpolation = interpolation(env);
        let shown = s.clone();
        self.shown(&shown)
    }

    fn control(&mut self, action: ControlAction, reason: ControlReason, env: &ToolEnv) -> ToolOutput {
        // With a selection the next transform tool carries on with what is pending.
        if reason == ControlReason::ToolHandoff && self.state.as_ref().is_some_and(|s| s.base.selection) {
            self.drag = None;
            *self.shared.lock().unwrap() = self.state.take().and_then(|s| s.to_frame());
            return ToolOutput::none();
        }
        let mut out = match action {
            ControlAction::Commit => self.apply(env),
            ControlAction::Halt if self.state.as_ref().is_some_and(State::changed) || reason == ControlReason::ExecutionFailed => self.discard(),
            ControlAction::Halt => {
                self.drag = None;
                self.state = None;
                ToolOutput::none()
            }
        };
        if matches!(self.kind, Kind::Perspective | Kind::Unified) {
            out.actions.push(Action::Info(Vec::new()));
        }
        out
    }

    fn refresh(&mut self, env: &ToolEnv) -> ToolOutput {
        if self.drag.is_some() || self.state.as_ref().is_some_and(|s| frame::valid(&s.base, env)) {
            return ToolOutput::none();
        }
        let had = self.state.is_some();
        self.image_per_screen = env.image_per_screen;
        if self.take_over(env) {
            let out = self.state.as_ref().map_or_else(ToolOutput::none, |s| self.shown(s));
            return out;
        }
        self.state = Frame::begin(env).ok().map(State::new);
        let overlay = match &self.state {
            Some(s) => Some(s.overlay(self.kind, self.image_per_screen)),
            None => had.then(Overlay::empty),
        };
        ToolOutput { overlay, ..Default::default() }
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
                let out = self.shown(&drag.from);
                self.state = Some(drag.from);
                out
            }
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    fn pending(&self, _env: &ToolEnv) -> bool {
        self.state.as_ref().is_some_and(State::changed)
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if !e.pressed || !self.state.as_ref().is_some_and(State::changed) {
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
        self.state.as_ref().is_some_and(State::changed).then(|| self.reset(env))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gimp_engine::LayerId;

    const SQUARE: [P; 4] = [(0.0, 0.0), (10.0, 0.0), (0.0, 10.0), (10.0, 10.0)];

    fn state() -> State {
        State::new(Frame {
            target: frame::Target::Layer,
            layer: LayerId(1),
            others: Vec::new(),
            area: Rect::new(0, 0, 10, 10),
            revision: 0,
            selection: false,
            center: (5.0, 5.0),
            angle: 0.0,
            size: (10.0, 10.0),
            pivot: None,
            interpolation: Interpolation::Linear,
            warp: None,
        })
    }

    fn at(m: Projective, p: P) -> P {
        let w = m[6] * p.0 + m[7] * p.1 + 1.0;
        ((m[0] * p.0 + m[2] * p.1 + m[4]) / w, (m[1] * p.0 + m[3] * p.1 + m[5]) / w)
    }

    fn close(a: P, b: P) -> bool {
        length(sub(a, b)) < 1e-3
    }

    #[test]
    fn the_homography_takes_each_point_to_its_target() {
        assert_eq!(homography(SQUARE, SQUARE), Some([1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]));
        let to = [(2.0, 0.0), (8.0, 0.0), (0.0, 10.0), (10.0, 10.0)];
        let m = homography(SQUARE, to).unwrap();
        assert!(SQUARE.iter().zip(to).all(|(&p, q)| close(at(m, p), q)), "{m:?}");
        assert!(m[7] != 0.0, "a trapezoid needs perspective");
        // 折成蝴蝶結時有點在地平線後面:照樣有矩陣,後面的部分由引擎裁掉(同 GIMP)。
        assert!(homography(SQUARE, [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]).is_some());
    }

    #[test]
    fn a_shear_drag_picks_its_direction_and_shifts_half_on_each_side() {
        let mut s = state();
        assert!(!shear(&mut s, (5.0, 8.0), (8.0, 8.0)), "3 pixels do not decide");
        assert!(shear(&mut s, (5.0, 8.0), (11.0, 8.0)));
        assert_eq!(s.horizontal, Some(true));
        // 在下半部往右拖 6:上緣左移 3、下緣右移 3。
        assert!(close(s.to[0], (-3.0, 0.0)) && close(s.to[2], (3.0, 10.0)), "{:?}", s.to);
    }

    #[test]
    fn unified_drags_keep_the_opposite_side_where_it_is() {
        let corner = unified(&state(), Part::Scale(3), (10.0, 10.0), (20.0, 15.0), false);
        assert!(close(corner.to[0], (0.0, 0.0)) && close(corner.to[3], (20.0, 15.0)) && close(corner.to[1], (20.0, 0.0)));
        let side = unified(&state(), Part::Side((1, 3)), (10.0, 5.0), (15.0, 9.0), false);
        assert!(close(side.to[0], (0.0, 0.0)) && close(side.to[3], (15.0, 10.0)), "{:?}", side.to);
        let sheared = unified(&state(), Part::Shear((0, 1)), (2.0, 0.0), (6.0, 7.0), true);
        assert!(close(sheared.to[0], (4.0, 0.0)) && close(sheared.to[2], (0.0, 10.0)));
    }

    #[test]
    fn scaling_around_the_pivot_leaves_it_in_place() {
        let mut from = state();
        from.pivot = Some((5.0, 5.0));
        let mut s = unified(&from, Part::Scale(3), (10.0, 10.0), (15.0, 15.0), false);
        keep_pivot(&from, &mut s);
        assert!(close(at(s.matrix().unwrap(), (5.0, 5.0)), (5.0, 5.0)), "{:?}", s.to);
        assert!(close(sub(s.to[3], s.to[0]), (15.0, 15.0)), "the size is the one the drag gave: {:?}", s.to);
    }

    #[test]
    fn handles_move_then_turn_and_scale_about_the_first_one() {
        assert_eq!(drag_handle(SQUARE, 1, 0, (2.0, 3.0))[3], (12.0, 13.0));
        // 兩個控制點:第二點繞第一點轉 90°,其他點跟著轉。
        let to = drag_handle(SQUARE, 2, 1, (-10.0, 10.0));
        assert!(close(to[0], (0.0, 0.0)) && close(to[2], (-10.0, 0.0)) && close(to[3], (-10.0, 10.0)), "{to:?}");
        // 三個控制點:第四點讓整體維持仿射。
        let to = drag_handle(SQUARE, 3, 1, (0.0, 4.0));
        assert!(close(to[3], (10.0, 14.0)), "{to:?}");
    }
}
