//! Measure: drag a line to read its length and angle; Shift adds a third point (the angle between two lines from the first
//! point); the endpoints can be dragged afterwards.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimpmeasuretool.c` (`button_press`, `motion`, `update_info`: distance and
//! width / height come from `p1 − p2` when there is a third point, the angle is shown as an absolute value in degrees, the
//! status text is `"%.1f pixels, %.2f° (%d × %d)"`), `gimptoolcompass.c` (the compass widget).
//!
//! Also `gimptoolcompass.c` `update_angle` (the angle is measured against the nearest horizontal or vertical axis in Auto
//! orientation, and against the chosen axis otherwise; the axis points the way that gives an angle of at most 90°),
//! `gimpmeasuretool.c` `recalc_matrix` / `straighten_button_clicked` (rotate by the compass angle about the first point),
//! `gimp_unit_get_scaled_digits` (digits of the readout in a unit).
//!
//! The info window (`gimp_measure_tool_dialog_update`: Distance, Angle, Width, Height, each in pixels and, when the unit is
//! not pixels, in the unit) is `Action::Info`, shown when `use-info-window` is on (`gimpmeasureoptions.c`, default off).
//! Straighten follows the Transform option of `gimp_transform_options_gui` (Layer, Selection or Path). `gimp_measure_tool_modifier_key`: pressing or releasing the toggle key (Ctrl)
//! swaps Horizontal and Vertical (Auto stays); here that holds while the key is down.
//!
//! Not aligned: Straighten always uses the Adjust clipping (the other transform options are not offered); the interpolation option defaults to Cubic like GIMP's preference;
//! the compass is not drawn rotated by the view (the canvas is never rotated here).

use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, HandleKind, Key, KeyEvent, ModKey, ModifierChange, Mods, OptionChoice, OptionScope, OptionWidget, Overlay,
    OverlayShape, OverlayStyle, PointerEvent, PointerPhase, Shortcut, Tool, ToolEnv, ToolId, ToolInfo, ToolOptionSpec, ToolOutput, ToolTraits,
};
use gimp_engine::extension::{ParamSpec, ParamType};
use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{Command, Interpolation, Unit, Value};

pub const MEASURE: &str = "gimp:measure";

/// Screen pixels within which a press grabs an existing point.
const GRAB: f32 = 8.0;

/// `EPSILON` of `gimptoolcompass.c`.
const EPSILON: f64 = 1e-6;

