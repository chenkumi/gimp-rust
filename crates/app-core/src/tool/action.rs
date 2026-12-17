//! What a tool asks the session to do. Plain data, executed by the session (phase 3).

use gimp_engine::{Command, Rect, Rgba};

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
    /// `anchor` in screen coordinates.
    ZoomAt { anchor: (f32, f32), factor: f32 },
    /// Image coordinates.
    ZoomToRect(Rect),
    FitImage,
    /// Screen pixels.
    PanBy { dx: f32, dy: f32 },
}
