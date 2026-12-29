//! UI-framework-independent application layer shared by every front-end prototype.
//!
//! - [`Session`]: owns the engine and one document; turns UI [`Intent`]s into engine commands.
//! - [`Model`]: the view model both UIs render (layer rows, tool state, task progress).
//! - [`TileSource`]: pulls changed display tiles for a viewport (the "event -> render side pulls tiles" pipeline).
//! - [`Scenario`]: a deterministic scripted interaction, so two front-ends run the *same* workload.
//! - [`Metrics`]: intent-to-screen latency and frame-time statistics, split by "engine busy" vs "idle".

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gimp_engine::command::{BrushSettings, LayerPatch, LayerPosition, SelectionShape, StrokeSample};
use gimp_engine::render::{DisplayTileKey, RenderRequest, TilePixels, TileVersion};
use gimp_engine::{Point, 
    BlendSpace, ColorSpace, Command, DisplayFormat, DocId, Engine, EngineEvent, LayerId, LayerKind, PixelFormat,
    ProcedureCall, Rect, Rgba, Size, SubscribeOptions, TaskId, TaskState, TextParams, Value,
};
use gimp_engine_mem::MemEngine;
pub use gimp_engine_mem::{file_formats, inspect_import, FormatEntry, ImportInfo};
pub use gimp_engine_mem::{Histogram, HistogramChannel, HISTOGRAM_BINS};
pub use proto_common::Viewport;

mod link_watch;
pub mod new_image;
pub mod workspace;
pub use workspace::{Tab, Workspace};
pub use gimp_engine_mem::{is_xcf_path, buffer_names, delete_buffer, load_plugins, PrintImage};
pub mod system_clipboard;
pub mod ants;
pub mod brush_spec;
pub mod curve_editor;
pub mod levels_pick;
pub mod mypaint_brushes;
mod builtin_data;
pub mod templates;
pub mod tool_presets;
pub mod work_state;
pub mod prefs;
pub mod color_history;
pub mod color_scales;
pub mod dynamics_files;
pub mod filter_presets;
pub mod recent;
pub mod resources;
pub mod color_selectors;
pub mod palette_formats;
pub mod paintable;
pub use gimp_engine_mem::default_threads;

/// 依偏好設定 `threads` 決定引擎的執行緒數;啟動時、任何運算之前呼叫。
pub fn apply_thread_preference() {
    let n = prefs::get("threads").and_then(|v| v.parse::<f64>().ok()).map_or_else(default_threads, |v| (v as usize).max(1));
    gimp_engine_mem::set_threads(n);
}
pub use gimp_engine_mem::METADATA_FIELDS;
pub mod screenshot;
pub mod size_entry;
pub mod contact_sheet;
pub mod gfig;
pub mod i18n;
pub mod image_map;
pub mod scripts;
mod sample;
pub mod stabilizer;
pub mod text_edit;
pub mod text_markup;
pub mod tool;
pub use sample::pick_text;
pub use stabilizer::{StabilizerKind, StrokeStabilizer};

pub const TILE: u32 = gimp_engine_mem::DISPLAY_TILE;

/// How a new selection combines with the existing one (Shift = Add, Alt = Subtract, both = Intersect in GIMP).
pub use gimp_engine::command::SelectionOp;

#[derive(Clone, Debug, PartialEq)]
pub struct LayerRow {
    pub id: LayerId,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub blend: gimp_engine::BlendMode,
    pub active: bool,
    /// Selected in the layers panel (GIMP's selected layers). The active layer is always among them.
    pub selected: bool,
    pub locked: bool,
    /// Position / alpha / visibility locks and the colour tag.
    pub flags: gimp_engine::LayerFlags,
    pub offset: Point,
    pub size: Size,
    /// Without an alpha channel the layer is always opaque: Clear and the eraser paint the background colour.
    pub has_alpha: bool,
    /// Layer mask and its state (show it instead of the layer, paint on it, apply it to the layer).
    pub has_mask: bool,
    pub mask_show: bool,
    pub mask_edit: bool,
    pub mask_apply: bool,
    /// The path the mask follows and its feather radius.
    pub vector_mask: Option<(gimp_engine::PathId, f32)>,
    /// Floating selection, not anchored yet.
    pub floating: bool,
    /// Non-destructive filters on the layer, bottom first.
    pub effects: Vec<gimp_engine::EffectInfo>,
    /// The content of a text layer.
    pub text: Option<Arc<gimp_engine::TextParams>>,
    /// Comes from an external file (Open as Link Layer).
    pub link: bool,
    /// The content of a vector layer.
    pub vector: Option<Arc<gimp_engine::VectorParams>>,
    /// Layer group: the rows that follow it with a larger `depth` are its children (pre-order, top to bottom).
    pub group: bool,
    /// Nesting depth (0 = top level) and the group the layer is in.
    pub depth: u32,
    pub parent: Option<LayerId>,
}

/// 已安裝的字型家族(第一次要用時在背景列舉)。
static FONTS: std::sync::RwLock<Option<&'static [String]>> = std::sync::RwLock::new(None);
static FONTS_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `gimp_image_strong_undo` / `_redo` 的目標狀態:先走一步;弱步驟(`gimp_undo_is_weak`:只改可見性或屬性)
/// 連著的話一起走。
fn strong_target(steps: &[(gimp_engine::HistoryId, String)], initial: gimp_engine::HistoryId, current: usize, redo: bool) -> Option<gimp_engine::HistoryId> {
    let weak = |i: usize| matches!(steps[i].1.as_str(), "Layer Attributes" | "Path Visibility" | "Apply Layer Mask" | "Layer Mask Options" | "Edit Channel Attributes");
    let target = if redo {
        if current >= steps.len() {
            return None;
        }
        let mut t = current + 1;
        while t < steps.len() && weak(t) {
            t += 1;
        }
        t
    } else {
        let mut t = current.checked_sub(1)?;
        if weak(t) {
            while t > 0 && weak(t - 1) {
                t -= 1;
            }
        }
        t
    };
    Some(if target == 0 { initial } else { steps[target - 1].0 })
}

/// The layers selected in the panel, as last chosen. It only counts while it contains the engine's active layer:
/// anything that activates a layer outside it (a new layer, undo) falls back to that layer alone.
pub type LayerSelection = Arc<Mutex<Vec<LayerId>>>;

/// The layer search of GIMP's dock with its three methods (`GimpSelectMethod`): plain text, or with a `glob:` prefix a
/// `GPatternSpec` pattern (`*`, `?`, whole name), or with `regex:` a regular expression found anywhere in the name.
/// The pattern is case sensitive, as in GIMP; an invalid expression is an error.
pub fn name_matcher(term: &str) -> Result<Box<dyn Fn(&str) -> bool>, String> {
    let compile = |pattern: &str| regex::Regex::new(pattern).map_err(|_| "Invalid regular expression".to_owned());
    let re = if let Some(glob) = term.strip_prefix("glob:") {
        compile(&format!("(?s)^{}$", regex::escape(glob).replace("\\*", ".*").replace("\\?", ".")))?
    } else if let Some(pattern) = term.strip_prefix("regex:") {
        compile(pattern)?
    } else {
        let term = term.to_owned();
        return Ok(Box::new(move |name| name_matches(&term, name)));
    };
    Ok(Box::new(move |name| re.is_match(name)))
}

/// `g_str_match_string` (GIMP's plain-text item search): every word of the term starts some word of the name, ignoring case.
/// GLib also matches ASCII spellings of accented letters; that is not done.
pub fn name_matches(term: &str, name: &str) -> bool {
    let words = |s: &str| s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    let (term, name) = (words(term), words(name));
    !term.is_empty() && term.iter().all(|t| name.iter().any(|n| n.starts_with(t.as_str())))
}

/// The selected rows without those inside a selected group (`layers_delete_cmd_callback`): moving or removing the
/// group already takes them along.
pub fn selected_roots(rows: &[LayerRow]) -> Vec<&LayerRow> {
    let mut out: Vec<&LayerRow> = Vec::new();
    // Rows are in pre-order: everything deeper than the last kept group is inside it.
    let mut inside: Option<u32> = None;
    for row in rows {
        if inside.is_some_and(|depth| row.depth > depth) {
            continue;
        }
        inside = row.selected.then_some(row.depth);
        if row.selected {
            out.push(row);
        }
    }
    out
}

impl LayerRow {
    /// The rows of the document's layer tree in pre-order (a group, then its children), as the layers panel lists them.
    pub fn rows_of(info: &gimp_engine::DocumentInfo, selected: &[LayerId]) -> Vec<LayerRow> {
        fn walk(layers: &[gimp_engine::LayerInfo], active: Option<LayerId>, depth: u32, parent: Option<LayerId>, out: &mut Vec<LayerRow>) {
            for l in layers {
                out.push(LayerRow {
                    id: l.id,
                    name: l.name.clone(),
                    visible: l.visible,
                    opacity: l.opacity,
                    blend: l.blend,
                    active: active == Some(l.id),
                    selected: active == Some(l.id),
                    locked: l.locked,
                    flags: l.flags,
                    offset: l.offset,
                    size: l.size,
                    has_alpha: l.has_alpha,
                    has_mask: l.has_mask,
                    mask_show: l.mask_show,
                    mask_edit: l.mask_edit,
                    mask_apply: l.mask_apply,
                    vector_mask: l.vector_mask,
                    floating: l.floating,
                    effects: l.effects.clone(),
                    text: l.text.clone(),
                    link: l.link.is_some(),
                    vector: l.vector.clone(),
                    group: l.kind == LayerKind::Group,
                    depth,
                    parent,
                });
                walk(&l.children, active, depth + 1, Some(l.id), out);
            }
        }
        let mut out = Vec::new();
        walk(&info.layers, info.active_layer, 0, None, &mut out);
        if info.active_layer.is_some_and(|a| selected.contains(&a)) {
            for row in &mut out {
                row.selected = selected.contains(&row.id);
            }
        }
        out
    }
}

/// The moves of Raise / Lower / Raise to Top / Lower to Bottom for the selected layers, among their siblings. As in
/// `layers_raise_cmd_callback`, nothing moves when one of them cannot go a step further.
fn stack_moves(intent: &Intent, rows: &[LayerRow]) -> Vec<(LayerId, LayerPosition)> {
    let mut parents: Vec<Option<LayerId>> = Vec::new();
    for l in rows.iter().filter(|l| l.selected) {
        if !parents.contains(&l.parent) {
            parents.push(l.parent);
        }
    }
    let mut moves = Vec::new();
    for parent in parents {
        let mut order: Vec<(LayerId, bool)> = rows.iter().filter(|l| l.parent == parent).map(|l| (l.id, l.selected)).collect();
        let up = matches!(intent, Intent::RaiseLayer | Intent::LayerToTop);
        let step = matches!(intent, Intent::RaiseLayer | Intent::LowerLayer);
        let end = if up { order.first() } else { order.last() };
        if step && end.is_some_and(|&(_, selected)| selected) {
            return Vec::new();
        }
        let mut ids: Vec<LayerId> = order.iter().filter(|&&(_, selected)| selected).map(|&(id, _)| id).collect();
        // Raise one by one from the top, to the top from the bottom (keeps their order); the reverse going down.
        if matches!(intent, Intent::LowerLayer | Intent::LayerToTop) {
            ids.reverse();
        }
        for id in ids {
            let i = order.iter().position(|&(o, _)| o == id).expect("sibling");
            let target = match intent {
                Intent::RaiseLayer => i - 1,
                Intent::LowerLayer => i + 1,
                Intent::LayerToTop => 0,
                _ => order.len() - 1,
            };
            if target == i {
                continue;
            }
            let other = order[target].0;
            moves.push((id, if up { LayerPosition::Above(other) } else { LayerPosition::Below(other) }));
            let entry = order.remove(i);
            order.insert(target, entry);
        }
    }
    moves
}

/// Which layer mask switch `Intent::ToggleMask` flips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskFlag {
    Show,
    Edit,
    Disable,
}

/// One tool option the option bar shows (booleans and numbers; the brush's own controls are separate).
#[derive(Clone, Debug, PartialEq)]
pub struct OptionRow {
    pub name: String,
    pub label: String,
    pub value: OptionValue,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OptionValue {
    /// The current value and the `(value, label)` pairs to choose from.
    Choice { current: String, choices: Vec<(String, String)> },
    Bool(bool),
    Float { value: f64, min: f64, max: f64, slider: bool },
    Color(gimp_engine::Rgba),
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskView {
    /// Negative = unknown (the executor does not report progress).
    pub fraction: f32,
    pub label: String,
}

/// One custom channel in the Channels panel.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelRow {
    pub id: gimp_engine::ChannelId,
    pub name: String,
    pub color: gimp_engine::Rgba,
    pub visible: bool,
    pub show_masked: bool,
    pub color_tag: u8,
    pub lock_pixels: bool,
    pub lock_position: bool,
    /// The edit target: brushes and Fill / Clear paint it.
    pub active: bool,
}

/// One path in the Paths panel, with its strokes for drawing.
#[derive(Clone, Debug, PartialEq)]
pub struct PathRow {
    pub id: gimp_engine::PathId,
    pub name: String,
    pub visible: bool,
    /// The path the Paths tool edits.
    pub active: bool,
    pub color_tag: u8,
    pub strokes: Vec<gimp_engine::PathStroke>,
    pub locks: gimp_engine::PathLocks,
}

/// One sample point in the Sample Points panel.
#[derive(Clone, Debug, PartialEq)]
pub struct SamplePointRow {
    pub id: gimp_engine::SamplePointId,
    pub x: i32,
    pub y: i32,
    pub mode: gimp_engine::ColorPickMode,
}

/// The Navigation panel's picture of the whole image: straight-alpha RGBA8, at most 512 px on a side.
#[derive(Debug, PartialEq)]
pub struct Overview {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// Everything a UI needs to draw its panels. Cheap to clone (a handful of rows).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Model {
    /// Bumped on every change, so a UI can cheaply detect "needs repaint".
    pub serial: u64,
    pub doc_name: String,
    pub layers: Vec<LayerRow>,
    /// The custom channels (Select > Save to Channel), in creation order.
    pub channels: Vec<ChannelRow>,
    /// Which of R, G, B, A are shown and painted on.
    pub components: gimp_engine::command::Components,
    /// The colormap of an indexed image and the entry picked in its panel.
    pub colormap: Vec<[u8; 3]>,
    pub colormap_entry: Option<usize>,
    /// Quick Mask is on, and whether it marks the selected areas (default: the masked ones).
    pub quick_mask: bool,
    pub quick_mask_inverted: bool,
    /// The paths (Select > To Path, the Paths tool), in creation order.
    pub paths: Vec<PathRow>,
    pub sample_points: Vec<SamplePointRow>,
    pub revision: u64,
    pub can_undo: bool,
    /// Unsaved changes (`DocumentInfo::is_dirty`: undoing back to the saved state is clean).
    pub dirty: bool,
    pub can_redo: bool,
    pub undo_label: Option<String>,
    /// Undo History panel: the initial state's id, every step (oldest first) and how many are applied.
    pub history: Vec<(gimp_engine::HistoryId, String)>,
    pub history_initial: gimp_engine::HistoryId,
    pub history_current: usize,
    /// Bumped when a background histogram finishes, so a panel showing it redraws.
    pub histogram_serial: u64,
    /// Bumped when a background overview (the Navigation panel's picture) finishes.
    pub overview_serial: u64,
    /// The active gradient, palette, pattern and font (by name; GIMP's context). Fonts load in the background.
    pub gradient: String,
    pub palette: String,
    /// Bumped when a user palette changes.
    pub palette_serial: u64,
    /// The selected colour of the palette.
    pub palette_color: Option<usize>,
    pub pattern: String,
    pub font: String,
    /// Bumped when the system font list has been read.
    pub fonts_serial: u64,
    pub task: Option<TaskView>,
    /// The active framework tool.
    pub tool_id: Option<tool::ToolId>,
    /// The active tool paints with a brush: `brush_size` and `stabilizer` are its options.
    pub has_brush: bool,
    pub brush_size: f32,
    /// 0..=1.
    pub brush_opacity: f32,
    pub brush_hardness: f32,
    pub brush_spacing: f32,
    pub brush_incremental: bool,
    pub brush_lock_to_view: bool,
    /// The active brush ("round" = the generated default) and the names the library offers besides it.
    pub brush_name: String,
    pub brush_names: Vec<String>,
    /// The generated brushes (`.vbr`), which the brush editor can change.
    pub brush_specs: Vec<brush_spec::BrushSpec>,
    /// Where brush files are read from and written to.
    pub brush_dir: Option<std::path::PathBuf>,
    /// GIMP `brush-aspect-ratio` (-20..20) and `brush-angle` (degrees).
    pub brush_aspect: f32,
    pub brush_angle: f32,
    /// Mirror symmetry painting (GIMP `GimpMirror`); applies to every paint tool.
    pub mirror: gimp_engine::command::Mirror,
    /// The image's guides (Image > Guides). `hide_guides` is View > Show Guides turned off.
    pub guides: Vec<gimp_engine::Guide>,
    pub hide_guides: bool,
    /// View > Snap to Guides (GIMP: on by default).
    pub snap_to_guides: bool,
    /// The image's grid (Image > Configure Grid), View > Show Grid, Snap to Grid, Snap to Canvas Edges.
    pub grid: gimp_engine::Grid,
    /// The image's soft-proofing settings (Image > Color Management).
    pub simulation: gimp_engine::Simulation,
    pub show_grid: bool,
    /// View > Show All: what the layers have outside the canvas is shown too.
    pub show_all: bool,
    /// View > Show Selection (the marching ants); the selection itself is not affected.
    pub show_selection: bool,
    pub snap_to_grid: bool,
    pub snap_to_canvas: bool,
    pub snap_to_path: bool,
    pub snap_to_bbox: bool,
    pub snap_to_equidistance: bool,
    /// How pointer samples are turned into stroke points (applies to the next stroke).
    pub stabilizer: StabilizerKind,
    pub blur_radius: f64,
    /// Pixels for Feather / Grow / Shrink (GIMP asks in a dialog; its default for feathering is 5).
    pub select_radius: u32,
    /// Select > Border options (GIMP's dialog defaults: smooth, no edge lock); the width is `select_radius`.
    pub border_style: gimp_engine::command::BorderStyle,
    pub border_edge_lock: bool,
    pub message: Option<String>,
    /// What a click or key would do with the current tool, shown while there is nothing else to report.
    pub tool_status: Option<&'static str>,
    /// A stroke is open (pointer down): its uncommitted result is visible through the live preview.
    pub stroking: bool,
    /// Counts live-preview updates, so a UI that repaints on model changes repaints while a stroke grows.
    pub preview_ticks: u64,
    /// Bounding box of the current selection; `None` = nothing selected.
    pub selection_bounds: Option<Rect>,
    /// Bumped whenever the selection changes, so a UI knows when to fetch the outline again.
    pub selection_gen: u64,
    /// The active tool's options for the option bar.
    pub tool_options: Vec<OptionRow>,
    /// The active tool's info window: (label, value) rows, empty when it has none.
    pub tool_info: Vec<(String, String)>,
    /// 使用者設定的 Quick Mask 顏色(`None` = 預設紅色 50%)。
    pub quick_mask_color: Option<Rgba>,
    /// Foreground and background colour (8-bit RGB).
    pub foreground: [u8; 3],
    /// Image size in pixels, resolution (ppi) and unit: the layout settings (XCF stores all three).
    pub image_size: (u32, u32),
    /// Image > Mode and Precision: the pixel format, whether colour channels are stored linear, and the colour profile.
    /// `None` only before the first refresh.
    pub precision: Option<gimp_engine::Precision>,
    pub gray: bool,
    pub linear: bool,
    pub indexed: bool,
    /// The embedded profile's description; empty = built-in sRGB / grayscale.
    pub profile_name: String,
    /// "Use sRGB Profile" has a profile set aside.
    pub using_srgb: bool,
    pub resolution: gimp_engine::Resolution,
    pub unit: gimp_engine::Unit,
    /// Image > Image Properties > Comment (`gimp-comment`).
    pub comment: String,
    /// The XCF file the document was opened from or saved to (Save writes here); `None` = never saved.
    pub file: Option<String>,
    pub background: [u8; 3],
    /// Alpha of the two colours (0..1): the colour chooser edits it with the colour.
    pub foreground_alpha: f32,
    pub background_alpha: f32,
}

/// What fills the space an offset leaves (`GimpOffsetType` without the wrap flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffsetEdge {
    /// The background colour.
    Background,
    Transparent,
    /// What leaves on one side comes back on the other.
    Wrap,
}

/// The layers Image > Canvas Size resizes to the new canvas (`GimpItemSet`; GIMP's linked set has no counterpart).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasLayers {
    All,
    ImageSized,
    Visible,
}

/// Layer > Stack 的選取方向(`GimpActionSelectType` 的 previous / next / first / last)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerStep {
    Previous,
    Next,
    Top,
    Bottom,
}

/// Where a dragged layer lands, relative to the row it was dropped on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropPlace {
    Above,
    Below,
    /// At the top of a layer group.
    Into,
}

/// The moves a drop makes, in an order that keeps the dragged layers' own order. Empty when the target is one of
/// them or inside one of them.
fn drop_moves(rows: &[LayerRow], layer: LayerId, target: LayerId, place: DropPlace) -> Vec<(LayerId, LayerPosition)> {
    let mut dragged: Vec<LayerId> = selected_roots(rows).iter().map(|l| l.id).collect();
    if !rows.iter().any(|l| l.id == layer && l.selected) {
        dragged = vec![layer];
    }
    let mut at = Some(target);
    while let Some(id) = at {
        if dragged.contains(&id) {
            return Vec::new();
        }
        at = rows.iter().find(|l| l.id == id).and_then(|l| l.parent);
    }
    let to = match place {
        DropPlace::Above => LayerPosition::Above(target),
        DropPlace::Below => LayerPosition::Below(target),
        DropPlace::Into => LayerPosition::IntoGroup(target),
    };
    // Each move lands next to the target, so all but "above" go from the bottom up.
    if place != DropPlace::Above {
        dragged.reverse();
    }
    dragged.into_iter().map(|id| (id, to)).collect()
}

/// The file each user brush came from, by brush name (all documents share the brush folder).
fn brush_files() -> std::sync::MutexGuard<'static, std::collections::HashMap<String, std::path::PathBuf>> {
    static FILES: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, std::path::PathBuf>>> = std::sync::LazyLock::new(Default::default);
    FILES.lock().expect("brush files")
}

fn is_brush_file(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|x| ["gbr", "gpb", "gih", "vbr"].iter().any(|e| x.eq_ignore_ascii_case(e)))
}

/// The four locks of a layer (GIMP's lock button in the layers dock).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerLock {
    Pixels,
    Position,
    Alpha,
    Visibility,
}

impl LayerLock {
    pub fn is_set(self, l: &LayerRow) -> bool {
        match self {
            LayerLock::Pixels => l.locked,
            LayerLock::Position => l.flags.lock_position,
            LayerLock::Alpha => l.flags.lock_alpha,
            LayerLock::Visibility => l.flags.lock_visibility,
        }
    }

    fn patch(self, on: bool) -> LayerPatch {
        let mut p = LayerPatch::default();
        match self {
            LayerLock::Pixels => p.locked = Some(on),
            LayerLock::Position => p.lock_position = Some(on),
            LayerLock::Alpha => p.lock_alpha = Some(on),
            LayerLock::Visibility => p.lock_visibility = Some(on),
        }
        p
    }
}

