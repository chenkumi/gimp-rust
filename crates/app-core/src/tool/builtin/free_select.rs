//! Free Select: a hand-drawn region made of polygonal and free-hand segments.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimpfreeselecttool.c` (shortcut F, the selection options; `commit` and
//! `select` -> `gimp_channel_select_polygon`), `gimppolygonselecttool.c` and `app/display/gimptoolpolygon.c`
//! (`button_press`, `button_release`, `motion`, `should_close`, `move_segment_vertex_to`, `key_press`).
//!
//! Aligned:
//! - A click adds a polygon vertex, a press-drag-release adds a free segment (a point per motion event) that starts at
//!   the press; a release without drag reverts the free points of the segment.
//! - The shape closes when the button is released near the first point (3+ points, nothing moved: the grab radius is
//!   half the 13 px circle handle), or on the second click of a double click.
//! - A press near a vertex (and no Shift, `suppress_handles`) grabs it; dragging moves it and the free points of the two
//!   segments next to it follow (a similarity transform that keeps the other end, `fit_segment`). Also when closed.
//! - The selection is applied when the shape closes and again after every vertex move (one undo step, replaced each
//!   time); an unclosed shape is selected on Enter or when the tool changes, as `gimp_free_select_tool_commit`. A
//!   change of the document by something else drops the shape.
//! - Ctrl (the constrain modifier) holds new vertices to 15 degree steps from the previous vertex.
//! - Backspace removes the last segment, or re-opens a closed shape; Esc cancels; Enter commits; a double click inside
//!   a closed shape commits. The modifiers at the first press choose the operation (Shift add, Ctrl subtract, both
//!   intersect), as `operation_at_start`.
//! - The fill is `gimp_channel_select_polygon` (even-odd, antialias option default on, "Feather edges" wraps the new
//!   shape), see the engine's `Selection::polygon`.
//!
//! Not aligned:
//! - Hovering draws the pending segment from the last vertex to the pointer (`gimp_tool_polygon_hover`): it jumps to
//!   the first point where a click would close the shape, is not drawn over a grabbable vertex, and Ctrl holds its
//!   15 degree steps. The status hints are those of
//!   `gimp_tool_polygon_status_update`.
//! - Vertex moves use the similarity fit as read from the function name; the exact `fit_segment` was not compared.

use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{Command, Value};

use super::options::free_select_options;
use super::select::op_from_mods;
use crate::tool::{
    Action, ActiveModifiers, ControlAction, ControlReason, CoordPrecision, CursorHint, DirtyKind, HandleKind, Key, KeyEvent,
    Mods, Overlay, OverlayShape, OverlayStyle, PointerEvent, PointerPhase, ReleaseKind, Shortcut, Tool, ToolEnv, ToolEvent,
    ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const FREE_SELECT: &str = "gimp:free-select";

/// `POINT_GRAB_THRESHOLD_SQ`: `GIMP_CANVAS_HANDLE_SIZE_CIRCLE` (13) / 2 screen pixels.
const GRAB: f32 = 6.5;

pub fn free_select_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(FREE_SELECT),
        label: "Free Select".into(),
        group: "Select".into(),
        icon: "free-select".into(),
        shortcut: Some(Shortcut { key: Key::Char('f'), mods: Mods::default() }),
        options: free_select_options(),
        traits: ToolTraits {
            wants_click: true,
            active_modifiers: ActiveModifiers::Separate,
            precision: CoordPrecision::Subpixel,
            // `dirty_mask SELECTION`; our shape is not applied yet, so a selection made by something else wins.
            on_dirty: vec![(DirtyKind::ImageSize, ControlAction::Halt), (DirtyKind::Selection, ControlAction::Halt)],
            preserve: false,
            handoff_group: None,
        },
    }
}

type P = (f32, f32);

fn dist(a: P, b: P) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// `gimp_display_shell_constrain_line` with `GIMP_CONSTRAIN_LINE_15_DEGREES`: the length stays, the angle is rounded.
fn constrained(from: P, to: P) -> P {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let len = (dx * dx + dy * dy).sqrt();
    if len == 0.0 {
        return to;
    }
    let step = 15f32.to_radians();
    let a = (dy.atan2(dx) / step).round() * step;
    (from.0 + len * a.cos(), from.1 + len * a.sin())
}

