//! Measure: drag a line to read its length and angle; Shift adds a third point (the angle between two lines from the first
//! point); the endpoints can be dragged afterwards.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimpmeasuretool.c` (`button_press`, `motion`, `update_info`: distance and
//! width / height come from `p1 − p2` when there is a third point, the angle is shown as an absolute value in degrees, the
//! status text is `"%.1f pixels, %.2f° (%d × %d)"`), `gimptoolcompass.c` (the compass widget).
//!
//! Not aligned: the "Straighten" button and the info window (the readout is the status text only); distances are in
//! pixels (GIMP also shows the document unit); points are rounded to whole pixels like the compass does.

use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, HandleKind, Key, KeyEvent, Mods, Overlay,
    OverlayShape, OverlayStyle, PointerEvent, PointerPhase, Shortcut, Tool, ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const MEASURE: &str = "gimp:measure";

/// Screen pixels within which a press grabs an existing point.
const GRAB: f32 = 8.0;

pub fn measure_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(MEASURE),
        label: "Measure".into(),
        group: "View".into(),
        icon: "measure".into(),
        shortcut: Some(Shortcut { key: Key::Char('m'), mods: Mods { shift: true, ..Mods::default() } }),
        options: vec![],
        traits: ToolTraits { wants_click: false, preserve: true, ..Default::default() },
    }
}

/// The readout for 2 or 3 points (`gimp_measure_tool_update_info`); `None` with fewer than 2.
pub fn measure_text(points: &[(i32, i32)]) -> Option<String> {
    let [p0, p1, rest @ ..] = points else { return None };
    let (ax, ay) = ((p1.0 - p0.0) as f64, (p1.1 - p0.1) as f64);
    let (bx, by) = match rest.first() {
        Some(p2) => ((p2.0 - p0.0) as f64, (p2.1 - p0.1) as f64),
        None => (0.0, 0.0),
    };
    let (w, h) = ((ax - bx).abs(), (ay - by).abs());
    let distance = ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt();
    Some(format!("{distance:.1} pixels, {:.2}\u{b0} ({} \u{d7} {})", angle(points), w as i32, h as i32))
}

/// The absolute angle in degrees: of the first line against the horizontal, or between the two lines of three points.
pub fn angle(points: &[(i32, i32)]) -> f64 {
    let [p0, p1, rest @ ..] = points else { return 0.0 };
    let a1 = ((p1.1 - p0.1) as f64).atan2((p1.0 - p0.0) as f64);
    let a = match rest.first() {
        Some(p2) => {
            let a2 = ((p2.1 - p0.1) as f64).atan2((p2.0 - p0.0) as f64);
            let mut d = (a2 - a1).abs();
            if d > std::f64::consts::PI {
                d = 2.0 * std::f64::consts::PI - d;
            }
            d
        }
        None => a1.abs(),
    };
    a.to_degrees()
}

pub struct MeasureTool {
    info: ToolInfo,
    points: Vec<(i32, i32)>,
    /// The point being dragged.
    grab: Option<usize>,
}

impl MeasureTool {
    pub fn new() -> Self {
        Self { info: measure_info(), points: Vec::new(), grab: None }
    }

    fn output(&self) -> ToolOutput {
        let mut shapes = Vec::new();
        let at = |p: &(i32, i32)| (p.0 as f32 + 0.5, p.1 as f32 + 0.5);
        for p in self.points.iter().skip(1) {
            shapes.push((OverlayStyle::Rubber, OverlayShape::Polyline { points: vec![at(&self.points[0]), at(p)], closed: false }));
        }
        for p in &self.points {
            shapes.push((OverlayStyle::Handle, OverlayShape::Handle { at: at(p), kind: HandleKind::Square }));
        }
        let mut out = ToolOutput::none().with_overlay(Overlay { shapes });
        if let Some(t) = measure_text(&self.points) {
            out.actions.push(Action::Message(t));
        }
        out
    }

    fn clear(&mut self) -> ToolOutput {
        let had = !self.points.is_empty();
        self.points.clear();
        self.grab = None;
        ToolOutput { overlay: had.then(Overlay::empty), ..Default::default() }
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

    fn pointer(&mut self, e: &PointerEvent, _: &ToolEnv) -> ToolOutput {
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
                let mut out = self.output();
                out.cursor = Some(CursorHint::Crosshair);
                out
            }
            PointerPhase::Move => match self.grab {
                Some(i) => {
                    self.points[i] = pos;
                    self.output()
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

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && !self.points.is_empty() {
            return self.clear().consumed();
        }
        ToolOutput::none()
    }

    fn busy(&self) -> bool {
        self.grab.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_readout_follows_the_status_text_of_gimp() {
        assert_eq!(measure_text(&[(0, 0)]), None);
        assert_eq!(measure_text(&[(0, 0), (30, 40)]).unwrap(), "50.0 pixels, 53.13\u{b0} (30 \u{d7} 40)");
        // The angle is absolute: going up-left or down-left of the start gives the same value.
        assert_eq!(angle(&[(10, 10), (0, 0)]), angle(&[(10, 10), (0, 20)]));
    }

    #[test]
    fn a_third_point_measures_the_angle_between_the_lines_and_the_distance_between_the_ends() {
        let pts = [(0, 0), (10, 0), (0, 10)];
        assert!((angle(&pts) - 90.0).abs() < 1e-9);
        // distance, width and height use p1 − p2 (`ax − bx`, `ay − by`).
        assert_eq!(measure_text(&pts).unwrap(), "14.1 pixels, 90.00\u{b0} (10 \u{d7} 10)");
    }
}