#[derive(Clone, Debug)]
pub enum Intent {
    SelectLayer(LayerId),
    /// The item search of GIMP's Layers dock (plain text): selects every layer whose name matches.
    SelectLayersByName(String),
    /// Ctrl+click / Shift+click on a row of the layers panel: add or remove one, or take the range from the active one.
    ToggleLayerSelected(LayerId),
    ExtendLayerSelection(LayerId),
    ToggleVisible(LayerId),
    /// Layer > Edit Layer Attributes, the name only.
    RenameLayer(LayerId, String),
    /// Layer Attributes 的位置欄。
    SetLayerPosition(LayerId, gimp_engine::Point),
    /// Turns a lock of the layer on or off; with several layers selected they all get the same.
    ToggleLock(LayerId, LayerLock),
    /// Edit > Clear Undo History.
    ClearUndoHistory,
    /// A layer dragged in the panel and dropped on `target`. A selected layer takes the whole selection with it.
    DropLayer { layer: LayerId, target: LayerId, place: DropPlace },
    /// `GimpColorTag` (0 = none), for the selected layers.
    SetColorTag(LayerId, u8),
    /// Composite mode of the selected layers: `(clip to backdrop, clip to layer, union)`; both clips is Intersection,
    /// all off is Auto.
    SetCompositeMode(LayerId, bool, bool, bool),
    /// The selected layers' blend space (`composite` false) or composite space; `None` is Auto.
    SetLayerSpace(LayerId, bool, Option<gimp_engine::BlendSpace>),
    SetOpacity(LayerId, f32),
    SetBlend(LayerId, gimp_engine::BlendMode),
    AddLayer,
    /// Layer > New Layer Group.
    AddLayerGroup,
    /// Layer > Merge Layer Group (the active layer must be a group).
    MergeGroup,
    RemoveLayer(LayerId),
    /// Non-destructive filters of a layer: show / hide one, delete one, or merge them all into the pixels.
    ShowEffect(LayerId, gimp_engine::EffectId, bool),
    /// A filter's opacity (0–1) and blend mode (`None` = Replace).
    SetEffectBlend(LayerId, gimp_engine::EffectId, f32, Option<gimp_engine::BlendMode>),
    RemoveEffect(LayerId, gimp_engine::EffectId),
    MergeEffects(LayerId),
    /// Moves a filter in the layer's stack; `to` counts from the bottom (the one applied first).
    MoveEffect(LayerId, gimp_engine::EffectId, usize),
    DuplicateLayer(LayerId),
    /// Layer > Text to Path: the outlines of the active text layer become a new path.
    TextToPath(LayerId),
    /// 同 `TextToPath`,但沿目前路徑彎曲(`PathId` 是目標路徑)。
    TextAlongPath(LayerId, gimp_engine::PathId),
    /// Gaussian blur on the active layer, runs as a background task.
    Blur,
    /// Invert on the active layer, runs as a background task.
    Invert,
    /// A Colors-menu filter (`gimp:threshold`, …) with numeric arguments on the active layer, runs as a background task.
    ApplyProcedure { label: &'static str, name: &'static str, args: Vec<(&'static str, f64)> },
    /// Filters > Generic > GEGL Graph on the active layer: the pipeline as typed.
    GeglGraph(String),
    /// Image > Canvas Size (GIMP's `gimp_image_resize` with no layer resizing): the new size, and where the old image's
    /// top left corner lands on it.
    /// Colors > Info > Border Average: sets the foreground colour.
    BorderAverage { thickness: u32, exponent: u32 },
    DifferenceClouds { seed: f64, detail: f64, tileable: bool, turbulent: bool, x_size: f64, y_size: f64 },
    ResizeCanvas { width: u32, height: u32, offset_x: i32, offset_y: i32 },
    /// The same with the Canvas Size dialog's "Resize layers" set; `fill` colours what they gain (`None` = transparent).
    ResizeCanvasAndLayers { width: u32, height: u32, offset_x: i32, offset_y: i32, layers: CanvasLayers, fill: Option<gimp_engine::Rgba>, resize_text: bool },
    /// Image > Crop to Content.
    CropImageToContent,
    /// Layer > Transform > Offset on the active layer, runs as a background task.
    OffsetLayer { x: i32, y: i32, edge: OffsetEdge },
    CancelTask,
    Undo,
    Redo,
    SelectAll,
    SelectNone,
    SelectInvert,
    /// Modify the selection by `Model::select_radius` pixels.
    FeatherSelection,
    GrowSelection,
    ShrinkSelection,
    /// Select > Border (width `Model::select_radius`, options `border_style` / `border_edge_lock`), Sharpen, Remove Holes.
    BorderSelection,
    SharpenSelection,
    RemoveHoles,
    SetBorderStyle(gimp_engine::command::BorderStyle),
    SetBorderEdgeLock(bool),
    /// Image > Merge Visible Layers with GIMP's dialog defaults (expand as necessary, keep invisible layers).
    MergeVisibleLayers,
    SetSelectRadius(u32),
    /// Picks a brush by name ("round" is the generated default).
    PickBrush(String),
    /// Sets the mirror symmetry. An axis that has no position yet goes to the middle of the canvas, like GIMP does on the
    /// first activation of the mirror guide.
    SetMirror(gimp_engine::command::Mirror),
    /// Image > Guides > New Guide (`script-fu-guide-new`): a guide at a pixel position; like the PDB it has to lie in
    /// `[0, size]` of the image.
    AddGuide { orientation: gimp_engine::Orientation, position: i32 },
    /// Image > Guides > New Guide (by Percent) (`script-fu-guide-new-percent`).
    AddGuidePercent { orientation: gimp_engine::Orientation, percent: f64 },
    /// Image > Guides > New Guides from Selection: four guides around the selection's bounds, one undo step.
    GuidesFromSelection,
    /// Image > Guides > Remove all Guides, one undo step.
    RemoveAllGuides,
    /// View > Show Guides.
    ShowGuides(bool),
    SnapToGuides(bool),
    /// Image > Configure Grid: one undo step ("Grid"); nothing happens when it equals the current grid.
    SetGrid(gimp_engine::Grid),
    /// Settings > Layout: resolution and unit, one undo step ("Change Image Resolution").
    SetResolution(gimp_engine::Resolution, gimp_engine::Unit),
    SetImageComment(String),
    ShowGrid(bool),
    ShowAll(bool),
    SnapToGrid(bool),
    SnapToCanvas(bool),
    SnapToPath(bool),
    SnapToBbox(bool),
    SnapToEquidistance(bool),
    /// View > Color Management: monitor profile and soft-proofing of this image. Not an undo step.
    SetDisplayColor(gimp_engine::DisplayColor),
    /// The image's soft-proofing profile, intent and black point compensation (not an undo step).
    SetSimulation { profile: Option<Vec<u8>>, intent: gimp_engine::RenderingIntent, black_point_compensation: bool },
    /// Image > Color Management > Assign Color Profile (`None` discards it): one undo step, pixels untouched.
    AssignProfile(Option<Vec<u8>>),
    /// Image > Color Management > Convert to Color Profile: a background task ("Converting color profile"), one undo step.
    ConvertProfile { profile: Option<Vec<u8>>, intent: gimp_engine::RenderingIntent, black_point_compensation: bool },
    /// Cut the selected pixels of the active layer into a floating selection.
    FloatSelection,
    CopyVisible,
    /// Cut / Copy / Copy Visible Named.
    CopyNamed { name: String, cut: bool, visible: bool },
    /// Paste a named buffer.
    PasteNamed { name: String, floating: bool },
    PasteNamedInPlace(String),
    PasteNamedInto(String),
    /// 色盤面板的 Merge:目前的色盤接上另一個。
    MergePalette(String),
    AddBackgroundToPalette,
    /// Colormap:用背景色新增一格。
    AddColormapBackground,
    /// Colormap:依目前選的那一格在作用圖層選取。
    SelectColormapColor,
    NewGradient,
    /// Select > Fill Selection Outline, with the foreground colour.
    FillSelectionOutline,
    CopyFloatSelection,
    NewFromVisible,
    CropLayerToContent,
    SelectAdjacentLayer(LayerStep),
    /// Merge the floating selection back into the layer it was cut from.
    AnchorFloating,
    /// Drop the floating selection and restore the layer and the selection from before it floated.
    CancelFloating,
    /// Turn the floating selection into an ordinary layer.
    FloatingToLayer,
    SetBlurRadius(f64),
    /// Image > Transform > Flip Horizontally / Vertically (`gimp_image_flip`).
    FlipImage { horizontal: bool },
    /// Image > Transform > Rotate (`gimp_image_rotate`).
    RotateImage(gimp_engine::Rotation),
    /// Image > Transform > Arbitrary Rotation, degrees clockwise.
    RotateImageBy(f32),
    /// Layer > Rasterize, on the selected text layers.
    Rasterize,
    /// Layer > Revert Rasterize, on the active layer.
    RevertRasterize,
    /// Layer > Transform > Flip on the active layer (the whole layer, whatever the selection).
    FlipLayer { horizontal: bool },
    /// Layer > Transform > Rotate on the active layer, around the layer's centre.
    RotateLayer(gimp_engine::Rotation),
    /// Image > Crop to Selection (`image_crop_to_selection`): crops the layers too.
    CropToSelection,
    /// Layer > Merge Down on the active layer.
    MergeDown,
    /// Image > Flatten Image, over the background colour.
    FlattenImage,
    /// Image > Mode > Indexed.
    ConvertToIndexed { palette: gimp_engine::command::IndexedPalette, dither: gimp_engine::command::IndexedDither, dither_alpha: bool, dither_text: bool, remove_unused: bool },
    /// Image > Mode > RGB (indexed images).
    ConvertToRgb,
    ConvertToGrayscale,
    /// Layer > New Layer…
    NewLayer { name: String, width: u32, height: u32, offset_x: i32, offset_y: i32, opacity: f32, blend: gimp_engine::BlendMode, fill: Option<gimp_engine::Rgba> },
    /// Image > Merge Visible Layers… with its options (`MergeVisibleLayers` uses GIMP's defaults).
    MergeVisibleWith { merge: gimp_engine::command::MergeType, discard_invisible: bool, active_group_only: bool },
    /// Shift+click on a layer's eye: show only it among its siblings, or bring the others back.
    ShowOnlyLayer(LayerId),
    SetChannelLock { channel: gimp_engine::ChannelId, pixels: Option<bool>, position: Option<bool> },
    ConvertPrecision { precision: gimp_engine::Precision, linear: bool },
    UseSrgbProfile(bool),
    /// Image > Save Color Profile to File (the built-in profile when the image has none).
    SaveColorProfile(std::path::PathBuf),
    /// The Colormap panel: pick an entry, then change it to the foreground colour, add the foreground or delete it.
    SelectColormapEntry(usize),
    SetColormapEntry,
    AddColormapEntry,
    DeleteColormapEntry,
    /// Layer > Stack: one step up or down, or to the very top or bottom, for the active layer.
    RaiseLayer,
    LowerLayer,
    LayerToTop,
    LayerToBottom,
    /// File > Open as Layers: the file's layers go above the active layer, centred on the image.
    OpenAsLayers(std::path::PathBuf),
    OpenAsLinkLayer(std::path::PathBuf),
    /// Renders the selected link layers from their files again.
    ReloadLinkLayer,
    /// Layer > Transparency > Alpha to Selection (replace, add, subtract or intersect) from the active layer.
    AlphaToSelection(gimp_engine::command::SelectionOp),
    /// Edit > Fill with FG / BG Color: the selection (the whole layer without one) of the active layer, Normal mode.
    FillWithColor { foreground: bool },
    /// Edit > Clear: erases the selection (the whole layer without one) of the active layer.
    Clear,
    /// Edit > Stroke Selection: a line `width` pixels wide in the foreground colour along the selection's boundary, on the active layer.
    StrokeSelection { width: u32, style: gimp_engine::StrokeStyle },
    /// Layer > Mask > Add Layer Mask (initialised from white, black, the selection or the layer's alpha) / Apply / Delete.
    /// 第二個值:建立後反相。
    AddLayerMask(gimp_engine::command::MaskInit, bool),
    ApplyLayerMask,
    DeleteLayerMask,
    /// A layer mask that follows a path, feathered by `feather` pixels.
    MaskFromPath { path: gimp_engine::PathId, feather: f32 },
    /// Layer > Mask > Show / Edit / Disable Layer Mask: flips the one that is given.
    ToggleMask(MaskFlag),
    /// A click on a layer's thumbnail (`mask: false`) or mask chip: selects the layer and makes it (or its mask) the edit target.
    SelectEditTarget { layer: gimp_engine::LayerId, mask: bool },
    /// Layer > Mask > Mask to Selection.
    MaskToSelection(gimp_engine::command::SelectionOp),
    /// Select > Save to Channel / Channels panel: Channel to Selection (with the operation) and Delete Channel.
    SaveToChannel,
    /// Channels panel: the edit target (`None` = back to the layers).
    SelectChannel(Option<gimp_engine::ChannelId>),
    /// Channels panel: the eye, the overlay colour and opacity, and which side the colour covers.
    SetChannelProps { channel: gimp_engine::ChannelId, visible: Option<bool>, color: Option<gimp_engine::Rgba>, show_masked: Option<bool> },
    /// Select > Toggle Quick Mask, and Quick Mask Marks (selected / masked areas).
    ToggleQuickMask,
    SetQuickMaskInverted(bool),
    /// Quick Mask 的顏色與不透明度。
    SetQuickMaskColor(Rgba),
    /// Select > Distort: threshold, spread, granularity, smooth, smooth horizontally, smooth vertically.
    DistortSelection { threshold: f32, spread: u32, granularity: u32, smooth: f32, smooth_h: bool, smooth_v: bool },
    /// Undo History panel: jump to a state.
    GotoHistory(gimp_engine::HistoryId),
    ChannelToSelection(gimp_engine::ChannelId, gimp_engine::command::SelectionOp),
    DeleteChannel(gimp_engine::ChannelId),
    RenameChannel(gimp_engine::ChannelId, String),
    DuplicateChannel(gimp_engine::ChannelId),
    /// A sample point dropped on the image (Shift-drag from a ruler), removed or shown in another mode (Sample Points panel).
    AddSamplePoint { x: i32, y: i32 },
    RemoveSamplePoint(gimp_engine::SamplePointId),
    MoveSamplePoint(gimp_engine::SamplePointId, i32, i32),
    SetSamplePointMode(gimp_engine::SamplePointId, gimp_engine::ColorPickMode),
    /// A click in the Selection Editor's picture: selects the pixels of the active layer that have the colour at the
    /// image pixel (the By Color tool with its default options), combined by the operation.
    SelectByColorAt { x: i32, y: i32, op: gimp_engine::command::SelectionOp },
    /// Select > To Path: the selection's outline becomes a new path.
    SelectionToPath(gimp_engine::TraceOptions),
    /// Choose the active gradient / palette / pattern / font by name (GIMP's context).
    SelectGradient(String),
    SelectPalette(String),
    /// A new, empty user palette, selected.
    NewPalette,
    /// GIMP's Import Palette from the image (its colormap when indexed, else the visible result).
    PaletteFromImage { colors: usize, interval: u8, selection_only: bool },
    /// GIMP's Import Palette from the current gradient.
    PaletteFromGradient { colors: usize },
    /// The colour of the palette the next Remove / Replace acts on (the pressed swatch).
    SelectPaletteColor(usize),
    RemovePaletteColor,
    /// Replace the selected colour with the foreground colour.
    ReplacePaletteColor,
    RenamePalette(String),
    DeletePalette,
    DuplicatePalette,
    /// Palettes: sort the colours of the chosen palette by a channel (ascending or not).
    SortPalette(resources::SortChannel, bool),
    /// A `.pat`, `.ggr` or `.gpl` file; the imported resource becomes the current one.
    ImportResource(std::path::PathBuf),
    /// These act on the current gradient / pattern.
    DuplicateGradient,
    /// The selected palette as a new gradient (`palette-to-gradient.py`).
    PaletteToGradient { repeating: bool },
    /// Rotate the selected palette's colors (`palette-offset.py`).
    OffsetPalette(i64),
    DeleteGradient,
    RenameGradient(String),
    DeletePattern,
    DuplicatePattern,
    RenamePattern(String),
    /// The selected palette colour's name.
    RenamePaletteColor(String),
    SetPaletteColumns(u32),
    /// The current brush: copy it (generated brushes only, as in GIMP) or delete it and its file.
    DuplicateBrush,
    DeleteBrush,
    /// Append the foreground colour to the selected palette (user palettes only).
    AddForegroundToPalette,
    SelectPattern(String),
    SelectFont(String),
    /// The content of the active text layer, from the Text tool's panel.
    SetLayerText(String),
    /// Style the characters `[from, to)` of the active text layer (bold, italic, underline, strike, colour; `text_markup`).
    StyleLayerText(usize, usize, text_markup::StyleChange),
    /// The same without a selection: the style the next typed characters take.
    PendingTextStyle(text_markup::StyleChange),
    /// Edit > Fill with Pattern: the selection (the whole layer without one) of the active layer.
    FillWithPattern,
    /// Select > From Path (replace) and the Paths panel's Path to Selection (with the operation).
    PathToSelection(gimp_engine::PathId, gimp_engine::command::SelectionOp),
    /// Paths panel: the path the Paths tool edits (`None` = no path), eye, rename, duplicate, delete.
    SelectPath(Option<gimp_engine::PathId>),
    SetPathVisible(gimp_engine::PathId, bool),
    SetItemColorTag(gimp_engine::command::TaggedItem, u8),
    /// Reads the brush folder again (Brushes > Refresh).
    RefreshBrushes,
    RenamePath(gimp_engine::PathId, String),
    DuplicatePath(gimp_engine::PathId),
    /// 拖到畫布上的顏色、圖樣與通道(`gimpdisplayshell-dnd.c`)。顏色與圖樣只用這一次,不改目前的前景色與圖樣。
    DropColor(gimp_engine::Rgba),
    DropPattern(String),
    LayerFromChannel(gimp_engine::ChannelId),
    NewChannel,
    /// -1 raises in the list, 1 lowers.
    MoveChannel(gimp_engine::ChannelId, i32),
    NewPath,
    MovePath(gimp_engine::PathId, i32),
    MergeVisiblePaths,
    /// The text of an SVG file or of the clipboard.
    ImportPaths(String),
    /// The R, G, B, A switches of the channels dock.
    SetComponents(gimp_engine::command::Components),
    DeletePath(gimp_engine::PathId),
    /// Edit > Fill Path (foreground colour) and Stroke Path (a line `width` pixels wide in the foreground colour), on the active layer.
    FillPath(gimp_engine::PathId),
    StrokePath(gimp_engine::PathId, u32, gimp_engine::StrokeStyle),
    /// Stroke > Paint tool:用 Paintbrush 目前的選項沿選取邊界或路徑描。
    StrokeWithPaint(gimp_engine::StrokeSource),
    /// Edit > Copy / Cut: the selection (the whole layer without one) of the active layer goes to the clipboard.
    Copy,
    Cut,
    /// Edit > Paste (a floating selection), Paste In Place, Paste as New Layer.
    Paste { floating: bool, in_place: bool },
    /// Layer > Transparency > Add / Remove Alpha Channel on the active layer.
    AddAlphaChannel,
    RemoveAlphaChannel,
    /// Layer > Layer Boundary Size: the new size, and where the old layer's top left corner lands on it.
    ResizeLayer { width: u32, height: u32, offset_x: i32, offset_y: i32 },
    /// Image > Scale Image and Layer > Scale Layer (run in the background).
    ScaleImage { width: u32, height: u32, interpolation: gimp_engine::Interpolation },
    ScaleLayer { width: u32, height: u32, interpolation: gimp_engine::Interpolation },
    /// Layer > Layers to Image Size on the active layer.
    LayersToImageSize,
    /// Layer > Resize Layers to Selection.
    LayersToSelection,
    /// Edit > Paste Into Selection.
    PasteInto,
    PasteIntoInPlace,
    /// Edit > Paste:置中於檢視範圍(影像座標)。
    PasteInView { floating: bool, view: gimp_engine::Rect },
    /// Edit > Strong Undo / Redo:連同只改屬性(可見性、模式、不透明度…)的步驟一起。
    StrongUndo,
    StrongRedo,
    /// Select > Fill Selection Outline,用背景色。
    FillSelectionOutlineBackground,
    /// Colormap:交換兩格顏色(`plug-in-colormap-swap`)。
    SwapColormapEntries(usize, usize),
    SetPathLock { path: gimp_engine::PathId, strokes: Option<bool>, position: Option<bool>, visibility: Option<bool> },
    /// Image > Fit Canvas to Layers / to Selection (`gimp_image_resize_to_layers` / `_to_selection`).
    FitCanvasToLayers,
    FitCanvasToSelection,
    /// View > Show Selection.
    ShowSelection(bool),
}

impl Intent {
    fn name(&self) -> &'static str {
        match self {
            Intent::SelectLayer(_) | Intent::ToggleLayerSelected(_) | Intent::ExtendLayerSelection(_) | Intent::SelectLayersByName(_) => "select-layer",
            Intent::ToggleVisible(_) => "toggle-visibility",
            Intent::RenameLayer(..) => "rename-layer",
            Intent::SetLayerPosition(..) => "set-layer-position",
            Intent::ToggleLock(..) => "lock-layer",
            Intent::DropLayer { .. } => "drop-layer",
            Intent::ClearUndoHistory => "clear-undo-history",
            Intent::SetColorTag(..) => "color-tag",
            Intent::SetCompositeMode(..) => "composite-mode",
            Intent::SetLayerSpace(..) => "layer-space",
            Intent::SetBlend(..) => "set-blend",
            Intent::SetOpacity(..) => "set-opacity",
            Intent::AddLayer => "add-layer",
            Intent::AddLayerGroup => "add-layer-group",
            Intent::MergeGroup => "merge-group",
            Intent::RemoveLayer(_) => "remove-layer",
            Intent::ShowEffect(..) => "show-effect",
            Intent::SetEffectBlend(..) => "set-effect-blend",
            Intent::RemoveEffect(..) => "remove-effect",
            Intent::MergeEffects(_) => "merge-effects",
            Intent::MoveEffect(..) => "move-effect",
            Intent::DuplicateLayer(_) => "duplicate-layer",
            Intent::TextToPath(_) => "text-to-path",
            Intent::TextAlongPath(..) => "text-along-path",
            Intent::Blur => "blur (background task)",
            Intent::Invert => "invert (background task)",
            Intent::ApplyProcedure { .. } => "apply-procedure (background task)",
            Intent::GeglGraph(_) => "gegl-graph (background task)",
            Intent::BorderAverage { .. } => "border-average",
            Intent::DifferenceClouds { .. } => "difference-clouds",
            Intent::ResizeCanvas { .. } | Intent::ResizeCanvasAndLayers { .. } => "resize-canvas",
            Intent::CropImageToContent => "crop-to-content",
            Intent::OffsetLayer { .. } => "offset-layer (background task)",
            Intent::CancelTask => "cancel-task",
            Intent::Undo => "undo",
            Intent::Redo => "redo",
            Intent::SelectAll => "select-all",
            Intent::SelectNone => "select-none",
            Intent::SelectInvert => "select-invert",
            Intent::FeatherSelection => "select-feather",
            Intent::GrowSelection => "select-grow",
            Intent::ShrinkSelection => "select-shrink",
            Intent::BorderSelection => "select-border",
            Intent::SharpenSelection => "select-sharpen",
            Intent::RemoveHoles => "select-remove-holes",
            Intent::SetBorderStyle(_) => "select-border-style",
            Intent::SetBorderEdgeLock(_) => "select-border-edge-lock",
            Intent::MergeVisibleLayers => "merge-visible-layers",
            Intent::SetSelectRadius(_) => "set-select-radius",
            Intent::PickBrush(_) => "pick-brush",
            Intent::SetMirror(_) => "set-mirror",
            Intent::AddGuide { .. } => "add-guide",
            Intent::AddGuidePercent { .. } => "add-guide-percent",
            Intent::GuidesFromSelection => "guides-from-selection",
            Intent::RemoveAllGuides => "remove-all-guides",
            Intent::ShowGuides(_) => "show-guides",
            Intent::SnapToGuides(_) => "snap-to-guides",
            Intent::SetGrid(_) => "set-grid",
            Intent::SetResolution(..) => "set-resolution",
            Intent::SetImageComment(_) => "set-image-comment",
            Intent::ShowGrid(_) => "show-grid",
            Intent::ShowAll(_) => "show-all",
            Intent::SnapToGrid(_) => "snap-to-grid",
            Intent::SnapToCanvas(_) => "snap-to-canvas",
            Intent::SnapToPath(_) => "snap-to-path",
            Intent::SnapToBbox(_) => "snap-to-bbox",
            Intent::SnapToEquidistance(_) => "snap-to-equidistance",
            Intent::SetDisplayColor(_) => "set-display-color",
            Intent::SetSimulation { .. } => "set-simulation",
            Intent::AssignProfile(_) => "assign-profile",
            Intent::ConvertProfile { .. } => "convert-profile",
            Intent::AddLayerMask(..) => "add-layer-mask",
            Intent::ApplyLayerMask => "apply-layer-mask",
            Intent::DeleteLayerMask => "delete-layer-mask",
            Intent::MaskFromPath { .. } => "mask-from-path",
            Intent::ToggleMask(_) => "toggle-mask",
            Intent::MaskToSelection(_) => "mask-to-selection",
            Intent::SaveToChannel => "save-to-channel",
            Intent::SelectChannel(_) => "select-channel",
            Intent::SetChannelProps { .. } => "set-channel-props",
            Intent::ToggleQuickMask => "toggle-quick-mask",
            Intent::SetQuickMaskInverted(_) => "set-quick-mask-inverted",
            Intent::SetQuickMaskColor(_) => "set-quick-mask-color",
            Intent::DistortSelection { .. } => "distort-selection",
            Intent::GotoHistory(_) => "goto-history",
            Intent::ChannelToSelection(..) => "channel-to-selection",
            Intent::DeleteChannel(_) => "delete-channel",
            Intent::RenameChannel(..) => "rename-channel",
            Intent::DuplicateChannel(_) => "duplicate-channel",
            Intent::AddSamplePoint { .. } => "add-sample-point",
            Intent::RemoveSamplePoint(_) => "remove-sample-point",
            Intent::MoveSamplePoint(..) => "move-sample-point",
            Intent::SetSamplePointMode(..) => "set-sample-point-mode",
            Intent::SelectByColorAt { .. } => "select-by-color-at",
            Intent::SelectionToPath(..) => "selection-to-path",
            Intent::SelectGradient(_) => "select-gradient",
            Intent::SelectPalette(_) => "select-palette",
            Intent::NewPalette => "new-palette",
            Intent::PaletteFromImage { .. } => "palette-from-image",
            Intent::PaletteFromGradient { .. } => "palette-from-gradient",
            Intent::AddForegroundToPalette => "add-to-palette",
            Intent::SelectPaletteColor(_) => "select-palette-color",
            Intent::RemovePaletteColor => "remove-palette-color",
            Intent::ReplacePaletteColor => "replace-palette-color",
            Intent::RenamePalette(_) => "rename-palette",
            Intent::DeletePalette => "delete-palette",
            Intent::DuplicatePalette => "duplicate-palette",
            Intent::SortPalette(..) => "sort-palette",
            Intent::ImportResource(_) => "import-resource",
            Intent::DuplicateGradient => "duplicate-gradient",
            Intent::PaletteToGradient { .. } => "palette-to-gradient",
            Intent::OffsetPalette(_) => "offset-palette",
            Intent::DeleteGradient => "delete-gradient",
            Intent::RenameGradient(_) => "rename-gradient",
            Intent::DeletePattern => "delete-pattern",
            Intent::DuplicatePattern => "duplicate-pattern",
            Intent::RenamePattern(_) => "rename-pattern",
            Intent::RenamePaletteColor(_) => "rename-palette-color",
            Intent::SetPaletteColumns(_) => "set-palette-columns",
            Intent::DuplicateBrush => "duplicate-brush",
            Intent::DeleteBrush => "delete-brush",
            Intent::SelectPattern(_) => "select-pattern",
            Intent::SelectFont(_) => "select-font",
            Intent::SetLayerText(_) => "set-layer-text",
            Intent::StyleLayerText(..) => "style-layer-text",
            Intent::PendingTextStyle(_) => "pending-text-style",
            Intent::FillWithPattern => "fill-with-pattern",
            Intent::PathToSelection(..) => "path-to-selection",
            Intent::SelectPath(_) => "select-path",
            Intent::SetPathVisible(..) => "set-path-visible",
            Intent::SetItemColorTag(..) => "set-item-color-tag",
            Intent::RefreshBrushes => "refresh-brushes",
            Intent::RenamePath(..) => "rename-path",
            Intent::DuplicatePath(_) => "duplicate-path",
            Intent::DropColor(_) => "drop-color",
            Intent::DropPattern(_) => "drop-pattern",
            Intent::LayerFromChannel(_) => "layer-from-channel",
            Intent::NewChannel => "new-channel",
            Intent::MoveChannel(..) => "move-channel",
            Intent::NewPath => "new-path",
            Intent::MovePath(..) => "move-path",
            Intent::MergeVisiblePaths => "merge-visible-paths",
            Intent::ImportPaths(_) => "import-paths",
            Intent::SetComponents(_) => "set-components",
            Intent::DeletePath(_) => "delete-path",
            Intent::FillPath(_) => "fill-path",
            Intent::StrokePath(..) => "stroke-path",
            Intent::StrokeWithPaint(..) => "stroke-with-paint",
            Intent::SelectEditTarget { .. } => "select-edit-target",
            Intent::Copy => "copy",
            Intent::Cut => "cut",
            Intent::Paste { .. } => "paste",
            Intent::FloatSelection => "float-selection",
            Intent::CopyVisible => "copy-visible",
            Intent::CopyNamed { .. } => "copy-named",
            Intent::PasteNamed { .. } => "paste-named",
            Intent::PasteNamedInPlace(_) => "paste-named-in-place",
            Intent::PasteNamedInto(_) => "paste-named-into",
            Intent::MergePalette(_) => "merge-palette",
            Intent::AddBackgroundToPalette => "add-background-to-palette",
            Intent::AddColormapBackground => "add-colormap-background",
            Intent::SelectColormapColor => "select-colormap-color",
            Intent::NewGradient => "new-gradient",
            Intent::FillSelectionOutline => "fill-selection-outline",
            Intent::CopyFloatSelection => "copy-float-selection",
            Intent::NewFromVisible => "new-from-visible",
            Intent::CropLayerToContent => "crop-layer-to-content",
            Intent::SelectAdjacentLayer(_) => "select-layer",
            Intent::AnchorFloating => "anchor-floating",
            Intent::CancelFloating => "cancel-floating",
            Intent::FloatingToLayer => "floating-to-layer",
            Intent::SetBlurRadius(_) => "set-blur-radius",
            Intent::FlipImage { .. } => "flip-image",
            Intent::RotateImage(_) => "rotate-image",
            Intent::RotateImageBy(_) => "rotate-image-by",
            Intent::Rasterize => "rasterize",
            Intent::RevertRasterize => "revert-rasterize",
            Intent::FlipLayer { .. } => "flip-layer",
            Intent::RotateLayer(_) => "rotate-layer",
            Intent::CropToSelection => "crop-to-selection",
            Intent::MergeDown => "merge-down",
            Intent::FlattenImage => "flatten-image",
            Intent::ConvertToIndexed { .. } => "convert-to-indexed",
            Intent::ConvertToRgb => "convert-to-rgb",
            Intent::ConvertToGrayscale => "convert-to-grayscale",
            Intent::NewLayer { .. } => "new-layer",
            Intent::MergeVisibleWith { .. } => "merge-visible-with",
            Intent::ShowOnlyLayer(_) => "show-only-layer",
            Intent::SetChannelLock { .. } => "set-channel-lock",
            Intent::ConvertPrecision { .. } => "convert-precision",
            Intent::UseSrgbProfile(_) => "use-srgb-profile",
            Intent::SaveColorProfile(_) => "save-color-profile",
            Intent::SelectColormapEntry(_) => "select-colormap-entry",
            Intent::SetColormapEntry => "set-colormap-entry",
            Intent::AddColormapEntry => "add-colormap-entry",
            Intent::DeleteColormapEntry => "delete-colormap-entry",
            Intent::RaiseLayer => "raise-layer",
            Intent::LowerLayer => "lower-layer",
            Intent::LayerToTop => "layer-to-top",
            Intent::LayerToBottom => "layer-to-bottom",
            Intent::OpenAsLayers(_) => "open-as-layers",
            Intent::OpenAsLinkLayer(_) => "open-as-link-layer",
            Intent::ReloadLinkLayer => "reload-link-layer",
            Intent::AlphaToSelection(_) => "alpha-to-selection",
            Intent::FillWithColor { .. } => "fill-with-color",
            Intent::Clear => "clear",
            Intent::StrokeSelection { .. } => "stroke-selection",
            Intent::AddAlphaChannel => "add-alpha-channel",
            Intent::RemoveAlphaChannel => "remove-alpha-channel",
            Intent::ResizeLayer { .. } => "resize-layer",
            Intent::LayersToImageSize => "layers-to-image-size",
            Intent::LayersToSelection => "layers-to-selection",
            Intent::PasteInto => "paste-into",
            Intent::PasteIntoInPlace => "paste-into-in-place",
            Intent::PasteInView { .. } => "paste-in-view",
            Intent::StrongUndo => "strong-undo",
            Intent::StrongRedo => "strong-redo",
            Intent::FillSelectionOutlineBackground => "fill-selection-outline-background",
            Intent::SwapColormapEntries(..) => "swap-colormap-entries",
            Intent::SetPathLock { .. } => "set-path-lock",
            Intent::ScaleImage { .. } => "scale-image",
            Intent::ScaleLayer { .. } => "scale-layer",
            Intent::FitCanvasToLayers => "fit-canvas-to-layers",
            Intent::FitCanvasToSelection => "fit-canvas-to-selection",
            Intent::ShowSelection(_) => "show-selection",
        }
    }
}

// ───────────────────────────── metrics ─────────────────────────────

struct Pending {
    name: &'static str,
    t0: Instant,
    is_async: bool,
    /// Document revision when the intent was dispatched.
    base_rev: u64,
    /// Set when the engine has committed: (revision, time of commit).
    committed: Option<(u64, Instant)>,
}

#[derive(Clone, Debug)]
pub struct OpResult {
    pub name: &'static str,
    /// Dispatch -> engine committed.
    pub engine_ms: f32,
    /// Committed -> tiles for that revision handed to the GPU path.
    pub to_screen_ms: f32,
}

#[derive(Default)]
pub struct Metrics {
    pending: Vec<Pending>,
    pub done: Vec<OpResult>,
    idle_frames: Vec<f32>,
    busy_frames: Vec<f32>,
    last_frame: Option<Instant>,
    busy: bool,
    /// Time spent inside UI-thread dispatches that ran synchronously (blocks the frame).
    pub ui_blocking_ms: Vec<(&'static str, f32)>,
    /// Every tile pull that returned changed tiles: (ms, changed tiles). Time the caller was blocked in the engine.
    pub pulls: Vec<(f32, usize)>,
    /// Same pulls with the time since the first frame (seconds) and level, for the verbose timeline.
    pub timeline: Vec<String>,
    first_frame: Option<Instant>,
}

fn verbose_metrics() -> bool {
    static VERBOSE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *VERBOSE.get_or_init(|| std::env::var_os("APP_CORE_VERBOSE").is_some())
}

// Keep recent samples in interactive sessions. Drop a batch at once to amortize the copy.
fn record_sample<T>(samples: &mut Vec<T>, value: T) {
    const LIMIT: usize = 8192;
    if samples.len() == LIMIT && !verbose_metrics() && std::env::var_os("CANVAS_SCENARIO").is_none() && std::env::var_os("CANVAS_BENCH").is_none() {
        samples.drain(..LIMIT / 2);
    }
    samples.push(value);
}

fn pct(v: &[f32], p: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    s[((s.len() - 1) as f32 * p).round() as usize]
}

#[cfg(test)]
mod metrics_tests {
    use super::*;

    #[test]
    fn interactive_metrics_keep_recent_samples() {
        let mut samples = Vec::new();
        for i in 0..20_000 {
            record_sample(&mut samples, i);
        }
        assert_eq!(samples.last(), Some(&19_999));
        if !verbose_metrics() && std::env::var_os("CANVAS_SCENARIO").is_none() && std::env::var_os("CANVAS_BENCH").is_none() {
            assert!(samples.len() <= 8192);
        } else {
            assert_eq!(samples.len(), 20_000);
        }
    }
}

impl Metrics {
    fn frame_line(label: &str, v: &[f32]) -> String {
        if v.is_empty() {
            return format!("{label:<22} no frames\n");
        }
        let avg = v.iter().sum::<f32>() / v.len() as f32;
        format!(
            "{label:<22} frames {:>5}  avg {:6.2} ms ({:5.1} fps)  p95 {:6.2}  p99 {:6.2}  max {:7.2}\n",
            v.len(),
            avg,
            1000.0 / avg,
            pct(v, 0.95),
            pct(v, 0.99),
            v.iter().cloned().fold(0.0, f32::max)
        )
    }