pub fn measure_info() -> ToolInfo {
    let choice = |value: &str, label: &str| OptionChoice { value: Value::String(value.into()), label: label.into() };
    ToolInfo {
        id: ToolId::new(MEASURE),
        label: "Measure".into(),
        group: "View".into(),
        icon: "measure".into(),
        shortcut: Some(Shortcut { key: Key::Char('m'), mods: Mods { shift: true, ..Mods::default() } }),
        options: vec![
            ToolOptionSpec {
                param: ParamSpec {
                    name: "orientation".into(),
                    label: "Orientation".into(),
                    ty: ParamType::String,
                    default: Some(Value::String("auto".into())),
                    range: None,
                },
                group: "Measure".into(),
                widget: OptionWidget::Choice(vec![choice("auto", "Auto"), choice("horizontal", "Horizontal"), choice("vertical", "Vertical")]),
                scope: OptionScope::PerTool,
                when: vec![],
            },
            ToolOptionSpec {
                param: ParamSpec { name: "use-info-window".into(), label: "Use info window".into(), ty: ParamType::Bool, default: Some(Value::Bool(false)), range: None },
                group: "Measure".into(),
                widget: OptionWidget::Checkbox,
                scope: OptionScope::PerTool,
                when: vec![],
            },
            ToolOptionSpec {
                param: ParamSpec {
                    name: "transform-type".into(),
                    label: "Transform".into(),
                    ty: ParamType::String,
                    default: Some(Value::String("layer".into())),
                    range: None,
                },
                group: "Straighten".into(),
                widget: OptionWidget::Choice(vec![choice("layer", "Layer"), choice("selection", "Selection"), choice("path", "Path"), choice("image", "Image")]),
                scope: OptionScope::PerTool,
                when: vec![],
            },
            ToolOptionSpec {
                param: ParamSpec {
                    name: "interpolation".into(),
                    label: "Interpolation".into(),
                    ty: ParamType::String,
                    default: Some(Value::String("cubic".into())),
                    range: None,
                },
                group: "Straighten".into(),
                widget: OptionWidget::Choice(vec![choice("none", "None"), choice("linear", "Linear"), choice("cubic", "Cubic"), choice("nohalo", "NoHalo"), choice("lohalo", "LoHalo")]),
                scope: OptionScope::PerTool,
                when: vec![],
            },
        ],
        traits: ToolTraits { wants_click: false, preserve: true, ..Default::default() },
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Orientation {
    Auto,
    Horizontal,
    Vertical,
}

impl Orientation {
    /// The option's value; `flipped` (the toggle key is held) swaps Horizontal and Vertical.
    fn of(env: &ToolEnv, flipped: bool) -> Self {
        match (env.options.get("orientation"), flipped) {
            (Some(Value::String(s)), false) if s == "horizontal" => Orientation::Horizontal,
            (Some(Value::String(s)), true) if s == "horizontal" => Orientation::Vertical,
            (Some(Value::String(s)), false) if s == "vertical" => Orientation::Vertical,
            (Some(Value::String(s)), true) if s == "vertical" => Orientation::Horizontal,
            _ => Orientation::Auto,
        }
    }
}

/// The signed angle (radians) that turns the first line onto the reference axis, and the orientation that was
/// used (`gimp_tool_compass_update_angle`: `pixel_angle = atan2(r1 × r2, r1 · r2)`; with two points the axis is flipped when
/// the angle exceeds 90°, and Auto picks the vertical axis when the horizontal angle exceeds 45°). With a third point the
/// second line is the axis. Pixel space: the resolution only matters for the angle in the unit, which GIMP shows the same
/// way when the resolution is square.
pub fn compass_angle(points: &[(i32, i32)], orientation: Orientation) -> f64 {
    let [p0, p1, rest @ ..] = points else { return 0.0 };
    let r1 = ((p1.0 - p0.0) as f64, (p1.1 - p0.1) as f64);
    let angle_to = |r2: (f64, f64)| (r1.0 * r2.1 - r1.1 * r2.0).atan2(r1.0 * r2.0 + r1.1 * r2.1);
    if let Some(p2) = rest.first() {
        return angle_to(((p2.0 - p0.0) as f64, (p2.1 - p0.1) as f64));
    }
    // The axis: along x for Horizontal, up (−y, `angle −= π/2`) for Vertical; flipped when the angle would pass 90°.
    let axis = |vertical: bool| {
        let r2 = if vertical { (0.0, -1.0) } else { (1.0, 0.0) };
        let a = angle_to(r2);
        if a.abs() > std::f64::consts::FRAC_PI_2 + EPSILON { angle_to((-r2.0, -r2.1)) } else { a }
    };
    match orientation {
        Orientation::Horizontal => axis(false),
        Orientation::Vertical => axis(true),
        Orientation::Auto => {
            let h = axis(false);
            if h.abs() <= std::f64::consts::FRAC_PI_4 + EPSILON { h } else { axis(true) }
        }
    }
}

/// The absolute angle in degrees (`fabs(pixel_angle)`).
pub fn angle(points: &[(i32, i32)], orientation: Orientation) -> f64 {
    compass_angle(points, orientation).abs().to_degrees()
}

/// Digits that tell neighbouring pixels apart in `unit` at `ppi` (`gimp_unit_get_scaled_digits`).
fn scaled_digits(unit: Unit, ppi: f64) -> usize {
    let one_pixel = unit.from_pixels(1.0, ppi);
    ((1.0 / one_pixel).log10().ceil().max(0.0) as usize).max(unit.digits())
}

/// The info window's rows (`gimp_measure_tool_dialog_update`): pixels first, then the value in the unit when it is not pixels;
/// empty with fewer than 2 points. The angle in the unit equals the pixel angle here (the window shows it only when they differ).
pub fn info_rows(points: &[(i32, i32)], orientation: Orientation, unit: Unit, res: gimp_engine::Resolution) -> Vec<(String, String)> {
    let [p0, p1, rest @ ..] = points else { return Vec::new() };
    let (ax, ay) = ((p1.0 - p0.0) as f64, (p1.1 - p0.1) as f64);
    let (bx, by) = match rest.first() {
        Some(p2) => ((p2.0 - p0.0) as f64, (p2.1 - p0.1) as f64),
        None => (0.0, 0.0),
    };
    let (w, h) = ((ax - bx).abs(), (ay - by).abs());
    let pixel_distance = ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt();
    let mut rows = vec![
        ("Distance".to_owned(), format!("{pixel_distance:.1} pixels")),
        ("Angle".to_owned(), format!("{:.2}\u{b0}", angle(points, orientation))),
        ("Width".to_owned(), format!("{} pixels", w as i32)),
        ("Height".to_owned(), format!("{} pixels", h as i32)),
    ];
    if unit != Unit::Pixel {
        let inch_distance = ((ax - bx) / res.x).hypot((ay - by) / res.y);
        let digits = if inch_distance > 0.0 { scaled_digits(unit, pixel_distance / inch_distance) } else { 0 };
        let (dw, dh) = (scaled_digits(unit, res.x), scaled_digits(unit, res.y));
        let name = unit.abbreviation();
        rows[0].1 += &format!("  {:.digits$} {name}", inch_distance / unit.inches().unwrap_or(1.0));
        rows[2].1 += &format!("  {:.dw$} {name}", unit.from_pixels(w, res.x));
        rows[3].1 += &format!("  {:.dh$} {name}", unit.from_pixels(h, res.y));
    }
    rows
}

/// The readout for 2 or 3 points (`gimp_measure_tool_dialog_update`); `None` with fewer than 2. In pixels it is
/// `"%.1f pixels, %.2f° (%d × %d)"`, in another unit `"%.Nf <unit>, %.2f° (%.Nf × %.Nf)"`.
pub fn measure_text(points: &[(i32, i32)], orientation: Orientation, unit: Unit, res: gimp_engine::Resolution) -> Option<String> {
    let [p0, p1, rest @ ..] = points else { return None };
    let (ax, ay) = ((p1.0 - p0.0) as f64, (p1.1 - p0.1) as f64);
    let (bx, by) = match rest.first() {
        Some(p2) => ((p2.0 - p0.0) as f64, (p2.1 - p0.1) as f64),
        None => (0.0, 0.0),
    };
    let (w, h) = ((ax - bx).abs(), (ay - by).abs());
    let pixel_distance = ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt();
    let deg = angle(points, orientation);
    if unit == Unit::Pixel {
        return Some(format!("{pixel_distance:.1} pixels, {deg:.2}\u{b0} ({} \u{d7} {})", w as i32, h as i32));
    }
    // The distance is taken through inches, so a non-square resolution is honoured.
    let inch_distance = ((ax - bx) / res.x).hypot((ay - by) / res.y);
    let unit_distance = inch_distance / unit.inches().unwrap_or(1.0);
    let digits = if inch_distance > 0.0 { scaled_digits(unit, pixel_distance / inch_distance) } else { 0 };
    let (dw, dh) = (scaled_digits(unit, res.x), scaled_digits(unit, res.y));
    Some(format!(
        "{unit_distance:.digits$} {}, {deg:.2}\u{b0} ({:.dw$} \u{d7} {:.dh$})",
        unit.abbreviation(),
        unit.from_pixels(w, res.x),
        unit.from_pixels(h, res.y)
    ))
}

pub struct MeasureTool {
    info: ToolInfo,
    points: Vec<(i32, i32)>,
    /// The point being dragged.
    grab: Option<usize>,
    /// The orientation toggle key is held.
    flipped: bool,
}

impl MeasureTool {
    pub fn new() -> Self {
        Self { info: measure_info(), points: Vec::new(), grab: None, flipped: false }
    }

    fn output(&self, env: &ToolEnv) -> ToolOutput {
        let mut shapes = Vec::new();
        let at = |p: &(i32, i32)| (p.0 as f32 + 0.5, p.1 as f32 + 0.5);
        for p in self.points.iter().skip(1) {
            shapes.push((OverlayStyle::Rubber, OverlayShape::Polyline { points: vec![at(&self.points[0]), at(p)], closed: false }));
        }
        for p in &self.points {
            shapes.push((OverlayStyle::Handle, OverlayShape::Handle { at: at(p), kind: HandleKind::Square }));
        }
        let mut out = ToolOutput::none().with_overlay(Overlay { shapes });
        let orientation = Orientation::of(env, self.flipped);
        if let Some(t) = measure_text(&self.points, orientation, env.unit, env.resolution) {
            out.actions.push(Action::Message(t));
        }
        if env.options.bool("use-info-window").unwrap_or(false) {
            out.actions.push(Action::Info(info_rows(&self.points, orientation, env.unit, env.resolution)));
        }
        out
    }

    fn clear(&mut self) -> ToolOutput {
        let had = !self.points.is_empty();
        self.points.clear();
        self.grab = None;
        ToolOutput { overlay: had.then(Overlay::empty), actions: if had { vec![Action::Info(Vec::new())] } else { Vec::new() }, ..Default::default() }
    }
}

impl Default for MeasureTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for MeasureTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        self.clear()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let pos = (e.pos.0.round() as i32, e.pos.1.round() as i32);
        match e.phase {
            PointerPhase::Down => {
                let reach = GRAB * e.image_per_screen.max(1e-6);
                let near = self.points.iter().position(|p| ((p.0 as f32 - e.pos.0).powi(2) + (p.1 as f32 - e.pos.1).powi(2)).sqrt() <= reach);
                self.grab = match near {
                    Some(i) => Some(i),
                    None if e.mods.shift && self.points.len() == 2 => {
                        self.points.push(pos);
                        Some(2)
                    }
                    None => {
                        self.points = vec![pos, pos];
                        Some(1)
                    }
                };
                let mut out = self.output(env);
                out.cursor = Some(CursorHint::Crosshair);
                out
            }
            PointerPhase::Move => match self.grab {
                Some(i) => {
                    self.points[i] = pos;
                    self.output(env)
                }
                None => ToolOutput::none(),
            },
            PointerPhase::Up => {
                self.grab = None;
                ToolOutput::none()
            }
            PointerPhase::Cancel => self.clear(),
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    fn modifiers_changed(&mut self, c: &ModifierChange, env: &ToolEnv) -> ToolOutput {
        if c.changed != ModKey::Ctrl || self.flipped == c.pressed {
            return ToolOutput::none();
        }
        self.flipped = c.pressed;
        if self.points.len() < 2 { ToolOutput::none() } else { self.output(env) }
    }

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && !self.points.is_empty() {
            return self.clear().consumed();
        }
        ToolOutput::none()
    }

    /// "Straighten" (`gimp_measure_tool_straighten_button_clicked`): rotates the active layer by the compass angle about the
    /// first point, then the tool halts. Clipping is Adjust; the interpolation is the option.
    fn command(&mut self, name: &str, env: &ToolEnv) -> ToolOutput {
        let (true, Some(layer)) = (name == "straighten" && self.points.len() >= 2, env.active_layer) else { return ToolOutput::none() };
        let theta = compass_angle(&self.points, Orientation::of(env, self.flipped));
        let (sin, cos) = theta.sin_cos();
        let (cx, cy) = (self.points[0].0 as f64, self.points[0].1 as f64);
        // `gimp_transform_matrix_rotate_center`: x' = R (x − c) + c.
        let matrix = [cos as f32, sin as f32, -sin as f32, cos as f32, (cx - cos * cx + sin * cy) as f32, (cy - sin * cx - cos * cy) as f32];
        let mut out = self.clear();
        let doc = env.doc;
        let interpolation = match env.options.get("interpolation") {
            Some(Value::String(s)) if s == "none" => Interpolation::None,
            Some(Value::String(s)) if s == "linear" => Interpolation::Linear,
            Some(Value::String(s)) if s == "nohalo" => Interpolation::NoHalo,
            Some(Value::String(s)) if s == "lohalo" => Interpolation::LoHalo,
            _ => Interpolation::Cubic,
        };
        out.actions.push(Action::Execute(match env.options.get("transform-type") {
            Some(Value::String(s)) if s == "selection" => Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Transform { matrix: gimp_engine::projective(matrix), interpolation } },
            Some(Value::String(s)) if s == "path" => Command::TransformPath { doc, matrix: gimp_engine::projective(matrix) },
            Some(Value::String(s)) if s == "image" => Command::TransformImage { doc, matrix: gimp_engine::projective(matrix), interpolation, resize: Default::default() },
            _ => Command::Transform { doc, layer, matrix: gimp_engine::projective(matrix), interpolation, resize: Default::default() },
        }));
        out
    }

    fn busy(&self) -> bool {
        self.grab.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gimp_engine::Resolution;

    const PX: Unit = Unit::Pixel;
    const RES: Resolution = Resolution { x: 300.0, y: 300.0 };
    use Orientation::*;

    #[test]
    fn the_readout_in_pixels_follows_the_status_text_of_gimp() {
        assert_eq!(measure_text(&[(0, 0)], Auto, PX, RES), None);
        // 30 × 40: the horizontal angle (53.13°) is past 45°, so Auto measures against the vertical axis: 36.87°.
        assert_eq!(measure_text(&[(0, 0), (30, 40)], Auto, PX, RES).unwrap(), "50.0 pixels, 36.87\u{b0} (30 \u{d7} 40)");
        assert_eq!(measure_text(&[(0, 0), (30, 40)], Horizontal, PX, RES).unwrap(), "50.0 pixels, 53.13\u{b0} (30 \u{d7} 40)");
        assert_eq!(measure_text(&[(0, 0), (30, 40)], Vertical, PX, RES).unwrap(), "50.0 pixels, 36.87\u{b0} (30 \u{d7} 40)");
    }

    #[test]
    fn the_info_window_rows_give_pixels_and_then_the_unit() {
        assert!(info_rows(&[(0, 0)], Auto, PX, RES).is_empty());
        let rows = info_rows(&[(0, 0), (30, 40)], Horizontal, PX, RES);
        let text: Vec<_> = rows.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        assert_eq!(text, ["Distance: 50.0 pixels", "Angle: 53.13\u{b0}", "Width: 30 pixels", "Height: 40 pixels"]);
        // In inches at 300 ppi: 50 px = 0.1667 in; every row keeps its pixel value first.
        let inch = info_rows(&[(0, 0), (30, 40)], Horizontal, Unit::Inch, RES);
        assert!(inch[0].1.starts_with("50.0 pixels  0.") && inch[2].1.starts_with("30 pixels  0.1"), "{inch:?}");
    }

    #[test]
    fn the_axis_flips_so_a_line_in_any_direction_gives_an_angle_up_to_90_degrees() {
        // The same line drawn the other way, and mirrored, reads the same.
        for p in [(100, 10), (-100, 10), (100, -10), (-100, -10)] {
            assert!((angle(&[(0, 0), p], Auto) - 5.71).abs() < 0.01, "{p:?}: {}", angle(&[(0, 0), p], Auto));
        }
        assert!((angle(&[(0, 0), (0, 50)], Auto) - 0.0).abs() < 1e-9, "a vertical line is straight against the vertical axis");
        assert!((angle(&[(0, 0), (0, 50)], Horizontal) - 90.0).abs() < 1e-9);
    }

    #[test]
    fn a_third_point_measures_the_angle_between_the_lines_and_the_distance_between_the_ends() {
        let pts = [(0, 0), (10, 0), (0, 10)];
        assert!((angle(&pts, Auto) - 90.0).abs() < 1e-9);
        // distance, width and height use p1 − p2 (`ax − bx`, `ay − by`).
        assert_eq!(measure_text(&pts, Auto, PX, RES).unwrap(), "14.1 pixels, 90.00\u{b0} (10 \u{d7} 10)");
    }

    #[test]
    fn another_unit_reads_through_inches_with_digits_that_tell_pixels_apart() {
        // 300 ppi: 300 px is one inch; an inch shows 3 digits, a pixel is 0.0033 in so 3 digits suffice.
        assert_eq!(measure_text(&[(0, 0), (300, 0)], Auto, Unit::Inch, RES).unwrap(), "1.000 in, 0.00\u{b0} (1.000 \u{d7} 0.000)");
        // Millimetres: a pixel is 0.0847 mm, so 2 digits (the unit's own) are enough, and 3 would be too many.
        assert_eq!(measure_text(&[(0, 0), (300, 0)], Auto, Unit::Millimeter, RES).unwrap(), "25.40 mm, 0.00\u{b0} (25.40 \u{d7} 0.00)");
        // A low resolution needs more digits than the unit's default (72 ppi: a pixel is 0.0139 in → 2 → at least 3).
        assert_eq!(scaled_digits(Unit::Inch, 72.0), 3);
        assert_eq!(scaled_digits(Unit::Inch, 5000.0), 4);
    }
}
