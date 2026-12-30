//! 工具箱、滑鼠停駐與各種一次性的介面狀態。

use super::*;

/// Offset dialog: the next drag on the image sets the offset (`gimpoffsettool.c`), with the dialog out of the way.
#[derive(Clone, Default, PartialEq)]
pub(super) struct OffsetDrag(pub(super) bool);

/// The offset shown on the canvas while it is being chosen.
pub(super) fn preview_offset() {
    let (d, i) = (global::<OffsetDraft>().get_untracked(), global::<OffsetOpen>().get_untracked().0.unwrap_or(0));
    // Radio order (wrap, background, transparent) to `GimpOffsetType` (0 colour, 1 transparent, 2 wrap).
    let kind = [2.0, 0.0, 1.0][usize::from(i)];
    session().preview_procedure("Offset", "gimp:offset", Some(vec![("x", d.x), ("y", d.y), ("type", kind)]));
}

pub(super) fn close_offset() {
    session().preview_procedure("Offset", "gimp:offset", None);
    global::<OffsetOpen>().set(OffsetOpen(None));
}

/// What the Layer > Offset fields hold.
#[derive(Clone, Default, PartialEq)]
pub(super) struct OffsetDraft {
    pub(super) x: f64,
    pub(super) y: f64,
}

/// Values typed into the Colors menu fields, by `"<filter>.<parameter>"`; missing keys read as the filter's default.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ColorDraft(pub(super) std::collections::BTreeMap<&'static str, f64>);

/// Zoom of the view in percent (reported by the render thread).
#[derive(Clone, Default, PartialEq)]
pub(super) struct ZoomPct(pub(super) f32);

/// The colour panel edits the background colour instead of the foreground.
#[derive(Clone, Default, PartialEq)]
pub(super) struct EditBg(pub(super) bool);

/// The tool panel shows its Settings tab (instead of Color) when the tool has both.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ShowSettings(pub(super) bool);

/// No document is open (the tab strip is empty).
/// 沒開影像時文件區中央的兩個入口(名稱和「檔案」選單的項目分開,避免重名)。
pub(super) fn empty_state() -> impl IntoElement {
    view()
        .flex_1()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(GAP))
        .child(primary_chip(|| "New image…".into(), open_new_image))
        .child(chip(|| "Open image…".into(), || false, open_files))
}

pub(super) fn no_document() -> bool {
    global::<Tabs>().get().0.is_empty()
}

/// The tools that paint with the colours: their panel has a Color tab next to Settings.
pub(super) fn uses_color() -> bool {
    !global::<Hand>().get().0
        && model().tool_id.as_ref().is_some_and(|t| matches!(t.0.as_str(), paint::PAINTBRUSH | paint::PENCIL | paint::AIRBRUSH | paint::INK | mypaint_tool::MYPAINT | bucket_fill::BUCKET_FILL | gradient::GRADIENT | text_tool::TEXT | color_picker::COLOR_PICKER))
}

/// The tool each toolbox group last showed (index into its tools).
#[derive(Clone, Default, PartialEq)]
pub(super) struct Recent(pub(super) [usize; GROUPS.len()]);

/// 工具列分組改過幾次;工具列依它重建。
#[derive(Clone, Default, PartialEq)]
pub(super) struct ToolboxRev(pub(super) u64);

/// Toolbox groups: one button each, showing the tool used last; the property bar's first slot switches within a group.
pub(super) const GROUPS: [&[&str]; 20] = [
    // Fixed shapes (rectangle, ellipse; later polygon and the like), then the region selects (wand, by colour; later others).
    &[select::RECT_SELECT, select::ELLIPSE_SELECT, free_select::FREE_SELECT, iscissors::ISCISSORS],
    &[select::FUZZY_SELECT, select::BY_COLOR_SELECT, foreground_tool::FOREGROUND_SELECT],
    &[move_tool::MOVE, align_tool::ALIGN],
    &[transform_tool::ROTATE],
    &[transform_tool::SCALE],
    &[flip_tool::FLIP],
    &[warp_tool::WARP, npd_tool::NPOINT_DEFORM, cage_tool::CAGE],
    &[crop_tool::CROP],
    &[paint::PAINTBRUSH, paint::AIRBRUSH, paint::INK, mypaint_tool::MYPAINT],
    &[paint::PENCIL],
    &[paint::ERASER],
    &[clone_tool::CLONE, clone_tool::HEAL, clone_tool::PERSPECTIVE_CLONE, seamless_tool::SEAMLESS_CLONE],
    &[retouch_tool::SMUDGE, retouch_tool::CONVOLVE, retouch_tool::DODGE_BURN],
    &[bucket_fill::BUCKET_FILL, gradient::GRADIENT],
    &[path_tool::PATH],
    &[quad_tool::UNIFIED, quad_tool::SHEAR, quad_tool::PERSPECTIVE, quad_tool::HANDLE, quad_tool::TRANSFORM_3D],
    &[shape_tool::SHAPE],
    &[text_tool::TEXT],
    &[color_picker::COLOR_PICKER],
    &[magnify::MAGNIFY, measure_tool::MEASURE],
];

