//! What a tool asks the session to do. Plain data, executed by the session (phase 3).

use gimp_engine::{Projective, Command, Interpolation, LayerId, Rgba};
use proto_common::Viewport;

use super::builtin::magnify::zoom_step;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// One command, one undo step. Always goes through the document's ordered queue; the result comes back as a
    /// [`ToolEvent`](super::ToolEvent).
    Execute(Command),
    /// Same path as `Execute`, with an explicit label for the property bar (default: the command's undo label).
    Task { label: String, command: Command },

    /// Takes back the last undo step, in order with the commands: a tool that redoes its own step with new values
    /// (the adjustable selection rectangle).
    Undo,

    /// Open a transaction (a gesture made of several commands). At most one at a time; the session owns it.
    BeginTransaction { label: String },
    /// A command inside the open transaction, including `StrokeBegin` / `StrokeSegment` / `StrokeEnd`.
    TxExecute(Command),
    CommitTransaction,
    AbortTransaction,

    /// A command shown as a live preview that stays up between gestures (`None` removes it): the document does not change
    /// until [`Action::CommitPreview`]. The dialogs' filter preview, for a tool whose operation is still being adjusted.
    PreviewCommand { label: String, command: Option<Command> },
    /// Makes the preview of [`Action::PreviewCommand`] one undo step.
    CommitPreview,

    /// Shows a transformation that is not applied yet (`None` removes it). The document does not change.
    PreviewTransform(Option<(LayerId, Projective, Interpolation)>),

    /// Shows a displacement map that is not committed yet (`None` removes it); the Warp tool's preview.
    PreviewWarp(Option<(LayerId, std::sync::Arc<gimp_engine::warp::WarpMap>, Interpolation)>),

    /// The Warp tool's Create Animation: a new document with this many frames of the layer warped by the map.
    Animate(LayerId, std::sync::Arc<gimp_engine::warp::WarpMap>, Interpolation, u32),

    SetForeground(Rgba),
    /// Append a picked colour to the selected palette (the picker's palette target).
    AddPaletteColor(Rgba),
    SetBackground(Rgba),
    /// View changes are executed by the front end's viewport and never enter the document's undo history.
    View(ViewAction),
    Message(String),
    /// The rows (label, value) of the tool's info window (`GimpToolGui`, e.g. the Measure tool's Distance / Angle / Width /
    /// Height); empty closes it.
    Info(Vec<(String, String)>),
    /// Choose the selected layers (the align tool picking on the canvas); `primary` becomes the active one.
    SelectLayers { primary: gimp_engine::LayerId, layers: Vec<gimp_engine::LayerId> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ViewAction {
    /// Zoom by `factor`, keeping the image point `at` where it is on screen.
    ZoomAt { at: (f32, f32), factor: f32 },
    /// Two corners in image coordinates. In: the rectangle fills the view. Out: the view shrinks so that it would fit
    /// into the rectangle (GIMP `gimp_display_shell_scale_to_rectangle`).
    ZoomToRect { from: (f32, f32), to: (f32, f32), out: bool },
    FitImage,
    /// View > Fill Window (`gimp_display_shell_scale_fill`): the image covers the view, centred.
    FillWindow,
    /// Screen pixels.
    PanBy { dx: f32, dy: f32 },
    /// One zoom preset in or out (GIMP `view-zoom-in` / `view-zoom-out`).
    Step { out: bool },
    /// 100% (GIMP `view-zoom-1-1`).
    ActualSize,
    /// An exact zoom factor from the View > Zoom menu (GIMP `view-zoom-explicit`): `GIMP_ZOOM_TO`, centred when the image fits
    /// in the view, else on the view's centre (`zoom_from_menu`).
    ZoomTo(f32),
    /// View > Center Image: the zoom stays.
    Center,
}

/// Keeps the image from being scrolled out of sight, after GIMP's `gimp_display_shell_scroll_clamp_and_update`
/// (`gimpdisplayshell-scroll.c`, `OVERPAN_FACTOR` 0.5), applied to every scroll and scale: while the image is larger
/// than the view, the view centre stays on the image; otherwise the image centre stays in the view.
pub fn clamp_pan(vp: &mut Viewport, view: (f32, f32), image: (f32, f32)) {
    let clamp = |pan: f32, size: f32, view: f32| {
        let size = size * vp.zoom;
        let (min, max) = if view < size { (view / 2.0 - size, view / 2.0) } else { (-size / 2.0, view - size / 2.0) };
        pan.clamp(min, max)
    };
    let (x, y) = (clamp(vp.pan_x, image.0, view.0), clamp(vp.pan_y, image.1, view.1));
    (vp.pan_x, vp.pan_y) = (x, y);
}

/// Zooms without a pointer position. The focus, per axis, is GIMP's "best guess" (`gimpdisplayshell-scale.c`,
/// `gimp_display_shell_scale_get_zoom_focus`): the image centre while the image fits in the view before and after,
/// otherwise the view centre.
fn zoom_from_menu(vp: &mut Viewport, zoom: f32, view: (f32, f32), image: (f32, f32)) {
    let zoom = zoom.clamp(Viewport::MIN_ZOOM, Viewport::MAX_ZOOM);
    let focus = |pan: f32, size: f32, view: f32| {
        let fits = pan >= 0.0 && pan + size * vp.zoom <= view && size * zoom <= view;
        if fits { pan + size * vp.zoom / 2.0 } else { view / 2.0 }
    };
    let (x, y) = (focus(vp.pan_x, image.0, view.0), focus(vp.pan_y, image.1, view.1));
    vp.zoom_at(x, y, zoom / vp.zoom);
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
            ViewAction::FillWindow => {
                let zoom = (view.0 / image.0).max(view.1 / image.1).clamp(Viewport::MIN_ZOOM, Viewport::MAX_ZOOM);
                *vp = Viewport { zoom, pan_x: (view.0 - image.0 * zoom) / 2.0, pan_y: (view.1 - image.1 * zoom) / 2.0 };
            }
            ViewAction::PanBy { dx, dy } => vp.pan_by(dx, dy),
            ViewAction::Step { out } => {
                let zoom = zoom_step(out, vp.zoom as f64) as f32;
                zoom_from_menu(vp, zoom, view, image);
            }
            ViewAction::ActualSize => zoom_from_menu(vp, 1.0, view, image),
            ViewAction::ZoomTo(zoom) => zoom_from_menu(vp, zoom, view, image),
            ViewAction::Center => (vp.pan_x, vp.pan_y) = ((view.0 - image.0 * vp.zoom) / 2.0, (view.1 - image.1 * vp.zoom) / 2.0),
        }
        clamp_pan(vp, view, image);
    }
}
