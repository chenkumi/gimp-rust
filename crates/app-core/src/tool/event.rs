//! Input and notification events. All plain data.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerPhase {
    Down,
    Move,
    Up,
    /// The interaction was taken away (capture lost, focus lost, tool switched). No `Up` follows.
    Cancel,
    /// Movement with no button pressed.
    Hover,
}

/// How a release is classified, GIMP `GimpButtonReleaseType`. Only meaningful on `Up`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseKind {
    Normal,
    /// The tool wants clicks and the release was within the click time and distance of the press. The event's
    /// position is the press position.
    Click,
    /// No motion at all between press and release.
    NoMotion,
    /// Another button was held at release (GIMP; not produced yet, see the draft's list of differences).
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Primary,
    Secondary,
    Middle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModKey {
    Shift,
    Ctrl,
    Alt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerSource {
    Mouse,
    Pen,
    Eraser,
    Touch,
}

/// A sample the platform merged into an event (high-rate pens), oldest first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerSample {
    pub pos: (f32, f32),
    pub pressure: f32,
    pub tilt: (f32, f32),
    pub time_us: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointerEvent {
    pub phase: PointerPhase,
    /// Image coordinates.
    pub pos: (f32, f32),
    /// Physical screen pixels, for drag-distance tests.
    pub screen_pos: (f32, f32),
    /// `None` for `Hover` and `Cancel`.
    pub button: Option<Button>,
    /// 1 single, 2 double, 3 triple (GIMP `GimpButtonPressType`). Set on `Down`.
    pub click_count: u8,
    /// `Some` only when `phase == Up`.
    pub release: Option<ReleaseKind>,
    pub mods: Mods,
    pub source: PointerSource,
    /// 1.0 for a mouse.
    pub pressure: f32,
    pub tilt: (f32, f32),
    /// Monotonic microseconds.
    pub time_us: u64,
    /// 1 / zoom.
    pub image_per_screen: f32,
    /// Samples since the previous event, oldest first; empty when nothing was merged.
    pub coalesced: Vec<PointerSample>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Escape,
    Enter,
    Backspace,
    Delete,
    Arrow(Dir),
    Char(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub mods: Mods,
    pub pressed: bool,
}

/// A key plus modifiers; a tool's default shortcut is one of these, not a bare character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub key: Key,
    pub mods: Mods,
}

/// Modifier keys changed in the middle of a drag (GIMP's active modifier state).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModifierChange {
    pub mods: Mods,
    pub changed: ModKey,
    pub pressed: bool,
}

/// Session -> tool notifications.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolEvent {
    ActionFailed { message: String },
    /// Only delivered to the interaction that issued the command.
    CommandFinished,
    /// The revision changed (undo, another front end).
    DocumentChanged,
    ActiveLayerChanged,
    SelectionChanged,
}