pub(super) fn tool_icon(id: &str) -> &'static str {
    match id {
        move_tool::MOVE => "move",
        select::RECT_SELECT => "select-rect",
        select::ELLIPSE_SELECT => "select-ellipse",
        free_select::FREE_SELECT => "select-free",
        iscissors::ISCISSORS => "select-scissors",
        select::FUZZY_SELECT => "select-fuzzy",
        select::BY_COLOR_SELECT => "select-color",
        foreground_tool::FOREGROUND_SELECT => "select-foreground",
        transform_tool::ROTATE => "rotate",
        transform_tool::SCALE => "scale",
        flip_tool::FLIP => "flip",
        warp_tool::WARP => "warp",
        npd_tool::NPOINT_DEFORM => "n-point",
        cage_tool::CAGE => "cage",
        crop_tool::CROP => "crop",
        paint::PAINTBRUSH => "brush",
        paint::PENCIL => "pencil",
        mypaint_tool::MYPAINT => "mypaint",
        paint::AIRBRUSH => "airbrush",
        paint::INK => "ink",
        paint::ERASER => "eraser",
        clone_tool::CLONE => "clone",
        clone_tool::HEAL => "heal",
        clone_tool::PERSPECTIVE_CLONE => "perspective-clone",
        seamless_tool::SEAMLESS_CLONE => "seamless-clone",
        align_tool::ALIGN => "align",
        retouch_tool::SMUDGE => "smudge",
        retouch_tool::CONVOLVE => "blur",
        retouch_tool::DODGE_BURN => "dodge",
        bucket_fill::BUCKET_FILL => "bucket",
        gradient::GRADIENT => "gradient",
        path_tool::PATH => "path",
        shape_tool::SHAPE => "shape",
        quad_tool::UNIFIED => "unified",
        quad_tool::SHEAR => "shear",
        quad_tool::PERSPECTIVE => "perspective",
        quad_tool::HANDLE => "handle",
        quad_tool::TRANSFORM_3D => "transform-3d",
        text_tool::TEXT => "text",
        color_picker::COLOR_PICKER => "picker",
        _ => "zoom",
    }
}

/// 使用者的工具排列:扁平順序,加上每個工具是否和前一個同組(GIMP *Preferences > Toolbox* 的分組與順序)。
pub(super) type Toolbox = Vec<(&'static str, bool)>;

pub(super) static TOOLBOX: Mutex<Option<Toolbox>> = Mutex::new(None);

pub(super) fn default_toolbox() -> Toolbox {
    GROUPS.iter().flat_map(|g| g.iter().enumerate().map(|(i, &id)| (id, i > 0))).collect()
}

/// 設定檔的格式:組之間用 `,`,組內用 `|`。不認得的工具丟掉,缺的各自成一組接在後面。
pub(super) fn parse_toolbox(text: &str) -> Toolbox {
    let known = default_toolbox();
    let mut out: Toolbox = Vec::new();
    for group in text.split(',') {
        let mut joined = false;
        for name in group.split('|') {
            if let Some(&(id, _)) = known.iter().find(|k| k.0 == name)
                && !out.iter().any(|o| o.0 == id) {
                    out.push((id, joined));
                    joined = true;
                }
        }
    }
    for (id, _) in known {
        if !out.iter().any(|o| o.0 == id) {
            out.push((id, false));
        }
    }
    out
}

pub(super) fn toolbox() -> Toolbox {
    TOOLBOX.lock().unwrap().get_or_insert_with(|| prefs::get("toolbox").map_or_else(default_toolbox, |t| parse_toolbox(&t))).clone()
}

/// `None` = 回到預設排列。
pub(super) fn set_toolbox(toolbox: Option<Toolbox>) {
    let text = toolbox.as_ref().map(|t| {
        t.iter().enumerate().map(|(i, &(id, joined))| if i == 0 { id.to_owned() } else { format!("{}{id}", if joined { '|' } else { ',' }) }).collect::<String>()
    });
    prefs::set("toolbox", text.as_deref());
    *TOOLBOX.lock().unwrap() = Some(toolbox.unwrap_or_else(default_toolbox));
    // 組的編號變了:各組「最近用的工具」重來。
    global::<Recent>().set(Recent::default());
    global::<ToolboxRev>().set(ToolboxRev(global::<ToolboxRev>().get_untracked().0 + 1));
}

pub(super) fn tool_groups() -> Vec<Vec<&'static str>> {
    if prefs::get("toolbox-groups").is_some_and(|v| v == "false") {
        return toolbox().into_iter().map(|(id, _)| vec![id]).collect();
    }
    let mut groups: Vec<Vec<&'static str>> = Vec::new();
    for (id, joined) in toolbox() {
        match groups.last_mut() {
            Some(g) if joined => g.push(id),
            _ => groups.push(vec![id]),
        }
    }
    groups
}