    pub fn report(&self, title: &str) -> String {
        let mut s = format!("=== {title} ===\n");
        s += "-- intent latency (ms) --\n";
        for r in &self.done {
            s += &format!("{:<26} engine {:8.1}   to-screen {:7.1}\n", r.name, r.engine_ms, r.to_screen_ms);
        }
        s += "-- UI-thread blocking inside dispatch (ms) --\n";
        for (n, ms) in &self.ui_blocking_ms {
            s += &format!("{n:<26} {ms:8.1}\n");
        }
        let n = self.pulls.len();
        if n > 0 {
            let ms: Vec<f32> = self.pulls.iter().map(|p| p.0).collect();
            let tiles: usize = self.pulls.iter().map(|p| p.1).sum();
            s += &format!(
                "-- tile pulls with changes: {n} pulls, {tiles} tiles; ms avg {:.1}  p95 {:.1}  max {:.1} --\n",
                ms.iter().sum::<f32>() / n as f32,
                pct(&ms, 0.95),
                ms.iter().cloned().fold(0.0, f32::max)
            );
        }
        if verbose_metrics() {
            for l in &self.timeline {
                s += l;
                s += "\n";
            }
        }
        s += "-- frame times --\n";
        s += &Self::frame_line("engine task running", &self.busy_frames);
        s += &Self::frame_line("idle", &self.idle_frames);
        s
    }
}

// ───────────────────────────── session ─────────────────────────────

/// 直方圖面板的背景結果:算的是哪個狀態、是否還在算、上一次的結果。
#[derive(Clone, Default)]
struct DockHistogram {
    wanted: Option<HistogramKey>,
    done: Option<(HistogramKey, DockValue)>,
}

#[derive(Clone)]
enum DockValue {
    Histogram(Arc<gimp_engine_mem::Histogram>),
    Colors(u64),
}

/// What a histogram was computed for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct HistogramKey {
    revision: u64,
    selection_gen: u64,
    layer: LayerId,
}

struct Shared {
    engine: MemEngine,
    doc: DocId,
    /// The document's size; a crop changes it, so `refresh` keeps it current.
    size: Mutex<(u32, u32)>,
    events: Mutex<Receiver<EngineEvent>>,
    model: Mutex<Model>,
    selected: LayerSelection,
    /// Named sets of layers (GIMP's item sets), for this session only: XCF does not keep them.
    layer_sets: Mutex<Vec<(String, Vec<LayerId>)>>,
    /// See `sample::EnginePixels::key`.
    key: u64,
    /// The Clone and Heal sources; the workspace carries them along when another document becomes current.
    clone_sources: tool::builtin::clone_tool::CloneSources,
    task: Mutex<Option<TaskId>>,
    /// Name of the running task: engine progress events carry no label of their own for state changes.
    task_label: Mutex<String>,
    /// The save in flight: its task and the file it writes. The file becomes the document's file once it succeeded.
    pending_save: Mutex<Option<(gimp_engine::TaskId, std::path::PathBuf)>>,
    /// The native file the document lives in (`Session::save`).
    file: Mutex<Option<std::path::PathBuf>>,
    /// The file the document was opened from when it is not a native one (GIMP's imported file): Revert and Overwrite use it.
    source: Mutex<Option<std::path::PathBuf>>,
    /// Colors > Components > Recompose: the image, layer and colour model this document was decomposed from.
    decomposed: Mutex<Option<(std::sync::Weak<Shared>, LayerId, u32)>>,
    /// Called after intents that make new engine content available, so a waiting `TileWorker` pulls right away
    /// instead of at its next poll tick.
    wakers: Mutex<Vec<Box<dyn Fn() + Send + Sync>>>,
    /// 連結圖層來源檔的修改時間。
    link_watch: Mutex<link_watch::LinkWatch>,
    metrics: Mutex<Metrics>,
    /// Outline of the selection, cached per `Model::selection_gen`.
    outline: Mutex<Option<(u64, Arc<gimp_engine::SelectionOutline>)>>,
    /// Outline of the floating selection, cached per `Model::revision`, and the revision being computed.
    floating: Mutex<(Option<(u64, Arc<gimp_engine::SelectionOutline>)>, Option<u64>)>,
    /// The outline of the region the active tool is previewing, with the request it was computed for.
    region: Mutex<Option<(tool::RegionRequest, Arc<gimp_engine::SelectionOutline>)>>,
    region_job: std::sync::atomic::AtomicBool,
    /// The `selection_gen` a background outline computation is running for.
    outline_job: Mutex<Option<u64>>,
    /// The Histogram panel's last result with the state it was computed for, and the state a background job runs for.
    histogram: Mutex<Option<(HistogramKey, Arc<gimp_engine_mem::Histogram>)>>,
    histogram_job: Mutex<Option<HistogramKey>>,
    /// 直方圖面板另外要的:指定 TRC 的分佈圖與唯一顏色數,鍵是 `None` = 唯一顏色、`Some(linear)` = 分佈圖。
    dock_histogram: Mutex<std::collections::BTreeMap<Option<bool>, DockHistogram>>,
    /// The Navigation panel's picture with the revision it shows, and the revision a background job runs for.
    overview: Mutex<Option<(u64, Arc<Overview>)>>,
    overview_job: Mutex<Option<u64>>,
    /// Undo History 各步驟的縮圖:步驟是目前狀態時算出的總覽圖(GIMP 在步驟產生時做 `gimp_undo_create_preview`)。
    history_thumbs: Mutex<Vec<(gimp_engine::HistoryId, Arc<Overview>)>>,
    /// The selection changed and the tool has not been told yet (it is told once the new outline is ready).
    selection_unannounced: std::sync::atomic::AtomicBool,
    /// The text layer whose font, size and so on the Text tool options last took over.
    text_loaded: Mutex<Option<gimp_engine::LayerId>>,
    /// 沒有選取時按下的樣式:套用在下一次打進去的字(`text_markup`)。
    pending_text_style: Mutex<Vec<text_markup::StyleChange>>,
    /// The tool framework: the active tool, the document executor and the tool options. Lock order: `host` before
    /// `model`.
    host: Mutex<tool::ToolHost>,
    /// 因為筆尾(橡皮擦端)落下而換成橡皮擦時,原本的工具。
    before_eraser: Mutex<Option<tool::ToolId>>,
    preview_cancelled: std::sync::atomic::AtomicBool,
}

#[derive(Clone)]
pub struct Session(Arc<Shared>);

impl Session {
    /// 認出同一份文件的鍵(分頁會搬動,索引不能當身分)。
    pub fn key(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
}

const INK: Rgba = Rgba { r: 0.85, g: 0.25, b: 0.1, a: 1.0 };

fn brush(size: f32, erase: bool) -> BrushSettings {
    BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None, aspect_ratio: 0.0, angle: 0.0, brush: "round".into(), size, hardness: 0.8, spacing: 0.1, opacity: 1.0, incremental: false, hard: false, color: INK, erase }
}

fn samples(points: &[(f32, f32)]) -> Vec<StrokeSample> {
    points
        .iter()
        .enumerate()
        .map(|(i, &pos)| StrokeSample { pos, pressure: 1.0, tilt: (0.0, 0.0), time_ms: i as u32 * 8 })
        .collect()
}

/// Stroke Path 的虛線預設(`gimp_dash_pattern_new_from_preset`);長度以線寬為單位,`None` = 實線。
pub const DASH_PRESETS: [(&str, &[f32]); 10] = [
    ("Line", &[]),
    ("Long dashes", &[9.0, 3.0]),
    ("Medium dashes", &[6.0, 6.0]),
    ("Short dashes", &[3.0, 9.0]),
    ("Sparse dots", &[1.0, 5.0, 1.0, 5.0]),
    ("Normal dots", &[1.0, 3.0, 1.0, 3.0, 1.0, 3.0]),
    ("Dense dots", &[1.0; 12]),
    ("Stipples", &[0.5; 24]),
    ("Dash, dot", &[7.0, 2.0, 1.0, 2.0]),
    ("Dash, dot, dot", &[7.0, 1.0, 1.0, 1.0, 1.0, 1.0]),
];

pub fn image_size_from_env() -> (u32, u32) {
    std::env::var("CANVAS_SIZE")
        .ok()
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((8000, 6000))
}

impl Session {
    /// Builds the starting document: grey background, a "Sketch" layer with some strokes, a translucent "Overlay".
    pub fn new(w: u32, h: u32) -> Self {
        let engine = MemEngine::new();
        let events = engine.subscribe(SubscribeOptions { capacity: 4096 });
        let doc = engine
            .execute(Command::NewDocument {
                size: Size { w, h },
                format: PixelFormat::RGBA8,
                color_space: ColorSpace::SRGB,
                blend_space: BlendSpace::Linear,
                background: Some(Rgba { r: 0.92, g: 0.92, b: 0.92, a: 1.0 }),
                resolution: Default::default(),
                unit: Default::default(),
                icc_profile: None,
            })
            .expect("new document")
            .created_docs[0];
        let add = |name: &str| {
            engine
                .execute(Command::AddLayer { doc, name: name.into(), kind: LayerKind::Raster, at: LayerPosition::Top })
                .expect("add layer")
                .created_layers[0]
        };
        let sketch = add("Sketch");
        // Some starting content so the canvas is not blank: a few long strokes.
        let (fw, fh) = (w as f32, h as f32);
        let mut tx = engine.transaction(doc, "Initial strokes").expect("tx");
        tx.execute(Command::StrokeBegin { doc, layer: sketch, brush: brush(fw.min(fh) * 0.02, false) }).expect("begin");
        for k in 0..6 {
            let y = fh * (0.12 + 0.15 * k as f32);
            let pts: Vec<(f32, f32)> =
                (0..=80).map(|i| (fw * (0.05 + 0.9 * i as f32 / 80.0), y + (i as f32 * 0.4 + k as f32).sin() * fh * 0.04)).collect();
            tx.execute(Command::StrokeSegment { doc, samples: samples(&pts) }).expect("segment");
        }
        tx.execute(Command::StrokeEnd { doc }).expect("end");
        tx.commit().expect("commit");
        let overlay = add("Overlay");
        engine.execute(Command::Fill { doc, layer: overlay, color: Rgba { r: 0.1, g: 0.3, b: 0.9, a: 0.35 } }).expect("fill");
        engine.execute(Command::SetActiveLayer { doc, layer: sketch }).expect("active");

        Self::from_document(engine, doc, events, (w, h))
    }

    /// Image > Duplicate: a new session with a copy of this document (its own engine, never saved, no history).
    pub fn duplicate(&self) -> gimp_engine::Result<Self> {
        let engine = MemEngine::new();
        let events = engine.subscribe(SubscribeOptions { capacity: 4096 });
        let doc = engine.duplicate_from(&self.0.engine, self.0.doc)?;
        let Size { w, h } = engine.document(doc)?.size;
        Ok(Self::from_document(engine, doc, events, (w, h)))
    }

    /// An edit of this document that has no tool or intent of its own (the image commands in the Filters menu).
    pub fn run_command(&self, label: &str, command: impl FnOnce(DocId) -> Command) {
        let command = command(self.0.doc);
        self.host().edit(label, command);
    }

    /// Filters > Animation: the result as a new session.
    pub fn animation(&self, op: gimp_engine::command::AnimationOp) -> gimp_engine::Result<Self> {
        let mut made = self.new_images(|doc| Command::Animation { doc, op })?;
        made.pop().ok_or_else(|| gimp_engine::EngineError::NotAllowed("no image was produced".into()))
    }

    /// Colors > Map > Sample Colorize on the active layer. `source`: 0 the layer below, 1 the layer above, 2 the active
    /// gradient, 3 the reversed gradient. `options` are the procedure's other arguments.
    pub fn sample_colorize(&self, source: u32, options: Vec<(&'static str, gimp_engine::Value)>) -> gimp_engine::Result<()> {
        use gimp_engine::Value;
        let refuse = |why: &str| gimp_engine::EngineError::NotAllowed(why.into());
        let layers = self.model().layers;
        let active = layers.iter().position(|l| l.active).ok_or_else(|| refuse("a layer is required"))?;
        let mut call = gimp_engine::command::ProcedureCall::new("gimp:sample-colorize");
        if source >= 2 {
            let gradient = resources::gradient(&self.model().gradient).ok_or_else(|| refuse("no gradient is selected"))?;
            // 一個敘述裡只能拿一次鎖,兩次會自己卡住。
            let fg = self.host().foreground();
            let bg = self.host().background();
            let colors = (0..256).flat_map(|i| {
                let at = f64::from(i) / 255.0;
                let c = gradient.color_at(if source == 3 { 1.0 - at } else { at }, false, fg, bg);
                [c.r, c.g, c.b].map(|v| Value::Int((v.clamp(0.0, 1.0) * 255.0 + 0.5) as i64))
            });
            call = call.arg("gradient", Value::List(colors.collect()));
        } else {
            let index = if source == 0 { Some(active + 1) } else { active.checked_sub(1) };
            let sample = index.and_then(|i| layers.get(i)).map(|l| l.id).ok_or_else(|| refuse("there is no such sample layer"))?;
            let info = self.0.engine.document(self.0.doc)?;
            let rect = info.layers.iter().find(|l| l.id == sample).map(|l| Rect::new(l.offset.x, l.offset.y, l.size.w, l.size.h)).ok_or_else(|| refuse("the sample must be a top level layer"))?;
            let pixels = self.0.engine.read_layer(self.0.doc, sample, rect)?.0;
            let mut histogram = std::collections::BTreeMap::<[u8; 3], i64>::new();
            for p in pixels.data.chunks_exact(4).filter(|p| p[3] != 0) {
                *histogram.entry([p[0], p[1], p[2]]).or_default() += 1;
            }
            if histogram.is_empty() {
                return Err(refuse("the sample layer has no visible pixel"));
            }
            let list = histogram.into_iter().flat_map(|(c, n)| [Value::Int(c[0].into()), Value::Int(c[1].into()), Value::Int(c[2].into()), Value::Int(n)]);
            call = call.arg("samples", Value::List(list.collect()));
        }
        let layer = layers[active].id;
        let call = options.into_iter().fold(call, |call, (name, value)| call.arg(name, value));
        self.run_command("Sample Colorize", |doc| Command::ApplyFilter { doc, layer, filter: call, region: None });
        Ok(())
    }

    /// Filters > Animation > Playback: every frame composed (as Unoptimize does) and scaled to fit `max`, with its
    /// duration in milliseconds. Returns the frame size too.
    pub fn animation_frames(&self, max: (u32, u32)) -> gimp_engine::Result<((u32, u32), Vec<(u32, Vec<u8>)>)> {
        let film = self.animation(gimp_engine::command::AnimationOp::Unoptimize)?;
        let Size { w, h } = film.0.engine.document(film.0.doc)?.size;
        let scale = (max.0 as f64 / w.max(1) as f64).min(max.1 as f64 / h.max(1) as f64).min(1.0);
        let size = (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1));
        film.sync_done("playback", std::time::Instant::now());
        let frames = film.model().layers.iter().rev().map(|l| Ok((gimp_engine_mem::frame_duration(&l.name), film.layer_preview(l.id, size.0, size.1)?))).collect::<gimp_engine::Result<_>>()?;
        Ok((size, frames))
    }

    /// Decompose to layers; the result remembers where it came from so it can be recomposed.
    pub fn decompose(&self, layer: LayerId, kind: u32, as_layers: bool) -> gimp_engine::Result<Vec<Self>> {
        let images = self.new_images(|doc| Command::Decompose { doc, layer, kind, as_layers })?;
        if as_layers {
            if let Some(image) = images.first() {
                *image.0.decomposed.lock().unwrap() = Some((Arc::downgrade(&self.0), layer, kind));
            }
        }
        Ok(images)
    }

    /// Colors > Components > Recompose: puts the (edited) components back into the layer they came from.
    pub fn recompose(&self) -> gimp_engine::Result<()> {
        let refuse = |why: &str| gimp_engine::EngineError::NotAllowed(why.into());
        let (from, layer, kind) = self.0.decomposed.lock().unwrap().clone().ok_or_else(|| refuse("this image was not produced by Decompose to layers"))?;
        let source = Self(from.upgrade().ok_or_else(|| refuse("the source image is closed"))?);
        let made = self.new_images(|doc| Command::Compose { doc, kind })?.pop().ok_or_else(|| refuse("no image was produced"))?;
        let flat = made.0.engine.flatten(made.0.doc)?;
        let size = made.0.engine.document(made.0.doc)?.size;
        // RGBA and Alpha models produce their own alpha; the others keep the layer's.
        let command = Command::ReplacePixels { doc: source.0.doc, layer, size, rgba: Arc::new(flat.data.to_vec()), keep_alpha: !matches!(kind, 1 | 2) };
        source.host().edit("Recompose", command);
        Ok(())
    }

    /// File > Create > Screenshot: the captured pixels as a new image.
    pub fn from_capture(shot: screenshot::Capture) -> gimp_engine::Result<Self> {
        let session = Self::new_blank((shot.width, shot.height), gimp_engine::Resolution::default(), gimp_engine::Unit::Pixel, Some(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }), PixelFormat::RGBA8, ColorSpace::SRGB, None);
        let engine = &session.0.engine;
        let layer = engine.document(session.0.doc)?.layers[0].id;
        let size = Size { w: shot.width, h: shot.height };
        engine.execute(Command::ReplacePixels { doc: session.0.doc, layer, size, rgba: Arc::new(shot.rgba), keep_alpha: false })?;
        session.sync_done("screenshot", std::time::Instant::now());
        Ok(session)
    }

    /// Runs a command that produces images (animation, decompose, compose) and hands each one over as its own session.
    pub fn new_images(&self, command: impl FnOnce(DocId) -> Command) -> gimp_engine::Result<Vec<Self>> {
        let made = self.0.engine.execute(command(self.0.doc))?.created_docs;
        let sessions = made
            .iter()
            .map(|&image| {
                let engine = MemEngine::new();
                let events = engine.subscribe(SubscribeOptions { capacity: 4096 });
                let doc = engine.duplicate_from(&self.0.engine, image)?;
                let Size { w, h } = engine.document(doc)?.size;
                Ok(Self::from_document(engine, doc, events, (w, h)))
            })
            .collect();
        for doc in made {
            self.0.engine.execute(Command::CloseDocument { doc })?;
        }
        sessions
    }

    /// Whether both handles are the same open document.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// File > Revert: the file to load again (the document's own file, else the one it was imported from).
    pub fn revert_path(&self) -> Option<std::path::PathBuf> {
        self.0.file.lock().unwrap().clone().or_else(|| self.0.source.lock().unwrap().clone())
    }

    /// File > Overwrite: the imported file, while the document has not been saved as its own file.
    pub fn overwrite_path(&self) -> Option<std::path::PathBuf> {
        if self.0.file.lock().unwrap().is_some() { None } else { self.0.source.lock().unwrap().clone() }
    }

    /// File > Save a Copy: writes the XCF in a background task without changing the document's file or saved state.
    pub fn save_copy(&self, path: std::path::PathBuf) {
        if self.0.task.lock().unwrap().is_some() {
            return self.fail("a task is already running");
        }
        self.start_task("Saving a copy", Command::SaveCopy { doc: self.0.doc, path }, "Save a Copy", Instant::now());
    }

    /// Warp > Create Animation: a new session with one layer per frame (its own engine, never saved, no history).
    pub fn warp_animation(&self, layer: gimp_engine::LayerId, map: &gimp_engine::warp::WarpMap, interpolation: gimp_engine::Interpolation, frames: u32) -> gimp_engine::Result<Self> {
        let engine = MemEngine::new();
        let events = engine.subscribe(SubscribeOptions { capacity: 4096 });
        let doc = engine.warp_animation_from(&self.0.engine, self.0.doc, layer, map, interpolation, frames)?;
        let Size { w, h } = engine.document(doc)?.size;
        Ok(Self::from_document(engine, doc, events, (w, h)))
    }

    /// Buffers > Paste as New Image: a named buffer as a new session.
    pub fn from_buffer(name: &str) -> gimp_engine::Result<Self> {
        let engine = MemEngine::new();
        let events = engine.subscribe(SubscribeOptions { capacity: 4096 });
        let doc = engine.execute(Command::PasteNamedAsNewImage { name: name.to_owned() })?.created_docs[0];
        let Size { w, h } = engine.document(doc)?.size;
        Ok(Self::from_document(engine, doc, events, (w, h)))
    }

    /// Edit > Paste as New Image: the clipboard as a new session.
    pub fn from_clipboard() -> gimp_engine::Result<Self> {
        let engine = MemEngine::new();
        let events = engine.subscribe(SubscribeOptions { capacity: 4096 });
        let doc = engine.execute(Command::PasteAsNewImage)?.created_docs[0];
        let Size { w, h } = engine.document(doc)?.size;
        Ok(Self::from_document(engine, doc, events, (w, h)))
    }

    pub fn open(path: std::path::PathBuf) -> gimp_engine::Result<Self> {
        Self::open_with(path, Vec::new())
    }

    /// `open` with the answers to the import questions (`FileFormat::load_with`).
    pub fn open_with(path: std::path::PathBuf, options: Vec<(String, Value)>) -> gimp_engine::Result<Self> {
        let engine = MemEngine::new();
        let events = engine.subscribe(SubscribeOptions { capacity: 4096 });
        // Preferences > Image Import & Export(預設值同 `gimpcoreconfig.c`)。
        let mut options = options;
        for (name, default) in [("import-promote-float", false), ("import-promote-dither", true), ("import-add-alpha", false)] {
            options.push((name.to_owned(), Value::Bool(prefs::get(name).map_or(default, |v| v == "true"))));
        }
        let doc = engine.execute(Command::OpenDocumentWith { path: path.clone(), options })?.created_docs[0];
        let Size { w, h } = engine.document(doc)?.size;
        // Save does not write back to the opened file: the loader drops what the engine has no model for (layer masks,
        // channels, paths, parasites), so overwriting it silently would lose that data. Save asks for a file instead.
        let session = Self::from_document(engine, doc, events, (w, h));
        recent::add(&path);
        if !gimp_engine_mem::is_xcf_path(&path) {
            *session.0.source.lock().unwrap() = Some(path);
        }
        Ok(session)
    }

    /// A blank document for File > New: `bg` fills the Background layer (`None` = transparent); `format` is `RGBA8` or `GRAY_A8`.
    /// Whether `bytes` can be the color profile of an RGB (or, with `gray`, grayscale) image; the message is for the user.
    pub fn check_profile(bytes: &[u8], gray: bool) -> Result<(), String> {
        gimp_engine_mem::check_profile(bytes, gray).map_err(|e| e.to_string())
    }

    /// Whether `bytes` can be an image's soft-proofing profile (any valid ICC profile).
    pub fn check_simulation_profile(bytes: &[u8]) -> Result<(), String> {
        gimp_engine_mem::check_simulation_profile(bytes).map_err(|e| e.to_string())
    }

    pub fn new_blank(size: (u32, u32), resolution: gimp_engine::Resolution, unit: gimp_engine::Unit, bg: Option<Rgba>, format: PixelFormat, color_space: ColorSpace, icc_profile: Option<Vec<u8>>) -> Self {
        let engine = MemEngine::new();
        engine.set_default_grid(work_state::default_grid());
        engine.set_background_name(&i18n::tr("Background"));
        let events = engine.subscribe(SubscribeOptions { capacity: 4096 });
        let doc = engine
            .execute(Command::NewDocument {
                size: Size { w: size.0, h: size.1 },
                format,
                color_space,
                blend_space: BlendSpace::Linear,
                background: bg,
                resolution,
                unit,
                icc_profile,
            })
            .expect("new document")
            .created_docs[0];
        Self::from_document(engine, doc, events, size)
    }

    /// New Image 的「Fill with: Pattern」:把剛建好的背景鋪上圖樣,歷史清掉(新影像沒有可復原的步驟)。
    /// 同步執行,只在建立文件的背景執行緒呼叫。
    pub fn fill_new_with_pattern(&self, name: &str) -> gimp_engine::Result<()> {
        let (engine, doc) = (&self.0.engine, self.0.doc);
        let (Some(pattern), Some(layer)) = (resources::pattern(name), engine.document(doc)?.layers.first().map(|l| l.id)) else { return Ok(()) };
        engine.execute(Command::PatternFill { doc, layer, at: None, also: Vec::new(), pattern, opacity: 1.0, options: Default::default(), mode: Default::default(), border: None })?;
        engine.clear_history(doc)
    }

    /// File > New's comment: part of the new image, so it is not an undo step.
    pub fn set_new_comment(&self, comment: String) -> gimp_engine::Result<()> {
        let (engine, doc) = (&self.0.engine, self.0.doc);
        engine.execute(Command::SetImageComment { doc, comment })?;
        engine.clear_history(doc)
    }

    /// File > Save / Save As: writes the native (XCF) file in a background task ("Saving" in the property bar) and, once
    /// it succeeded, remembers it as the document's file. Failures arrive as the model's message.
    pub fn save(&self, path: std::path::PathBuf) {
        if self.0.task.lock().unwrap().is_some() {
            return self.fail("a task is already running");
        }
        // File > Better XCF Compression(GIMP 存檔對話框的同名選項):預設 zlib,關掉改用 RLE。
        let command = match prefs::get("xcf-compression").as_deref() {
            Some("rle") => Command::SaveDocumentWith { doc: self.0.doc, path: path.clone(), options: vec![("compression".into(), Value::String("rle".into()))] },
            _ => Command::SaveDocument { doc: self.0.doc, path: path.clone() },
        };
        self.start_task("Saving", command, "Save", Instant::now());
        if let Some(id) = *self.0.task.lock().unwrap() {
            *self.0.pending_save.lock().unwrap() = Some((id, path));
        }
    }

    /// The pixels File > Print… puts on paper.
    pub fn print_image(&self) -> gimp_engine::Result<PrintImage> {
        self.0.engine.print_image(self.0.doc)
    }

    /// Which metadata the document carries: (Exif, XMP, IPTC).
    pub fn metadata_kinds(&self) -> (bool, bool, bool) {
        self.0.engine.metadata_kinds(self.0.doc).unwrap_or_default()
    }

    /// Image > Metadata: the document's Exif, XMP and IPTC entries, and the editable fields' current values.
    pub fn metadata(&self) -> (Vec<gimp_engine_mem::MetadataEntry>, [String; 5]) {
        self.0.engine.metadata(self.0.doc).unwrap_or_default()
    }

    /// File > Export As: the format follows the file extension (PNG, JPEG or WebP).
    pub fn export(&self, path: std::path::PathBuf) -> gimp_engine::Result<()> {
        self.export_with(path, vec![])
    }

    /// [`Self::export`] with the format's own options (quality, GIF animation).
    pub fn export_with(&self, path: std::path::PathBuf, options: Vec<(String, gimp_engine::Value)>) -> gimp_engine::Result<()> {
        self.0.engine.execute(Command::ExportImage { doc: self.0.doc, path, format: None, options })?;
        Ok(())
    }

    /// 辨識工作階段(分頁)用:每份文件的版本號各自從頭算,快取鍵只用版本號會互相命中。
    pub fn id(&self) -> usize {
        std::sync::Arc::as_ptr(&self.0) as usize
    }

    pub fn layer_preview(&self, layer: LayerId, w: u32, h: u32) -> gimp_engine::Result<Vec<u8>> {
        self.0.engine.layer_preview(self.0.doc, layer, w, h)
    }

    /// The layer mask as a grey picture, see `MemEngine::mask_preview`.
    pub fn mask_preview(&self, layer: LayerId, w: u32, h: u32) -> gimp_engine::Result<Vec<u8>> {
        self.0.engine.mask_preview(self.0.doc, layer, w, h)
    }

    /// The selection mask as a grey picture (the Selection Editor's preview), see `MemEngine::selection_preview`.
    /// One path (or all of them) as SVG text, for Export Path and Copy Path.
    pub fn export_paths(&self, path: Option<gimp_engine::PathId>) -> gimp_engine::Result<String> {
        self.0.engine.export_paths(self.0.doc, path)
    }

    /// Dashboard 的快取群組:顯示分塊與合成前綴快取佔用的位元組、儲存分塊數。
    pub fn cache_usage(&self) -> Option<(usize, usize, usize)> {
        let s = self.0.engine.stats(self.0.doc).ok()?;
        Some((s.display_bytes, s.prefix_bytes, s.allocated_storage_tiles))
    }

    pub fn selection_preview(&self, w: u32, h: u32) -> gimp_engine::Result<Vec<u8>> {
        self.0.engine.selection_preview(self.0.doc, w, h)
    }

