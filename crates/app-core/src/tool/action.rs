//! What a tool asks the session to do. Plain data, executed by the session (phase 3).

use gimp_engine::{Command, Rgba};
use proto_common::Viewport;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// One command, one undo step. Always goes through the document's ordered queue; the result comes back as a
    /// [`ToolEvent`](super::ToolEvent).
    Execute(Command),
    /// Same path as `Execute`, with an explicit label for the property bar (default: the command's undo label).
    Task { label: String, command: Command },

    /// Open a transaction (a gesture made of several commands). At most one at a time; the session owns it.
    BeginTransaction { label: String },
    /// A command inside the open transaction, including `StrokeBegin` / `StrokeSegment` / `StrokeEnd`.
    TxExecute(Command),
    CommitTransaction,
    AbortTransaction,

    SetForeground(Rgba),
    SetBackground(Rgba),
    /// View changes are executed by the front end's viewport and never enter the document's undo history.
    View(ViewAction),
    Message(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ViewAction {
    /// Zoom by `factor`, keeping the image point `at` where it is on screen.
    ZoomAt { at: (f32, f32), factor: f32 },
    /// Two corners in image coordinates. In: the rectangle fills the view. Out: the view shrinks so that it would fit
    /// into the rectangle (GIMP `gimp_display_shell_scale_to_rectangle`).
    ZoomToRect { from: (f32, f32), to: (f32, f32), out: bool },
    FitImage,
    /// Screen pixels.
    PanBy { dx: f32, dy: f32 },
}

impl ViewAction {
    /// Applies the action to a viewport showing an image of size `image` in a view of size `view`.
    pub fn apply(&self, vp: &mut Viewport, view: (f32, f32), image: (f32, f32)) {
        let screen = |vp: &Viewport, p: (f32, f32)| (p.0 * vp.zoom + vp.pan_x, p.1 * vp.zoom + vp.pan_y);
        match *self {
            ViewAction::ZoomAt { at, factor } => {
                let (x, y) = screen(vp, at);
                vp.zoom_at(x, y, factor);
            }
            ViewAction::ZoomToRect { from, to, out } => {
                let (w, h) = (((to.0 - from.0).abs() * vp.zoom).max(1.0), ((to.1 - from.1).abs() * vp.zoom).max(1.0));
                let factor = if out { (w / view.0).max(h / view.1) } else { (view.0 / w).min(view.1 / h) };
                let zoom = (vp.zoom * factor).clamp(Viewport::MIN_ZOOM, Viewport::MAX_ZOOM);
                let rect_center = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
                let view_center = (view.0 / 2.0, view.1 / 2.0);
                // In: the rectangle's centre goes to the view's centre. Out: what was at the view's centre goes to
                // where the rectangle's centre was.
                let (point, target) = if out {
                    (vp.screen_to_image(view_center.0, view_center.1), screen(vp, rect_center))
                } else {
                    (rect_center, view_center)
                };
                *vp = Viewport { zoom, pan_x: target.0 - point.0 * zoom, pan_y: target.1 - point.1 * zoom };
            }
            ViewAction::FitImage => *vp = Viewport::fit(image.0, image.1, view.0, view.1),
            ViewAction::PanBy { dx, dy } => vp.pan_by(dx, dy),
        }
    }
}