pub(super) fn group_of(id: &str) -> Option<usize> {
    tool_groups().iter().position(|g| g.contains(&id))
}

pub(super) fn active_group() -> Option<usize> {
    if global::<Hand>().get().0 { return None; }
    model().tool_id.as_ref().and_then(|t| group_of(&t.0))
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct Hand(pub(super) bool);

/// Space is held: the pointer pans.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Panning(pub(super) bool);

#[derive(Clone, Default, PartialEq)]
pub(super) struct Hover(pub(super) Option<[f32; 2]>);
/// 指標移動時 Ctrl 是否按著:仿製與修復此時是在取來源,不受可畫範圍限制。
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct SourcePick(pub(super) bool);

/// 繪圖或填色工具的指標是否停在畫不到的地方(游標換成「禁止」)。
pub(super) fn unpaintable_under_pointer() -> bool {
    use app_core::paintable;
    let Some([x, y]) = global::<Hover>().get().0 else { return false };
    let m = model();
    let Some(guard) = paintable::guard(&m).filter(|g| g.cursor) else { return false };
    let source = m.tool_id.as_ref().is_some_and(|t| matches!(t.0.as_str(), app_core::tool::builtin::clone_tool::CLONE | app_core::tool::builtin::clone_tool::HEAL));
    if global::<Hand>().get().0 || (source && global::<SourcePick>().get().0) {
        return false;
    }
    let outline = m.selection_bounds.is_some().then(|| session().selection_outline_ready());
    let loops = outline.as_ref().map_or(&[][..], |o| &o.loops);
    !paintable::reaches(paintable::target(&m, session().image_size()), loops, effective_vp().screen_to_image(x, y), guard.radius)
}

/// The pointer moved over the canvas with no button down: tools that show something under it (a pending segment) redraw.
pub(super) fn tool_hover(e: &MouseEvent) {
    use app_core::tool::{Mods, RawPointer};
    let vp = effective_vp();
    let raw = RawPointer {
        mods: Mods { shift: e.modifiers.shift, ctrl: e.modifiers.ctrl, alt: e.modifiers.alt },
        image_per_screen: 1.0 / vp.zoom.max(1e-4),
        ..RawPointer::mouse(0.0, 0.0, 0)
    };
    let at = unturned(e.position.x.0, e.position.y.0);
    let (x, y) = vp.screen_to_image(at.0, at.1);
    if session().pointer_hover(&RawPointer { pos: (x, y), screen_pos: (e.page_position.x.0, e.page_position.y.0), ..raw }) {
        refresh_model();
    }
}

/// A sample point the Move tool is dragging: its id and where it is now (image coordinates, pixel centre).
#[derive(Clone, Default, PartialEq)]
pub(super) struct SampleDrag(pub(super) Option<(gimp_engine::SamplePointId, f32, f32)>);

#[derive(Clone, Default, PartialEq)]
pub(super) struct FileStatus(pub(super) String);

/// Files being opened or reverted: how many, and how often the user cancelled. A load that was cancelled runs to its end
/// (the loaders take no interruption) and its result is dropped.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Loading {
    pub(super) count: u32,
    pub(super) cancelled: u32,
}

/// `load_session_with`, or `None` when the user cancelled while it ran.
pub(super) async fn load_cancellable(path: std::path::PathBuf, options: Vec<(String, gimp_engine::Value)>) -> Option<Result<Session, String>> {
    let before = global::<Loading>().get_untracked();
    global::<Loading>().set(Loading { count: before.count + 1, ..before });
    let loaded = load_session_with(path, options).await;
    let after = global::<Loading>().get_untracked();
    global::<Loading>().set(Loading { count: after.count - 1, ..after });
    (after.cancelled == before.cancelled).then_some(loaded)
}

/// Which side panel sections are folded: the layers (mask 2).
#[derive(Clone, Default, PartialEq)]
pub(super) struct Folded(pub(super) u32);

/// The layer groups the layers panel shows collapsed (layer ids).
#[derive(Clone, Default, PartialEq)]
pub(super) struct Collapsed(pub(super) Vec<u64>);

/// The layer rows the panel lists: all rows except those inside a collapsed group.
pub(super) fn visible_layer_rows() -> Vec<LayerRow> {
    let collapsed = global::<Collapsed>().get().0;
    let mut hide_below: Option<u32> = None;
    let mut out = Vec::new();
    for row in model().layers {
        if hide_below.is_some_and(|d| row.depth > d) {
            continue;
        }
        hide_below = if row.group && collapsed.contains(&row.id.0) { Some(row.depth) } else { None };
        out.push(row);
    }
    out
}