    fn from_document(engine: MemEngine, doc: DocId, events: Receiver<EngineEvent>, size: (u32, u32)) -> Self {
        work_state::apply_resources(&engine);
        static NEXT_IMAGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let key = NEXT_IMAGE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let clone_sources = tool::builtin::clone_tool::CloneSources::default();
        let selected = LayerSelection::default();
        let host = {
            let e: Arc<dyn Engine> = Arc::new(engine.clone());
            let mut registry = tool::ToolRegistry::new();
            tool::builtin::register_all_with(&mut registry, &clone_sources);
            let env = tool::EngineEnvSource { engine: e.clone(), doc, selection_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)), selected: selected.clone() };
            let pixels = sample::EnginePixels { engine: engine.clone(), doc, key };
            let mut host = tool::ToolHost::new(registry, tool::Executor::threaded(e, doc), Arc::new(env), Arc::new(pixels));
            host.set_gradient(resources::gradient(resources::DEFAULT_GRADIENT));
            host.set_pattern(resources::all().pattern(resources::DEFAULT_PATTERN).cloned());
            host
        };
        gimp_engine_mem::set_pattern_source(resources::patterns);
        let s = Session(Arc::new(Shared {
            engine,
            doc,
            size: Mutex::new(size),
            events: Mutex::new(events),
            model: Mutex::new(Model { brush_size: 24.0, brush_opacity: 1.0, brush_hardness: 0.5, brush_spacing: 0.1, brush_name: "round".into(), brush_names: vec!["round".into()], blur_radius: 12.0, select_radius: prefs::get("default-select-radius").and_then(|v| v.parse().ok()).unwrap_or(5), snap_to_guides: true, show_selection: true, foreground_alpha: 1.0, background_alpha: 1.0, gradient: resources::DEFAULT_GRADIENT.into(), palette: resources::DEFAULT_PALETTE.into(), pattern: resources::DEFAULT_PATTERN.into(), font: "Sans-serif".into(), ..Default::default() }), // stabilizer: StabilizerKind::default() = Smooth
            selected,
            layer_sets: Default::default(),
            key,
            clone_sources,
            task: Mutex::new(None),
            task_label: Mutex::new(String::new()),
            pending_save: Mutex::new(None),
            file: Mutex::new(None),
            source: Mutex::new(None),
            decomposed: Mutex::new(None),
            wakers: Mutex::new(Vec::new()),
            link_watch: Default::default(),
            metrics: Mutex::new(Metrics::default()),
            outline: Mutex::new(None),
            floating: Mutex::new((None, None)),
            outline_job: Mutex::new(None),
            histogram: Mutex::new(None),
            histogram_job: Mutex::new(None),
            dock_histogram: Default::default(),
            overview: Mutex::new(None),
            overview_job: Mutex::new(None),
            history_thumbs: Mutex::new(Vec::new()),
            region: Mutex::new(None),
            region_job: Default::default(),
            selection_unannounced: std::sync::atomic::AtomicBool::new(false),
            text_loaded: Mutex::new(None),
            pending_text_style: Mutex::new(Vec::new()),
            host: Mutex::new(host),
            before_eraser: Mutex::new(None),
            preview_cancelled: Default::default(),
        }));
        // Results of executor commands wake the tile worker like the old intents did.
        {
            let weak = Arc::downgrade(&s.0);
            s.0.host.lock().unwrap().executor().set_waker(move || {
                if let Some(sh) = weak.upgrade() {
                    for f in sh.wakers.lock().unwrap().iter() {
                        f();
                    }
                }
            });
        }
        s.set_tool(&tool::ToolId::new(tool::builtin::paint::PAINTBRUSH));
        s.refresh();
        s
    }

    /// Registers a callback run after intents that produce new engine content (stroke moves, commits).
    /// `TileWorker` uses it to pull immediately instead of waiting for its poll tick.
    pub fn on_activity(&self, f: impl Fn() + Send + Sync + 'static) {
        self.0.wakers.lock().unwrap().push(Box::new(f));
    }

    fn notify(&self) {
        for f in self.0.wakers.lock().unwrap().iter() {
            f();
        }
    }

    /// 分頁列要顯示的:名稱與是否有未存檔的修改(直接問引擎,不經模型,所以不必先 `pump`)。
    pub fn tab(&self) -> workspace::Tab {
        match self.0.engine.document(self.0.doc) {
            Ok(info) => workspace::Tab { name: info.name.clone(), dirty: info.is_dirty() },
            Err(_) => workspace::Tab { name: String::new(), dirty: false },
        }
    }

    /// The document's pixel format and transfer function (for File > Create Template).
    pub fn pixel_type(&self) -> (gimp_engine::PixelFormat, gimp_engine::ColorSpace) {
        let info = self.0.engine.document(self.0.doc).expect("the session's document");
        (info.format, info.color_space)
    }

    pub fn image_size(&self) -> (u32, u32) {
        *self.0.size.lock().unwrap()
    }

    /// Remembers the selected layers under `name` (replacing a set of the same name).
    pub fn save_layer_set(&self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let ids = self.selected_ids();
        let mut sets = self.0.layer_sets.lock().unwrap();
        sets.retain(|(n, _)| n != name);
        sets.push((name.to_owned(), ids));
    }

    pub fn layer_set_names(&self) -> Vec<String> {
        self.0.layer_sets.lock().unwrap().iter().map(|(n, _)| n.clone()).collect()
    }

    /// Selects the layers of the set that still exist.
    pub fn select_layer_set(&self, name: &str) {
        let Some(ids) = self.0.layer_sets.lock().unwrap().iter().find(|(n, _)| n == name).map(|(_, ids)| ids.clone()) else { return };
        let rows = self.model().layers;
        let ids: Vec<LayerId> = ids.into_iter().filter(|id| rows.iter().any(|l| l.id == *id)).collect();
        match ids.first() {
            Some(&first) => self.select_layers(first, ids),
            None => self.fail("The layers of this set are gone"),
        }
    }

    pub fn delete_layer_set(&self, name: &str) {
        self.0.layer_sets.lock().unwrap().retain(|(n, _)| n != name);
    }

    /// The engine's id of this session's image.
    pub fn doc_id(&self) -> DocId {
        self.0.doc
    }

    pub fn engine(&self) -> &MemEngine {
        &self.0.engine
    }

    pub fn model(&self) -> Model {
        self.0.model.lock().unwrap().clone()
    }

    pub fn max_level(&self) -> usize {
        let (w, h) = self.image_size();
        let m = w.max(h);
        (0..).find(|&n| (m >> n) <= TILE).unwrap_or(0)
    }

    /// Re-reads the document into the model.
    fn refresh(&self) {
        let s = &self.0;
        let info = s.engine.document(s.doc).expect("doc");
        let us = s.engine.undo_state(s.doc).expect("undo state");
        *s.size.lock().unwrap() = (info.size.w, info.size.h);
        self.mirror_from_guides(&info);
        let mut m = s.model.lock().unwrap();
        let next = Model {
            quick_mask_color: m.quick_mask_color,
            serial: m.serial,
            doc_name: info.name.clone(),
            layers: LayerRow::rows_of(&info, &s.selected.lock().unwrap()),
            channels: info
                .channels
                .iter()
                .map(|c| ChannelRow { id: c.id, name: c.name.clone(), color: c.color, visible: c.visible, show_masked: c.show_masked, color_tag: c.color_tag, lock_pixels: c.lock_pixels, lock_position: c.lock_position, active: info.active_channel == Some(c.id) })
                .collect(),
            components: s.engine.components(s.doc).unwrap_or_default(),
            colormap: info.colormap.clone().unwrap_or_default(),
            colormap_entry: m.colormap_entry,
            quick_mask: info.quick_mask,
            quick_mask_inverted: info.quick_mask_inverted,
            sample_points: info.sample_points.iter().map(|p| SamplePointRow { id: p.id, x: p.x, y: p.y, mode: p.pick_mode }).collect(),
            paths: info.paths.iter().map(|p| PathRow { id: p.id, name: p.name.clone(), visible: p.visible, active: info.active_path == Some(p.id), color_tag: p.color_tag, strokes: p.strokes.clone(), locks: p.locks }).collect(),
            revision: info.revision.0,
            can_undo: us.current > 0,
            dirty: info.is_dirty(),
            can_redo: us.current < us.steps.len(),
            undo_label: (us.current > 0).then(|| us.steps[us.current - 1].label.clone()),
            history: us.steps.iter().map(|s| (s.id, s.label.clone())).collect(),
            history_initial: us.initial_id,
            history_current: us.current,
            histogram_serial: m.histogram_serial,
            overview_serial: m.overview_serial,
            gradient: m.gradient.clone(),
            palette: m.palette.clone(),
            palette_serial: m.palette_serial,
            palette_color: m.palette_color,
            pattern: m.pattern.clone(),
            font: m.font.clone(),
            fonts_serial: m.fonts_serial,
            task: m.task.clone(),
            tool_id: m.tool_id.clone(),
            has_brush: m.has_brush,
            brush_size: m.brush_size,
            brush_opacity: m.brush_opacity,
            brush_hardness: m.brush_hardness,
            brush_spacing: m.brush_spacing,
            brush_incremental: m.brush_incremental,
            brush_lock_to_view: m.brush_lock_to_view,
            brush_name: m.brush_name.clone(),
            brush_names: m.brush_names.clone(),
            brush_specs: m.brush_specs.clone(),
            brush_dir: m.brush_dir.clone(),
            brush_aspect: m.brush_aspect,
            brush_angle: m.brush_angle,
            mirror: m.mirror,
            guides: info.guides.clone(),
            hide_guides: m.hide_guides,
            snap_to_guides: m.snap_to_guides,
            grid: info.grid,
            simulation: info.simulation.clone(),
            show_grid: m.show_grid,
            show_all: m.show_all,
            show_selection: m.show_selection,
            snap_to_grid: m.snap_to_grid,
            snap_to_canvas: m.snap_to_canvas,
            snap_to_path: m.snap_to_path,
            snap_to_bbox: m.snap_to_bbox,
            snap_to_equidistance: m.snap_to_equidistance,
            stabilizer: m.stabilizer,
            blur_radius: m.blur_radius,
            select_radius: m.select_radius,
            border_style: m.border_style,
            border_edge_lock: m.border_edge_lock,
            message: m.message.clone(),
            tool_status: m.tool_status,
            stroking: m.stroking,
            preview_ticks: m.preview_ticks,
            selection_bounds: info.selection_bounds,
            selection_gen: m.selection_gen,
            tool_options: m.tool_options.clone(),
            tool_info: m.tool_info.clone(),
            foreground: m.foreground,
            image_size: (info.size.w, info.size.h),
            precision: Some(info.format.precision),
            gray: info.format.is_gray(),
            linear: info.color_space.transfer == gimp_engine::TransferFunction::Linear,
            indexed: info.colormap.is_some(),
            profile_name: info.icc_profile.as_deref().map(|p| gimp_engine_mem::profile_name(p)).unwrap_or_default(),
            using_srgb: info.has_hidden_profile,
            resolution: info.resolution,
            unit: info.unit,
            comment: info.comment.clone(),
            file: s.file.lock().unwrap().as_ref().map(|p| p.display().to_string()),
            background: m.background,
            foreground_alpha: m.foreground_alpha,
            background_alpha: m.background_alpha,
        };
        if next != *m {
            *m = Model { serial: m.serial + 1, ..next };
        }
    }

    fn edit_model(&self, f: impl FnOnce(&mut Model)) {
        let mut m = self.0.model.lock().unwrap();
        let before = m.clone();
        f(&mut m);
        if *m != before {
            m.serial += 1;
        }
    }

    /// Drains engine events. Call once per frame from whichever thread drives the UI.
    pub fn pump(&self) {
        let mut changed = false;
        let mut async_commits = Vec::new();
        {
            let rx = self.0.events.lock().unwrap();
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    EngineEvent::TaskChanged { task, state, fraction, label, .. } => {
                        if *self.0.task.lock().unwrap() == Some(task) {
                            match state {
                                TaskState::Completed | TaskState::Failed | TaskState::Cancelled => {
                                    if let Some((id, path)) = self.0.pending_save.lock().unwrap().take() {
                                        if id == task && state == TaskState::Completed {
                                            recent::add(&path);
                                            *self.0.file.lock().unwrap() = Some(path);
                                            self.edit_model(|m| m.message = Some("Saved".into()));
                                        }
                                    }
                                    *self.0.task.lock().unwrap() = None;
                                    self.edit_model(|m| m.task = None);
                                    self.0.metrics.lock().unwrap().busy = false;
                                }
                                _ => {
                                    let label = if label.is_empty() { self.0.task_label.lock().unwrap().clone() } else { label };
                                    self.edit_model(|m| m.task = Some(TaskView { fraction, label }))
                                }
                            }
                        }
                    }
                    EngineEvent::PixelsChanged { revision, .. } => {
                        async_commits.push(revision.0);
                        changed = true;
                    }
                    EngineEvent::PreviewChanged { .. } => self.edit_model(|m| m.preview_ticks += 1),
                    EngineEvent::SelectionChanged { .. } => {
                        self.0.selection_unannounced.store(true, std::sync::atomic::Ordering::SeqCst);
                        self.edit_model(|m| m.selection_gen += 1);
                        changed = true;
                    }
                    EngineEvent::Message { text, .. } => self.edit_model(|m| m.message = Some(text)),
                    EngineEvent::StructureChanged { .. } | EngineEvent::HistoryChanged { .. } | EngineEvent::Resync { .. } => {
                        changed = true
                    }
                    _ => {}
                }
            }
        }
        if !async_commits.is_empty() {
            let mut mt = self.0.metrics.lock().unwrap();
            for r in async_commits {
                if let Some(p) = mt.pending.iter_mut().find(|p| p.is_async && p.committed.is_none()) {
                    p.committed = Some((r, Instant::now()));
                }
            }
        }
        if changed {
            self.refresh();
        }
        self.reload_changed_links();
        // Results of tool commands go back to the tool that issued them; errors become the model's message.
        // The tools hear about a selection change only once its marching ants can be drawn, so a rubber band can stay
        // on screen until then and the hand-over has no gap and no flash of the previous selection's outline.
        if self.0.selection_unannounced.load(std::sync::atomic::Ordering::SeqCst) {
            let sel = self.model().selection_bounds.is_some();
            if sel {
                let _ = self.selection_outline_ready(); // starts the computation if it is not running yet
            }
            if !sel {
                // Nothing selected: drop the old outline now, so the next selection never shows it while its own is
                // being computed.
                let gen_now = self.model().selection_gen;
                let empty = gimp_engine::SelectionOutline { revision: gimp_engine::Revision(0), loops: Vec::new() };
                *self.0.outline.lock().unwrap() = Some((gen_now, Arc::new(empty)));
            }
            if !sel || self.outline_is_current() {
                self.0.selection_unannounced.store(false, std::sync::atomic::Ordering::SeqCst);
                self.0.host.lock().unwrap().document_changed(tool::DirtyKind::Selection);
            }
        }
        let (routed, messages) = {
            let mut h = self.0.host.lock().unwrap();
            let routed = h.pump();
            h.refresh_tool();
            (routed, h.take_messages())
        };
        // Every frame: the executor's running label appears and disappears without any pointer event.
        let _ = routed;
        self.load_text_options();
        self.sync_tool_state();
        if let Some(m) = messages.last() {
            self.fail(m);
        }
    }

    // ───────────── tool framework ─────────────

    /// The tool host. Lock order: take it before touching the model (`edit_model` is fine while holding it).
    pub fn host(&self) -> std::sync::MutexGuard<'_, tool::ToolHost> {
        self.0.host.lock().unwrap()
    }

    /// Pattern Stroke 的 `pattern`:對話框裡是圖樣清單的序號,濾鏡參數存名稱。
    fn pattern_value(index: f64) -> Option<Value> {
        (index >= 0.0).then(|| resources::patterns().get(index as usize).map(|p| Value::String(p.name.clone()))).flatten()
    }

    /// 對作用中圖層套用程序的命令。
    fn procedure_command(&self, proc: &'static str, args: Vec<(&'static str, f64)>) -> Option<Command> {
        let layer = self.model().layers.iter().find(|l| l.active)?.id;
        let mut filter = ProcedureCall::new(proc);
        // Split view(只用於預覽):`split-side` 是濾鏡結果所在的一側(1 左、2 右、3 上、4 下),`split-at` 是分界(0..1)。
        let number = |key: &str| args.iter().find(|(k, _)| *k == key).map(|&(_, v)| v);
        let (side, at) = (number("split-side").unwrap_or(0.0) as u32, number("split-at").unwrap_or(0.5));
        let region = if side == 0 { None } else { self.split_region(layer, side, at) };
        let mut args: Vec<(&'static str, f64)> = args.into_iter().filter(|(k, _)| !matches!(*k, "split-side" | "split-at")).collect();
        // 範圍限定走混合路徑(效果遮罩),逐像素濾鏡才會遵守它。
        if region.is_some() && !args.iter().any(|(k, _)| *k == "filter-opacity") {
            args.push(("filter-opacity", 100.0));
        }
        // 宣告成圖層 / 顏色型態的參數(`source-1`、`t1-color1` 等)要送圖層編號 / 選單顏色。
        let typed: Vec<(String, gimp_engine::extension::ParamType)> = self.0.engine.procedures().into_iter().find(|p| p.name == proc).map(|p| p.params.into_iter().map(|p| (p.name, p.ty)).collect()).unwrap_or_default();
        let is = |k: &str, ty| typed.iter().any(|(n, t)| n == k && *t == ty);
        filter.args = args.into_iter().map(|(k, v)| (k.into(), if k == "pattern" { Self::pattern_value(v).unwrap_or_else(|| Value::String(String::new())) } else if matches!(k, "color" | "color1" | "color2" | "fg-color" | "bg-color" | "joints-color" | "light-color" | "line-color") || is(k, gimp_engine::extension::ParamType::Color) { Value::Color(self.menu_color(v)) } else if matches!(k, "aux" | "aux2") || is(k, gimp_engine::extension::ParamType::Layer) { Value::Layer(LayerId(v as u64)) } else { Value::Float(v) })).collect();
        // Gradient Map / Palette Map take the colours of the active gradient / palette.
        if matches!(proc, "gimp:gradient-map" | "gimp:palette-map" | "gimp:fractal-explorer" | "gimp:flame") {
            filter.args.push(("colors".into(), Value::List(self.map_colors(proc != "gimp:palette-map").into_iter().map(Value::Color).collect())));
        }
        Some(Command::ApplyFilter { doc: self.0.doc, layer, filter, region })
    }

    /// Split view 的濾鏡側(文件座標)。
    fn split_region(&self, layer: LayerId, side: u32, at: f64) -> Option<Rect> {
        let info = self.0.engine.document(self.0.doc).ok()?;
        let l = find_layer(&info.layers, layer)?;
        let (x, y, w, h) = (l.offset.x, l.offset.y, l.size.w, l.size.h);
        let at = at.clamp(0.0, 1.0);
        let (cw, ch) = ((w as f64 * at).round() as u32, (h as f64 * at).round() as u32);
        Some(match side {
            1 => Rect::new(x, y, cw, h),
            2 => Rect::new(x + cw as i32, y, w - cw, h),
            3 => Rect::new(x, y, w, ch),
            _ => Rect::new(x, y + ch as i32, w, h - ch),
        })
    }

    fn palette_from_image(&self, colors: usize, interval: u8, selection_only: bool) -> Result<resources::Palette, String> {
        let info = self.0.engine.document(self.0.doc).map_err(|e| e.to_string())?;
        // 索引色影像直接複製色表(`gimp_palette_import_from_indexed_image`)。
        if let Some(map) = &info.colormap {
            let colors = map.iter().map(|&rgb| resources::PaletteColor { rgb, name: "Untitled".into() }).collect();
            return Ok(resources::Palette { name: info.name.clone(), columns: 0, colors });
        }
        let rgba = self.0.engine.flatten_srgb8(self.0.doc).map_err(|e| e.to_string())?;
        // 沒有選取時「只取選取的像素」等於全部。
        let mask = if selection_only && info.selection_bounds.is_some() {
            let gray = self.0.engine.selection_preview(self.0.doc, info.size.w, info.size.h).map_err(|e| e.to_string())?;
            Some(gray.iter().step_by(4).copied().collect::<Vec<u8>>())
        } else {
            None
        };
        Ok(palette_formats::from_pixels(&info.name, &rgba, mask.as_deref(), colors.clamp(2, 10000), interval))
    }

    fn finish_palette_import(&self, made: Result<resources::Palette, String>) {
        match made.and_then(resources::add_new_palette) {
            Ok(name) => self.dispatch(Intent::SelectPalette(name)),
            Err(e) => self.edit_model(|m| m.message = Some(e)),
        }
    }

    fn map_colors(&self, gradient: bool) -> Vec<Rgba> {
        if gradient {
            let Some(g) = resources::gradient(&self.model().gradient) else { return Vec::new() };
            // One lock at a time: two `host()` guards in one statement deadlock.
            let fg = self.host().foreground();
            let bg = self.host().background();
            // `gimp_gradient_get_uniform_samples` with `NSAMPLES` (2048).
            (0..2048).map(|i| g.color_at(i as f64 / 2047.0, false, fg, bg)).collect()
        } else {
            let Some(p) = resources::palette(&self.model().palette) else { return Vec::new() };
            p.colors.iter().map(|c| Rgba { r: c.rgb[0] as f32 / 255.0, g: c.rgb[1] as f32 / 255.0, b: c.rgb[2] as f32 / 255.0, a: 1.0 }).collect()
        }
    }

    /// `border-average.c`: the most frequent colour (in buckets) of the border of the active layer becomes the
    /// foreground colour. `thickness` in pixels, `exponent` = bits of the bucket size (0–8, GIMP's default is 4).
    fn border_average(&self, thickness: u32, exponent: u32) -> Option<()> {
        let info = self.0.engine.document(self.0.doc).ok()?;
        let layer = self.model().layers.iter().find(|l| l.active)?.id;
        let layer = find_layer(&info.layers, layer)?;
        let bounds = Rect::new(layer.offset.x, layer.offset.y, layer.size.w, layer.size.h);
        let region = info.selection_bounds.map_or(bounds, |s| {
            let (x0, y0) = (s.x.max(bounds.x), s.y.max(bounds.y));
            let (x1, y1) = ((s.x + s.w as i32).min(bounds.x + bounds.w as i32), (s.y + s.h as i32).min(bounds.y + bounds.h as i32));
            Rect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
        });
        let pixels = self.0.engine.read_layer(self.0.doc, layer.id, region).ok()?.0;
        let (w, h, t) = (region.w as usize, region.h as usize, thickness as usize);
        let exponent = exponent.min(8);
        let mut buckets = std::collections::BTreeMap::<[u8; 3], u32>::new();
        for y in 0..h {
            for x in 0..w {
                if y >= t && y + t < h && x >= t && x + t < w {
                    continue;
                }
                let p = &pixels.data[(y * w + x) * 4..][..3];
                let key = std::array::from_fn(|c| (p[c] as u32 >> exponent) as u8);
                *buckets.entry(key).or_default() += 1;
            }
        }
        // The first bucket with the highest count, in R, G, B order.
        let best = buckets.iter().fold(None, |best: Option<(&[u8; 3], u32)>, (k, &n)| if best.is_none_or(|(_, m)| n > m) { Some((k, n)) } else { best })?.0;
        let half = if exponent == 0 { 0 } else { 1u32 << (exponent - 1) };
        let [r, g, b] = best.map(|v| (((v as u32) << exponent) + half).min(255) as f32 / 255.0);
        self.set_color(false, Rgba { r, g, b, a: 1.0 });
        Some(())
    }

    /// `difference-clouds.scm`: solid noise on a new layer in Difference mode, merged down.
    fn difference_clouds(&self, seed: f64, detail: f64, tileable: bool, turbulent: bool, x_size: f64, y_size: f64) -> Option<()> {
        let info = self.0.engine.document(self.0.doc).ok()?;
        let layer = self.model().layers.iter().find(|l| l.active)?.id;
        let layer = find_layer(&info.layers, layer)?;
        let (offset, size) = (layer.offset, layer.size);
        let filter = [("seed", seed), ("detail", detail), ("tileable", tileable as i64 as f64), ("turbulent", turbulent as i64 as f64), ("x-size", x_size), ("y-size", y_size)]
            .into_iter()
            .fold(ProcedureCall::new("gimp:noise-solid"), |f, (k, v)| f.arg(k, Value::Float(v)));
        let doc = self.0.doc;
        let mut tx = self.0.engine.transaction(doc, "Difference Clouds").map_err(|e| self.fail(e)).ok()?;
        let run = (|| -> Result<(), gimp_engine::EngineError> {
            let clouds = tx
                .execute(Command::NewLayer { doc, name: "Clouds".into(), at: LayerPosition::Above(layer.id), size, offset, opacity: 1.0, blend: gimp_engine::BlendMode::Difference, fill: None })?
                .created_layers[0];
            tx.execute(Command::ApplyFilter { doc, layer: clouds, filter, region: None })?;
            tx.execute(Command::MergeDown { doc, layer: clouds })?;
            Ok(())
        })();
        match run.and_then(|()| tx.commit().map(|_| ())) {
            Ok(()) => self.sync_done("difference-clouds", Instant::now()),
            Err(e) => self.fail(e),
        }
        Some(())
    }

    /// Colors > Hot with "New layer": a copy of the layer that keeps only the pixels that were out of range, corrected.
    fn hot_on_new_layer(&self, mode: f64, action: f64) -> Option<()> {
        let layer = self.model().layers.iter().find(|l| l.active)?.id;
        let doc = self.0.doc;
        let filter = ProcedureCall::new("gimp:hot").arg("mode", Value::Float(mode)).arg("action", Value::Float(action)).arg("mask-only", Value::Float(1.0));
        let name = format!("hot mask ({}, {})", if mode == 0.0 { "ntsc" } else { "pal" }, ["lum redux", "sat redux", "flag"][(action as usize).min(2)]);
        let mut tx = self.0.engine.transaction(doc, "Hot").map_err(|e| self.fail(e)).ok()?;
        let run = (|| -> Result<(), gimp_engine::EngineError> {
            let copy = tx.execute(Command::DuplicateLayer { doc, layer })?.created_layers[0];
            tx.execute(Command::AddAlphaChannel { doc, layer: copy })?;
            tx.execute(Command::ApplyFilter { doc, layer: copy, filter, region: None })?;
            tx.execute(Command::SetLayer { doc, layer: copy, patch: LayerPatch { name: Some(name), opacity: Some(1.0), blend: Some(gimp_engine::BlendMode::Normal), ..Default::default() } })?;
            tx.execute(Command::SetActiveLayer { doc, layer: copy })?;
            Ok(())
        })();
        match run.and_then(|()| tx.commit().map(|_| ())) {
            Ok(()) => self.sync_done("hot", Instant::now()),
            Err(e) => self.fail(e),
        }
        Some(())
    }

    /// 參數 `color` 是選單的四選一:0 黑、1 白、2 前景色、3 背景色。
    fn menu_color(&self, v: f64) -> Rgba {
        match v as i64 {
            1 => Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            2 => self.host().foreground(),
            3 => self.host().background(),
            4 => Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 },
            // 從影像點選的顏色:`PICKED_COLOR` + 0xRRGGBB。
            v if v >= PICKED_COLOR as i64 => {
                let c = |shift: u32| ((v >> shift) & 0xff) as f32 / 255.0;
                Rgba { r: c(16), g: c(8), b: c(0), a: 1.0 }
            }
            _ => Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
        }
    }

    /// The arguments of one filter in a layer's stack as the dialogs hold them: numbers, a colour as its menu choice
    /// (-1 when it is none of the four, so that editing keeps it).
    pub fn effect_args(&self, layer: LayerId, effect: gimp_engine::EffectId) -> Vec<(String, f64)> {
        let model = self.model();
        let Some(e) = model.layers.iter().find(|l| l.id == layer).and_then(|l| l.effects.iter().find(|e| e.id == effect)) else { return vec![] };
        e.args
            .iter()
            .filter_map(|(k, v)| {
                let v = match v {
                    Value::Float(v) => *v,
                    Value::Int(v) => *v as f64,
                    Value::Bool(v) => *v as i64 as f64,
                    Value::Color(c) => (0..5).find(|&i| self.menu_color(i as f64) == *c).map_or_else(|| picked_color(*c), |i| i as f64),
                    Value::String(name) if k == "pattern" => resources::patterns().iter().position(|p| p.name == *name).map_or(-1.0, |i| i as f64),
                    _ => return None,
                };
                Some((k.clone(), v))
            })
            .chain([("filter-clip".to_owned(), e.clip as i64 as f64)])
            .collect()
    }

    /// Live preview of new arguments for a filter already in the stack (`None` = back to how it was).
    pub fn preview_effect_edit(&self, label: &str, layer: LayerId, effect: gimp_engine::EffectId, args: Option<Vec<(&'static str, f64)>>) {
        let command = args.map(|args| {
            let old = self.model().layers.iter().find(|l| l.id == layer).and_then(|l| l.effects.iter().find(|e| e.id == effect).map(|e| e.args.clone())).unwrap_or_default();
            let args = args
                .into_iter()
                .filter_map(|(k, v)| {
                    let kept = old.iter().find(|(n, _)| n == k).map(|(_, v)| v);
                    let color = k == "color" || matches!(kept, Some(Value::Color(_)));
                    let value = match k {
                        "pattern" => Self::pattern_value(v).or_else(|| kept.cloned())?,
                        _ if color && v < 0.0 => kept?.clone(),
                        _ if color => Value::Color(self.menu_color(v)),
                        _ => Value::Float(v),
                    };
                    Some((k.to_owned(), value))
                })
                .collect();
            Command::SetEffect { doc: self.0.doc, layer, effect, args: Some(args), enabled: None }
        });
        self.host().preview_filter(label, command);
    }

    /// 對話框的即時預覽:把程序套用在作用中圖層的一份交易裡給畫面看(`None` = 取消預覽,文件回到原樣)。
    pub fn preview_procedure(&self, label: &str, proc: &'static str, args: Option<Vec<(&'static str, f64)>>) {
        let command = args.and_then(|a| self.procedure_command(proc, a));
        self.host().preview_filter(label, command);
    }

    /// 這個濾鏡能不能留在效果堆疊裡(混合選項只有這種濾鏡有)。
    pub fn effect_capable(&self, proc: &str) -> bool {
        self.0.engine.procedures().iter().any(|p| p.name == proc && p.effect_capable)
    }

    /// Like [`Self::preview_procedure`] but as a non-destructive filter on top of the layer's stack (GIMP's dialogs
    /// without "Merge filter"). For a filter that cannot stay editable, it is the merged one; a selection becomes the
    /// filter's mask.
    pub fn preview_effect(&self, label: &str, proc: &'static str, args: Vec<(&'static str, f64)>) {
        let capable = self.0.engine.procedures().iter().any(|p| p.name == proc && p.effect_capable);
        let merged = !capable;
        let command = self.procedure_command(proc, args).map(|c| match c {
            // 分割預覽要限定範圍,只能走 `ApplyFilter`;提交前前端會不帶分割再送一次。
            Command::ApplyFilter { doc, layer, filter, region: None } if !merged => Command::AddEffect { doc, layer, filter, at: None },
            c => c,
        });
        self.host().preview_filter(label, command);
    }

    /// 把目前的預覽提交成一個 Undo 步驟。
    pub fn commit_procedure_preview(&self) {
        self.host().commit_filter_preview();
    }

    /// Sets the foreground (`background = false`) or background colour, as the colour chooser does.
    pub fn set_color(&self, background: bool, color: Rgba) {
        {
            let mut h = self.host();
            if background { h.set_background(color) } else { h.set_foreground(color) }
        }
        self.sync_tool_state();
        if !background {
            self.restyle_text_with(true);
        }
    }

    /// GIMP's "swap colors" (X).
    pub fn swap_colors(&self) {
        self.host().swap_colors();
        self.sync_tool_state();
        self.restyle_text_with(true);
    }

    /// GIMP's "default colors" (D).
    pub fn reset_colors(&self) {
        self.host().reset_colors();
        self.sync_tool_state();
        self.restyle_text_with(true);
    }

    fn edit_palette_target(&self) -> (String, Option<usize>) {
        let m = self.0.model.lock().unwrap();
        (m.palette.clone(), m.palette_color)
    }

    /// `layer` 上第一個不透明且 RGB 等於 `color` 的像素,影像座標。
    fn find_pixel(&self, doc: DocId, layer: LayerId, color: [u8; 3]) -> Option<gimp_engine::Point> {
        let (offset, size) = {
            let m = self.model();
            let row = m.layers.iter().find(|l| l.id == layer)?;
            (row.offset, row.size)
        };
        let buffer = self.0.engine.read_layer(doc, layer, gimp_engine::Rect::new(0, 0, size.w, size.h)).ok()?.0;
        let bpp = buffer.data.len() / (size.w as usize * size.h as usize).max(1);
        let i = buffer.data.chunks_exact(bpp.max(4)).position(|p| p[..3] == color && p[3] != 0)?;
        Some(gimp_engine::Point { x: offset.x + (i as u32 % size.w) as i32, y: offset.y + (i as u32 / size.w) as i32 })
    }

    fn add_to_palette(&self, c: gimp_engine::Rgba) {
        let name = self.0.model.lock().unwrap().palette.clone();
        let result = resources::add_palette_color(&name, [byte(c.r), byte(c.g), byte(c.b)]);
        self.edit_model(|m| match result {
            Ok(()) => m.palette_serial += 1,
            Err(e) => m.message = Some(e),
        });
    }

    /// Mirrors the host's state into the model (a stroke is open, the active tool's size and stabilizer).
    fn sync_tool_state(&self) {
        // A tool that picked layers on the canvas.
        let picked = self.0.host.lock().unwrap().take_layer_selection();
        if let Some((primary, layers)) = picked {
            self.select_layers(primary, layers);
        }
        // A colour picked into the palette.
        let color = self.0.host.lock().unwrap().take_palette_color();
        if let Some(c) = color {
            self.add_to_palette(c);
        }
        let saved = self.0.host.lock().unwrap().take_saved_gradient();
        if let Some(g) = saved {
            match resources::save_gradient(&g) {
                Ok(g) => self.dispatch(Intent::SelectGradient(g.name.clone())),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            }
        }
        let status = self.host().status();
        let (busy, size, opacity, tip, shape, stab, rows, running, colors, alphas, info) = {
            let h = self.0.host.lock().unwrap();
            let opts = h.option_values().map(|(_, o)| o);
            let rows: Vec<OptionRow> = h
                .option_values()
                .map(|(specs, vals)| {
                    specs
                        .iter()
                        .filter(|sp| sp.group != "Brush" && sp.group != "Stroke" && sp.visible(&vals))
                        .filter_map(|sp| {
                            let p = &sp.param;
                            let value = match p.ty {
                                gimp_engine::extension::ParamType::Bool => {
                                    OptionValue::Bool(vals.bool(&p.name).or(match &p.default { Some(Value::Bool(b)) => Some(*b), _ => None })?)
                                }
                                gimp_engine::extension::ParamType::Float => {
                                    let (min, max) = p.range?;
                                    let d = match &p.default { Some(Value::Float(f)) => Some(*f), _ => None };
                                    OptionValue::Float { value: vals.float(&p.name).or(d)?, min, max, slider: matches!(sp.widget, tool::OptionWidget::Slider) }
                                }
                                // 整數型和小數型用同一種控制項;寫回時 `ToolOptionSpec::coerce` 會取整。
                                gimp_engine::extension::ParamType::Int => {
                                    let (min, max) = p.range?;
                                    let d = match &p.default { Some(Value::Int(i)) => Some(*i), _ => None };
                                    OptionValue::Float { value: vals.int(&p.name).or(d)? as f64, min, max, slider: matches!(sp.widget, tool::OptionWidget::Slider) }
                                }
                                gimp_engine::extension::ParamType::Color => match vals.get(&p.name).or(p.default.as_ref())? {
                                    Value::Color(c) => OptionValue::Color(*c),
                                    _ => return None,
                                },
                                gimp_engine::extension::ParamType::String => {
                                    let text = |v: &Value| match v {
                                        Value::String(s) => Some(s.clone()),
                                        _ => None,
                                    };
                                    if matches!(sp.widget, tool::OptionWidget::Text) {
                                        return Some(OptionRow { name: p.name.clone(), label: p.label.clone(), value: OptionValue::Text(vals.get(&p.name).and_then(text)?) });
                                    }
                                    let tool::OptionWidget::Choice(choices) = &sp.widget else { return None };
                                    let current = vals.get(&p.name).and_then(text)?;
                                    let choices = choices.iter().filter_map(|c| Some((text(&c.value)?, c.label.clone()))).collect();
                                    OptionValue::Choice { current, choices }
                                }
                                _ => return None,
                            };
                            Some(OptionRow { name: p.name.clone(), label: p.label.clone(), value })
                        })
                        .collect()
                })
                .unwrap_or_default();
            // 只在指標按著(筆劃、拖曳)時隱藏;前景選取顯示遮罩期間一直是 busy,計算進度要看得到。
            let running = if h.is_pressed() { None } else { h.executor().running().map(|r| r.label) };
            let size = opts.as_ref().and_then(|o| o.float("size")).map(|f| f as f32);
            let opacity = opts.as_ref().and_then(|o| o.float("opacity")).map(|f| f as f32);
            let tip = opts.as_ref().and_then(|o| Some((o.float("hardness")? as f32, o.float("spacing")? as f32, matches!(o.get("incremental"), Some(Value::Bool(true))), matches!(o.get("lock-to-view"), Some(Value::Bool(true))))));
            let shape = opts.as_ref().map(|o| {
                let name = match o.get("brush") {
                    Some(Value::String(n)) => n.clone(),
                    _ => "round".to_string(),
                };
                (name, o.float("aspect-ratio").unwrap_or(0.0) as f32, o.float("angle").unwrap_or(0.0) as f32)
            });
            let stab = opts
                .as_ref()
                .and_then(|o| match o.get("stabilizer") {
                    Some(Value::String(n)) => tool::builtin::options::stabilizer_kind(n),
                    _ => None,
                });
            let rgb = |c: Rgba| [c.r, c.g, c.b].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
            (h.busy(), size, opacity, tip, shape, stab, rows, running, (rgb(h.foreground()), rgb(h.background())), (h.foreground().a, h.background().a), h.info().to_vec())
        };
        // The engine paints the background colour where a layer without alpha is cleared, erased or grown.
        let background = self.host().background();
        self.0.engine.set_background(background);
        // A running executor command shows its label like the engine tasks do (no progress is reported).
        let engine_task = self.0.task.lock().unwrap().is_some();
        self.edit_model(|m| {
            m.stroking = busy;
            m.tool_status = status;
            m.tool_options = rows;
            m.tool_info = info;
            (m.foreground, m.background) = colors;
            (m.foreground_alpha, m.background_alpha) = alphas;
            // Ink has a size of its own (listed with its options), not the brush's fields.

            m.has_brush = tip.is_some();
            if !engine_task {
                m.task = running.map(|label| TaskView { fraction: -1.0, label });
            }
            if let Some(v) = size {
                m.brush_size = v;
            }
            if let Some(v) = opacity {
                m.brush_opacity = v;
            }
            if let Some(v) = tip {
                (m.brush_hardness, m.brush_spacing, m.brush_incremental, m.brush_lock_to_view) = v;
            }
            if let Some(k) = stab {
                m.stabilizer = k;
            }
            if let Some((name, aspect, angle)) = shape {
                (m.brush_name, m.brush_aspect, m.brush_angle) = (name, aspect, angle);
            }
        });
    }

    /// Adds a brush file (`.gbr`, `.gpb`, `.gih` or `.vbr` bytes) to the library and returns its name.
    pub fn register_brush(&self, gbr: &[u8]) -> Result<String, String> {
        let info = self.0.engine.register_brush(gbr).map_err(|e| format!("{e}"))?;
        let names: Vec<String> = self.0.engine.brushes().into_iter().map(|b| b.name).collect();
        let spec = std::str::from_utf8(gbr).ok().and_then(brush_spec::BrushSpec::parse);
        self.edit_model(|m| {
            m.brush_names = names;
            if let Some(spec) = spec {
                m.brush_specs.retain(|s| s.name != spec.name);
                m.brush_specs.push(spec);
            }
        });
        Ok(info.name)
    }

    /// The mask of a brush, for its thumbnail in the Brushes panel.
    pub fn brush_mask(&self, name: &str) -> Option<(usize, usize, Vec<u8>)> {
        self.0.engine.brush_mask(name)
    }

    fn duplicate_brush(&self, name: &str) {
        let m = self.model();
        let Some(mut spec) = m.brush_specs.iter().find(|s| s.name == name).cloned() else {
            return self.fail("Only generated brushes can be duplicated".to_owned());
        };
        let base = format!("{name} copy");
        spec.name = std::iter::once(base.clone()).chain((2..).map(|i| format!("{base} {i}"))).find(|n| !m.brush_names.contains(n)).expect("endless");
        self.save_brush(spec);
    }

    fn delete_brush(&self, name: &str) {
        let file = brush_files().get(name).cloned();
        let Some(file) = file else {
            return self.fail("This brush is read-only".to_owned());
        };
        if let Err(e) = std::fs::remove_file(&file) {
            return self.fail(format!("Cannot delete the brush: {e}"));
        }
        brush_files().remove(name);
        self.0.engine.remove_brush(name);
        let names: Vec<String> = self.0.engine.brushes().into_iter().map(|b| b.name).collect();
        self.edit_model(|m| {
            m.brush_names = names;
            m.brush_specs.retain(|s| s.name != name);
        });
        self.dispatch(Intent::PickBrush("round".into()));
    }

    /// Copies a brush file into the brush folder and picks it.
    fn import_brush(&self, path: &std::path::Path) {
        let result = std::fs::read(path).map_err(|e| e.to_string()).and_then(|bytes| {
            let name = self.register_brush(&bytes)?;
            if let (Some(dir), Some(file)) = (self.model().brush_dir, path.file_name()) {
                let target = dir.join(file);
                std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&target, &bytes)).map_err(|e| format!("Cannot save the brush: {e}"))?;
                brush_files().insert(name.clone(), target);
            }
            Ok(name)
        });
        match result {
            Ok(name) => self.dispatch(Intent::PickBrush(name)),
            Err(e) => self.fail(e),
        }
    }

    /// The brush editor's "new brush": a generated brush under an unused name, saved and picked.
    pub fn new_brush(&self) {
        let taken = self.model().brush_names;
        let name = (1..).map(|i| format!("Custom brush {i}")).find(|n| !taken.contains(n)).expect("endless");
        self.save_brush(brush_spec::BrushSpec::new(&name));
    }

    /// Registers the edited brush (replacing the one of the same name), writes its `.vbr` and picks it.
    pub fn save_brush(&self, spec: brush_spec::BrushSpec) {
        let text = spec.to_vbr();
        if let Err(e) = self.register_brush(text.as_bytes()) {
            return self.fail(e);
        }
        if let Some(dir) = self.model().brush_dir {
            let file = dir.join(format!("{}.vbr", spec.name));
            match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, text)) {
                Ok(()) => brush_files().insert(spec.name.clone(), file),
                Err(e) => return self.fail(format!("Cannot save the brush: {e}")),
            };
        }
        self.dispatch(Intent::PickBrush(spec.name));
    }

    /// Registers the generated brushes that ship with the program (not files: the editor saves a copy when one is changed).
    pub fn load_builtin_brushes(&self) {
        for spec in brush_spec::builtin() {
            if let Err(e) = self.register_brush(spec.to_vbr().as_bytes()) {
                self.fail(e);
            }
        }
    }

    /// Loads every brush file (`.gbr`, `.gpb`, `.gih`, `.vbr`) of `dir` (files that fail are skipped and reported). Returns how many were added.
    pub fn load_brush_dir(&self, dir: &std::path::Path) -> usize {
        self.edit_model(|m| m.brush_dir = Some(dir.to_owned()));
        let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| ["gbr", "gpb", "gih", "vbr"].iter().any(|e| x.eq_ignore_ascii_case(e)))).collect();
        paths.sort();
        let mut added = 0;
        for path in paths {
            let result = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| self.register_brush(&b));
            match result {
                Ok(name) => {
                    brush_files().insert(name, path);
                    added += 1;
                }
                Err(e) => self.fail(format!("{}: {e}", path.display())),
            }
        }
        added
    }

    /// `gimp_data_factory_data_refresh` for the brush folder: brushes whose file is gone are dropped, the rest are read
    /// again and new files are added.
    fn refresh_brushes(&self) {
        let Some(dir) = self.model().brush_dir else { return };
        let gone: Vec<String> = brush_files().iter().filter(|(_, path)| path.parent() == Some(dir.as_path()) && !path.exists()).map(|(name, _)| name.clone()).collect();
        for name in gone {
            brush_files().remove(&name);
            self.0.engine.remove_brush(&name);
        }
        self.load_brush_dir(&dir);
        let names: Vec<String> = self.0.engine.brushes().into_iter().map(|b| b.name).collect();
        self.edit_model(|m| {
            m.brush_specs.retain(|s| names.contains(&s.name));
            if !names.contains(&m.brush_name) {
                m.brush_name = names.first().cloned().unwrap_or_default();
            }
            m.brush_names = names;
        });
    }

    /// Picks the brush of the active paint tool. GIMP links the brush's own values into the options when the brush
    /// changes (`gimp_paint_options_set_default_brush_*`, all links default on): size, spacing, hardness, aspect ratio
    /// and angle take the brush's native values (the engine reports them in `BrushInfo`).
    /// View > Snap to ...: the switches live in the model, the host snaps pointer events by them.
    fn set_snap(&self, change: impl FnOnce(&mut Model)) {
        self.edit_model(change);
        let m = self.model();
        self.host().set_snap(tool::guides::SnapTo { guides: m.snap_to_guides, grid: m.snap_to_grid, canvas: m.snap_to_canvas, path: m.snap_to_path, bbox: m.snap_to_bbox, equidistance: m.snap_to_equidistance });
    }

    /// `gimp-image-add-hguide` / `-vguide`: the position has to lie inside the image.
    fn add_guide(&self, orientation: gimp_engine::Orientation, position: i32) {
        let (w, h) = self.image_size();
        let max = if orientation == gimp_engine::Orientation::Horizontal { h } else { w } as i32;
        if !(0..=max).contains(&position) {
            return self.fail(format!("A guide has to lie inside the image (0 to {max})"));
        }
        let doc = self.0.doc;
        self.run_guides("Add Guide", vec![Command::AddGuide { doc, orientation, position }]);
    }

    /// `script-fu-guides-from-selection`: vertical x1, horizontal y1, vertical x2, horizontal y2 (the right and bottom
    /// edges are exclusive), one undo group.
    fn guides_from_selection(&self) {
        let Some(b) = self.model().selection_bounds else {
            return self.fail("No selection to base guides on. Make a selection first!");
        };
        use gimp_engine::Orientation::{Horizontal as H, Vertical as V};
        let doc = self.0.doc;
        let (x2, y2) = (b.x + b.w as i32, b.y + b.h as i32);
        let cmds = [(V, b.x), (H, b.y), (V, x2), (H, y2)].into_iter().map(|(orientation, position)| Command::AddGuide { doc, orientation, position }).collect();
        self.run_guides("Add Guides", cmds);
    }

    /// One command is a plain edit (its own label); several are one undo step.
    fn run_guides(&self, label: &str, mut cmds: Vec<Command>) {
        match cmds.len() {
            0 => {}
            1 => self.host().edit("Edit", cmds.remove(0)),
            _ => self.host().edit_many(label, cmds),
        }
    }

    // A guide dragged out of a ruler: the front end reports the pointer in image coordinates.
    pub fn guide_new_begin(&self, orientation: gimp_engine::Orientation) {
        self.host().guide_begin(orientation);
    }
    pub fn guide_drag_to(&self, pos: (f32, f32)) {
        self.host().guide_update(pos);
    }
    pub fn guide_drag_end(&self, pos: (f32, f32)) {
        self.host().guide_end(pos);
    }
    pub fn guide_drag_cancel(&self) {
        self.host().guide_cancel();
    }
    /// The guides a drag holds right now (they are drawn from the tool overlay while it lasts).
    pub fn dragged_guides(&self) -> Vec<gimp_engine::GuideId> {
        self.host().dragged_guides()
    }

    /// The canvas rotation / flip of the front end, for brushes locked to the view.
    pub fn set_view_turn(&self, view: tool::ViewTurn) {
        self.host().set_view_turn(view);
    }

    pub fn set_mirror(&self, mut m: gimp_engine::command::Mirror) {
        // `gimp_mirror_add_guide`:位置小於 1 = 還沒設過,放在畫布中央(水平軸:高的一半;垂直軸:寬的一半)。
        if let Ok(info) = self.0.engine.document(self.0.doc) {
            // 軸是整數位置的參考線(`gimp_guide_get_position` 轉成 gdouble),整數除法同 GIMP。
            if (m.horizontal || m.point || m.mandala.is_some()) && m.y < 1.0 {
                m.y = (info.size.h / 2) as f64;
            }
            // `gimp_tiling_constructed`:間距預設是影像的一半。
            if let Some(t) = &mut m.tiling
                && t.interval_x == 0.0
                && t.interval_y == 0.0
            {
                (t.interval_x, t.interval_y) = ((info.size.w / 2) as f64, (info.size.h / 2) as f64);
            }
            if (m.vertical || m.point || m.mandala.is_some()) && m.x < 1.0 {
                m.x = (info.size.w / 2) as f64;
            }
        }
        m.x = m.x.round();
        m.y = m.y.round();
        self.host().set_mirror(m);
        self.edit_model(|model| model.mirror = m);
        self.push_mirror_guides(&m);
    }

    /// 鏡射軸對應的參考線(`gimp_mirror_add_guide` / `_remove_guide`):啟用的軸有一條,停用的沒有。
    fn push_mirror_guides(&self, m: &gimp_engine::command::Mirror) {
        use gimp_engine::{GuideStyle, Orientation};
        let doc = self.0.doc;
        let Ok(info) = self.0.engine.document(doc) else { return };
        for (orientation, on, at) in [(Orientation::Horizontal, m.horizontal || m.point, m.y), (Orientation::Vertical, m.vertical || m.point, m.x)] {
            let have = info.guides.iter().find(|g| g.style == GuideStyle::Mirror && g.orientation == orientation).map(|g| g.position);
            let want = on.then_some(at as i32);
            if have != want {
                let _ = self.0.engine.execute(Command::SetMirrorGuide { doc, orientation, position: want });
            }
        }
    }

    /// 軸被拖動或因裁切被移走之後,把結果讀回(`gimp_mirror_guide_position_cb` / `_removed_cb`:位置跟著走;軸沒了就
    /// 關掉那個方向和中心對稱,位置歸零)。
    fn mirror_from_guides(&self, info: &gimp_engine::DocumentInfo) {
        use gimp_engine::{GuideStyle, Orientation};
        let mut m = self.model().mirror;
        let before = m;
        for orientation in [Orientation::Horizontal, Orientation::Vertical] {
            let horizontal = orientation == Orientation::Horizontal;
            let used = if horizontal { m.horizontal } else { m.vertical } || m.point;
            if !used {
                continue;
            }
            let found = info.guides.iter().find(|g| g.style == GuideStyle::Mirror && g.orientation == orientation);
            match (found, horizontal) {
                (Some(g), true) => m.y = g.position as f64,
                (Some(g), false) => m.x = g.position as f64,
                (None, true) => (m.horizontal, m.point, m.y) = (false, false, 0.0),
                (None, false) => (m.vertical, m.point, m.x) = (false, false, 0.0),
            }
        }
        if m != before {
            self.host().set_mirror(m);
            self.edit_model(|model| model.mirror = m);
            // 關掉的方向不再需要的另一條軸(例如中心對稱少了一條)一起移除。
            self.push_mirror_guides(&m);
        }
    }

    pub fn pick_brush(&self, name: &str) {
        let Some(info) = self.0.engine.brushes().into_iter().find(|b| b.name == name) else {
            return self.fail(format!("unknown brush '{name}'"));
        };
        self.set_tool_option("brush", Value::String(name.into()));
        // 只有連結著的值跟著筆刷走(`brush-link-*`)。
        for (option, value) in Self::native_values(&info) {
            if self.active_option(&format!("link-{option}")) != Some(Value::Bool(false)) {
                self.set_tool_option(option, value);
            }
        }
    }

    fn active_option(&self, name: &str) -> Option<Value> {
        let host = self.host();
        host.active_tool().and_then(|id| host.options(id)).and_then(|o| o.get(name)).cloned()
    }

    /// 把一個選項重設為目前筆刷的原生值(GIMP 選項旁的重設鈕)。
    pub fn reset_to_brush(&self, option: &str) {
        let Some(Value::String(name)) = self.active_option("brush") else { return };
        let Some(info) = self.0.engine.brushes().into_iter().find(|b| b.name == name) else { return };
        if let Some((option, value)) = Self::native_values(&info).into_iter().find(|(o, _)| *o == option) {
            self.set_tool_option(option, value);
        }
    }

    fn native_values(info: &gimp_engine::model::BrushInfo) -> [(&'static str, Value); 5] {
        [
            ("size", Value::Float(info.size as f64)),
            ("spacing", Value::Float(info.spacing as f64 / 100.0)),
            ("hardness", Value::Float(info.hardness as f64)),
            ("aspect-ratio", Value::Float(info.aspect_ratio as f64)),
            ("angle", Value::Float(info.angle as f64)),
        ]
    }

    /// View changes the active tool asked for; the front end applies them with [`tool::ViewAction::apply`].
    pub fn take_view_actions(&self) -> Vec<tool::ViewAction> {
        self.host().take_view_actions()
    }

    /// Every registered tool, in toolbox order.
    pub fn tools(&self) -> Vec<tool::ToolInfo> {
        self.0.host.lock().unwrap().registry().infos().cloned().collect()
    }

    /// Makes `id` the active tool (the host sends the old one Commit then Halt).
    pub fn set_tool(&self, id: &tool::ToolId) {
        // 使用者自己選了工具:筆尖下次落下不再換回去。
        *self.0.before_eraser.lock().unwrap() = None;
        self.switch_tool(id);
    }

    /// 翻筆換工具。GIMP 把筆尖與橡皮擦端當成兩個裝置,各自記住工具(`gimpdevicemanager.c`,
    /// `devices-share-tool` 預設關;橡皮擦端的預設工具見 `gimpdeviceinfo.c` 的
    /// `gimp_device_info_set_default_tool`)。這裡是簡化版:橡皮擦端固定用橡皮擦,其他指標落下時換回原工具;
    /// 切換發生在落下時,不是筆靠近時。
    fn follow_pen_end(&self, source: tool::PointerSource) {
        let eraser = tool::ToolId::new(tool::builtin::paint::ERASER);
        let (active, busy) = {
            let h = self.host();
            (h.active_tool().cloned(), h.busy())
        };
        if busy {
            return;
        }
        if source == tool::PointerSource::Eraser {
            if let Some(active) = active.filter(|a| *a != eraser) {
                *self.0.before_eraser.lock().unwrap() = Some(active);
                self.switch_tool(&eraser);
            }
        } else {
            let before = self.0.before_eraser.lock().unwrap().take();
            if let Some(before) = before {
                self.switch_tool(&before);
            }
        }
    }

    fn switch_tool(&self, id: &tool::ToolId) {
        let r = self.0.host.lock().unwrap().set_tool(id);
        if let Err(e) = r {
            self.fail(e);
            return;
        }
        self.edit_model(|m| m.tool_id = Some(id.clone()));
        self.sync_tool_state();
        self.notify();
    }

    fn queue_select(&self, label: &str, shape: SelectionShape) {
        let command = Command::Select { doc: self.0.doc, op: SelectionOp::Replace, shape };
        self.host().edit(label, command);
    }

    /// Runs `input`, which ends in one commit on the executor, and records its latency under `name`.
    fn measure_commit(&self, name: &'static str, input: impl FnOnce()) {
        let t0 = Instant::now();
        let base_rev = self.model().revision;
        self.0.metrics.lock().unwrap().pending.push(Pending { name, t0, is_async: true, base_rev, committed: None });
        input();
        record_sample(&mut self.0.metrics.lock().unwrap().ui_blocking_ms, (name, t0.elapsed().as_secs_f32() * 1000.0));
    }

    /// Tool Presets > New: the active tool with its options, brush, pattern and gradient, under the tool's id.
    pub fn save_tool_preset(&self) -> Option<String> {
        let preset = self.current_tool_preset()?;
        let name = tool_presets::add(preset);
        self.notify();
        Some(name)
    }

    /// Tool Presets > Overwrite:用目前的工具狀態蓋掉 `name`。
    pub fn overwrite_tool_preset(&self, name: &str) {
        if let Some(preset) = self.current_tool_preset() {
            tool_presets::overwrite(name, preset);
            self.notify();
        }
    }

    fn current_tool_preset(&self) -> Option<tool_presets::ToolPreset> {
        let m = self.model();
        let tool = m.tool_id.as_ref()?.0.clone();
        let mut options: Vec<(String, Value)> = Vec::new();
        if m.has_brush {
            let fields = [("size", m.brush_size), ("opacity", m.brush_opacity), ("hardness", m.brush_hardness), ("spacing", m.brush_spacing), ("aspect-ratio", m.brush_aspect), ("angle", m.brush_angle)];
            options.extend(fields.map(|(name, v)| (name.to_owned(), Value::Float(v as f64))));
            // 以下也是面板自己排版、不在 `tool_options` 裡的選項。
            options.push(("incremental".into(), Value::Bool(m.brush_incremental)));
            options.push(("lock-to-view".into(), Value::Bool(m.brush_lock_to_view)));
            options.push(("stabilizer".into(), Value::String(tool::builtin::options::stabilizer_name(m.stabilizer).into())));
        }
        options.extend(m.tool_options.iter().map(|row| {
            let value = match &row.value {
                OptionValue::Choice { current, .. } => Value::String(current.clone()),
                OptionValue::Bool(v) => Value::Bool(*v),
                OptionValue::Float { value, .. } => Value::Float(*value),
                OptionValue::Color(c) => Value::Color(*c),
                OptionValue::Text(t) => Value::String(t.clone()),
            };
            (row.name.clone(), value)
        }));
        let label = self.tools().into_iter().find(|t| t.id.0 == tool).map_or_else(|| tool.clone(), |t| t.label);
        let preset = tool_presets::ToolPreset { name: label, tool, brush: m.brush_name.clone(), pattern: m.pattern.clone(), gradient: m.gradient.clone(), options };
        Some(preset)
    }

    /// MyPaint Brushes > Refresh and Delete (`delete` names the brush to remove first).
    pub fn refresh_mypaint_brushes(&self, delete: Option<&str>) {
        match delete {
            Some(name) => {
                if let Err(e) = mypaint_brushes::delete(name) {
                    self.fail(e);
                }
            }
            None => mypaint_brushes::refresh(),
        }
        {
            let mut host = self.host();
            host.update_tool_info(tool::builtin::mypaint_tool::info());
            // The chosen brush may be gone.
            let id = tool::ToolId::new(tool::builtin::mypaint_tool::MYPAINT);
            let gone = host.options(&id).and_then(|o| match o.get("brush") {
                Some(Value::String(n)) => mypaint_brushes::get(n).is_none().then_some(()),
                _ => None,
            });
            if gone.is_some() && host.active_tool() == Some(&id) {
                let _ = host.set_option("brush", Value::String(mypaint_brushes::all()[0].name.clone()));
            }
        }
        self.sync_tool_state();
        self.notify();
    }

    /// Dynamics > New: the active painting tool's "Custom" settings as a new set.
    pub fn save_dynamics(&self) {
        let tool = self.host().active_tool().cloned();
        let options = tool.and_then(|t| {
            let host = self.host();
            let o = host.options(&t)?;
            Some(dynamics_files::Dynamics::option_names().filter_map(|n| o.get(&n).cloned().map(|v| (n, v))).collect::<Vec<_>>())
        });
        match options {
            Some(options) if !options.is_empty() => {
                if let Err(e) = dynamics_files::add(dynamics_files::Dynamics { name: "Untitled".into(), options }) {
                    self.fail(e);
                }
                self.notify();
            }
            _ => self.fail("Choose a painting tool first"),
        }
    }

    /// Sets the active painting tool to a saved set of dynamics.
    pub fn apply_dynamics(&self, name: &str) {
        let Some(saved) = dynamics_files::list().into_iter().find(|d| d.name == name) else { return };
        let result = {
            let mut host = self.host();
            host.set_option("dynamics", Value::String("custom".into())).map(|_| {
                for (name, value) in saved.options {
                    let _ = host.set_option(&name, value);
                }
            })
        };
        if let Err(e) = result {
            self.fail(e);
        }
        self.sync_tool_state();
        self.notify();
    }

    pub fn apply_tool_preset(&self, name: &str) {
        let Some(preset) = tool_presets::list().into_iter().find(|p| p.name == name) else { return };
        self.set_tool(&tool::ToolId::new(&preset.tool));
        // 筆刷先選:選筆刷會把大小等換成筆刷的原值,之後再套記下的值。
        // 內建預設只帶用得到的資源;沒有的筆刷保留目前的。
        if self.model().brush_names.contains(&preset.brush) {
            self.dispatch(Intent::PickBrush(preset.brush));
        }
        if !preset.pattern.is_empty() {
            self.dispatch(Intent::SelectPattern(preset.pattern));
        }
        if !preset.gradient.is_empty() {
            self.dispatch(Intent::SelectGradient(preset.gradient));
        }
        let mut dynamics = None;
        {
            let mut host = self.host();
            for (name, value) in preset.options {
                if let ("dynamics-file", Value::String(file)) = (name.as_str(), &value) {
                    dynamics = Some(file.clone());
                    continue;
                }
                // 目前工具沒有的選項(例如筆刷欄位)略過。
                let _ = host.set_option(&name, value);
            }
        }
        if let Some(name) = dynamics {
            self.apply_dynamics(&name);
        }
        self.sync_tool_state();
        self.notify();
    }

    /// Sets an option of the active tool (checkbox / number in the option bar).
    /// A button of the active tool's option bar (Measure's "Straighten").
    /// 目前工具建議的游標形狀。
    pub fn tool_cursor(&self) -> tool::CursorHint {
        self.host().cursor()
    }

    pub fn tool_command(&self, name: &str) {
        self.0.host.lock().unwrap().command(name);
        self.sync_tool_state();
    }

    /// Warp > Create Animation, once the tool asked for it: the new session to open (an error reads as a message).
    pub fn take_animation(&self) -> Option<gimp_engine::Result<Session>> {
        let (layer, map, interpolation, frames) = self.0.host.lock().unwrap().take_animation()?;
        Some(self.warp_animation(layer, &map, interpolation, frames))
    }

    /// Resets the current tool's options, or every tool's with `all`, to their defaults.
    pub fn reset_tool_options(&self, all: bool) {
        self.0.host.lock().unwrap().reset_options(all);
        self.sync_tool_state();
        self.restyle_text();
    }

    pub fn set_tool_option(&self, name: &str, value: Value) {
        let r = self.0.host.lock().unwrap().set_option(name, value);
        if let Err(e) = r {
            self.fail(e);
        }
        self.sync_tool_state();
        self.restyle_text();
    }

    /// Picking another text layer with the Text tool makes its font, size and so on the tool options
    /// (`gimp_text_tool_connect`: the options follow the layer being edited).
    fn load_text_options(&self) {
        let m = self.model();
        let on_text_tool = m.tool_id.as_ref().is_some_and(|t| t.0 == tool::builtin::text_tool::TEXT);
        let layer = m.layers.iter().find(|l| l.active && l.text.is_some());
        let mut loaded = self.0.text_loaded.lock().unwrap();
        let Some(l) = layer.filter(|_| on_text_tool) else {
            if !on_text_tool {
                *loaded = None;
            }
            return;
        };
        if *loaded == Some(l.id) {
            return;
        }
        *loaded = Some(l.id);
        let t = l.text.clone().unwrap();
        drop(m);
        {
            let mut h = self.host();
            h.set_font(&t.font);
            let justify = match t.justify {
                gimp_engine::TextJustify::Right => "right",
                gimp_engine::TextJustify::Center => "center",
                _ => "left",
            };
            for (name, v) in [
                ("font-size", Value::Float(t.size as f64)),
                ("antialias", Value::Bool(t.antialias)),
                ("justify", Value::String(justify.into())),
                ("line-spacing", Value::Float(t.line_spacing as f64)),
                ("letter-spacing", Value::Float(t.letter_spacing as f64)),
                ("padding", Value::Float(t.padding as f64)),
                ("indent", Value::Float(t.indent as f64)),
                ("hinting", Value::String(gimp_engine::TextHinting::ALL.iter().find(|h| h.0 == t.hinting).map_or("medium", |h| h.1).into())),
                ("language", Value::String(t.language.clone())),
                ("box-mode", Value::String(if t.box_size.is_some() { "fixed" } else { "dynamic" }.into())),
            ] {
                let _ = h.set_option(name, v);
            }
        }
        self.sync_tool_state();
    }

    /// Where the insertion point before character `index` of the active text layer is, in image coordinates:
    /// `(x, y, height)`.
    /// The Text tool holds an empty frame that waits for the first typed character (its overlay; see `text_tool`).
    pub fn text_pending(&self) -> bool {
        let h = self.host();
        h.active_tool().map(|t| t.0.as_str()) == Some(tool::builtin::text_tool::TEXT) && !h.overlay().is_empty()
    }

    /// All the text of the active text layer was deleted. The engine does not keep blank text, so the layer is removed, as GIMP
    /// does when the Text tool lets go of an empty layer (`gimp_text_tool_remove_empty_text_layer`); the frame it had (its
    /// corner, or a fixed box's rectangle) waits for the next typed character again.
    pub fn text_emptied(&self) {
        let Some((id, at, size, fixed)) = self.model().layers.iter().find(|l| l.active && l.text.is_some()).map(|l| (l.id, l.offset, l.size, l.text.as_ref().is_some_and(|t| t.box_size.is_some()))) else { return };
        self.dispatch(Intent::RemoveLayer(id));
        // The layer is gone before the next typed character makes a new one.
        self.host().executor().flush();
        self.pump();
        let (w, h) = if fixed { (size.w, size.h) } else { (0, 0) };
        self.host().command(&format!("frame {} {} {} {}", at.x, at.y, w, h));
    }

    pub fn text_caret_rect(&self, index: usize) -> Option<(f32, f32, f32)> {
        let m = self.model();
        let l = m.layers.iter().find(|l| l.active && l.text.is_some())?;
        let (x, y, h) = gimp_engine_mem::text_caret_position(l.text.as_ref()?, index)?;
        Some((l.offset.x as f32 + x, l.offset.y as f32 + y, h))
    }

    /// The insertion point nearest to the image point `(x, y)` when the point lies inside the active text layer
    /// (a click or drag on the text puts the caret there); `None` outside it.
    pub fn text_index_at(&self, x: f32, y: f32) -> Option<usize> {
        let m = self.model();
        let l = m.layers.iter().find(|l| l.active && l.text.is_some())?;
        let (lx, ly) = (x - l.offset.x as f32, y - l.offset.y as f32);
        if lx < 0.0 || ly < 0.0 || lx >= l.size.w as f32 || ly >= l.size.h as f32 {
            return None;
        }
        gimp_engine_mem::text_caret_index_at(l.text.as_ref()?, lx, ly)
    }

    /// The insertion point one line above (`down == false`) or below `index`, at the same horizontal position; on the
    /// first line Up goes to the start and on the last line Down to the end of the text.
    pub fn text_index_vertical(&self, index: usize, down: bool) -> Option<usize> {
        let m = self.model();
        let l = m.layers.iter().find(|l| l.active && l.text.is_some())?;
        gimp_engine_mem::text_caret_vertical(l.text.as_ref()?, index, down)
    }

    /// Whether the style button for `change` shows as on: the characters `[from, to)` all have it, or without a selection the
    /// next typed characters will.
    pub fn text_style_active(&self, from: usize, to: usize, change: text_markup::StyleChange) -> bool {
        if from == to {
            return self.0.pending_text_style.lock().unwrap().contains(&change);
        }
        let m = self.model();
        let Some(t) = m.layers.iter().find(|l| l.active).and_then(|l| l.text.as_ref()) else { return false };
        text_markup::has_style(&t.text, t.markup.as_deref(), from, to, change)
    }

    /// The Text tool's options and the active font style the active text layer (GIMP: the options are the layer's
    /// properties while a text layer is being edited).
    fn restyle_text(&self) {
        self.restyle_text_with(false);
    }

    /// `follow_foreground`: the foreground colour just changed, so the text takes it (GIMP's text colour option is the
    /// foreground colour while a text layer is being edited).
    fn restyle_text_with(&self, follow_foreground: bool) {
        let Some(base) = self.model().layers.iter().find(|l| l.active).and_then(|l| l.text.clone()) else { return };
        let params = {
            let h = self.host();
            if h.active_tool().map(|t| t.0.as_str()) != Some(tool::builtin::text_tool::TEXT) {
                return;
            }
            let Some((_, options)) = h.option_values() else { return };
            // The colour stays the layer's own unless the foreground colour just changed.
            let color = if follow_foreground { h.foreground() } else { base.color };
            // The options do not cover markup or the GIMP properties the engine only carries. The box keeps its size;
            // switching to Fixed takes the layer's current one (`gimp_text_tool_apply`: `box-mode`).
            let fixed = options.get("box-mode") == Some(&Value::String("fixed".into()));
            let size = self.model().layers.iter().find(|l| l.active).map(|l| (l.size.w as f32, l.size.h as f32));
            let params = TextParams {
                box_size: if fixed { base.box_size.or(size) } else { None },
                dpi: base.dpi,
                markup: base.markup.clone(),
                extra: base.extra.clone(),
                ..tool::builtin::text_tool::params_from(&options, base.text.clone(), &h.font_name(), color)
            };
            params
        };
        if params != *base {
            self.set_text(params);
        }
    }

    /// 輸入法組字中的文字:插在作用中文字圖層的 `[lo, hi)`(字元)並加底線,只出現在畫面上
    /// (`gimptexttool-editor.c` 的 `gimp_text_tool_editor_update_preedit`)。空字串收掉預覽;提交組好的字之前要先收掉。
    pub fn preview_preedit(&self, lo: usize, hi: usize, preedit: &str) {
        let layer = self.model().layers.iter().find(|l| l.active).and_then(|l| Some((l.id, l.text.clone()?)));
        let Some((layer, base)) = layer.filter(|_| !preedit.is_empty()) else { return self.host().clear_filter_preview() };
        let chars: Vec<char> = base.text.chars().collect();
        let (lo, hi) = (lo.min(chars.len()), hi.clamp(lo.min(chars.len()), chars.len()));
        let text: String = chars[..lo].iter().copied().chain(preedit.chars()).chain(chars[hi..].iter().copied()).collect();
        let n = preedit.chars().count();
        let mut markup = text_markup::after_edit(&base.text, base.markup.as_deref(), &text);
        if !text_markup::has_style(&text, markup.as_deref(), lo, lo + n, text_markup::StyleChange::Underline) {
            if let Some(m) = text_markup::apply(&text, markup.as_deref(), lo, lo + n, text_markup::StyleChange::Underline) {
                markup = m;
            }
        }
        let doc = self.0.doc;
        self.host().preview_filter("Edit Text", Some(Command::SetText { doc, layer, text: TextParams { text, markup, ..(*base).clone() } }));
    }

    fn set_text(&self, text: TextParams) {
        let Some(layer) = self.model().layers.iter().find(|l| l.active).map(|l| l.id) else { return };
        let doc = self.0.doc;
        self.host().edit("Edit Text", Command::SetText { doc, layer, text });
    }

    /// Pointer input for the active tool. The front end must also keep calling `pump`.
    pub fn pointer_down(&self, raw: &tool::RawPointer, button: tool::Button) {
        self.follow_pen_end(raw.source);
        // `gimppainttool.c` and friends: "Cannot paint on multiple layers. Select only one layer."
        let tool = self.host().active_tool().cloned();
        if button == tool::Button::Primary && tool.is_some_and(|t| tool::builtin::needs_single_layer(&t.0)) && self.selected_ids().len() > 1 {
            return self.fail("Select only one layer");
        }
        self.0.host.lock().unwrap().down(raw, button);
        self.sync_tool_state();
    }

    pub fn pointer_moved(&self, raw: &tool::RawPointer) {
        self.0.host.lock().unwrap().moved(raw);
        self.sync_tool_state();
    }

    /// A modifier key went down or up (the tools that react, like Measure's orientation toggle, hear it).
    /// The front end's clock for tools with a timer (Warp's periodic stroke).
    pub fn tool_tick(&self, now_ms: u64) {
        if self.0.host.lock().unwrap().tick(now_ms) {
            self.sync_tool_state();
        }
    }

    pub fn modifier_changed(&self, changed: tool::ModKey, pressed: bool, mods: tool::Mods) {
        self.0.host.lock().unwrap().modifiers_changed(&tool::ModifierChange { mods, changed, pressed });
        self.sync_tool_state();
    }

    /// The pointer moved with no button down. `true` when the tool's overlay or hint changed (the front end redraws then).
    pub fn pointer_hover(&self, raw: &tool::RawPointer) -> bool {
        let changed = {
            let mut host = self.0.host.lock().unwrap();
            let before = (host.overlay().clone(), host.status());
            host.hover(raw);
            (host.overlay(), host.status()) != (&before.0, before.1)
        };
        if changed {
            self.sync_tool_state();
        }
        changed
    }

    pub fn pointer_up(&self, raw: &tool::RawPointer, button: tool::Button) {
        self.0.host.lock().unwrap().up(raw, button);
        self.sync_tool_state();
    }

    pub fn pointer_lost(&self, raw: &tool::RawPointer) {
        self.0.host.lock().unwrap().pointer_lost(raw);
        self.sync_tool_state();
    }

    /// Something waits for Apply / Cancel: the active tool's pending operation, or a floating selection.
    pub fn pending(&self) -> bool {
        let floating = self.0.model.lock().unwrap().layers.iter().any(|l| l.floating);
        floating || self.host().pending()
    }

    /// 目前工具還在點範圍:`Some(能不能封閉)`,見 `Tool::unclosed`。
    pub fn unclosed(&self) -> Option<bool> {
        self.host().unclosed()
    }

    pub fn close_shape(&self) {
        self.host().close_shape();
    }

    /// The active tool's typed values (empty unless something is pending).
    pub fn tool_fields(&self) -> Vec<tool::ToolField> {
        self.host().fields()
    }

    /// A rotation gesture for the pending transform; `false` when there is none, so the view can take it.
    pub fn turn_tool(&self, clockwise: f32) -> bool {
        self.host().turn(clockwise)
    }

    pub fn set_tool_field(&self, name: &str, value: f64) {
        self.host().set_field(name, value);
    }

    /// Image pixels per screen pixel of the view (the arrow keys of the move tool step in screen pixels).
    pub fn set_view_scale(&self, image_per_screen: f32) {
        self.host().set_view_scale(image_per_screen);
    }

    /// Keyboard input for the active framework tool; `true` = consumed.
    pub fn tool_key(&self, e: &tool::KeyEvent) -> bool {
        use tool::Key;
        let floating = self.0.model.lock().unwrap().layers.iter().any(|l| l.floating);
        // Ctrl+H anchors (GIMP's `layers-anchor`).
        if e.pressed && floating && e.mods.ctrl && e.key == Key::Char('h') {
            self.dispatch(Intent::AnchorFloating);
            return true;
        }
        let consumed = self.0.host.lock().unwrap().key(e);
        self.sync_tool_state();
        // What the tool leaves alone applies to the floating selection: Enter merges it, Esc drops it. Not in GIMP.
        if !consumed && e.pressed && floating {
            match e.key {
                Key::Enter => self.dispatch(Intent::AnchorFloating),
                Key::Escape => self.dispatch(Intent::CancelFloating),
                _ => return false,
            }
            return true;
        }
        consumed
    }

    fn outline_is_current(&self) -> bool {
        let want = self.0.model.lock().unwrap().selection_gen;
        self.0.outline.lock().unwrap().as_ref().is_some_and(|(g, _)| *g == want)
    }

    /// The floating selection's boundary, or `None` without one. Computed in the background like
    /// [`Self::selection_outline_ready`]; the previous one is returned meanwhile.
    pub fn floating_outline_ready(&self) -> Option<Arc<gimp_engine::SelectionOutline>> {
        let s = &self.0;
        let (want, floating) = {
            let m = s.model.lock().unwrap();
            (m.revision, m.layers.iter().any(|l| l.floating))
        };
        if !floating {
            return None;
        }
        let mut cache = s.floating.lock().unwrap();
        let current = cache.0.as_ref().map(|(_, o)| o.clone());
        if cache.0.as_ref().is_some_and(|(r, _)| *r == want) || cache.1 == Some(want) {
            return current;
        }
        cache.1 = Some(want);
        let sh = self.0.clone();
        std::thread::spawn(move || {
            if let Ok(o) = sh.engine.floating_outline(sh.doc) {
                let mut cache = sh.floating.lock().unwrap();
                if cache.0.as_ref().is_none_or(|(r, _)| *r < want) {
                    cache.0 = Some((want, Arc::new(o)));
                }
                drop(cache);
                for f in sh.wakers.lock().unwrap().iter() {
                    f();
                }
            }
        });
        current
    }

    /// Like [`Self::selection_outline`] but never computes on the calling thread (the renderer calls it every frame).
    /// Returns the outline of the current selection if it is ready; otherwise starts a background computation and
    /// returns the previous outline (empty if there is none) until it finishes, then wakes the activity callbacks.
    pub fn selection_outline_ready(&self) -> Arc<gimp_engine::SelectionOutline> {
        let s = &self.0;
        let want = s.model.lock().unwrap().selection_gen;
        let stale = {
            let cache = s.outline.lock().unwrap();
            match cache.as_ref() {
                Some((g, o)) if *g == want => return o.clone(),
                Some((_, o)) => o.clone(),
                None => Arc::new(gimp_engine::SelectionOutline { revision: gimp_engine::Revision(0), loops: Vec::new() }),
            }
        };
        let mut job = s.outline_job.lock().unwrap();
        if *job != Some(want) {
            *job = Some(want);
            let sh = self.0.clone();
            std::thread::spawn(move || {
                if let Ok(o) = sh.engine.selection_outline(sh.doc) {
                    let mut cache = sh.outline.lock().unwrap();
                    // An older computation finishing late must not replace a newer result.
                    if cache.as_ref().is_none_or(|(g, _)| *g < want) {
                        *cache = Some((want, Arc::new(o)));
                    }
                }
                let mut job = sh.outline_job.lock().unwrap();
                if *job == Some(want) {
                    *job = None;
                }
                drop(job);
                for f in sh.wakers.lock().unwrap().iter() {
                    f();
                }
            });
        }
        stale
    }

    /// Threshold's Auto on the active layer's histogram; `channel` is the dialog's choice (Value, Red, Green, Blue,
    /// Alpha, Luminance, RGB). `None` while the histogram is still being computed.
    pub fn auto_threshold(&self, channel: usize) -> Option<usize> {
        use gimp_engine_mem::HistogramChannel as C;
        let channel = [C::Value, C::Red, C::Green, C::Blue, C::Alpha, C::Luminance, C::Rgb][channel.min(6)];
        Some(self.histogram()?.threshold(channel))
    }

    /// 直方圖面板:目前圖層在線性或非線性下的分佈圖(背景計算,同 [`Self::histogram`])。
    pub fn dock_histogram(&self, linear: bool) -> Option<Arc<gimp_engine_mem::Histogram>> {
        match self.dock_value(Some(linear))? {
            DockValue::Histogram(h) => Some(h),
            DockValue::Colors(_) => None,
        }
    }

    /// 直方圖面板的 Compute unique colors。
    pub fn unique_colors(&self) -> Option<u64> {
        match self.dock_value(None)? {
            DockValue::Colors(n) => Some(n),
            DockValue::Histogram(_) => None,
        }
    }

    fn dock_value(&self, what: Option<bool>) -> Option<DockValue> {
        let s = &self.0;
        let (layer, key) = {
            let m = s.model.lock().unwrap();
            let layer = m.layers.iter().find(|l| l.active)?.id;
            (layer, HistogramKey { revision: m.revision, selection_gen: m.selection_gen, layer })
        };
        let mut cache = s.dock_histogram.lock().unwrap();
        let entry = cache.entry(what).or_default();
        let done = entry.done.clone();
        if done.as_ref().is_some_and(|(k, _)| *k == key) || entry.wanted == Some(key) {
            return done.map(|d| d.1);
        }
        entry.wanted = Some(key);
        let sh = self.0.clone();
        std::thread::spawn(move || {
            let value = match what {
                Some(linear) => DockValue::Histogram(Arc::new(sh.engine.histogram_trc(sh.doc, layer, Some(linear)).unwrap_or_default())),
                None => DockValue::Colors(sh.engine.unique_colors(sh.doc, layer).unwrap_or(0)),
            };
            sh.dock_histogram.lock().unwrap().entry(what).or_default().done = Some((key, value));
            let mut m = sh.model.lock().unwrap();
            m.histogram_serial += 1;
            m.serial += 1;
            drop(m);
            for f in sh.wakers.lock().unwrap().iter() {
                f();
            }
        });
        done.map(|d| d.1)
    }

    /// Colors > Info > Export Histogram (`histogram-export.py` with its defaults: bucket size 0.01, percent, the active
    /// layer): one row per bucket. Computes on the calling thread.
    pub fn histogram_csv(&self) -> Result<String, String> {
        use gimp_engine_mem::HistogramChannel as C;
        let (layer, gray, alpha) = {
            let m = self.0.model.lock().unwrap();
            let l = m.layers.iter().find(|l| l.active).ok_or("There is no active layer")?;
            (l.id, self.0.engine.document(self.0.doc).is_ok_and(|d| d.format.is_gray()), l.has_alpha)
        };
        let h = self.0.engine.histogram(self.0.doc, layer).map_err(|e| e.to_string())?;
        let mut channels = vec![("Value", C::Value)];
        if !gray {
            channels.extend([("Red", C::Red), ("Green", C::Green), ("Blue", C::Blue), ("Luminance", C::Luminance)]);
        }
        if alpha {
            channels.push(("Alpha", C::Alpha));
        }
        let mut out = format!("Range start,{}\r\n", channels.iter().map(|c| c.0).collect::<Vec<_>>().join(","));
        let last = h.len().saturating_sub(1);
        let bin = |v: f64| (v * last as f64).round() as usize;
        for i in 0..100 {
            let start = f64::from(i) * 0.01;
            let row: Vec<String> = channels
                .iter()
                .map(|&(_, c)| {
                    let pixels = h.count(c, 0, last);
                    let share = if pixels > 0.0 { h.count(c, bin(start), bin((start + 0.01).min(1.0))) / pixels } else { 0.0 };
                    format!("{:.2}%", share * 100.0)
                })
                .collect();
            out += &format!("{start},{}\r\n", row.join(","));
        }
        Ok(out)
    }

    /// The histogram of the active layer (inside the selection, if any). Never computes on the calling thread: when
    /// the cached one is for an older state, a background job starts and the older one (if any) is returned until it
    /// is done; then `Model::histogram_serial` changes and the wakers run.
    pub fn histogram(&self) -> Option<Arc<gimp_engine_mem::Histogram>> {
        let s = &self.0;
        let (layer, key) = {
            let m = s.model.lock().unwrap();
            let layer = m.layers.iter().find(|l| l.active)?.id;
            (layer, HistogramKey { revision: m.revision, selection_gen: m.selection_gen, layer })
        };
        let stale = {
            let cache = s.histogram.lock().unwrap();
            match cache.as_ref() {
                Some((k, h)) if *k == key => return Some(h.clone()),
                Some((_, h)) => Some(h.clone()),
                None => None,
            }
        };
        let mut job = s.histogram_job.lock().unwrap();
        if *job != Some(key) {
            *job = Some(key);
            let sh = self.0.clone();
            std::thread::spawn(move || {
                if let Ok(h) = sh.engine.histogram(sh.doc, layer) {
                    *sh.histogram.lock().unwrap() = Some((key, Arc::new(h)));
                } else {
                    // The layer is gone or unreadable: remember an empty result so no new job starts for this state.
                    *sh.histogram.lock().unwrap() = Some((key, Arc::new(Default::default())));
                }
                let mut job = sh.histogram_job.lock().unwrap();
                if *job == Some(key) {
                    *job = None;
                }
                drop(job);
                let mut m = sh.model.lock().unwrap();
                m.histogram_serial += 1;
                m.serial += 1;
                drop(m);
                for f in sh.wakers.lock().unwrap().iter() {
                    f();
                }
            });
        }
        stale
    }

    /// The whole image as a small picture for the Navigation panel. Never computes on the calling thread: the picture of
    /// an older revision is returned until a background job for the current one is done; then
    /// `Model::overview_serial` changes and the wakers run.
    pub fn overview(&self) -> Option<Arc<Overview>> {
        let s = &self.0;
        let revision = s.model.lock().unwrap().revision;
        let stale = match s.overview.lock().unwrap().as_ref() {
            Some((r, o)) if *r == revision => return Some(o.clone()),
            Some((_, o)) => Some(o.clone()),
            None => None,
        };
        let mut job = s.overview_job.lock().unwrap();
        if *job != Some(revision) {
            *job = Some(revision);
            let sh = self.0.clone();
            let step = {
                let m = s.model.lock().unwrap();
                m.history_current.checked_sub(1).and_then(|i| m.history.get(i)).map_or(m.history_initial, |h| h.0)
            };
            std::thread::spawn(move || {
                let picture = sample::overview(&sh.engine, sh.doc).map(|(w, h, rgba)| Arc::new(Overview { w, h, rgba }));
                if let Some(p) = picture {
                    // 計算期間文件又變了就不知道這張圖屬於哪一步。
                    let history: Option<Vec<gimp_engine::HistoryId>> = {
                        let m = sh.model.lock().unwrap();
                        (m.revision == revision).then(|| std::iter::once(m.history_initial).chain(m.history.iter().map(|h| h.0)).collect())
                    };
                    if let Some(history) = history {
                        let mut thumbs = sh.history_thumbs.lock().unwrap();
                        thumbs.retain(|(id, _)| *id != step && history.contains(id));
                        thumbs.push((step, p.clone()));
                    }
                    *sh.overview.lock().unwrap() = Some((revision, p));
                }
                let mut job = sh.overview_job.lock().unwrap();
                if *job == Some(revision) {
                    *job = None;
                }
                drop(job);
                let mut m = sh.model.lock().unwrap();
                m.overview_serial += 1;
                m.serial += 1;
                drop(m);
                for f in sh.wakers.lock().unwrap().iter() {
                    f();
                }
            });
        }
        stale
    }

    /// The picture of an Undo History step, when it has been the current one while the overview was computed.
    pub fn history_thumbnail(&self, id: gimp_engine::HistoryId) -> Option<Arc<Overview>> {
        self.0.history_thumbs.lock().unwrap().iter().find(|(i, _)| *i == id).map(|(_, o)| o.clone())
    }

    /// Fonts > Rescan:下次讀 `fonts` 時重新列舉。
    pub fn rescan_fonts(&self) {
        *FONTS.write().unwrap() = None;
        FONTS_STARTED.store(false, std::sync::atomic::Ordering::SeqCst);
        self.fonts();
    }

    /// The installed font families. The first call starts reading them on a thread and returns `None`;
    /// `Model::fonts_serial` changes (and the wakers run) when the list is there.
    pub fn fonts(&self) -> Option<&'static [String]> {
        if let Some(f) = *FONTS.read().unwrap() {
            return Some(f);
        }
        if !FONTS_STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let sh = self.0.clone();
            std::thread::spawn(move || {
                // 清單只在重新掃描時換掉,舊的留著(呼叫端拿的是 `'static` 參考)。
                *FONTS.write().unwrap() = Some(resources::system_fonts().leak());
                let mut m = sh.model.lock().unwrap();
                m.fonts_serial += 1;
                m.serial += 1;
                drop(m);
                for f in sh.wakers.lock().unwrap().iter() {
                    f();
                }
            });
        }
        None
    }

    /// The active layer's colour at an image pixel (`None` outside it): what the Levels pickers read, the layer as it was
    /// before the dialog's preview.
    /// Alt + 中鍵點選(`gimp_image_pick_layer`):指標下最上層有像素的圖層成為目前圖層。
    pub fn pick_layer_at(&self, at: (i32, i32)) {
        use tool::ToolQuery;
        let picked = sample::EnginePixels { engine: self.0.engine.clone(), doc: self.0.doc, key: self.0.key }.pick_layer(at);
        if let Some(id) = picked {
            self.dispatch(Intent::SelectLayer(id));
        }
    }

    /// The image carries an embedded RGB profile that is not sRGB: opening it asks whether to keep or convert it.
    pub fn has_foreign_profile(&self) -> bool {
        self.0.engine.document(self.0.doc).is_ok_and(|d| !d.format.is_gray() && d.icc_profile.as_deref().is_some_and(|p| !gimp_engine_mem::is_srgb_profile(p)))
    }

    /// The tool, colours and tool options of this session, to save or hand to another one.
    pub fn tool_state(&self) -> work_state::State {
        self.host().state()
    }

    pub fn restore_tool_state(&self, state: &work_state::State) {
        if state.is_empty() {
            return;
        }
        self.host().restore_state(state);
        // 還原可能換了工具:工具列與選項面板看的是模型。
        let active = self.host().active_tool().cloned();
        self.edit_model(|m| m.tool_id = active);
        self.sync_tool_state();
    }

    pub fn layer_color_at(&self, at: (i32, i32)) -> Option<gimp_engine::Rgba> {
        use tool::ToolQuery;
        sample::EnginePixels { engine: self.0.engine.clone(), doc: self.0.doc, key: self.0.key }.sample_pixel(at, false, 0)
    }

    /// The merged colour at an image pixel (`None` outside the image): what the Pointer and Sample Points panels show.
    pub fn color_at(&self, at: (i32, i32)) -> Option<gimp_engine::Rgba> {
        use tool::ToolQuery;
        sample::EnginePixels { engine: self.0.engine.clone(), doc: self.0.doc, key: self.0.key }.sample_pixel(at, true, 0)
    }

    /// The outline of the region the active tool is previewing (the wand's threshold drag), `None` without one. Never
    /// computes on the calling thread: one background computation runs at a time, always for the newest request, and
    /// until it finishes the previous threshold's outline is returned.
    pub fn region_preview(&self) -> Option<Arc<gimp_engine::SelectionOutline>> {
        use std::sync::atomic::Ordering;
        let want = self.host().region_preview().cloned();
        let s = &self.0;
        let mut cache = s.region.lock().unwrap();
        let Some(want) = want else {
            *cache = None;
            return None;
        };
        if let Some((r, o)) = cache.as_ref()
            && *r == want
        {
            return Some(o.clone());
        }
        let stale = cache.as_ref().filter(|(r, _)| r.layer == want.layer && r.at == want.at).map(|(_, o)| o.clone());
        drop(cache);
        if !s.region_job.swap(true, Ordering::AcqRel) {
            let sh = self.0.clone();
            std::thread::spawn(move || {
                // A failure (say the layer was removed) is cached as an empty outline for this request, so the next
                // poll does not start another thread for the same request.
                let o = sh.engine.wand_outline(sh.doc, want.layer, want.at, &want.options, want.level).unwrap_or_else(|_| {
                    gimp_engine::SelectionOutline { revision: gimp_engine::Revision::default(), loops: Vec::new() }
                });
                *sh.region.lock().unwrap() = Some((want, Arc::new(o)));
                sh.region_job.store(false, Ordering::Release);
                for f in sh.wakers.lock().unwrap().iter() {
                    f();
                }
            });
        }
        stale
    }

    /// The selection outline for marching ants (cached until the selection changes). Empty when nothing is selected.
    pub fn selection_outline(&self) -> Arc<gimp_engine::SelectionOutline> {
        let s = &self.0;
        let want = s.model.lock().unwrap().selection_gen;
        let mut cache = s.outline.lock().unwrap();
        if let Some((g, o)) = cache.as_ref() {
            if *g == want {
                return o.clone();
            }
        }
        let o = Arc::new(s.engine.selection_outline(s.doc).expect("doc"));
        *cache = Some((want, o.clone()));
        o
    }

    /// Runs `command` as a background task and shows `label` in the model right away, so the UI can say
    /// "working" before the engine has reported anything.
    /// Runs `command` as a background task and shows `label` in the model right away, so the UI can say
    /// "working" before the engine has reported anything.
    /// 來源檔寫好新內容的連結圖層在背景重新載入(見 `link_watch.rs`)。
    fn reload_changed_links(&self) {
        let mut watch = self.0.link_watch.lock().unwrap();
        if !watch.due() {
            return;
        }
        let Ok(doc) = self.0.engine.document(self.0.doc) else { return };
        let busy = self.0.task.lock().unwrap().is_some();
        if let Some(layer) = watch.changed(&doc.layers, busy) {
            drop(watch);
            self.start_task("Reload Linked Layer", Command::ReloadLink { doc: self.0.doc, layer }, "reload-link-layer", Instant::now());
        }
    }

    fn start_task(&self, label: &str, command: Command, name: &'static str, t0: Instant) {
        let s = &self.0;
        if s.task.lock().unwrap().is_some() {
            self.fail("a task is already running");
            return;
        }
        match s.engine.submit(command) {
            Ok(handle) => {
                *s.task_label.lock().unwrap() = label.to_owned();
                *s.task.lock().unwrap() = Some(handle.id());
                let base_rev = s.model.lock().unwrap().revision;
                let mut mt = s.metrics.lock().unwrap();
                mt.busy = true;
                mt.pending.push(Pending { name, t0, is_async: true, base_rev, committed: None });
                drop(mt);
                self.edit_model(|m| (m.task, m.message) = (Some(TaskView { fraction: 0.0, label: label.to_owned() }), None));
            }
            Err(e) => self.fail(e),
        }
    }

    fn sync_done(&self, name: &'static str, t0: Instant) {
        let rev = self.0.engine.document(self.0.doc).map(|d| d.revision.0).unwrap_or(0);
        let mut mt = self.0.metrics.lock().unwrap();
        record_sample(&mut mt.ui_blocking_ms, (name, t0.elapsed().as_secs_f32() * 1000.0));
        mt.pending.push(Pending { name, t0, is_async: false, base_rev: rev, committed: Some((rev, Instant::now())) });
    }

    fn fail(&self, e: impl std::fmt::Display) {
        let text = e.to_string();
        self.edit_model(|m| m.message = Some(text));
    }

    /// Selects `layers` in the panel with `primary` (one of them) as the active layer.
    pub fn select_layers(&self, primary: LayerId, layers: Vec<LayerId>) {
        // A floating selection stays the only selected layer until it is anchored.
        self.refresh();
        if self.model().layers.iter().any(|l| l.floating && (layers != [l.id])) {
            self.edit_model(|m| m.message = Some("Anchor the floating selection first".into()));
            return;
        }
        *self.0.selected.lock().unwrap() = layers;
        // The model may be behind an edit that has just been committed.
        self.refresh();
        if !self.model().layers.iter().any(|l| l.active && l.id == primary) {
            if let Err(e) = self.0.engine.execute(Command::SetActiveLayer { doc: self.0.doc, layer: primary }) {
                return self.fail(e);
            }
        }
        self.refresh();
        self.host().refresh_tool();
        self.sync_tool_state();
    }

    /// Takes over the clone sources set in `from` (the document that was current), as they belong to the tool.
    pub(crate) fn adopt_clone_sources(&self, from: &Session) {
        self.0.clone_sources.copy_from(&from.0.clone_sources);
    }

    /// Drops clone sources pointing into the document `closed`.
    pub(crate) fn forget_clone_source(&self, closed: &Session) {
        self.0.clone_sources.forget(closed.0.key);
    }

    fn selected_ids(&self) -> Vec<LayerId> {
        self.model().layers.iter().filter(|l| l.selected).map(|l| l.id).collect()
    }

    /// `gimp_item_tree_get_insert_pos` with the active parent: into the active group (at its top), above the active
    /// layer when that is inside a group. At the top level the new layer goes above everything (GIMP puts it above the
    /// active layer; this app has always put it on top).
    fn new_layer_position(&self) -> LayerPosition {
        match self.model().layers.iter().find(|l| l.active) {
            Some(l) if l.group => LayerPosition::IntoGroup(l.id),
            Some(l) if l.parent.is_some() => LayerPosition::Above(l.id),
            _ => LayerPosition::Top,
        }
    }

    fn save_color_profile(&self, path: std::path::PathBuf) {
        let Ok(info) = self.0.engine.document(self.0.doc) else { return };
        let bytes = match &info.icc_profile {
            Some(p) => p.to_vec(),
            None => gimp_engine_mem::builtin_profile(info.format.is_gray(), info.color_space.transfer == gimp_engine::TransferFunction::Linear),
        };
        let message = match std::fs::write(&path, bytes) {
            Ok(()) => format!("Color profile saved to {}", path.display()),
            Err(e) => format!("Cannot save the color profile: {e}"),
        };
        self.edit_model(|m| m.message = Some(message));
    }

    /// Several layer commands as one undo step; returns the layers they created.
    fn layer_batch(&self, name: &'static str, label: &str, commands: Vec<Command>) -> Option<Vec<LayerId>> {
        let t0 = Instant::now();
        let run = || -> Result<Vec<LayerId>, gimp_engine::EngineError> {
            let mut tx = self.0.engine.transaction(self.0.doc, label)?;
            let mut created = Vec::new();
            for c in commands {
                created.extend(tx.execute(c)?.created_layers);
            }
            // Activating a new layer belongs to the same step.
            if let Some(&last) = created.last() {
                tx.execute(Command::SetActiveLayer { doc: self.0.doc, layer: last })?;
            }
            tx.commit()?;
            Ok(created)
        };
        match run() {
            Ok(created) => {
                self.sync_done(name, t0);
                Some(created)
            }
            Err(e) => {
                self.fail(e);
                None
            }
        }
    }

    /// The layer intents that act on every selected layer (`layers-commands.c`); `false` = not one of those.
    fn dispatch_to_selected(&self, intent: &Intent, m: &Model) -> bool {
        let doc = self.0.doc;
        let name = intent.name();
        let rows: Vec<&LayerRow> = m.layers.iter().filter(|l| l.selected).collect();
        let primary = |id: LayerId| rows.iter().any(|l| l.id == id);
        let patch = |patch: LayerPatch| rows.iter().map(|l| Command::SetLayer { doc, layer: l.id, patch: patch.clone() }).collect::<Vec<_>>();
        match *intent {
            Intent::SetBlend(layer, mode) if primary(layer) => {
                self.layer_batch(name, "Set Layers Mode", patch(LayerPatch { blend: Some(mode), ..Default::default() }));
            }
            Intent::ToggleLock(layer, lock) if primary(layer) => {
                let on = !rows.iter().find(|l| l.id == layer).is_some_and(|l| lock.is_set(l));
                self.layer_batch(name, "Set Layers Lock", patch(lock.patch(on)));
            }
            Intent::SetColorTag(layer, tag) if primary(layer) => {
                self.layer_batch(name, "Set Layers Color Tag", patch(LayerPatch { color_tag: Some(tag), ..Default::default() }));
            }
            Intent::SetCompositeMode(layer, backdrop, own, union) if primary(layer) => {
                self.layer_batch(name, "Set Layers Composite Mode", patch(LayerPatch { clip_to_backdrop: Some(backdrop), clip_to_layer: Some(own), composite_union: Some(union), ..Default::default() }));
            }
            Intent::SetLayerSpace(layer, composite, space) if primary(layer) => {
                self.layer_batch(name, "Set Layers Color Space", patch(space_patch(composite, space)));
            }
            Intent::SetOpacity(layer, v) if primary(layer) => {
                self.layer_batch(name, "Set Layers Opacity", patch(LayerPatch { opacity: Some(v), ..Default::default() }));
            }
            Intent::RemoveLayer(layer) if primary(layer) => {
                let commands = selected_roots(&m.layers).iter().map(|l| Command::RemoveLayer { doc, layer: l.id }).collect();
                self.layer_batch(name, "Remove Layers", commands);
            }
            Intent::DuplicateLayer(layer) if primary(layer) => {
                let commands = selected_roots(&m.layers).iter().map(|l| Command::DuplicateLayer { doc, layer: l.id }).collect();
                // The copies become the selection.
                if let Some(copies) = self.layer_batch(name, "Duplicate Layers", commands) {
                    // The batch has made the last copy active.
                    if let Some(&last) = copies.last() {
                        self.select_layers(last, copies);
                    }
                }
            }
            Intent::RaiseLayer | Intent::LowerLayer | Intent::LayerToTop | Intent::LayerToBottom => {
                let moves = stack_moves(intent, &m.layers);
                if !moves.is_empty() {
                    let commands = moves.into_iter().map(|(layer, to)| Command::MoveLayer { doc, layer, to }).collect();
                    self.layer_batch(name, "Move Layers", commands);
                }
            }
            // `drawable_flip_cmd_callback` / `drawable_rotate_cmd_callback`: each layer around its own centre.
            Intent::FlipLayer { horizontal } => {
                let commands = selected_roots(&m.layers).iter().map(|l| Command::FlipLayer { doc, layer: l.id, horizontal }).collect();
                self.layer_batch(name, "Flip Drawables", commands);
            }
            Intent::RotateLayer(rotation) => {
                let commands = selected_roots(&m.layers).iter().map(|l| Command::RotateLayer { doc, layer: l.id, rotation }).collect();
                self.layer_batch(name, "Rotate Drawables", commands);
            }
            // `gimp_image_merge_down`: from the bottom up, so a run of selected layers ends as one.
            Intent::MergeDown => {
                let commands = selected_roots(&m.layers).iter().rev().map(|l| Command::MergeDown { doc, layer: l.id }).collect();
                if let Some(created) = self.layer_batch(name, "Merge Down", commands) {
                    // The merged layers are selected (not the ones a later merge of the run took in).
                    self.refresh();
                    let merged: Vec<LayerId> = created.into_iter().filter(|id| self.model().layers.iter().any(|l| l.id == *id)).collect();
                    if let Some(&last) = merged.last() {
                        self.select_layers(last, merged);
                    }
                }
            }
            // These work on one layer; doing them to the active one alone would be a surprise.
            Intent::Blur
            | Intent::Invert
            | Intent::ApplyProcedure { .. }
            | Intent::GeglGraph(_)
            | Intent::MergeGroup
            | Intent::OffsetLayer { .. }
            | Intent::ResizeLayer { .. }
            | Intent::LayersToImageSize
            | Intent::CopyFloatSelection
            | Intent::CropLayerToContent
            | Intent::ScaleLayer { .. } => self.fail("Select only one layer"),
            // `layers-actions.c`: the mask actions work on every selected layer that can take them.
            Intent::AddLayerMask(init, invert) => {
                let commands = rows.iter().filter(|l| !l.has_mask).map(|l| Command::SetLayerMask { doc, layer: l.id, mask: Some(init), invert }).collect();
                self.layer_batch(name, "Add Layer Masks", commands);
            }
            Intent::ApplyLayerMask => {
                let commands = rows.iter().filter(|l| l.has_mask && !l.group).map(|l| Command::ApplyLayerMask { doc, layer: l.id }).collect();
                self.layer_batch(name, "Apply Layer Masks", commands);
            }
            Intent::DeleteLayerMask => {
                let commands = rows.iter().filter(|l| l.has_mask).map(|l| Command::SetLayerMask { doc, layer: l.id, mask: None, invert: false }).collect();
                self.layer_batch(name, "Delete Layer Masks", commands);
            }
            _ => return false,
        }
        true
    }

    /// 即時預覽開著交易,其他編輯會得到 `DocumentBusy`。照 GIMP 讓出文件:
    /// 工具裡的改動(N 點變形、籠套變換…)先套用;濾鏡對話框的預覽則取消,不套用濾鏡
    /// (`gimpfiltertool.c` 設了 dirty mask,動作是預設的 HALT)。
    fn release_document_for(&self, intent: &Intent) {
        use Intent::*;
        // 這些不改文件。
        if matches!(intent, CancelTask | ShowGrid(..) | ShowGuides(..) | ShowAll(..) | ShowSelection(..) | SnapToGrid(..) | SnapToGuides(..) | SnapToCanvas(..) | SnapToPath(..) | SnapToBbox(..) | SnapToEquidistance(..) | SetDisplayColor(..) | SetSimulation { .. } | SetMirror(..) | PickBrush(..) | SelectPattern(..) | SelectFont(..) | SelectPalette(..) | SelectGradient(..) | SelectPaletteColor(..) | RefreshBrushes | Copy | CopyVisible | CopyNamed { .. }) {
            return;
        }
        let pending = self.host().pending();
        // 復原類由持有改動的工具自己處理。
        if pending && matches!(intent, Undo | Redo | GotoHistory(..) | StrongUndo | StrongRedo) {
            return;
        }
        if !pending && !self.host().filter_previewing() {
            return;
        }
        // 開交易的請求可能還排著。
        self.host().executor().flush();
        if pending {
            // 試開一個交易(丟掉 = 什麼都沒做):開得成就沒有人佔著文件。
            if !matches!(self.0.engine.transaction(self.0.doc, "Probe"), Err(gimp_engine::EngineError::DocumentBusy(_))) {
                return;
            }
            self.host().document_saving();
        } else {
            self.host().clear_filter_preview();
            self.0.preview_cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.host().executor().flush();
        self.pump();
    }

    /// 上次問過之後,是否有濾鏡預覽因為別的編輯被取消(前端要跟著關掉對話框)。
    pub fn take_preview_cancelled(&self) -> bool {
        self.0.preview_cancelled.swap(false, std::sync::atomic::Ordering::Relaxed)
    }

    pub fn dispatch(&self, intent: Intent) {
        self.release_document_for(&intent);
        let s = &self.0;
        let doc = s.doc;
        let name = intent.name();
        let t0 = Instant::now();
        let m = self.model();
        let active = m.layers.iter().find(|l| l.active).map(|l| l.id);
        let sync = |cmd: Command| match s.engine.execute(cmd) {
            Ok(_) => self.sync_done(name, t0),
            Err(e) => self.fail(e),
        };
        if m.layers.iter().filter(|l| l.selected).count() > 1 && self.dispatch_to_selected(&intent, &m) {
            return;
        }
        match intent {
            Intent::SelectLayer(layer) => self.select_layers(layer, vec![layer]),
            Intent::SelectLayersByName(ref term) => {
                let matches = match name_matcher(term) {
                    Ok(matches) => matches,
                    Err(e) => return self.fail(e),
                };
                let ids: Vec<LayerId> = m.layers.iter().filter(|l| matches(&l.name)).map(|l| l.id).collect();
                // Nothing matching leaves the selection as it is (this program always has a selected layer).
                match ids.first() {
                    Some(&first) => self.select_layers(first, ids),
                    None => self.edit_model(|m| m.message = Some("No layer matches".into())),
                }
            }
            Intent::ToggleLayerSelected(layer) => {
                let mut ids = self.selected_ids();
                match ids.iter().position(|&id| id == layer) {
                    // The last one stays selected.
                    Some(_) if ids.len() == 1 => {}
                    Some(i) => {
                        ids.remove(i);
                        let primary = active.filter(|a| *a != layer).unwrap_or(ids[0]);
                        self.select_layers(primary, ids);
                    }
                    None => {
                        ids.push(layer);
                        self.select_layers(layer, ids);
                    }
                }
            }
            Intent::ExtendLayerSelection(layer) => {
                // From the active layer to this one, in the order of the list.
                let at = |id: Option<LayerId>| m.layers.iter().position(|l| Some(l.id) == id);
                if let (Some(a), Some(b), Some(primary)) = (at(active), at(Some(layer)), active) {
                    self.select_layers(primary, m.layers[a.min(b)..=a.max(b)].iter().map(|l| l.id).collect());
                }
            }
            Intent::ToggleVisible(layer) => {
                let visible = m.layers.iter().find(|l| l.id == layer).is_some_and(|l| l.visible);
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { visible: Some(!visible), ..Default::default() } })
            }
            Intent::SetComponents(components) => match self.0.engine.execute(Command::SetComponents { doc, components }) {
                Ok(_) => self.sync_done(intent.name(), t0),
                Err(e) => self.fail(e),
            },
            Intent::ClearUndoHistory => match self.0.engine.clear_history(doc) {
                Ok(()) => self.sync_done(intent.name(), t0),
                Err(e) => self.fail(e),
            },
            Intent::DropLayer { layer, target, place } => {
                let commands: Vec<Command> = drop_moves(&m.layers, layer, target, place).into_iter().map(|(layer, to)| Command::MoveLayer { doc, layer, to }).collect();
                if !commands.is_empty() {
                    self.layer_batch(intent.name(), "Move Layer", commands);
                }
            }
            Intent::ToggleLock(layer, lock) => {
                let Some(l) = m.layers.iter().find(|l| l.id == layer) else { return };
                let patch = lock.patch(!lock.is_set(l));
                sync(Command::SetLayer { doc, layer, patch })
            }
            Intent::SetColorTag(layer, tag) => {
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { color_tag: Some(tag), ..Default::default() } })
            }
            Intent::SetCompositeMode(layer, backdrop, own, union) => {
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { clip_to_backdrop: Some(backdrop), clip_to_layer: Some(own), composite_union: Some(union), ..Default::default() } })
            }
            Intent::SetLayerSpace(layer, composite, space) => sync(Command::SetLayer { doc, layer, patch: space_patch(composite, space) }),
            Intent::SetLayerPosition(layer, offset) => {
                let Some(row) = m.layers.iter().find(|l| l.id == layer) else { return };
                self.host().edit("Layer Attributes", Command::ResizeLayer { doc, layer, size: row.size, offset, fill: None });
            }
            Intent::RenameLayer(layer, ref name) => {
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { name: Some(name.clone()), ..Default::default() } })
            }
            Intent::SetBlend(layer, mode) => {
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { blend: Some(mode), ..Default::default() } })
            }
            Intent::SetOpacity(layer, v) => {
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { opacity: Some(v), ..Default::default() } })
            }
            Intent::AddLayer | Intent::AddLayerGroup => {
                let group = matches!(intent, Intent::AddLayerGroup);
                // `gimp_item_tree_get_insert_pos` with the active parent: into the active group (at its top), above the
                // active layer when that is inside a group. At the top level the new layer goes above everything
                // (GIMP puts it above the active layer; this app has always put it on top).
                let at = self.new_layer_position();
                let name = if group { format!("Layer Group {}", m.layers.iter().filter(|l| l.group).count() + 1) } else { format!("Layer {}", m.layers.len() + 1) };
                sync(Command::AddLayer { doc, name, kind: if group { LayerKind::Group } else { LayerKind::Raster }, at })
            }
            Intent::MergeGroup => {
                let Some(layer) = active else { return };
                self.host().edit("Merge Layer Group", Command::MergeGroup { doc, layer });
            }
            Intent::RemoveLayer(layer) => sync(Command::RemoveLayer { doc, layer }),
            // The copy becomes the active layer (`layers_duplicate_cmd_callback`), as with several layers.
            Intent::DuplicateLayer(layer) => {
                self.layer_batch(name, "Duplicate Layer", vec![Command::DuplicateLayer { doc, layer }]);
            }
            Intent::SetEffectBlend(layer, effect, opacity, mode) => sync(Command::SetEffectBlend { doc, layer, effect, opacity, mode }),
            Intent::ShowEffect(layer, effect, enabled) => sync(Command::SetEffect { doc, layer, effect, args: None, enabled: Some(enabled) }),
            Intent::RemoveEffect(layer, effect) => sync(Command::RemoveEffect { doc, layer, effect }),
            Intent::MergeEffects(layer) => sync(Command::MergeEffects { doc, layer, effect: None }),
            Intent::MoveEffect(layer, effect, to) => sync(Command::MoveEffect { doc, layer, effect, to }),
            Intent::TextToPath(layer) => self.host().edit("Text to Path", Command::TextToPath { doc, layer, along: None }),
            Intent::TextAlongPath(layer, path) => self.host().edit("Text along Path", Command::TextToPath { doc, layer, along: Some(path) }),
            // Queued behind whatever is still running, so they apply to what the user saw them follow.
            Intent::Undo => self.measure_commit(name, || self.host().undo()),
            Intent::Redo => self.measure_commit(name, || self.host().redo()),
            Intent::GotoHistory(id) => self.measure_commit(name, || self.host().goto_history(id)),
            Intent::Blur | Intent::Invert => {
                let Some(layer) = active else { return };
                if s.task.lock().unwrap().is_some() {
                    self.fail("a task is already running");
                    return;
                }
                let filter = if matches!(intent, Intent::Blur) {
                    let mut c = ProcedureCall::new("gimp:gaussian-blur");
                    c.args.push(("radius".into(), Value::Float(m.blur_radius)));
                    c
                } else {
                    ProcedureCall::new("gimp:invert")
                };
                let label = if matches!(intent, Intent::Blur) { "Blur" } else { "Invert" };
                self.start_task(label, Command::ApplyFilter { doc, layer, filter, region: None }, name, t0);
            }
            // Colors > Hot with "Create a new layer" adds a layer instead of changing the active one.
            Intent::ApplyProcedure { name: "gimp:hot", ref args, .. } if args.iter().any(|&(k, v)| k == "mask-only" && v != 0.0) => {
                let value = |key| args.iter().find(|a| a.0 == key).map_or(0.0, |a| a.1);
                self.hot_on_new_layer(value("mode"), value("action"));
            }
            Intent::ApplyProcedure { label, name: proc, args } => {
                let Some(command) = self.procedure_command(proc, args) else { return };
                self.start_task(label, command, name, t0);
            }
            Intent::GeglGraph(pipeline) => {
                let Some(layer) = self.model().layers.iter().find(|l| l.active).map(|l| l.id) else { return };
                let filter = ProcedureCall { name: "gimp:gegl-graph".into(), args: vec![("string".into(), Value::String(pipeline))] };
                self.start_task("GEGL Graph", Command::ApplyFilter { doc: self.0.doc, layer, filter, region: None }, name, t0);
            }
            Intent::BorderAverage { thickness, exponent } => {
                self.border_average(thickness, exponent);
            }
            Intent::DifferenceClouds { seed, detail, tileable, turbulent, x_size, y_size } => {
                self.difference_clouds(seed, detail, tileable, turbulent, x_size, y_size);
            }
            Intent::ResizeCanvas { width, height, offset_x, offset_y } => {
                let (size, offset) = (Size { w: width, h: height }, Point { x: offset_x, y: offset_y });
                self.host().edit("Resize Image", Command::ResizeCanvas { doc, size, offset });
            }
            Intent::ResizeCanvasAndLayers { width, height, offset_x, offset_y, layers, fill, resize_text } => {
                // `gimp_image_resize_with_layers`: every layer moves with the canvas, then the chosen ones cover it.
                let (size, offset) = (Size { w: width, h: height }, Point { x: offset_x, y: offset_y });
                let (old_w, old_h) = self.image_size();
                let mut commands = vec![Command::ResizeCanvas { doc, size, offset }];
                for l in m.layers.iter().filter(|l| !l.group && (resize_text || l.text.is_none()) && !l.floating) {
                    let chosen = match layers {
                        CanvasLayers::All => true,
                        CanvasLayers::ImageSized => (l.size.w, l.size.h) == (old_w, old_h),
                        CanvasLayers::Visible => l.visible,
                    };
                    if chosen {
                        let at = Point { x: l.offset.x + offset_x, y: l.offset.y + offset_y };
                        // 未對齊:GIMP 的文字圖層放大後仍可編輯(標成改過),這裡先轉成點陣圖層。
                        if l.text.is_some() {
                            commands.push(Command::Rasterize { doc, layer: l.id });
                        }
                        commands.push(Command::ResizeLayer { doc, layer: l.id, size, offset: at, fill });
                    }
                }
                self.host().edit_many("Resize Image", commands);
            }
            Intent::CropImageToContent => self.host().edit("Crop to Content", Command::CropImageToContent { doc }),
            Intent::FlipImage { horizontal } => {
                let label = if horizontal { "Flip Image Horizontally" } else { "Flip Image Vertically" };
                self.host().edit(label, Command::FlipImage { doc, horizontal });
            }
            Intent::RotateImage(rotation) => self.host().edit("Rotate Image", Command::RotateImage { doc, rotation }),
            Intent::RotateImageBy(degrees) => self.host().edit("Rotate Image", Command::RotateImageBy { doc, degrees, interpolation: Default::default() }),
            // `layers_rasterize_cmd_callback`: the selected layers that can be rasterized.
            Intent::RevertRasterize => {
                if let Some(l) = m.layers.iter().find(|l| l.active) {
                    self.host().edit("Revert Rasterize", Command::RevertRasterize { doc, layer: l.id });
                }
            }
            Intent::Rasterize => {
                let commands: Vec<Command> = m.layers.iter().filter(|l| (l.selected || l.active) && (l.text.is_some() || l.link)).map(|l| Command::Rasterize { doc, layer: l.id }).collect();
                if commands.is_empty() {
                    return self.fail("No text or link layer is selected");
                }
                self.host().edit_many("Rasterize Layers", commands);
            }
            Intent::FlipLayer { horizontal } => {
                let Some(layer) = active else { return };
                self.host().edit("Flip Layer", Command::FlipLayer { doc, layer, horizontal });
            }
            Intent::RotateLayer(rotation) => {
                let Some(layer) = active else { return };
                self.host().edit("Rotate Layer", Command::RotateLayer { doc, layer, rotation });
            }
            Intent::CropToSelection => match m.selection_bounds {
                Some(rect) => self.host().edit("Crop Image", Command::Crop { doc, rect, delete_pixels: true }),
                None => self.fail("Cannot crop because the current selection is empty."),
            },
            Intent::MergeDown => {
                let Some(layer) = active else { return };
                self.host().edit("Merge Down", Command::MergeDown { doc, layer });
            }
            Intent::ConvertToIndexed { palette, dither, dither_alpha, dither_text, remove_unused } => {
                self.host().edit("Convert Image to Indexed", Command::ConvertToIndexed { doc, palette, dither, dither_alpha, dither_text, remove_unused });
            }
            Intent::ConvertToRgb => self.host().edit("Convert Image to RGB", Command::ConvertToRgb { doc }),
            Intent::ConvertToGrayscale => self.start_task("Converting to grayscale", Command::ConvertToGrayscale { doc }, name, t0),
            Intent::ConvertPrecision { precision, linear } => self.start_task("Converting precision", Command::ConvertPrecision { doc, precision, linear }, name, t0),
            Intent::NewLayer { name, width, height, offset_x, offset_y, opacity, blend, fill } => {
                let at = self.new_layer_position();
                let name = if name.is_empty() { format!("Layer {}", m.layers.len() + 1) } else { name };
                let (size, offset) = (Size { w: width, h: height }, Point { x: offset_x, y: offset_y });
                sync(Command::NewLayer { doc, name, at, size, offset, opacity, blend, fill })
            }
            Intent::MergeVisibleWith { merge, discard_invisible, active_group_only } => {
                self.host().edit("Merge Visible Layers", Command::MergeVisibleLayers { doc, merge, discard_invisible, active_group_only });
            }
            Intent::ShowOnlyLayer(layer) => {
                let Some(target) = m.layers.iter().find(|l| l.id == layer) else { return };
                // `gimp_item_toggle_exclusive_visible`: its groups and itself are shown; visible siblings are hidden, and
                // if there are none, every sibling comes back.
                let siblings: Vec<_> = m.layers.iter().filter(|l| l.id != layer && l.parent == target.parent && !l.floating && !l.flags.lock_visibility).collect();
                let hide = siblings.iter().any(|l| l.visible);
                let mut shown = vec![layer];
                let mut parent = target.parent;
                while let Some(id) = parent {
                    shown.push(id);
                    parent = m.layers.iter().find(|l| l.id == id).and_then(|l| l.parent);
                }
                let show = |id: LayerId, on: bool| Command::SetLayer { doc, layer: id, patch: LayerPatch { visible: Some(on), ..Default::default() } };
                let mut commands: Vec<Command> = shown.iter().map(|&id| show(id, true)).collect();
                commands.extend(siblings.iter().filter(|l| l.visible == hide).map(|l| show(l.id, !hide)));
                self.host().edit_many("Set Item Exclusive Visibility", commands);
            }
            Intent::SetChannelLock { channel, pixels, position } => self.host().edit("Lock/Unlock Channel", Command::SetChannelLock { doc, channel, pixels, position }),
            Intent::UseSrgbProfile(on) => sync(Command::SetUseSrgbProfile { doc, on }),
            Intent::SaveColorProfile(path) => self.save_color_profile(path),
            Intent::SelectColormapEntry(i) => self.edit_model(|m| m.colormap_entry = Some(i)),
            Intent::SetColormapEntry | Intent::AddColormapEntry | Intent::DeleteColormapEntry => {
                use gimp_engine::command::ColormapChange;
                let c = self.host().foreground();
                let color = [byte(c.r), byte(c.g), byte(c.b)];
                let (label, change) = match (intent, m.colormap_entry) {
                    (Intent::AddColormapEntry, _) => ("Add Color to Colormap", ColormapChange::Add(color)),
                    (Intent::SetColormapEntry, Some(index)) => ("Change Colormap entry", ColormapChange::Set { index, color }),
                    (Intent::DeleteColormapEntry, Some(index)) => ("Delete Colormap entry", ColormapChange::Delete(index)),
                    _ => return self.fail("No colormap entry is selected".to_owned()),
                };
                self.host().edit(label, Command::EditColormap { doc, change });
            }
            Intent::FlattenImage => {
                let background = self.host().background();
                self.host().edit("Flatten Image", Command::FlattenImage { doc, background });
            }
            Intent::RaiseLayer | Intent::LowerLayer | Intent::LayerToTop | Intent::LayerToBottom => {
                let Some(layer) = active else { return };
                // Layers only move among their siblings (the layers in the same group).
                let Some(me) = m.layers.iter().find(|l| l.id == layer) else { return };
                let siblings: Vec<LayerId> = m.layers.iter().filter(|l| l.parent == me.parent).map(|l| l.id).collect();
                let Some(i) = siblings.iter().position(|&id| id == layer) else { return };
                let last = siblings.len() - 1;
                let to = match intent {
                    Intent::RaiseLayer if i > 0 => LayerPosition::Above(siblings[i - 1]),
                    Intent::LowerLayer if i < last => LayerPosition::Below(siblings[i + 1]),
                    Intent::LayerToTop if i > 0 => LayerPosition::Above(siblings[0]),
                    Intent::LayerToBottom if i < last => LayerPosition::Below(siblings[last]),
                    _ => return, // already as far as it goes
                };
                self.host().edit("Move Layer", Command::MoveLayer { doc, layer, to });
            }
            Intent::AlphaToSelection(op) => {
                let Some(layer) = active else { return };
                self.host().edit("Alpha to Selection", Command::Select { doc, op, shape: SelectionShape::FromLayerAlpha(layer) });
            }
            Intent::AddLayerMask(init, invert) => {
                let Some(layer) = active else { return };
                sync(Command::SetLayerMask { doc, layer, mask: Some(init), invert })
            }
            Intent::ApplyLayerMask => {
                let Some(layer) = active else { return };
                sync(Command::ApplyLayerMask { doc, layer })
            }
            Intent::DeleteLayerMask => {
                let Some(layer) = active else { return };
                sync(Command::SetLayerMask { doc, layer, mask: None, invert: false })
            }
            Intent::MaskFromPath { path, feather } => {
                let Some(layer) = active else { return };
                sync(Command::SetVectorMask { doc, layer, path, feather })
            }
            Intent::ToggleMask(flag) => {
                let Some(l) = m.layers.iter().find(|l| l.active) else { return };
                let layer = l.id;
                let (show, edit, apply) = match flag {
                    MaskFlag::Show => (Some(!l.mask_show), None, None),
                    MaskFlag::Edit => (None, Some(!l.mask_edit), None),
                    MaskFlag::Disable => (None, None, Some(!l.mask_apply)),
                };
                sync(Command::SetMaskState { doc, layer, show, edit, apply })
            }
            Intent::SelectEditTarget { layer, mask } => {
                let has_mask = m.layers.iter().any(|l| l.id == layer && l.has_mask);
                let result = s.engine.execute(Command::SetActiveLayer { doc, layer }).and_then(|_| {
                    if has_mask {
                        s.engine.execute(Command::SetMaskState { doc, layer, show: None, edit: Some(mask), apply: None })
                    } else {
                        Ok(Default::default())
                    }
                });
                match result {
                    Ok(_) => self.sync_done(name, t0),
                    Err(e) => self.fail(e),
                }
            }
            Intent::SaveToChannel => self.host().edit("Selection to Channel", Command::SaveSelectionToChannel { doc }),
            Intent::ChannelToSelection(channel, op) => self.host().edit("Channel to Selection", Command::Select { doc, op, shape: SelectionShape::FromChannel(channel) }),
            Intent::RenameChannel(channel, name) => self.host().edit("Rename Channel", Command::RenameChannel { doc, channel, name }),
            Intent::DuplicateChannel(channel) => self.host().edit("Duplicate Channel", Command::DuplicateChannel { doc, channel }),
            Intent::DeleteChannel(channel) => self.host().edit("Delete Channel", Command::DeleteChannel { doc, channel }),
            Intent::AddSamplePoint { x, y } => self.host().edit("Add Sample Point", Command::AddSamplePoint { doc, x, y }),
            Intent::RemoveSamplePoint(id) => self.host().edit("Remove Sample Point", Command::RemoveSamplePoint { doc, id }),
            Intent::MoveSamplePoint(id, x, y) => self.host().edit("Move Sample Point", Command::MoveSamplePoint { doc, id, x, y }),
            Intent::SetSamplePointMode(id, mode) => self.host().edit("Change Sample Point Mode", Command::SetSamplePointMode { doc, id, mode }),
            Intent::SelectByColorAt { x, y, op } => {
                let Some(layer) = active else { return };
                let options = gimp_engine::command::WandOptions { contiguous: false, ..Default::default() };
                self.host().edit("Select by Color", Command::Select { doc, op, shape: SelectionShape::Wand { layer, at: gimp_engine::Point { x, y }, options } });
            }
            Intent::DistortSelection { threshold, spread, granularity, smooth, smooth_h, smooth_v } => {
                // The script draws its noise from `msrg-rand`; the seed comes from the clock.
                let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
                self.host().edit("Distort Selection", Command::DistortSelection { doc, threshold, spread, granularity, smooth, smooth_h, smooth_v, seed })
            }
            Intent::SelectionToPath(options) => self.host().edit("Selection to Path", Command::SelectionToPath { doc, options }),
            Intent::SelectGradient(name) => {
                let Some(g) = resources::gradient(&name) else { return };
                self.host().set_gradient(Some(g));
                self.edit_model(|m| m.gradient = name);
            }
            Intent::SelectPalette(name) => {
                if resources::palette(&name).is_some() {
                    self.edit_model(|m| (m.palette, m.palette_color) = (name, None));
                }
            }
            Intent::DuplicateBrush => self.duplicate_brush(&m.brush_name),
            Intent::DeleteBrush => self.delete_brush(&m.brush_name),
            Intent::ImportResource(ref path) if is_brush_file(path) => self.import_brush(path),
            Intent::ImportResource(ref path) => match resources::import(path) {
                Ok(resources::Imported::Pattern(name)) => self.dispatch(Intent::SelectPattern(name)),
                Ok(resources::Imported::Gradient(name)) => self.dispatch(Intent::SelectGradient(name)),
                Ok(resources::Imported::Palette(name)) => self.dispatch(Intent::SelectPalette(name)),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::DuplicatePalette => match resources::duplicate_palette(&m.palette) {
                Ok(name) => self.dispatch(Intent::SelectPalette(name)),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::SortPalette(channel, ascending) => match resources::sort_palette(&m.palette, channel, ascending) {
                Ok(name) => {
                    self.dispatch(Intent::SelectPalette(name));
                    self.edit_model(|m| m.palette_serial += 1);
                }
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::PaletteToGradient { repeating } => match resources::palette_to_gradient(&m.palette, repeating) {
                Ok(name) => self.dispatch(Intent::SelectGradient(name)),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::OffsetPalette(amount) => match resources::offset_palette(&m.palette, amount) {
                Ok(name) => {
                    self.dispatch(Intent::SelectPalette(name));
                    self.edit_model(|m| m.palette_serial += 1);
                }
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::DuplicateGradient => match resources::duplicate_gradient(&m.gradient) {
                Ok(name) => self.dispatch(Intent::SelectGradient(name)),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::DeleteGradient => match resources::delete_gradient(&m.gradient) {
                Ok(()) => self.dispatch(Intent::SelectGradient(resources::DEFAULT_GRADIENT.into())),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::RenameGradient(ref new) => match resources::rename_gradient(&m.gradient, new) {
                Ok(()) => self.dispatch(Intent::SelectGradient(new.trim().to_owned())),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::DeletePattern => match resources::delete_pattern(&m.pattern) {
                Ok(()) => self.dispatch(Intent::SelectPattern(resources::DEFAULT_PATTERN.into())),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::SelectPaletteColor(i) => self.edit_model(|m| m.palette_color = Some(i)),
            Intent::RemovePaletteColor | Intent::ReplacePaletteColor => {
                let (name, selected) = self.edit_palette_target();
                let result = match selected {
                    None => Err("No colour is selected".to_owned()),
                    Some(i) if matches!(intent, Intent::RemovePaletteColor) => resources::remove_palette_color(&name, i),
                    Some(i) => {
                        let c = self.host().foreground();
                        resources::set_palette_color(&name, i, [byte(c.r), byte(c.g), byte(c.b)])
                    }
                };
                let removed = matches!(intent, Intent::RemovePaletteColor);
                self.edit_model(|m| match result {
                    Ok(()) => {
                        m.palette_serial += 1;
                        if removed {
                            m.palette_color = None;
                        }
                    }
                    Err(e) => m.message = Some(e),
                });
            }
            Intent::DuplicatePattern => {
                let result = resources::duplicate_pattern(&m.pattern);
                match result {
                    Ok(name) => self.dispatch(Intent::SelectPattern(name)),
                    Err(e) => self.edit_model(|m| m.message = Some(e)),
                }
            }
            Intent::RenamePattern(new) => match resources::rename_pattern(&m.pattern, &new) {
                Ok(()) => self.dispatch(Intent::SelectPattern(new.trim().to_owned())),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::RenamePaletteColor(new) => {
                let (name, index) = self.edit_palette_target();
                let result = index.ok_or_else(|| "No colour is selected".to_owned()).and_then(|i| resources::set_palette_color_name(&name, i, &new));
                self.edit_model(|m| match result {
                    Ok(()) => m.palette_serial += 1,
                    Err(e) => m.message = Some(e),
                });
            }
            Intent::SetPaletteColumns(columns) => {
                let (name, _) = self.edit_palette_target();
                let result = resources::set_palette_columns(&name, columns);
                self.edit_model(|m| match result {
                    Ok(()) => m.palette_serial += 1,
                    Err(e) => m.message = Some(e),
                });
            }
            Intent::RenamePalette(new) => {
                let (name, _) = self.edit_palette_target();
                let result = resources::rename_palette(&name, &new);
                self.edit_model(|m| match result {
                    Ok(()) => (m.palette, m.palette_serial) = (new.trim().to_owned(), m.palette_serial + 1),
                    Err(e) => m.message = Some(e),
                });
            }
            Intent::DeletePalette => {
                let (name, _) = self.edit_palette_target();
                let result = resources::delete_palette(&name);
                self.edit_model(|m| match result {
                    Ok(()) => (m.palette, m.palette_color, m.palette_serial) = (resources::DEFAULT_PALETTE.into(), None, m.palette_serial + 1),
                    Err(e) => m.message = Some(e),
                });
            }
            Intent::PaletteFromImage { colors, interval, selection_only } => {
                let made = self.palette_from_image(colors, interval, selection_only);
                self.finish_palette_import(made);
            }
            Intent::PaletteFromGradient { colors } => {
                let made = resources::gradient(&m.gradient).ok_or_else(|| "There is no such gradient".to_owned()).map(|g| {
                    // One lock at a time: two `host()` guards in one statement deadlock.
                    let fg = self.host().foreground();
                    let bg = self.host().background();
                    palette_formats::from_gradient(&m.gradient, &g, fg, bg, colors)
                });
                self.finish_palette_import(made);
            }
            Intent::NewPalette => match resources::new_palette() {
                Ok(name) => self.edit_model(|m| (m.palette, m.palette_color) = (name, None)),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::AddForegroundToPalette => {
                let color = self.host().foreground();
                self.add_to_palette(color);
            }
            Intent::SelectPattern(name) => {
                let Some(p) = resources::pattern(&name) else { return };
                self.host().set_pattern(Some(p));
                self.edit_model(|m| m.pattern = name);
            }
            Intent::SelectFont(name) => {
                self.host().set_font(&name);
                self.edit_model(|m| m.font = name);
                self.restyle_text();
            }
            Intent::SetLayerText(text) => {
                let Some(base) = m.layers.iter().find(|l| l.active).and_then(|l| l.text.clone()) else { return };
                if base.text != text {
                    // The characters typed or kept take their styles along (see `text_markup`).
                    let mut markup = text_markup::after_edit(&base.text, base.markup.as_deref(), &text);
                    let pending = std::mem::take(&mut *self.0.pending_text_style.lock().unwrap());
                    let (lo, inserted) = text_markup::inserted_range(&base.text, &text);
                    if inserted > 0 {
                        for change in pending {
                            if let Some(m) = text_markup::apply(&text, markup.as_deref(), lo, lo + inserted, change) {
                                markup = m;
                            }
                        }
                    }
                    self.set_text(TextParams { text, markup, ..(*base).clone() });
                }
            }
            Intent::StyleLayerText(from, to, change) => {
                let Some(base) = m.layers.iter().find(|l| l.active).and_then(|l| l.text.clone()) else { return };
                if let Some(markup) = text_markup::apply(&base.text, base.markup.as_deref(), from, to, change) {
                    self.set_text(TextParams { markup, ..(*base).clone() });
                }
            }
            Intent::PendingTextStyle(change) => {
                use text_markup::StyleChange as C;
                let mut p = self.0.pending_text_style.lock().unwrap();
                // A toggle pressed twice is off again; a colour replaces the colour.
                let same = |a: &C, b: &C| a == b || matches!((a, b), (C::Color(_), C::Color(_)));
                match p.iter().position(|c| same(c, &change)) {
                    Some(i) if !matches!(change, C::Color(_) | C::Bigger | C::Smaller) => {
                        p.remove(i);
                    }
                    Some(i) if matches!(change, C::Color(_)) => p[i] = change,
                    _ => p.push(change),
                }
            }
            Intent::FillWithPattern => {
                let Some(layer) = active else { return };
                let Some(pattern) = resources::pattern(&m.pattern) else { return };
                let fill = Command::PatternFill { doc, layer, at: None, also: Vec::new(), pattern, opacity: 1.0, options: Default::default(), mode: Default::default(), border: None };
                self.host().edit("Fill with Pattern", fill);
            }
            Intent::PathToSelection(path, op) => self.host().edit("Path to Selection", Command::Select { doc, op, shape: SelectionShape::FromPath(path) }),
            Intent::SelectPath(path) => sync(Command::SetActivePath { doc, path }),
            Intent::SetPathVisible(path, visible) => self.host().edit("Path Visibility", Command::SetPathVisible { doc, path, visible }),
            Intent::SetItemColorTag(item, tag) => self.host().edit("Set Item Color Tag", Command::SetItemColorTag { doc, item, tag }),
            Intent::RefreshBrushes => self.refresh_brushes(),
            Intent::RenamePath(path, name) => self.host().edit("Rename Path", Command::RenamePath { doc, path, name }),
            Intent::DuplicatePath(path) => self.host().edit("Duplicate Path", Command::DuplicatePath { doc, path }),
            Intent::DeletePath(path) => self.host().edit("Delete Path", Command::DeletePath { doc, path }),
            Intent::LayerFromChannel(channel) => self.host().edit("Drop New Layer", Command::LayerFromChannel { doc, channel }),
            Intent::DropColor(color) => {
                let before = self.host().foreground();
                self.host().set_foreground(color);
                drop(m);
                self.dispatch(Intent::FillWithColor { foreground: true });
                self.host().set_foreground(before);
            }
            Intent::DropPattern(name) => {
                let before = std::mem::replace(&mut self.0.model.lock().unwrap().pattern, name);
                drop(m);
                self.dispatch(Intent::FillWithPattern);
                self.0.model.lock().unwrap().pattern = before;
            }
            Intent::NewChannel => self.host().edit("New Channel", Command::NewChannel { doc }),
            Intent::MoveChannel(channel, by) => self.host().edit("Move Channel", Command::MoveChannel { doc, channel, by }),
            Intent::NewPath => self.host().edit("New Path", Command::AddPath { doc, name: "Path".into(), strokes: Vec::new() }),
            Intent::MovePath(path, by) => self.host().edit("Move Path", Command::MovePath { doc, path, by }),
            Intent::MergeVisiblePaths => self.host().edit("Merge Visible Paths", Command::MergeVisiblePaths { doc }),
            // GIMP's import dialog starts with both "merge" and "scale to fit" off.
            Intent::ImportPaths(ref svg) => {
                // GIMP 的匯入路徑對話框選項 `path-import-merge` / `path-import-scale`(預設都關),放在偏好設定。
                let on = |key: &str| prefs::get(key).is_some_and(|v| v == "true");
                self.host().edit("Import Paths", Command::ImportPaths { doc, svg: svg.clone(), merge: on("path-import-merge"), scale: on("path-import-scale") })
            }
            Intent::FillPath(path) => {
                let Some(layer) = active else { return };
                let color = self.host().foreground();
                self.host().edit("Fill Path", Command::FillPath { doc, layer, path, color });
            }
            Intent::StrokeWithPaint(source) => {
                let Some(layer) = active else { return };
                let (fg, o) = {
                    let h = self.host();
                    (h.foreground(), h.options(&tool::ToolId::new(tool::builtin::paint::PAINTBRUSH)).cloned().unwrap_or_default())
                };
                let brush = tool::builtin::paint::stroke_brush(&o, fg);
                self.host().edit("Stroke", Command::StrokeWithBrush { doc, layer, source, brush });
            }
            Intent::StrokePath(path, width, style) => {
                let Some(layer) = active else { return };
                let color = self.host().foreground();
                self.host().edit("Stroke Path", Command::StrokePath { doc, layer, path, width, color, style });
            }
            Intent::MaskToSelection(op) => {
                let Some(layer) = active else { return };
                self.host().edit("Mask to Selection", Command::Select { doc, op, shape: SelectionShape::FromLayerMask(layer) });
            }
            Intent::SelectChannel(channel) => sync(Command::SetActiveChannel { doc, channel }),
            Intent::SetChannelProps { channel, visible, color, show_masked } => self.host().edit("Edit Channel Attributes", Command::SetChannelProps { doc, channel, visible, color, show_masked }),
            Intent::ToggleQuickMask => self.host().edit("Toggle Quick Mask", Command::SetQuickMask { doc, enabled: !m.quick_mask }),
            Intent::SetQuickMaskInverted(inverted) => self.host().edit("Configure Quick Mask", Command::SetQuickMaskInverted { doc, inverted }),
            Intent::SetQuickMaskColor(color) => {
                self.edit_model(|m| m.quick_mask_color = Some(color));
                self.host().edit("Configure Quick Mask", Command::SetQuickMaskColor { doc, color });
            }
            // With a channel as the edit target, filling and clearing paint the channel like they paint a mask.
            Intent::FillWithColor { foreground } if m.channels.iter().any(|c| c.active) => {
                let Some(channel) = m.channels.iter().find(|c| c.active).map(|c| c.id) else { return };
                let c = if foreground { self.host().foreground() } else { self.host().background() };
                let value = ((0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b).clamp(0.0, 1.0) * c.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                sync(Command::FillChannel { doc, channel, value })
            }
            Intent::Clear if m.channels.iter().any(|c| c.active) => {
                let Some(channel) = m.channels.iter().find(|c| c.active).map(|c| c.id) else { return };
                sync(Command::FillChannel { doc, channel, value: 0 })
            }
            // With the mask as the edit target, filling and clearing paint the mask: the colour's luminance, 0 for Clear.
            Intent::FillWithColor { foreground } if m.layers.iter().any(|l| l.active && l.has_mask && l.mask_edit) => {
                let Some(layer) = active else { return };
                let c = if foreground { self.host().foreground() } else { self.host().background() };
                // `gimp_drawable_edit_fill` on a mask: the colour converted to grey (Rec. 709 luminance of the stored values).
                let value = ((0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b).clamp(0.0, 1.0) * c.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                sync(Command::FillMask { doc, layer, value })
            }
            Intent::Clear if m.layers.iter().any(|l| l.active && l.has_mask && l.mask_edit) => {
                let Some(layer) = active else { return };
                sync(Command::FillMask { doc, layer, value: 0 })
            }
            Intent::FillWithColor { foreground } => {
                let Some(layer) = active else { return };
                let color = if foreground { self.host().foreground() } else { self.host().background() };
                let label = if foreground { "Fill with Foreground Color" } else { "Fill with Background Color" };
                // GIMP fills with Normal mode, so a colour with alpha composites like a brush stroke does.
                let fill = Command::BucketFill { doc, layer, at: None, also: Vec::new(), color, opacity: 1.0, options: Default::default(), mode: Default::default(), border: None };
                self.host().edit(label, fill);
            }
            Intent::FillSelectionOutline => {
                let Some(layer) = active else { return };
                let color = self.host().foreground();
                self.host().edit("Fill Selection Outline", Command::FillSelectionOutline { doc, layer, color });
            }
            Intent::Copy => {
                let Some(layer) = active else { return };
                sync(Command::Copy { doc, layer })
            }
            Intent::CopyVisible => sync(Command::CopyVisible { doc }),
            Intent::CopyNamed { name, cut, visible } => {
                let layer = if visible { None } else { active };
                if !visible && layer.is_none() {
                    return;
                }
                match s.engine.execute(Command::CopyNamed { doc, layer, name }) {
                    Ok(_) if cut => self.dispatch(Intent::Clear),
                    Ok(_) => {}
                    Err(e) => self.fail(&e.to_string()),
                }
            }
            Intent::PasteNamed { name, floating } => sync(Command::PasteNamed { doc, name, floating, in_place: false }),
            Intent::PasteNamedInPlace(name) => sync(Command::PasteNamed { doc, name, floating: false, in_place: true }),
            Intent::PasteNamedInto(name) => sync(Command::PasteNamedInto { doc, name, in_place: false }),
            Intent::MergePalette(other) => match resources::merge_palettes(&m.palette, &other) {
                Ok(name) => {
                    self.dispatch(Intent::SelectPalette(name));
                    self.edit_model(|m| m.palette_serial += 1);
                }
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::AddBackgroundToPalette => {
                let color = self.host().background();
                self.add_to_palette(color);
            }
            Intent::AddColormapBackground => {
                use gimp_engine::command::ColormapChange;
                let c = self.host().background();
                self.host().edit("Add Color to Colormap", Command::EditColormap { doc, change: ColormapChange::Add([byte(c.r), byte(c.g), byte(c.b)]) });
            }
            Intent::SelectColormapColor => {
                let Some(layer) = active else { return };
                let Some(&color) = m.colormap_entry.and_then(|i| m.colormap.get(i)) else { return self.fail("No colormap entry is selected".to_owned()) };
                let Some(at) = self.find_pixel(doc, layer, color) else { return self.fail("The layer does not use this colour".to_owned()) };
                let options = gimp_engine::command::WandOptions { contiguous: false, threshold: 0.0, ..Default::default() };
                self.host().edit("Select by Colormap entry", Command::Select { doc, op: gimp_engine::command::SelectionOp::Replace, shape: SelectionShape::Wand { layer, at, options } });
            }
            Intent::NewGradient => match resources::new_gradient() {
                Ok(name) => self.dispatch(Intent::SelectGradient(name)),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::Cut => {
                let Some(layer) = active else { return };
                match s.engine.execute(Command::Copy { doc, layer }) {
                    Ok(_) => self.dispatch(Intent::Clear),
                    Err(e) => self.fail(e),
                }
            }
            Intent::Paste { floating, in_place } => sync(Command::Paste { doc, floating, in_place }),
            Intent::PasteInto => sync(Command::PasteInto { doc, in_place: false }),
            Intent::PasteIntoInPlace => sync(Command::PasteInto { doc, in_place: true }),
            Intent::PasteInView { floating, view } => sync(Command::PasteInView { doc, floating, view }),
            Intent::StrongUndo | Intent::StrongRedo => {
                let redo = matches!(intent, Intent::StrongRedo);
                if let Some(state) = strong_target(&m.history, m.history_initial, m.history_current, redo) {
                    self.host().goto_history(state);
                }
            }
            Intent::FillSelectionOutlineBackground => {
                let Some(layer) = active else { return };
                let color = self.host().background();
                self.host().edit("Fill Selection Outline", Command::FillSelectionOutline { doc, layer, color });
            }
            Intent::SwapColormapEntries(a, b) => {
                use gimp_engine::command::ColormapChange;
                let mut order: Vec<usize> = (0..m.colormap.len()).collect();
                if a.max(b) >= order.len() {
                    return self.fail("No colormap entry is selected".to_owned());
                }
                order.swap(a, b);
                self.host().edit("Swap Colormap entries", Command::EditColormap { doc, change: ColormapChange::Reorder(order) });
            }
            Intent::SetPathLock { path, strokes, position, visibility } => self.host().edit("Lock/Unlock Path", Command::SetPathLock { doc, path, strokes, position, visibility }),
            Intent::Clear => {
                let Some(layer) = active else { return };
                // `gimp_drawable_edit_clear`: transparent with an alpha channel, the background colour without one.
                if m.layers.iter().any(|l| l.id == layer && !l.has_alpha) {
                    let color = self.host().background();
                    let fill = Command::BucketFill { doc, layer, at: None, also: Vec::new(), color, opacity: 1.0, options: Default::default(), mode: Default::default(), border: None };
                    return self.host().edit("Clear", fill);
                }
                let color = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
                self.host().edit("Clear", Command::Fill { doc, layer, color });
            }
            Intent::StrokeSelection { width, style } => {
                let Some(layer) = active else { return };
                let color = self.host().foreground();
                self.host().edit("Stroke Selection", Command::StrokeSelection { doc, layer, width, color, style });
            }
            Intent::AddAlphaChannel => {
                let Some(layer) = active else { return };
                self.host().edit("Add Alpha Channel", Command::AddAlphaChannel { doc, layer });
            }
            Intent::RemoveAlphaChannel => {
                let Some(layer) = active else { return };
                self.host().edit("Remove Alpha Channel", Command::RemoveAlphaChannel { doc, layer });
            }
            Intent::ResizeLayer { width, height, offset_x, offset_y } => {
                let Some(layer) = active else { return };
                let (size, offset) = (Size { w: width, h: height }, Point { x: offset_x, y: offset_y });
                self.host().edit("Resize Layer", Command::ResizeLayer { doc, layer, size, offset, fill: None });
            }
            Intent::ScaleImage { width, height, interpolation } => {
                let size = Size { w: width, h: height };
                self.start_task("Scaling image", Command::ScaleImage { doc, size, interpolation }, name, t0);
            }
            Intent::ScaleLayer { width, height, interpolation } => {
                let Some(layer) = active else { return };
                let size = Size { w: width, h: height };
                self.start_task("Scaling layer", Command::ScaleLayer { doc, layer, size, interpolation }, name, t0);
            }
            Intent::LayersToImageSize => {
                let Some(row) = m.layers.iter().find(|l| l.active) else { return };
                let (w, h) = self.image_size();
                self.host().edit("Layer to Image Size", Command::ResizeLayer { doc, layer: row.id, size: Size { w, h }, offset: row.offset, fill: None });
            }
            // `layers_crop_to_selection`: every selected layer takes the selection's bounds.
            Intent::LayersToSelection => {
                let Some(r) = m.selection_bounds else { return self.fail("Cannot crop because the current selection is empty") };
                let commands: Vec<Command> = m
                    .layers
                    .iter()
                    .filter(|l| l.selected || l.active)
                    .map(|l| Command::ResizeLayer { doc, layer: l.id, size: Size { w: r.w, h: r.h }, offset: Point { x: l.offset.x - r.x, y: l.offset.y - r.y }, fill: None })
                    .collect();
                self.host().edit_many("Crop Layer to Selection", commands);
            }
            Intent::FitCanvasToLayers => {
                // `gimp_image_resize_to_layers`: the union of every layer's bounds (hidden ones too).
                let bounds = m.layers.iter().filter(|l| !l.floating).map(|l| (l.offset.x, l.offset.y, l.offset.x + l.size.w as i32, l.offset.y + l.size.h as i32)).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)));
                if let Some((x0, y0, x1, y1)) = bounds {
                    let rect = gimp_engine::Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
                    self.host().edit("Resize Image", Command::Crop { doc, rect, delete_pixels: false });
                }
            }
            Intent::FitCanvasToSelection => {
                // No selection: GIMP does nothing (`gimp_item_bounds` of an empty mask fails).
                if let Some(rect) = m.selection_bounds {
                    self.host().edit("Resize Image", Command::Crop { doc, rect, delete_pixels: false });
                }
            }
            Intent::ShowSelection(on) => self.edit_model(|m| m.show_selection = on),
            Intent::OpenAsLayers(path) => {
                let at = active.map_or(LayerPosition::Top, LayerPosition::Above);
                self.host().edit("Open as Layers", Command::ImportLayers { doc, path, at });
            }
            Intent::OpenAsLinkLayer(path) => {
                let at = active.map_or(LayerPosition::Top, LayerPosition::Above);
                self.host().edit("Open as Link Layer", Command::ImportLinkLayer { doc, path, at });
            }
            Intent::ReloadLinkLayer => {
                let commands: Vec<Command> = m.layers.iter().filter(|l| (l.selected || l.active) && l.link).map(|l| Command::ReloadLink { doc, layer: l.id }).collect();
                if commands.is_empty() {
                    return self.fail("No link layer is selected");
                }
                for c in commands {
                    self.host().edit("Reload Linked Layer", c);
                }
            }
            Intent::OffsetLayer { x, y, edge } => {
                let Some(layer) = active else { return };
                if s.task.lock().unwrap().is_some() {
                    self.fail("a task is already running");
                    return;
                }
                // `GimpOffsetType`: 0 fill with the colour (the dialog passes the background), 1 transparent, 2 wrap.
                let (kind, color) = match edge {
                    OffsetEdge::Background => (0, Some(self.host().background())),
                    OffsetEdge::Transparent => (1, None),
                    OffsetEdge::Wrap => (2, None),
                };
                let mut call = ProcedureCall::new("gimp:offset");
                call.args.push(("x".into(), Value::Int(x.into())));
                call.args.push(("y".into(), Value::Int(y.into())));
                call.args.push(("type".into(), Value::Int(kind)));
                if let Some(c) = color {
                    call.args.push(("color".into(), Value::Color(c)));
                }
                self.start_task("Offset", Command::ApplyFilter { doc, layer, filter: call, region: None }, name, t0);
            }
            Intent::CancelTask => {
                if let Some(id) = *s.task.lock().unwrap() {
                    s.engine.cancel(id);
                } else {
                    self.host().cancel_running();
                }
            }
            Intent::SetSimulation { profile, intent, black_point_compensation } => sync(Command::SetSimulation { doc, profile, intent, black_point_compensation }),
            Intent::SetDisplayColor(display) => sync(Command::SetDisplayColor { doc, display }),
            Intent::AssignProfile(profile) => sync(Command::AssignProfile { doc, profile }),
            Intent::ConvertProfile { profile, intent, black_point_compensation } => {
                self.start_task("Converting color profile", Command::ConvertProfile { doc, profile, intent, black_point_compensation }, name, t0);
            }
            Intent::SelectAll => self.queue_select("Select All", SelectionShape::All),
            Intent::SelectNone => self.queue_select("Select None", SelectionShape::None),
            Intent::SelectInvert => self.queue_select("Invert Selection", SelectionShape::Invert),
            Intent::FeatherSelection => {
                let radius = self.model().select_radius as f32;
                self.queue_select("Feather Selection", SelectionShape::Feather { radius });
            }
            Intent::GrowSelection => {
                let radius = self.model().select_radius;
                self.queue_select("Grow Selection", SelectionShape::Grow { radius });
            }
            Intent::ShrinkSelection => {
                let radius = self.model().select_radius;
                self.queue_select("Shrink Selection", SelectionShape::Shrink { radius });
            }
            Intent::BorderSelection => {
                let m = self.model();
                let shape = SelectionShape::Border { radius: m.select_radius, style: m.border_style, edge_lock: m.border_edge_lock };
                self.queue_select("Border Selection", shape);
            }
            Intent::SharpenSelection => self.queue_select("Sharpen Selection", SelectionShape::Sharpen),
            Intent::RemoveHoles => self.queue_select("Remove Holes", SelectionShape::RemoveHoles),
            Intent::SetBorderStyle(v) => self.edit_model(|m| m.border_style = v),
            Intent::SetBorderEdgeLock(v) => self.edit_model(|m| m.border_edge_lock = v),
            Intent::MergeVisibleLayers => {
                let merge = gimp_engine::command::MergeType::default();
                self.host().edit("Merge Visible Layers", Command::MergeVisibleLayers { doc, merge, discard_invisible: false, active_group_only: true });
            }
            Intent::FloatSelection => {
                let Some(layer) = active else { return };
                self.host().edit("Float Selection", Command::FloatSelection { doc, layer });
            }
            Intent::CopyFloatSelection => {
                let Some(layer) = active else { return };
                self.host().edit("Float Selection", Command::CopyFloatSelection { doc, layer });
            }
            Intent::NewFromVisible => self.host().edit("New from Visible", Command::NewLayerFromVisible { doc }),
            Intent::CropLayerToContent => {
                let Some(layer) = active else { return };
                self.host().edit("Crop Layer to Content", Command::CropLayerToContent { doc, layer });
            }
            Intent::SelectAdjacentLayer(step) => {
                // `action_select_object`: among the layers beside the active one (the list runs top to bottom).
                let Some(current) = m.layers.iter().find(|l| l.active) else { return };
                let siblings: Vec<LayerId> = m.layers.iter().filter(|l| l.parent == current.parent).map(|l| l.id).collect();
                let Some(at) = siblings.iter().position(|&id| id == current.id) else { return };
                let to = match step {
                    LayerStep::Previous => at.saturating_sub(1),
                    LayerStep::Next => (at + 1).min(siblings.len() - 1),
                    LayerStep::Top => 0,
                    LayerStep::Bottom => siblings.len() - 1,
                };
                if to != at {
                    self.select_layers(siblings[to], vec![siblings[to]]);
                }
            }
            Intent::AnchorFloating => self.host().edit("Anchor Floating Selection", Command::AnchorFloating { doc }),
            Intent::CancelFloating => self.host().edit("Cancel Floating Selection", Command::CancelFloating { doc }),
            Intent::FloatingToLayer => self.host().edit("Floating Selection to Layer", Command::FloatingToLayer { doc }),
            Intent::SetSelectRadius(v) => self.edit_model(|m| m.select_radius = v.clamp(1, 500)),
            Intent::PickBrush(name) => self.pick_brush(&name),
            Intent::SetMirror(m) => self.set_mirror(m),
            Intent::AddGuide { orientation, position } => self.add_guide(orientation, position),
            Intent::AddGuidePercent { orientation, percent } => {
                let (w, h) = self.image_size();
                let size = if orientation == gimp_engine::Orientation::Horizontal { h } else { w };
                self.add_guide(orientation, (size as f64 * percent / 100.0) as i32)
            }
            Intent::GuidesFromSelection => self.guides_from_selection(),
            Intent::RemoveAllGuides => {
                let doc = self.0.doc;
                let cmds: Vec<Command> = self.model().guides.iter().map(|g| Command::RemoveGuide { doc, guide: g.id }).collect();
                self.run_guides("Remove Guides", cmds);
            }
            Intent::SnapToGuides(on) => self.set_snap(|m| m.snap_to_guides = on),
            Intent::SnapToGrid(on) => self.set_snap(|m| m.snap_to_grid = on),
            Intent::SnapToCanvas(on) => self.set_snap(|m| m.snap_to_canvas = on),
            Intent::SnapToPath(on) => self.set_snap(|m| m.snap_to_path = on),
            Intent::SnapToBbox(on) => self.set_snap(|m| m.snap_to_bbox = on),
            Intent::SnapToEquidistance(on) => self.set_snap(|m| m.snap_to_equidistance = on),
            Intent::ShowGrid(on) => self.edit_model(|m| m.show_grid = on),
            Intent::ShowAll(on) => self.edit_model(|m| m.show_all = on),
            Intent::SetGrid(grid) => sync(Command::SetGrid { doc, grid }),
            Intent::SetResolution(resolution, unit) => sync(Command::SetResolution { doc, resolution, unit }),
            Intent::SetImageComment(comment) => sync(Command::SetImageComment { doc, comment }),
            Intent::ShowGuides(show) => {
                self.host().set_hide_guides(!show);
                self.edit_model(|m| m.hide_guides = !show);
            }
            Intent::SetBlurRadius(v) => self.edit_model(|m| m.blur_radius = v.clamp(1.0, 100.0)),
        }
        self.refresh();
    }

    /// Call once per rendered frame with the revision whose tiles were just handed to the GPU path, and the
    /// instant that pull started. An async op may be visible in a pull before its event is drained, so a pull
    /// that sees a newer revision than the one at dispatch counts as the commit moment.
    pub fn presented(&self, revision: u64, pull_started: Instant) {
        let now = Instant::now();
        let mut mt = self.0.metrics.lock().unwrap();
        let mut i = 0;
        while i < mt.pending.len() {
            let p = &mt.pending[i];
            let committed = match p.committed {
                Some((r, t)) => Some((r, t.min(pull_started))),
                None if p.is_async && revision > p.base_rev => Some((revision, pull_started)),
                None => None,
            };
            match committed {
                Some((r, t_commit)) if r <= revision => {
                    let p = mt.pending.remove(i);
                    record_sample(&mut mt.done, OpResult {
                        name: p.name,
                        engine_ms: t_commit.duration_since(p.t0).as_secs_f32() * 1000.0,
                        to_screen_ms: now.duration_since(t_commit).as_secs_f32() * 1000.0,
                    });
                }
                _ => i += 1,
            }
        }
    }
    /// Call once per rendered frame to record frame-time statistics.
    pub fn frame_tick(&self) {
        let now = Instant::now();
        let mut mt = self.0.metrics.lock().unwrap();
        mt.first_frame.get_or_insert(now);
        if let Some(prev) = mt.last_frame {
            let dt = now.duration_since(prev).as_secs_f32() * 1000.0;
            if mt.busy {
                record_sample(&mut mt.busy_frames, dt)
            } else {
                record_sample(&mut mt.idle_frames, dt)
            }
        }
        mt.last_frame = Some(now);
    }

    pub fn report(&self, title: &str) -> String {
        self.0.metrics.lock().unwrap().report(title)
    }

    /// What is displayed, in image coordinates: the canvas, and with Show All also the visible layers
    /// (`gimp_image_get_bounding_box`).
    pub fn display_bounds(&self) -> Rect {
        let (w, h) = self.image_size();
        let m = self.0.model.lock().unwrap();
        let (mut x0, mut y0, mut x1, mut y1) = (0, 0, w as i32, h as i32);
        if m.show_all {
            for l in m.layers.iter().filter(|l| l.visible) {
                (x0, y0) = (x0.min(l.offset.x), y0.min(l.offset.y));
                (x1, y1) = (x1.max(l.offset.x + l.size.w as i32), y1.max(l.offset.y + l.size.h as i32));
            }
            // 尚未套用的變形也要看得到;透視把角點拉到很遠時,限制在影像大小的兩倍以內。
            if let Some(r) = self.0.engine.transform_preview_extent(self.0.doc) {
                (x0, y0) = (x0.min(r.x.max(-2 * w as i32)), y0.min(r.y.max(-2 * h as i32)));
                (x1, y1) = (x1.max((r.x + r.w as i32).min(3 * w as i32)), y1.max((r.y + r.h as i32).min(3 * h as i32)));
            }
        }
        Rect { x: x0, y: y0, w: (x1 - x0) as u32, h: (y1 - y0) as u32 }
    }

    /// Pulls display tiles; the engine only resends tiles whose version differs from `known`. `region` and the tile
    /// keys are relative to the top left of `bounds`.
    fn render(&self, bounds: Option<Rect>, level: u8, region: Rect, known: &[TileVersion], progressive: bool) -> gimp_engine::Result<gimp_engine::render::RenderBatch> {
        let request = RenderRequest {
                doc: self.0.doc,
                level,
                region,
                output: ColorSpace::SRGB,
                format: DisplayFormat::Bgra8,
                prefer_gpu: false,
                // Show an open stroke while it is being drawn; identical to the committed view when no transaction is open.
                include_pending: true,
        };
        match bounds {
            Some(bounds) => self.0.engine.render_bounds(bounds, &request, known),
            None if progressive => self.0.engine.interactive_tiles(&request, known),
            None => self.0.engine.render_tiles(&request, known),
        }
    }
}

// ───────────────────────────── tile source ─────────────────────────────

#[derive(Clone)]
pub struct Tile {
    pub key: DisplayTileKey,
    pub width: u32,
    pub height: u32,
    pub version: u64,
    /// BGRA8, premultiplied alpha.
    pub data: Arc<[u8]>,
}

pub struct Frame {
    pub level: u8,
    /// Image coordinates of tile (0, 0); not (0, 0) only with Show All.
    pub origin: (i32, i32),
    pub revision: u64,
    /// Tiles whose version changed (new or modified): upload these.
    pub changed: Vec<Tile>,
    /// Keys of every tile covering the viewport (changed + unchanged): draw these.
    pub visible: Vec<DisplayTileKey>,
    /// When this pull started (pass to [`Session::presented`]).
    pub pulled_at: Instant,
}

/// One per consumer (UI thread or render thread). Remembers which tile versions the consumer already holds.
#[derive(Default)]
pub struct TileSource {
    progressive: bool,
    known: HashMap<DisplayTileKey, u64>,
}

impl TileSource {
    pub fn forget(&mut self, key: &DisplayTileKey) {
        self.known.remove(key);
    }

    /// `vp` maps image px -> view px (device pixels); `view` is the view size in the same unit.
    pub fn pull(&mut self, s: &Session, vp: &Viewport, view: (f32, f32)) -> Option<Frame> {
        let level = vp.mip_level(s.max_level()) as u8;
        let (iw, ih) = s.image_size();
        let bounds = s.display_bounds();
        // Only what reaches outside the canvas needs its own composite.
        let expanded = (bounds != Rect { x: 0, y: 0, w: iw, h: ih }).then_some(bounds);
        let (ox, oy) = (bounds.x as f32, bounds.y as f32);
        let (x0, y0) = vp.screen_to_image(0.0, 0.0);
        let (x1, y1) = vp.screen_to_image(view.0, view.1);
        let (x0, y0) = ((x0 - ox).floor().max(0.0), (y0 - oy).floor().max(0.0));
        let (x1, y1) = ((x1 - ox).ceil().min(bounds.w as f32), (y1 - oy).ceil().min(bounds.h as f32));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let region = Rect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32);
        let known: Vec<TileVersion> = self.known.iter().map(|(k, v)| TileVersion { key: *k, version: *v }).collect();
        let t0 = Instant::now();
        let batch = s.render(expanded, level, region, &known, self.progressive).ok()?;
        if !batch.tiles.is_empty() {
            let mut mt = s.0.metrics.lock().unwrap();
            let ms = t0.elapsed().as_secs_f32() * 1000.0;
            record_sample(&mut mt.pulls, (ms, batch.tiles.len()));
            if verbose_metrics() {
                let at = mt.first_frame.map_or(0.0, |f| f.elapsed().as_secs_f32());
                mt.timeline.push(format!("t={at:5.2}s level {level} rev {} tiles {:3} pull {ms:7.1} ms", batch.revision.0, batch.tiles.len()));
            }
        }
        let level = batch.tiles.first().map(|t| t.key.level).or_else(|| batch.unchanged.first().map(|k| k.level)).unwrap_or(level);
        let mut visible: Vec<DisplayTileKey> = batch.unchanged.clone();
        let mut changed = Vec::with_capacity(batch.tiles.len());
        for t in batch.tiles {
            let TilePixels::Cpu(data) = t.pixels else { continue };
            visible.push(t.key);
            self.known.insert(t.key, t.version);
            changed.push(Tile { key: t.key, width: t.width, height: t.height, version: t.version, data });
        }
        Some(Frame { level, origin: (bounds.x, bounds.y), revision: batch.revision.0, changed, visible, pulled_at: t0 })
    }
}

// ───────────────────────────── tile worker ─────────────────────────────

/// Pulls tiles on a background thread so a slow composite never blocks the UI / render loop.
/// The consumer sets the current view and polls for finished frames; it keeps drawing whatever it already holds meanwhile.
pub struct TileWorker {
    shared: Arc<WorkerShared>,
}

struct WorkerShared {
    request: Mutex<Option<(Viewport, (f32, f32))>>,
    results: Mutex<Vec<Frame>>,
    forget: Mutex<Vec<DisplayTileKey>>,
    stop: std::sync::atomic::AtomicBool,
    wake: std::sync::Condvar,
}

impl TileWorker {
    pub fn spawn(session: Session) -> Self {
        let shared = Arc::new(WorkerShared {
            request: Mutex::new(None),
            results: Mutex::new(Vec::new()),
            forget: Mutex::new(Vec::new()),
            stop: std::sync::atomic::AtomicBool::new(false),
            wake: std::sync::Condvar::new(),
        });
        let weak = Arc::downgrade(&shared);
        session.on_activity(move || {
            if let Some(w) = weak.upgrade() {
                w.wake.notify_one();
            }
        });
        let w = shared.clone();
        std::thread::Builder::new()
            .name("tile-worker".into())
            .spawn(move || {
                let mut src = TileSource { progressive: true, ..Default::default() };
                let mut last_sent: Option<(u8, u64, HashSet<DisplayTileKey>)> = None;
                while !w.stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let req = {
                        let g = w.request.lock().unwrap();
                        let (g, _) = w.wake.wait_timeout(g, std::time::Duration::from_millis(4)).unwrap();
                        *g
                    };
                    for k in w.forget.lock().unwrap().drain(..) {
                        src.forget(&k);
                    }
                    let Some((vp, view)) = req else { continue };
                    if let Some(frame) = src.pull(&session, &vp, view) {
                        // Only publish when there is something to upload, or what the consumer draws changed: level,
                        // revision, or which tiles are visible (all of them may already be uploaded).
                        let key = (frame.level, frame.revision, frame.visible.iter().copied().collect());
                        if !frame.changed.is_empty() || last_sent.as_ref() != Some(&key) {
                            last_sent = Some(key);
                            w.results.lock().unwrap().push(frame);
                        }
                    }
                }
            })
            .expect("spawn tile worker");
        Self { shared }
    }

    /// Tell the worker what is on screen now. Cheap; call every frame.
    pub fn set_view(&self, vp: Viewport, view: (f32, f32)) {
        *self.shared.request.lock().unwrap() = Some((vp, view));
        self.shared.wake.notify_one();
    }

    /// The consumer dropped these tiles (e.g. evicted their textures); the worker must resend them if needed again.
    pub fn forget(&self, keys: impl IntoIterator<Item = DisplayTileKey>) {
        self.shared.forget.lock().unwrap().extend(keys);
    }

    /// Frames finished since the last call, oldest first.
    pub fn poll(&self) -> Vec<Frame> {
        std::mem::take(&mut *self.shared.results.lock().unwrap())
    }
}

impl Drop for TileWorker {
    fn drop(&mut self) {
        self.shared.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.shared.wake.notify_all();
    }
}
// ───────────────────────────── scenario ─────────────────────────────

/// Deterministic scripted interaction. Times are seconds since the scenario started.
pub struct Scenario {
    steps: Vec<(f32, Step)>,
    next: usize,
    pub duration: f32,
    pan: (f32, f32),
}

#[derive(Clone)]
enum Step {
    Do(Intent),
    /// A paint stroke through the active tool framework, as pointer events in image coordinates.
    Stroke(Vec<(f32, f32)>),
}

/// Press, move through every point, release: the raw points with a 24 px brush, one undo step.
fn paint_stroke(s: &Session, points: &[(f32, f32)]) {
    let (Some(first), Some(last)) = (points.first(), points.last()) else { return };
    s.set_tool(&tool::ToolId::new(tool::builtin::paint::PAINTBRUSH));
    s.set_tool_option("size", Value::Float(24.0));
    s.set_tool_option("stabilizer", Value::String(tool::builtin::options::stabilizer_name(StabilizerKind::Raw).into()));
    let at = |p: &(f32, f32), i: usize| tool::RawPointer::mouse(p.0, p.1, i as u64 * 8000);
    s.measure_commit("paint-stroke", || {
        s.pointer_down(&at(first, 0), tool::Button::Primary);
        for (i, p) in points.iter().enumerate().skip(1) {
            s.pointer_moved(&at(p, i));
        }
        s.pointer_up(&at(last, points.len()), tool::Button::Primary);
    });
}

impl Scenario {
    pub fn new(s: &Session) -> Self {
        let m = s.model();
        let find = |name: &str| m.layers.iter().find(|l| l.name == name).expect("layer").id;
        let (sketch, overlay) = (find("Sketch"), find("Overlay"));
        let (iw, ih) = s.image_size();
        let (fw, fh) = (iw as f32, ih as f32);
        let zigzag: Vec<(f32, f32)> = (0..300)
            .map(|i| {
                let t = i as f32 / 299.0;
                (fw * (0.08 + 0.84 * t), fh * (0.5 + 0.35 * (t * 25.0).sin()))
            })
            .collect();
        let steps = vec![
            (0.5, Step::Do(Intent::SelectLayer(sketch))),
            (1.0, Step::Do(Intent::ToggleVisible(overlay))),
            (1.5, Step::Do(Intent::ToggleVisible(overlay))),
            (2.0, Step::Do(Intent::SetOpacity(overlay, 0.8))),
            (2.5, Step::Stroke(zigzag)),
            (3.5, Step::Do(Intent::Blur)),
            (7.0, Step::Do(Intent::Undo)),
            (7.5, Step::Do(Intent::Redo)),
            (8.0, Step::Do(Intent::AddLayer)),
        ];
        Self { steps, next: 0, duration: 9.5, pan: (0.0, 0.0) }
    }

    /// Dispatches every step that is due at time `t`.
    pub fn run_due(&mut self, t: f32, s: &Session) {
        while self.next < self.steps.len() && self.steps[self.next].0 <= t {
            let step = self.steps[self.next].1.clone();
            self.next += 1;
            match step {
                Step::Do(intent) => s.dispatch(intent),
                Step::Stroke(points) => paint_stroke(s, &points),
            }
        }
    }

    /// Scripted viewport: fit view, except 3.5..6.5 s where it pans at 2x fit zoom (to show smoothness during the blur task).
    pub fn viewport(&mut self, t: f32, s: &Session, view: (f32, f32)) -> Viewport {
        let (iw, ih) = s.image_size();
        let fit = Viewport::fit(iw as f32, ih as f32, view.0, view.1);
        if !(3.5..6.5).contains(&t) {
            return fit;
        }
        let k = (t - 3.5) / 3.0;
        let mut v = fit;
        v.zoom *= 2.0;
        // Pan left-to-right across the image at 2x zoom.
        let span = iw as f32 * v.zoom - view.0;
        v.pan_x = -span * k;
        v.pan_y = (view.1 - ih as f32 * v.zoom) / 2.0;
        self.pan = (v.pan_x, v.pan_y);
        v
    }
}

/// 0..1 的色彩分量 → 8 位元。
fn byte(v: f32) -> u8 {
    (|v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8)(v)
}

fn space_patch(composite: bool, space: Option<gimp_engine::BlendSpace>) -> LayerPatch {
    if composite {
        LayerPatch { composite_space: Some(space), ..Default::default() }
    } else {
        LayerPatch { blend_space: Some(space), ..Default::default() }
    }
}

/// 顏色參數在對話框裡是一個數字:小值是固定選項,其餘是 `PICKED_COLOR` + 0xRRGGBB。
pub const PICKED_COLOR: u32 = 0x0100_0000;

pub fn picked_color(c: Rgba) -> f64 {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (PICKED_COLOR + (byte(c.r) << 16 | byte(c.g) << 8 | byte(c.b))) as f64
}

/// The layer `id` anywhere in the layer tree.
fn find_layer(layers: &[gimp_engine::LayerInfo], id: LayerId) -> Option<&gimp_engine::LayerInfo> {
    layers.iter().find_map(|l| if l.id == id { Some(l) } else { find_layer(&l.children, id) })
}
