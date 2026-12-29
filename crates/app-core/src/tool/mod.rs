//! Tool framework (see `docs/tool-trait-draft.md`).
//!
//! A tool is a stateful event handler that lives in `app-core`, independent of the UI framework: the front end only
//! forwards pointer and keyboard events and draws the overlay a tool returns. Everything crossing the boundary is plain
//! data (events in, [`Action`]s and an [`Overlay`] out).

pub mod action;
pub mod builtin;
pub mod env;
pub mod executor;
pub mod guides;
pub mod host;
pub mod event;
pub mod options;
pub mod overlay;
pub mod pointer_synth;
pub mod registry;

pub use action::{Action, ViewAction, ViewTurn};
pub use env::{ReadSource, SourceHandle, ToolEnv, ToolQuery};
pub use host::{EngineEnvSource, EnvData, EnvSource, ToolHost};
pub use executor::{BACKLOG_LIMIT, Completion, CommandId, Executor, InteractionId, Running};
pub use event::{
    Button, Dir, Key, KeyEvent, ModKey, ModifierChange, Mods, PointerEvent, PointerPhase, PointerSample, PointerSource,
    ReleaseKind, Shortcut, ToolEvent,
};
pub use options::{OptionChoice, OptionScope, OptionWidget, ToolOptionSpec, ToolOptions};
pub use overlay::{HandleKind, Overlay, OverlayShape, OverlayStyle};
pub use pointer_synth::{ClickRule, PointerSynth, RawPointer};
pub use registry::{ToolFactory, ToolRegistry};

/// Stable identity, `namespace:name` like procedures (e.g. `gimp:rect-select`). Replaces the closed `Tool` enum.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ToolId(pub String);

impl ToolId {
    pub fn new(id: &str) -> Self {
        Self(id.to_string())
    }
}

/// What the front end needs to build a toolbox entry and the option bar.
#[derive(Clone, Debug)]
pub struct ToolInfo {
    pub id: ToolId,
    pub label: String,
    /// GIMP's toolbox group ("Select", "Paint", ...).
    pub group: String,
    /// Symbolic icon name, resolved by the front end.
    pub icon: String,
    pub shortcut: Option<Shortcut>,
    pub options: Vec<ToolOptionSpec>,
    pub traits: ToolTraits,
}

/// How modifier keys pressed *during* a drag are interpreted (GIMP `GimpToolActiveModifiers`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActiveModifiers {
    /// Modifiers mean the same thing at press time and during the drag.
    #[default]
    Same,
    /// The modifiers held at press time choose the mode (add / subtract / intersect); later changes mean something else.
    Separate,
}

/// Coordinate rounding the tool wants (GIMP `GimpCursorPrecision`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CoordPrecision {
    Pixel,
    PixelBorder,
    #[default]
    Subpixel,
}

/// Parts of the document a tool can ask to hear about (GIMP `GimpDirtyMask`, the subset we have).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DirtyKind {
    ImageSize,
    ImageStructure,
    Selection,
    ActiveLayer,
    LayerPixels,
    Path,
}

/// GIMP `GimpToolAction` without PAUSE / RESUME (we have no tool-driven redraw to pause).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlAction {
    /// Apply the operation in progress.
    Commit,
    /// Abandon it and return to the initial state.
    Halt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlReason {
    Escape,
    PointerLost,
    FocusLost,
    ToolChanged,
    /// The tool changed to one of the same [`ToolTraits::handoff_group`]: a tool that can pass what it holds on keeps it.
    ToolHandoff,
    DocumentSaving,
    DocumentClosed,
    Dirty(DirtyKind),
    ExecutionFailed,
}

/// Declarative behaviour, GIMP's `gimp_tool_control_set_*`: the session decides from this so a tool does not repeat the
/// same checks in every handler.
#[derive(Clone, Debug, Default)]
pub struct ToolTraits {
    /// The session classifies a release as a click (see [`ClickRule`]). Rect and polygon select want it.
    pub wants_click: bool,
    pub active_modifiers: ActiveModifiers,
    pub precision: CoordPrecision,
    /// Document changes the tool wants to be told about and the action the session performs for it.
    pub on_dirty: Vec<(DirtyKind, ControlAction)>,
    /// Leave the tool alone on `on_dirty` and layer switches (colour picker, magnify).
    pub preserve: bool,
    /// Tools of the same group can pass a pending operation on to each other: when the tool changes between two of
    /// them the old one is told `ControlReason::ToolHandoff` instead of `ToolChanged`, and the new one finds the
    /// operation where it was left.
    pub handoff_group: Option<&'static str>,
}

/// One typed value of a pending operation.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolField {
    pub name: &'static str,
    pub label: &'static str,
    pub value: f64,
    pub min: f64,
    pub max: f64,
}

/// A region the front end should show without selecting it: the magic wand at `at` with these options.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionRequest {
    pub layer: gimp_engine::LayerId,
    pub at: gimp_engine::Point,
    pub options: gimp_engine::command::WandOptions,
    /// Sample every 2^level image pixels: the resolution the view shows.
    pub level: u8,
}