/// Even-odd point in polygon.
pub(super) fn inside(points: &[P], p: P) -> bool {
    let mut odd = false;
    for i in 0..points.len() {
        let (a, b) = (points[i], points[(i + 1) % points.len()]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < a.0 + (p.1 - a.1) * (b.0 - a.0) / (b.1 - a.1) {
            odd = !odd;
        }
    }
    odd
}

/// Maps `src` (a run of points) so that its first point lands on `start` and its last on `end`: a rotation, scale and
/// translation, which is what keeps a free-hand segment's shape while one of its ends moves.
fn fit(src: &[P], start: P, end: P) -> Vec<P> {
    let (s0, e0) = (src[0], src[src.len() - 1]);
    let (ax, ay) = (e0.0 - s0.0, e0.1 - s0.1);
    let (bx, by) = (end.0 - start.0, end.1 - start.1);
    let den = ax * ax + ay * ay;
    if den < 1e-9 {
        return src.iter().map(|p| (p.0 + start.0 - s0.0, p.1 + start.1 - s0.1)).collect();
    }
    // The complex quotient b / a.
    let (qx, qy) = ((bx * ax + by * ay) / den, (by * ax - bx * ay) / den);
    src.iter()
        .map(|p| {
            let (rx, ry) = (p.0 - s0.0, p.1 - s0.1);
            (start.0 + rx * qx - ry * qy, start.1 + rx * qy + ry * qx)
        })
        .collect()
}

struct Press {
    /// The grabbed vertex (index into `segs`).
    grab: Option<usize>,
    /// The points of the segments before and after the grabbed vertex when it was grabbed.
    saved: Option<(Vec<P>, Vec<P>)>,
    modified: bool,
    double: bool,
}

/// The selection the closed shape has made while it stays adjustable.
struct Live {
    /// The document revision it belongs to; `None` until the command has finished.
    revision: Option<u64>,
    sent_at: u64,
    /// The last undo step is this selection, so the next one takes it back first.
    own_step: bool,
    points: Vec<P>,
}

#[derive(Default)]
pub struct FreeSelectTool {
    live: Option<Live>,
    points: Vec<P>,
    /// Indices into `points` where a segment ends (the first is the first point).
    segs: Vec<usize>,
    closed: bool,
    op: Option<SelectionOp>,
    press: Option<Press>,
    /// The selection was sent; the shape stays on screen until its result arrives.
    pending: bool,
}

impl FreeSelectTool {
    pub fn new() -> Self {
        Self::default()
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn cleared(&mut self) -> ToolOutput {
        self.reset();
        ToolOutput { overlay: Some(Overlay::empty()), status: Some(None), ..Default::default() }
    }

    fn shown(&self) -> ToolOutput {
        let mut shapes = Vec::new();
        if self.points.len() > 1 {
            shapes.push((OverlayStyle::Rubber, OverlayShape::Polyline { points: self.points.clone(), closed: self.closed }));
        }
        for &i in &self.segs {
            shapes.push((OverlayStyle::Handle, OverlayShape::Handle { at: self.points[i], kind: HandleKind::Circle }));
        }
        ToolOutput { overlay: Some(Overlay { shapes }), cursor: Some(CursorHint::Crosshair), ..Default::default() }
    }

    /// The pending segment (`gimp_tool_polygon_hover`).
    fn hover(&self, e: &PointerEvent) -> ToolOutput {
        if self.press.is_some() {
            return ToolOutput::none();
        }
        let status = |s| ToolOutput { status: Some(Some(s)), ..Default::default() };
        let grabbed = !e.mods.shift && self.grab_at(e.pos, e.image_per_screen).is_some();
        let Some(&last) = self.segs.last() else { return status("Click-Drag adds a free segment, Click adds a polygonal segment") };
        if self.closed {
            return status(if grabbed { "Click-Drag to move segment vertex" } else { "Return commits, Escape cancels, Backspace re-opens shape" });
        }
        let closes = self.points.len() >= 3 && dist(e.pos, self.points[0]) < GRAB * e.image_per_screen;
        let to = match () {
            _ if closes => Some(self.points[0]),
            _ if grabbed => None,
            _ if e.mods.ctrl => Some(constrained(self.points[last], e.pos)),
            _ => Some(e.pos),
        };
        let mut out = self.shown();
        out.status = Some(Some(match () {
            _ if closes => "Click to close shape",
            _ if grabbed => "Click-Drag to move segment vertex",
            _ => "Return commits, Escape cancels, Backspace removes last segment",
        }));
        if let (Some(to), Some(overlay)) = (to, &mut out.overlay) {
            let from = *self.points.last().unwrap_or(&self.points[last]);
            overlay.shapes.push((OverlayStyle::Rubber, OverlayShape::Polyline { points: vec![from, to], closed: false }));
        }
        out
    }

    fn grab_at(&self, pos: P, per_screen: f32) -> Option<usize> {
        let r = GRAB * per_screen;
        self.segs
            .iter()
            .enumerate()
            .map(|(k, &i)| (k, dist(self.points[i], pos)))
            .filter(|&(_, d)| d < r)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| k)
    }

    /// `gimp_tool_polygon_should_close`.
    fn should_close(&self, p: &Press, pos: P, per_screen: f32) -> bool {
        if p.modified || self.closed || self.segs.is_empty() || self.points.len() < 3 {
            return false;
        }
        p.double || dist(pos, self.points[0]) < GRAB * per_screen
    }

    fn move_vertex(&mut self, k: usize, to: P) {
        let Some(Press { saved: Some((lower, higher)), .. }) = &self.press else { return };
        let i = self.segs[k];
        if k > 0 {
            let from = self.segs[k - 1];
            let fitted = fit(lower, lower[0], to);
            self.points[from..=i].copy_from_slice(&fitted);
        }
        if k + 1 < self.segs.len() {
            let upto = self.segs[k + 1];
            let fitted = fit(higher, to, higher[higher.len() - 1]);
            self.points[i..=upto].copy_from_slice(&fitted);
        }
        if self.segs.len() == 1 {
            self.points[0] = to;
        }
    }

    /// The commands that select the shape as it is now, in place of the step before; empty when nothing changed.
    fn apply(&mut self, env: &ToolEnv) -> Vec<Action> {
        if self.points.len() < 3 || self.live.as_ref().is_some_and(|l| l.points == self.points) {
            return Vec::new();
        }
        let own = self.live.as_ref().is_some_and(|l| l.own_step && (l.revision.is_some() || env.in_flight > 0 || env.revision != l.sent_at));
        self.live = Some(Live { revision: None, sent_at: env.revision, own_step: true, points: self.points.clone() });
        let antialias = env.options.bool("antialias").unwrap_or(true);
        let shape = SelectionShape::Polygon { points: self.points.clone(), antialias };
        let shape = match env.options.bool("feather") {
            Some(true) => SelectionShape::Feathered {
                shape: Box::new(shape),
                radius: env.options.float("feather-radius").map_or(10.0, |r| r as f32),
            },
            _ => shape,
        };
        let op = self.op.unwrap_or(SelectionOp::Replace);
        let undo = own.then_some(Action::Undo);
        undo.into_iter().chain([Action::Task { label: "Free select".into(), command: Command::Select { doc: env.doc, op, shape } }]).collect()
    }

    /// `gimp_free_select_tool_select`: nothing is selected from fewer than three points.
    fn commit(&mut self, env: &ToolEnv) -> ToolOutput {
        let actions = self.apply(env);
        if actions.is_empty() {
            return self.cleared();
        }
        self.pending = true;
        self.press = None;
        let mut out = self.shown();
        out.actions = actions;
        out
    }

    fn remove_last_segment(&mut self) -> ToolOutput {
        if self.closed {
            self.closed = false;
            return self.shown();
        }
        self.segs.pop();
        match self.segs.last() {
            None => self.cleared(),
            Some(&i) => {
                self.points.truncate(i + 1);
                self.shown()
            }
        }
    }
}

impl Tool for FreeSelectTool {
    fn info(&self) -> &ToolInfo {
        static INFO: std::sync::OnceLock<ToolInfo> = std::sync::OnceLock::new();
        INFO.get_or_init(free_select_info)
    }

    fn control(&mut self, action: ControlAction, reason: ControlReason, env: &ToolEnv) -> ToolOutput {
        if self.pending {
            // The selection arrived (or failed): the shape is no longer needed.
            return self.cleared();
        }
        // 閉合後套用的選取是自己改的;是不是別人改的由 `refresh` 比版本。
        if self.live.is_some() && matches!(reason, ControlReason::Dirty(_)) {
            return ToolOutput::none();
        }
        let leaving = matches!(reason, ControlReason::ToolChanged | ControlReason::ToolHandoff | ControlReason::DocumentSaving);
        if action == ControlAction::Commit && leaving && !self.points.is_empty() {
            return self.commit(env);
        }
        if action == ControlAction::Commit && leaving {
            return ToolOutput::none();
        }
        self.cleared()
    }

    fn option_changed(&mut self, name: &str, _: &Value, env: &ToolEnv) -> ToolOutput {
        // `gimp_free_select_tool_options_notify`:閉合後可調整中的選取照新選項重做。
        if matches!(name, "antialias" | "feather" | "feather-radius") && !self.pending {
            if let Some(l) = &mut self.live {
                l.points.clear();
                return ToolOutput { actions: self.apply(env), ..Default::default() };
            }
        }
        ToolOutput::none()
    }

    fn refresh(&mut self, env: &ToolEnv) -> ToolOutput {
        if env.in_flight > 0 || self.pending {
            return ToolOutput::none();
        }
        let Some(l) = &mut self.live else { return ToolOutput::none() };
        match l.revision {
            None => {
                l.own_step &= env.revision != l.sent_at;
                l.revision = Some(env.revision);
                ToolOutput::none()
            }
            Some(at) if at != env.revision => self.cleared(),
            Some(_) => ToolOutput::none(),
        }
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        if self.pending {
            return ToolOutput::none();
        }
        match e.phase {
            PointerPhase::Down => {
                let double = e.click_count >= 2;
                let grab = if e.mods.shift { None } else { self.grab_at(e.pos, e.image_per_screen) };
                if let Some(k) = grab {
                    let i = self.segs[k];
                    let lower = (k > 0).then(|| self.points[self.segs[k - 1]..=i].to_vec()).unwrap_or_default();
                    let higher = (k + 1 < self.segs.len()).then(|| self.points[i..=self.segs[k + 1]].to_vec()).unwrap_or_default();
                    self.press = Some(Press { grab, saved: Some((lower, higher)), modified: false, double });
                } else if self.closed {
                    // A double click inside the closed shape commits.
                    if double && inside(&self.points, e.pos) {
                        return self.commit(env);
                    }
                    return ToolOutput::none();
                } else {
                    if self.points.is_empty() {
                        self.op = Some(op_from_mods(e.mods));
                    }
                    let at = match self.segs.last() {
                        Some(&i) if e.mods.ctrl => constrained(self.points[i], e.pos),
                        _ => e.pos,
                    };
                    self.points.push(at);
                    self.segs.push(self.points.len() - 1);
                    self.press = Some(Press { grab: None, saved: None, modified: false, double });
                }
                self.shown()
            }
            PointerPhase::Move => {
                let Some(p) = &mut self.press else { return ToolOutput::none() };
                match p.grab {
                    Some(k) => {
                        p.modified = true;
                        // The constraint is based on the vertex before, or the last one when the first is moved.
                        let to = if e.mods.ctrl && self.segs.len() > 1 {
                            let base = if k == 0 { self.segs.len() - 1 } else { k - 1 };
                            constrained(self.points[self.segs[base]], e.pos)
                        } else {
                            e.pos
                        };
                        self.move_vertex(k, to);
                    }
                    None => self.points.push(e.pos),
                }
                self.shown()
            }
            PointerPhase::Up => {
                let Some(mut p) = self.press.take() else { return ToolOutput::none() };
                match e.release {
                    Some(ReleaseKind::Click | ReleaseKind::NoMotion) => {
                        p.modified = false;
                        if p.grab.is_none() {
                            // Free points that were added by tiny movements.
                            if let Some(&i) = self.segs.last() {
                                self.points.truncate(i + 1);
                            }
                        }
                    }
                    Some(ReleaseKind::Cancel) => {
                        match p.grab {
                            Some(k) => {
                                // Back to where the grab started.
                                self.press = Some(p);
                                if let Some(Press { saved: Some((lo, hi)), .. }) = &self.press {
                                    let i = self.segs[k];
                                    if k > 0 {
                                        let from = self.segs[k - 1];
                                        self.points[from..=i].copy_from_slice(lo);
                                    }
                                    if k + 1 < self.segs.len() {
                                        let upto = self.segs[k + 1];
                                        self.points[i..=upto].copy_from_slice(hi);
                                    }
                                }
                                self.press = None;
                                return self.shown();
                            }
                            None => return self.remove_last_segment(),
                        }
                    }
                    _ => {
                        if p.grab.is_none() {
                            self.segs.push(self.points.len() - 1);
                        }
                    }
                }
                // After a drag the position is where it ended, after a click it is the press.
                if self.should_close(&p, e.pos, e.image_per_screen) {
                    self.closed = true;
                }
                // 閉合時、以及閉合後每次移動頂點都立刻套用。
                let actions = if self.closed { self.apply(env) } else { Vec::new() };
                let mut out = self.shown();
                out.actions = actions;
                out
            }
            PointerPhase::Cancel => {
                self.press = None;
                self.cleared()
            }
            PointerPhase::Hover => self.hover(e),
        }
    }

    fn event(&mut self, e: &ToolEvent, _: &ToolEnv) -> ToolOutput {
        match e {
            ToolEvent::ActionFailed { .. } if self.pending => self.cleared(),
            _ => ToolOutput::none(),
        }
    }

    fn pending(&self, _env: &ToolEnv) -> bool {
        !self.points.is_empty() && !self.pending && self.live.is_none()
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if !e.pressed || self.points.is_empty() || self.pending {
            return ToolOutput::none();
        }
        let out = match e.key {
            Key::Enter => self.commit(env),
            Key::Escape => self.cleared(),
            Key::Backspace => self.remove_last_segment(),
            _ => return ToolOutput::none(),
        };
        ToolOutput { consumed: true, ..out }
    }

    fn busy(&self) -> bool {
        self.press.is_some() || self.pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_constraint_rounds_the_angle_to_15_degrees_and_keeps_the_length() {
        let p = constrained((0.0, 0.0), (10.0, 1.0));
        assert!(p.1.abs() < 1e-4 && (p.0 - (101f32).sqrt()).abs() < 1e-3, "{p:?}");
        let q = constrained((0.0, 0.0), (10.0, 10.0));
        assert!((q.0 - q.1).abs() < 1e-3, "45 degrees is a multiple of 15: {q:?}");
    }

    #[test]
    fn a_fitted_run_keeps_its_ends_where_asked() {
        let run = [(0.0, 0.0), (5.0, 3.0), (10.0, 0.0)];
        let f = fit(&run, (0.0, 0.0), (0.0, 20.0));
        assert_eq!((f[0], f[2]), ((0.0, 0.0), (0.0, 20.0)));
        // The middle point is the same share along and the same distance (doubled by the scale) to the side.
        assert!((f[1].1 - 10.0).abs() < 1e-3, "{:?}", f[1]);
    }

    #[test]
    fn even_odd_inside() {
        let sq = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert!(inside(&sq, (5.0, 5.0)) && !inside(&sq, (15.0, 5.0)));
    }
}