/// A tool's answer to one event: all of it plain data.
#[derive(Clone, Debug, Default)]
pub struct ToolOutput {
    pub actions: Vec<Action>,
    /// `Some` replaces the overlay, `None` leaves it unchanged. An empty `Overlay` clears it.
    pub overlay: Option<Overlay>,
    pub cursor: Option<CursorHint>,
    /// `Some` replaces the region preview (`Some(None)` removes it), `None` leaves it unchanged.
    pub region: Option<Option<RegionRequest>>,
    /// Key / modifier events: `true` = handled, do not route further.
    pub consumed: bool,
    /// The status-bar hint (GIMP's `gimp_tool_replace_status`): `Some` replaces it (`Some(None)` removes it).
    pub status: Option<Option<&'static str>>,
}

impl ToolOutput {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn action(a: Action) -> Self {
        Self { actions: vec![a], ..Self::default() }
    }

    pub fn with_overlay(mut self, overlay: Overlay) -> Self {
        self.overlay = Some(overlay);
        self
    }

    pub fn consumed(mut self) -> Self {
        self.consumed = true;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorHint {
    Default,
    Crosshair,
    Brush,
    Wand,
    Move,
    Busy,
}

/// A tool. The methods run on the engine thread of the front end (NSH), so they must be quick: change the tool's own
/// state and return actions; never do image work here.
pub trait Tool: Send {
    fn info(&self) -> &ToolInfo;

    fn activate(&mut self, _env: &ToolEnv) -> ToolOutput {
        ToolOutput::none()
    }

    /// GIMP `control(action)`. Afterwards the tool has no interaction in progress. Cannot be refused.
    fn control(&mut self, action: ControlAction, reason: ControlReason, env: &ToolEnv) -> ToolOutput;

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput;
    /// 拖曳一個矩形時回傳它相對指標的位置:吸附就改用矩形的邊與中心,而不是指標本身。
    fn snap_box(&self) -> Option<guides::SnapBox> {
        None
    }

    fn modifiers_changed(&mut self, _c: &ModifierChange, _env: &ToolEnv) -> ToolOutput {
        ToolOutput::none()
    }

    /// The front end's clock (milliseconds since it started), for tools that act on a timer while a press is held
    /// (GIMP's `g_timeout_add`). Only called while the tool is `busy()`.
    fn tick(&mut self, _now_ms: u64, _env: &ToolEnv) -> ToolOutput {
        ToolOutput::none()
    }

    fn key(&mut self, _e: &KeyEvent, _env: &ToolEnv) -> ToolOutput {
        ToolOutput::none()
    }

    /// Other options that change with this one (choosing a brush loads the brush's own values).
    fn option_defaults(&self, _name: &str, _value: &gimp_engine::Value) -> Vec<(String, gimp_engine::Value)> {
        Vec::new()
    }

    fn option_changed(&mut self, _name: &str, _value: &gimp_engine::Value, _env: &ToolEnv) -> ToolOutput {
        ToolOutput::none()
    }

    /// Gives up the command being computed, keeping what the user has drawn (the Cancel button).
    fn cancel_running(&mut self, _env: &ToolEnv) -> ToolOutput {
        ToolOutput::none()
    }

    /// Notifications from the session (results, failures, document changes).
    fn event(&mut self, _e: &ToolEvent, _env: &ToolEnv) -> ToolOutput {
        ToolOutput::none()
    }

    /// Called when the tool was just selected and whenever no command is queued, so a tool can show handles for the
    /// current document before any click. Return an overlay only when it changed.
    fn refresh(&mut self, _env: &ToolEnv) -> ToolOutput {
        ToolOutput::none()
    }

    /// An operation is waiting to be confirmed (Enter) or cancelled (Escape): the front end shows the two buttons.
    /// Tools whose result already applied (the selection frames) stay `false`, as Escape would not undo it.
    fn pending(&self, _env: &ToolEnv) -> bool {
        false
    }

    /// 還在點範圍、尚未封閉:`Some(現在能不能封閉)`。浮動列此時給「完成圈選」而不是「套用」。
    fn unclosed(&self, _env: &ToolEnv) -> Option<bool> {
        None
    }

    fn close_shape(&mut self, _env: &ToolEnv) -> ToolOutput {
        ToolOutput::none()
    }

    /// Numbers of a pending operation that can also be typed (GIMP's on-canvas tool dialog). Empty = none.
    fn fields(&self) -> Vec<ToolField> {
        Vec::new()
    }

    /// A value typed into one of [`fields`](Self::fields).
    fn set_field(&mut self, _name: &str, _value: f64, _env: &ToolEnv) -> ToolOutput {
        ToolOutput::none()
    }

    /// A rotation gesture by `clockwise` degrees on the image. `None` = the tool has nothing to turn.
    fn turn(&mut self, _clockwise: f32, _env: &ToolEnv) -> Option<ToolOutput> {
        None
    }

    /// Tool-internal undo (e.g. remove the last polygon vertex). `Some` = handled, the document is not undone.
    fn undo(&mut self, _env: &ToolEnv) -> Option<ToolOutput> {
        None
    }

    fn redo(&mut self, _env: &ToolEnv) -> Option<ToolOutput> {
        None
    }

    /// A button of the tool's option bar (GIMP Measure's "Straighten"); `name` says which. The tool may ignore it.
    fn command(&mut self, _name: &str, _env: &ToolEnv) -> ToolOutput {
        ToolOutput::none()
    }

    /// Whether an interaction is in progress. For display and tests only; it never blocks switching tools.
    fn busy(&self) -> bool {
        false
    }
}
