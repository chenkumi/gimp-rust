//! 快捷鍵與拖放。

use super::*;

/// What the shortcuts dialog's search field holds.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ShortcutFilter(pub(super) String);

/// Rows the shortcuts dialog lists at once; the search field narrows the rest.
pub(super) const SHORTCUT_ROWS: usize = 100;

/// Edit > Keyboard Shortcuts is showing.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ShortcutsOpen(pub(super) bool);

/// The action whose new key the dialog is waiting for.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ShortcutCapture(pub(super) Option<String>);

/// Bumped when a binding changed, so the dialog shows it.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ShortcutGen(pub(super) u32);

/// A menu item as a bindable action: its path in the menus (`File/Save As…`), whether it needs a document, what it does.
pub(super) struct MenuAction {
    pub(super) path: String,
    pub(super) needs_doc: bool,
    pub(super) run: Rc<dyn Fn()>,
}

/// Every item of the menu bar. The Window menu lists documents and dialogs by name, so it is not bindable.
pub(super) fn menu_actions() -> Vec<MenuAction> {
    fn walk(path: &str, needs_doc: bool, entry: Entry, out: &mut Vec<MenuAction>) {
        match entry {
            Entry::Item(label, run) | Entry::Check(label, _, run) => {
                let path = format!("{path}/{label}");
                if !out.iter().any(|a| a.path == path) {
                    out.push(MenuAction { path, needs_doc, run });
                }
            }
            Entry::NeedsDoc(inner) => walk(path, true, *inner, out),
            Entry::Sub(label, entries) => {
                let path = format!("{path}/{label}");
                entries.into_iter().for_each(|e| walk(&path, needs_doc, e, out));
            }
            Entry::Sep | Entry::Field(..) => {}
        }
    }
    let mut out = Vec::new();
    for (menu, entries) in menus().into_iter().filter(|m| m.0 != "Window") {
        entries.into_iter().for_each(|e| walk(menu, false, e, &mut out));
    }
    out
}

/// GIMP's default keys (`app/actions/*-actions.c`) for the menu items here. Undo, Redo, Invert and Quick Mask are in
/// `default_bindings`' own list. Not aligned: GIMP's Shrink Wrap (Ctrl+J) has no counterpart.
pub(super) const MENU_KEYS: &[(&str, &[&str])] = &[
    ("Help/User Manual", &["F1"]),
    ("File/New…", &["Ctrl+KeyN"]),
    ("File/Open…", &["Ctrl+KeyO"]),
    ("File/Open as layers…", &["Ctrl+Alt+KeyO"]),
    ("File/Save", &["Ctrl+KeyS"]),
    ("File/Save As…", &["Ctrl+Shift+KeyS"]),
    // There is no remembered export target, so both export keys open Export As.
    ("File/Export As…", &["Ctrl+KeyE", "Ctrl+Shift+KeyE"]),
    ("File/Close view", &["Ctrl+KeyW"]),
    ("File/Close all", &["Ctrl+Shift+KeyW"]),
    ("File/Quit", &["Ctrl+KeyQ"]),
    ("Edit/Cut", &["Ctrl+KeyX"]),
    ("Edit/Copy", &["Ctrl+KeyC"]),
    ("Edit/Copy Visible", &["Ctrl+Shift+KeyC"]),
    ("Edit/Paste", &["Ctrl+KeyV"]),
    ("Edit/Paste In Place", &["Ctrl+Alt+KeyV"]),
    ("Edit/Paste as/Paste as New Image", &["Ctrl+Shift+KeyV"]),
    ("Edit/Clear", &["Delete"]),
    ("Edit/Fill/Fill with foreground color", &["Ctrl+Comma"]),
    ("Edit/Fill/Fill with background color", &["Ctrl+Period"]),
    ("Edit/Fill/Fill with pattern", &["Ctrl+Semicolon"]),
    ("Select/All", &["Ctrl+KeyA"]),
    ("Select/None", &["Ctrl+Shift+KeyA"]),
    ("Select/Float/Float", &["Ctrl+Shift+KeyL"]),
    ("Select/From Path", &["Shift+KeyV"]),
    ("View/Zoom/Zoom in", &["Equal", "Shift+Equal", "NumpadAdd"]),
    ("View/Zoom/Zoom out", &["Minus", "NumpadSubtract"]),
    ("View/Zoom/Zoom 100%", &["Digit1", "Numpad1"]),
    ("View/Zoom/2:1 (200%)", &["Digit2", "Numpad2"]),
    ("View/Zoom/4:1 (400%)", &["Digit3", "Numpad3"]),
    ("View/Zoom/8:1 (800%)", &["Digit4", "Numpad4"]),
    ("View/Zoom/16:1 (1600%)", &["Digit5", "Numpad5"]),
    ("View/Zoom/1:2 (50%)", &["Shift+Digit2"]),
    ("View/Zoom/1:4 (25%)", &["Shift+Digit3"]),
    ("View/Zoom/1:8 (12.5%)", &["Shift+Digit4"]),
    ("View/Zoom/1:16 (6.25%)", &["Shift+Digit5"]),
    ("View/Zoom/Center image", &["Shift+KeyJ"]),
    ("View/Zoom/Fit image", &["Ctrl+Shift+KeyJ"]),
    ("View/Zoom/Revert zoom", &["Backquote"]),
    ("View/Flip and Rotate/Reset flip and rotate", &["Shift+Digit1"]),
    ("View/Show/Show selection", &["Ctrl+KeyT"]),
    ("View/Show/Show guides", &["Ctrl+Shift+KeyT"]),
    ("View/Show/Show rulers", &["Ctrl+Shift+KeyR"]),
    ("Layer/New layer", &["Ctrl+Shift+KeyN"]),
    ("Layer/Duplicate layer", &["Ctrl+Shift+KeyD"]),
    ("Image/Duplicate", &["Ctrl+KeyD"]),
    ("Image/Merge visible layers…", &["Ctrl+KeyM"]),
    ("Image/Image Properties…", &["Alt+Enter"]),
    ("Filters/Repeat Last", &["Ctrl+KeyF"]),
    ("Filters/Re-Show Last", &["Ctrl+Shift+KeyF"]),
    ("Layer/Transform/Offset…", &["Ctrl+Shift+KeyO"]),
    ("Layer/Stack/Select top layer", &["Home"]),
    ("Layer/Stack/Select bottom layer", &["End"]),
    ("Layer/Stack/Select previous layer", &["PageUp"]),
    ("Layer/Stack/Select next layer", &["PageDown"]),
];

/// Menu items and submenus that moved (old path, new path): keys the user bound to the old path follow the item.
const MOVED_ITEMS: &[(&str, &str)] = &[
    ("File/Contact Sheet", "File/Create/Contact Sheet"),
    ("Layer/Lock and color tag", "Layer/Attributes/Lock and color tag"),
    ("Layer/Composite mode", "Layer/Attributes/Composite mode"),
    ("Layer/Blend space", "Layer/Attributes/Blend space"),
    ("Layer/Composite space", "Layer/Attributes/Composite space"),
    ("Layer/Select previous layer", "Layer/Stack/Select previous layer"),
    ("Layer/Select next layer", "Layer/Stack/Select next layer"),
    ("File/Screenshot…", "File/Create/Screenshot…"),
    ("Edit/Paste as New Layer", "Edit/Paste as/Paste as New Layer"),
    ("Edit/Paste as New Image", "Edit/Paste as/Paste as New Image"),
    ("Edit/Paste as New Brush…", "Edit/Paste as/Paste as New Brush…"),
    ("Edit/Paste as New Pattern…", "Edit/Paste as/Paste as New Pattern…"),
    ("Edit/Paste Into Selection", "Edit/Paste as/Paste Into Selection"),
    ("Edit/Paste Into Selection In Place", "Edit/Paste as/Paste Into Selection In Place"),
    ("Edit/Fill with foreground color", "Edit/Fill/Fill with foreground color"),
    ("Edit/Fill with background color", "Edit/Fill/Fill with background color"),
    ("Edit/Fill with pattern", "Edit/Fill/Fill with pattern"),
    ("Select/Float", "Select/Float/Float"),
    ("Select/Copy and Float", "Select/Float/Copy and Float"),
    ("Select/Anchor floating selection", "Select/Float/Anchor floating selection"),
    ("Select/Cancel floating selection", "Select/Float/Cancel floating selection"),
    ("Select/Floating selection to layer", "Select/Float/Floating selection to layer"),
    ("View/Zoom in", "View/Zoom/Zoom in"),
    ("View/Zoom out", "View/Zoom/Zoom out"),
    ("View/Fit image", "View/Zoom/Fit image"),
    ("View/Fill window", "View/Zoom/Fill window"),
    ("View/Revert zoom", "View/Zoom/Revert zoom"),
    ("View/Center image", "View/Zoom/Center image"),
    ("View/Zoom 100%", "View/Zoom/Zoom 100%"),
    ("View/Zoom to selection", "View/Zoom/Zoom to selection"),
    ("View/Show selection", "View/Show/Show selection"),
    ("View/Show rulers", "View/Show/Show rulers"),
    ("View/Show menubar", "View/Show/Show menubar"),
    ("View/Show scrollbars", "View/Show/Show scrollbars"),
    ("View/Show statusbar", "View/Show/Show statusbar"),
    ("View/Show guides", "View/Show/Show guides"),
    ("View/Show all", "View/Show/Show all"),
    ("View/Show grid", "View/Show/Show grid"),
    ("View/Show layer boundary", "View/Show/Show layer boundary"),
    ("View/Show canvas boundary", "View/Show/Show canvas boundary"),
    ("View/Show sample points", "View/Show/Show sample points"),
    ("View/Shade unpaintable area", "View/Show/Shade unpaintable area"),
    ("View/Snap to grid", "View/Snap/Snap to grid"),
    ("View/Snap to canvas edges", "View/Snap/Snap to canvas edges"),
    ("View/Snap to active path", "View/Snap/Snap to active path"),
    ("View/Snap to bounding boxes", "View/Snap/Snap to bounding boxes"),
    ("View/Snap to equidistance", "View/Snap/Snap to equidistance"),
    ("View/Snap to guides", "View/Snap/Snap to guides"),
    ("View/Monitor profile…", "View/Color Management/Monitor profile…"),
    ("View/Use the system monitor profile", "View/Color Management/Use the system monitor profile"),
    ("View/Monitor profile: built-in sRGB", "View/Color Management/Monitor profile: built-in sRGB"),
    ("View/Soft-proof profile…", "View/Color Management/Soft-proof profile…"),
    ("View/Color-manage this view", "View/Color Management/Color-manage this view"),
    ("View/Soft-proofing", "View/Color Management/Soft-proofing"),
    ("View/Mark out of gamut colors", "View/Color Management/Mark out of gamut colors"),
    ("View/Clip warning", "View/Color Management/Clip warning"),
    ("View/Display intents…", "View/Color Management/Display intents…"),
    ("Image/Assign color profile…", "Image/Color Management/Assign color profile…"),
    ("Image/Convert color profile…", "Image/Color Management/Convert color profile…"),
    ("Image/Discard color profile", "Image/Color Management/Discard color profile"),
    ("Image/Use sRGB Profile", "Image/Color Management/Use sRGB Profile"),
    ("Image/Save color profile to file…", "Image/Color Management/Save color profile to file…"),
    ("Image/Guides from selection", "Image/Guides/Guides from selection"),
    ("Image/Remove all guides", "Image/Guides/Remove all guides"),
    ("Image/Slice using guides", "Image/Guides/Slice using guides"),
    ("Image/View Metadata…", "Image/Metadata/View Metadata…"),
    ("Image/Edit Metadata…", "Image/Metadata/Edit Metadata…"),
    ("Layer/Offset…", "Layer/Transform/Offset…"),
    ("Layer/Text to Path", "Layer/Text/Text to Path"),
    ("Layer/Text along Path", "Layer/Text/Text along Path"),
    ("Layer/Layer sets…", "Layer/Layer Sets/Layer sets…"),
];

/// Carries the user's keys of moved menu items over to their new paths.
pub fn migrate_shortcuts() {
    for (old, new) in MOVED_ITEMS {
        prefs::rename_binding(&format!("menu:{old}"), &format!("menu:{new}"));
    }
}

/// Actions with no menu item: id, label, default keys (`tools-actions.c`, `context-actions.c`, `layers-actions.c`,
/// `dialogs-actions.c`; Ctrl+PageUp/Down switch image tabs as GTK's notebook does, Windows keeps Alt+Tab for itself).
pub(super) const KEY_ACTIONS: &[(&str, &str, &[&str])] = &[
    ("size-decrease", "Tool size: decrease", &["BracketLeft"]),
    ("size-increase", "Tool size: increase", &["BracketRight"]),
    ("size-decrease-skip", "Tool size: decrease by 10", &["Shift+BracketLeft"]),
    ("size-increase-skip", "Tool size: increase by 10", &["Shift+BracketRight"]),
    ("size-default", "Tool size: default", &["Backslash"]),
    ("opacity-decrease", "Tool opacity: decrease", &["Shift+Comma"]),
    ("opacity-increase", "Tool opacity: increase", &["Shift+Period"]),
    ("opacity-decrease-skip", "Tool opacity: decrease by 10", &["Ctrl+Shift+Comma"]),
    ("opacity-increase-skip", "Tool opacity: increase by 10", &["Ctrl+Shift+Period"]),
    ("swatch-previous", "Foreground: previous palette color", &["Digit9"]),
    ("swatch-next", "Foreground: next palette color", &["Digit0"]),
    ("previous-tool", "Swap to previous tool", &["Shift+KeyX"]),
    ("layer-switch-down", "Switch layers: down", &["Ctrl+Tab"]),
    ("layer-switch-up", "Switch layers: up", &["Ctrl+Shift+Tab"]),
    ("image-next", "Next image", &["Alt+Tab", "Ctrl+PageDown"]),
    ("image-previous", "Previous image", &["Alt+Shift+Tab", "Ctrl+PageUp"]),
    ("hide-docks", "Hide docks", &["Tab"]),
    // 選單列藏起來之後靠這個叫回來。
    ("show-menubar", "Show Menubar", &["Ctrl+Shift+KeyM"]),
    ("show-toolbox", "Show Toolbox", &["Ctrl+KeyB"]),
    ("show-layers", "Show Layers", &["Ctrl+KeyL"]),
    ("show-gradients", "Show Gradients", &["Ctrl+KeyG"]),
    ("show-brushes", "Show Brushes", &["Ctrl+Shift+KeyB"]),
    ("show-patterns", "Show Patterns", &["Ctrl+Shift+KeyP"]),
    ("search-commands", "Search and run a command", &["Slash"]),
    // 以下與 GIMP 相同,預設沒有按鍵;`名稱:參數` 由 `run_parametrized` 解讀。
    ("step:angle:-1", "Tool angle: decrease", &[]),
    ("step:angle:1", "Tool angle: increase", &[]),
    ("step:aspect-ratio:-0.1", "Tool aspect ratio: decrease", &[]),
    ("step:aspect-ratio:0.1", "Tool aspect ratio: increase", &[]),
    ("step:spacing:-0.01", "Tool spacing: decrease", &[]),
    ("step:spacing:0.01", "Tool spacing: increase", &[]),
    ("step:hardness:-0.01", "Tool hardness: decrease", &[]),
    ("step:hardness:0.01", "Tool hardness: increase", &[]),
    ("step:force:-0.01", "Tool force: decrease", &[]),
    ("step:force:0.01", "Tool force: increase", &[]),
    ("pick:brush:-1", "Previous brush", &[]),
    ("pick:brush:1", "Next brush", &[]),
    ("pick:pattern:-1", "Previous pattern", &[]),
    ("pick:pattern:1", "Next pattern", &[]),
    ("pick:gradient:-1", "Previous gradient", &[]),
    ("pick:gradient:1", "Next gradient", &[]),
    ("layer-opacity:-0.01", "Layer opacity: decrease", &[]),
    ("layer-opacity:0.01", "Layer opacity: increase", &[]),
    ("layer-opacity:-0.1", "Layer opacity: decrease by 10", &[]),
    ("layer-opacity:0.1", "Layer opacity: increase by 10", &[]),
    ("layer-mode:-1", "Layer mode: previous", &[]),
    ("layer-mode:1", "Layer mode: next", &[]),
    ("background-swatch:-1", "Background: previous palette color", &[]),
    ("background-swatch:1", "Background: next palette color", &[]),
    ("scroll:1,0", "Scroll canvas left", &[]),
    ("scroll:-1,0", "Scroll canvas right", &[]),
    ("scroll:0,1", "Scroll canvas up", &[]),
    ("scroll:0,-1", "Scroll canvas down", &[]),
];

/// Every rebindable action with its default keys: the ones `run_action` knows, the menu items, then the tools'.
pub(super) fn default_bindings() -> Vec<Binding> {
    let fixed: [(&str, &str, &[&str]); 6] = [
        ("undo", "Undo", &["Ctrl+KeyZ"]),
        ("redo", "Redo", &["Ctrl+KeyY", "Ctrl+Shift+KeyZ"]),
        ("invert-selection", "Invert selection", &["Ctrl+KeyI"]),
        ("quick-mask", "Toggle Quick Mask", &["Shift+KeyQ"]),
        ("swap-colors", "Swap colors", &["KeyX"]),
        ("default-colors", "Default colors", &["KeyD"]),
    ];
    let binding = |id: String, label: String, keys: &[&str]| Binding { id, label, keys: keys.iter().map(|k| (*k).to_owned()).collect() };
    let mut all: Vec<Binding> = fixed.iter().chain(KEY_ACTIONS).map(|&(id, label, keys)| binding(id.to_owned(), label.to_owned(), keys)).collect();
    for a in menu_actions() {
        let keys = MENU_KEYS.iter().find(|k| k.0 == a.path).map_or(&[][..], |k| k.1);
        all.push(binding(format!("menu:{}", a.path), a.path.replace('/', " › "), keys));
    }
    for t in session().tools() {
        let keys = match t.shortcut {
            Some(app_core::tool::Shortcut { key: app_core::tool::Key::Char(c), mods }) if c.is_ascii_alphabetic() => {
                vec![prefs::combo(false, mods.shift, false, &format!("Key{}", c.to_ascii_uppercase()))]
            }
            _ => vec![],
        };
        all.push(Binding { id: format!("tool:{}", t.id.0), label: t.label, keys });
    }
    all
}

/// The action a key press is bound to.
pub(super) fn bound_action(combo: &str) -> Option<String> {
    prefs::bindings(default_bindings()).into_iter().find(|b| b.keys.iter().any(|k| k == combo)).map(|b| b.id)
}

pub(super) fn run_action(id: &str) {
    match id {
        "undo" => dispatch(Intent::Undo),
        "redo" => dispatch(Intent::Redo),
        "invert-selection" => dispatch(Intent::SelectInvert),
        "quick-mask" => dispatch(Intent::ToggleQuickMask),
        "swap-colors" => {
            session().swap_colors();
            refresh_model();
        }
        "default-colors" => {
            session().reset_colors();
            refresh_model();
        }
        "size-decrease" => step_size(Some(-1.0)),
        "size-increase" => step_size(Some(1.0)),
        "size-decrease-skip" => step_size(Some(-10.0)),
        "size-increase-skip" => step_size(Some(10.0)),
        "size-default" => step_size(None),
        "opacity-decrease" => step_opacity(-0.01),
        "opacity-increase" => step_opacity(0.01),
        "opacity-decrease-skip" => step_opacity(-0.1),
        "opacity-increase-skip" => step_opacity(0.1),
        "swatch-previous" => step_swatch(false, -1),
        "swatch-next" => step_swatch(false, 1),
        "previous-tool" => {
            if let Some(t) = PREVIOUS_TOOL.with_borrow(Clone::clone) {
                set_tool(&t);
            }
        }
        "layer-switch-down" => {
            global::<LayerSwitch>().set(LayerSwitch(true));
            select_layer_at(|i, n| (i + 1) % n);
        }
        "layer-switch-up" => {
            global::<LayerSwitch>().set(LayerSwitch(true));
            select_layer_at(|i, n| (i + n - 1) % n);
        }
        "image-next" => step_image(1),
        "image-previous" => step_image(-1),
        "hide-docks" => set_chrome(|c| c.hide_docks = !c.hide_docks),
        "show-menubar" => set_chrome(|c| c.menubar = !c.menubar),
        "show-toolbox" => set_chrome(|c| c.toolbox = true),
        "show-layers" => show_section(2, |c| c.layers = true),
        "show-gradients" => show_section(1024, |c| c.gradients = true),
        "show-brushes" => show_section(32768, |c| c.brushes = true),
        "show-patterns" => show_section(4096, |c| c.patterns = true),
        "search-commands" => open_command_search(),
        _ if run_parametrized(id) => {}
        _ => {
            if let Some(path) = id.strip_prefix("menu:") {
                let found = menu_actions().into_iter().find(|a| a.path == path);
                if let Some(a) = found.filter(|a| !(a.needs_doc && no_document())) {
                    (a.run)();
                }
            } else if let Some(t) = session().tools().into_iter().find(|t| id.strip_prefix("tool:") == Some(t.id.0.as_str())) {
                set_tool(&t.id);
            }
        }
    }
}

thread_local! {
    /// The tool that was active before this one (GIMP's `tool_manager_swap_tools`).
    pub(super) static PREVIOUS_TOOL: RefCell<Option<ToolId>> = const { RefCell::new(None) };
}

/// Ctrl+Tab's list of layers is showing (until Ctrl is released).
#[derive(Clone, Default, PartialEq)]
pub(super) struct LayerSwitch(pub(super) bool);

pub(super) fn layer_switch_popup() -> impl IntoElement {
    when(
        || global::<LayerSwitch>().get().0,
        || {
            let rows = each(
                || model().layers,
                |l: &LayerRow| (l.id, l.name.clone(), l.active),
                |item: ReadSignal<LayerRow>, _: ReadSignal<usize>| {
                    view().px(px(PAD)).h(px(FIELD_H)).flex_row().items_center().bg(move || rgb(if item.get().active { HOVER() } else { PANEL() })).child(raw_text(move || item.get().name).text_color(rgb(TEXT())))
                },
            );
            view().absolute().top(px(80.0)).left(px(80.0)).child(panel().min_w(px(240.0)).child(rows))
        },
    )
}

/// A colour, pattern, channel, path or named buffer dragged onto the canvas (layers carry their `LayerId`).
#[derive(Clone)]
pub(super) struct DragColor(pub(super) [u8; 3]);
#[derive(Clone)]
pub(super) struct DragPattern(pub(super) String);
#[derive(Clone)]
pub(super) struct DragChannel(pub(super) gimp_engine::ChannelId);
#[derive(Clone)]
pub(super) struct DragPath(pub(super) gimp_engine::PathId);
#[derive(Clone)]
pub(super) struct DragBuffer(pub(super) String);

pub(super) fn rgb_bytes(c: u32) -> [u8; 3] {
    let [_, r, g, b] = c.to_be_bytes();
    [r, g, b]
}

pub(super) fn canvas_accepts(v: &nsh_core::DragValue) -> bool {
    !no_document()
        && (v.downcast_ref::<DragColor>().is_some()
            || v.downcast_ref::<DragPattern>().is_some()
            || v.downcast_ref::<DragChannel>().is_some()
            || v.downcast_ref::<DragPath>().is_some()
            || v.downcast_ref::<DragBuffer>().is_some()
            || v.downcast_ref::<gimp_engine::LayerId>().is_some())
}

/// `gimpdisplayshell-dnd.c`: a colour or pattern fills the selection, an item becomes a copy in the image, a buffer is
/// pasted as a new layer.
pub(super) fn drop_on_canvas(v: &nsh_core::DragValue) {
    if let Some(&DragColor(c)) = v.downcast_ref() {
        let [r, g, b] = c.map(|v| v as f32 / 255.0);
        dispatch(Intent::DropColor(gimp_engine::Rgba { r, g, b, a: 1.0 }));
    } else if let Some(DragPattern(name)) = v.downcast_ref() {
        dispatch(Intent::DropPattern(name.clone()));
    } else if let Some(&DragChannel(id)) = v.downcast_ref() {
        dispatch(Intent::LayerFromChannel(id));
    } else if let Some(&DragPath(id)) = v.downcast_ref() {
        dispatch(Intent::DuplicatePath(id));
    } else if let Some(DragBuffer(name)) = v.downcast_ref() {
        dispatch(Intent::PasteNamed { name: name.clone(), floating: false });
    } else if let Some(&id) = v.downcast_ref::<gimp_engine::LayerId>() {
        dispatch(Intent::DuplicateLayer(id));
    }
}

/// The local path of a `file:` URL (percent-encoded UTF-8; `file://host/share` is a network path).
pub(super) fn file_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let mut bytes = Vec::with_capacity(rest.len());
    let mut it = rest.bytes();
    while let Some(b) = it.next() {
        if b == b'%' {
            let hex = [it.next()?, it.next()?];
            bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            bytes.push(b);
        }
    }
    let path = String::from_utf8(bytes).ok()?;
    Some(match path.strip_prefix('/') {
        // "/C:/..." on Windows.
        Some(local) if local.as_bytes().get(1) == Some(&b':') => local.into(),
        Some(_) => path.into(),
        None => format!("//{path}").into(),
    })
}

/// Files dropped from the file manager: onto the canvas they become layers of the image (SVG: paths), anywhere else
/// they open as images (`gimp_display_shell_drop_uri_list`).
pub(super) fn drop_files(uris: &[String], on_canvas: bool) {
    let paths: Vec<_> = uris.iter().filter_map(|u| file_path(u)).collect();
    if !on_canvas || no_document() {
        spawn_detached(open_paths(paths));
        return;
    }
    for path in paths {
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")) {
            match std::fs::read_to_string(&path) {
                Ok(svg) => dispatch(Intent::ImportPaths(svg)),
                Err(e) => global::<FileStatus>().set(FileStatus(format!("Open failed: {}: {e}", path.display()))),
            }
        } else {
            dispatch(Intent::OpenAsLayers(path));
        }
    }
}

thread_local! {
    /// Where the running view or size drag started (view coordinates) and the view's angle there, not yet snapped.
    pub(super) static DRAG_FROM: Cell<Option<((f32, f32), f32)>> = const { Cell::new(None) };
}

/// One step of a view drag: zoom (`gimp_display_shell_scale_drag`, the distance mode), rotate around the middle
/// (`gimp_display_shell_rotate_drag`, 15° steps with Ctrl) or pan.
pub(super) fn view_drag(e: &MouseEvent, ctrl: bool, shift: bool) {
    let drag = global::<Drag>();
    let now = (e.position.x.0, e.position.y.0);
    let Some(last) = drag.get_untracked().0 else {
        DRAG_FROM.set(Some((now, global::<Turn>().get_untracked().0.angle)));
        drag.set(Drag(Some(now)));
        return;
    };
    drag.set(Drag(Some(now)));
    let Some((start, angle)) = DRAG_FROM.get() else { return };
    if shift {
        let size = global::<ViewSize>().get_untracked();
        let bearing = |p: (f32, f32)| (p.1 - size.1 / 2.0).atan2(p.0 - size.0 / 2.0).to_degrees();
        let angle = angle + bearing(now) - bearing(last);
        DRAG_FROM.set(Some((start, angle)));
        let shown = if ctrl { (angle / 15.0).round() * 15.0 } else { angle };
        global::<Turn>().update(|t| t.0.angle = shown.rem_euclid(360.0));
    } else if ctrl {
        let mut v = effective_vp();
        let (x, y) = unturned(start.0, start.1);
        v.zoom_at(x, y, (0.005 * (last.1 - now.1)).exp());
        store_user_vp(v);
    } else {
        let mut v = effective_vp();
        let (from, to) = (unturned(last.0, last.1), unturned(now.0, now.1));
        v.pan_by(to.0 - from.0, to.1 - from.1);
        store_user_vp(v);
    }
}

/// The brush size is the distance from where the drag started, in image pixels.
pub(super) fn size_drag(e: &MouseEvent) {
    let now = (e.position.x.0, e.position.y.0);
    let Some((start, _)) = DRAG_FROM.get() else {
        DRAG_FROM.set(Some((now, 0.0)));
        return;
    };
    let size = ((now.0 - start.0).hypot(now.1 - start.1) / effective_vp().zoom.max(1e-4)).floor().max(1.0);
    if model().has_brush || float_option("size").is_some() {
        set_option("size", gimp_engine::Value::Float(f64::from(size).min(1000.0)));
    }
}

/// The canvas's right-click menu: the menu bar's menus as submenus (GIMP's `<Image>` popup).
pub(super) fn image_popup() -> Vec<nsh_core::element::desktop::MenuItem> {
    fn item(entry: Entry, disabled: bool) -> Option<nsh_core::element::desktop::MenuItem> {
        use nsh_core::element::desktop::MenuItem;
        Some(match entry {
            Entry::Item(label, run) => MenuItem::new(label).disabled(disabled).on_select(move || run()),
            Entry::Check(label, get, run) => MenuItem::new(label).checked(get()).disabled(disabled).on_select(move || run()),
            Entry::Sep => MenuItem::separator(),
            Entry::Sub(label, entries) => MenuItem::submenu(label, entries.into_iter().filter_map(|e| item(e, disabled))),
            Entry::NeedsDoc(inner) => return item(*inner, disabled || no_document()),
            Entry::Field(..) => return None,
        })
    }
    menus().into_iter().map(|(name, entries)| nsh_core::element::desktop::MenuItem::submenu(name, entries.into_iter().filter_map(|e| item(e, false)))).collect()
}

/// The float value of the active tool's option `name`, with its range.
pub(super) fn float_option(name: &str) -> Option<(f64, f64, f64)> {
    model().tool_options.iter().find(|o| o.name == name).and_then(|o| match o.value {
        app_core::OptionValue::Float { value, min, max, .. } => Some((value, min, max)),
        _ => None,
    })
}

/// `tools-size-*`: a step in pixels, or (`None`) back to the option's default. The brush options are kept apart from
/// the other tool options (`Model.brush_size`).
pub(super) fn step_size(by: Option<f64>) {
    let m = model();
    let size = match m.has_brush {
        true => Some((m.brush_size as f64, 1.0, 1000.0)),
        false => float_option("size"),
    };
    let Some((value, min, max)) = size else { return };
    let to = match by {
        Some(by) => (value + by).clamp(min, max),
        None => {
            let found = session().tools().into_iter().find(|t| Some(&t.id) == m.tool_id.as_ref()).and_then(|t| t.options.into_iter().find(|o| o.param.name == "size"));
            match found.and_then(|o| o.param.default) {
                Some(gimp_engine::Value::Float(v)) => v,
                _ => return,
            }
        }
    };
    set_option("size", gimp_engine::Value::Float(to));
}

/// `tools-opacity-*`. A tool that paints with a colour has its opacity in the colour's alpha.
pub(super) fn step_opacity(by: f64) {
    let m = model();
    if uses_color() {
        let a = (m.foreground_alpha as f64 + by).clamp(0.0, 1.0) as f32;
        let [r, g, b] = m.foreground.map(|v| v as f32 / 255.0);
        session().set_color(false, gimp_engine::Rgba { r, g, b, a });
        refresh_model();
    } else if m.has_brush {
        set_option("opacity", gimp_engine::Value::Float((m.brush_opacity as f64 + by).clamp(0.0, 1.0)));
    } else if let Some((value, min, max)) = float_option("opacity") {
        set_option("opacity", gimp_engine::Value::Float((value + by).clamp(min, max)));
    }
}

/// The key actions that carry their argument in the id (`step:angle:-1`, `scroll:1,0`); `false` = not one of them.
pub(super) fn run_parametrized(id: &str) -> bool {
    let Some((kind, rest)) = id.split_once(':') else { return false };
    let number = |s: &str| s.parse::<f64>().unwrap_or(0.0);
    match kind {
        "step" => {
            let Some((name, by)) = rest.split_once(':') else { return false };
            if let Some((value, min, max)) = float_option(name) {
                set_option(name, gimp_engine::Value::Float((value + number(by)).clamp(min, max)));
            }
        }
        "pick" => {
            let Some((name, by)) = rest.split_once(':') else { return false };
            pick_choice(name, number(by) as isize);
        }
        "layer-opacity" => {
            if let Some(l) = active_layer() {
                dispatch(Intent::SetOpacity(l.id, (l.opacity + number(rest) as f32).clamp(0.0, 1.0)));
            }
        }
        "layer-mode" => {
            if let Some(l) = active_layer() {
                let modes: Vec<_> = blends().map(|(m, _)| m).collect();
                let at = modes.iter().position(|m| *m == l.blend).unwrap_or(0);
                let to = at.saturating_add_signed(number(rest) as isize).min(modes.len() - 1);
                dispatch(Intent::SetBlend(l.id, modes[to]));
            }
        }
        "background-swatch" => step_swatch(true, number(rest) as isize),
        "scroll" => {
            let Some((x, y)) = rest.split_once(',') else { return false };
            let mut v = effective_vp();
            let size = global::<ViewSize>().get();
            // 一次捲動可見範圍的十分之一(GIMP 捲軸的 step increment)。
            v.pan_x += number(x) as f32 * size.0 / 10.0;
            v.pan_y += number(y) as f32 * size.1 / 10.0;
            store_vp(v);
        }
        _ => return false,
    }
    true
}

/// `context-brush-previous / next` and the same for patterns and gradients: the neighbour in the current tool's list.
pub(super) fn pick_choice(name: &str, by: isize) {
    let m = model();
    let Some(current) = m.tool_options.iter().find(|o| o.name == name).and_then(|o| match &o.value {
        app_core::OptionValue::Choice { current, .. } => Some(current.clone()),
        _ => None,
    }) else {
        return;
    };
    let tool = session().tools().into_iter().find(|t| Some(&t.id) == m.tool_id.as_ref());
    let Some(app_core::tool::OptionWidget::Choice(choices)) = tool.and_then(|t| t.options.into_iter().find(|o| o.param.name == name)).map(|o| o.widget) else { return };
    let Some(last) = choices.len().checked_sub(1) else { return };
    let at = choices.iter().position(|c| matches!(&c.value, gimp_engine::Value::String(v) if *v == current)).unwrap_or(0);
    set_option(name, choices[at.saturating_add_signed(by).min(last)].value.clone());
}

/// `context-swatch-foreground-previous / next` (and background): the neighbour in the active palette.
pub(super) fn step_swatch(background: bool, by: isize) {
    let Some(palette) = app_core::resources::palette(&model().palette) else { return };
    let Some(last) = palette.colors.len().checked_sub(1) else { return };
    let m = model();
    let (fg, alpha) = if background { (m.background, m.background_alpha) } else { (m.foreground, m.foreground_alpha) };
    let at = palette.colors.iter().position(|c| c.rgb == fg);
    let to = at.map_or(0, |i| i.saturating_add_signed(by).min(last));
    let [r, g, b] = palette.colors[to].rgb.map(|v| v as f32 / 255.0);
    session().set_color(background, gimp_engine::Rgba { r, g, b, a: alpha });
    refresh_model();
}

/// Selects the layer row `pick(active row, rows)` of the layers as listed (top first).
pub(super) fn select_layer_at(pick: impl Fn(usize, usize) -> usize) {
    let layers = model().layers;
    let Some(i) = layers.iter().position(|l| l.active) else { return };
    dispatch(Intent::SelectLayer(layers[pick(i, layers.len())].id));
}

pub(super) fn step_image(by: isize) {
    let n = workspace().len() as isize;
    if n > 1 {
        workspace().activate((workspace().active_index() as isize + by).rem_euclid(n) as usize);
        refresh_model();
    }
}

pub(super) fn show_section(bit: u32, show: fn(&mut Chrome)) {
    set_chrome(show);
    global::<Folded>().update(|f| f.0 &= !bit);
}



/// The physical key; a source that does not say (the headless test engine) gets it from the letter typed.
pub(super) fn key_code(e: &nsh_core::KeyEvent) -> String {
    let mut chars = e.key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if e.code.is_empty() && c.is_ascii_alphabetic() => format!("Key{}", c.to_ascii_uppercase()),
        _ if e.code.is_empty() => match &*e.key {
            "[" | "{" => "BracketLeft".into(),
            "]" | "}" => "BracketRight".into(),
            "\\" => "Backslash".into(),
            "," | "<" => "Comma".into(),
            "." | ">" => "Period".into(),
            key => key.to_string(),
        },
        _ => e.code.to_string(),
    }
}

/// While the shortcuts dialog waits for a key: Esc gives up, Backspace and Delete clear the binding (as GIMP's
/// shortcut editor does), any other bindable key becomes it. A key another action had moves to this one.
pub(super) fn capture_shortcut(e: &nsh_core::KeyEvent) -> bool {
    let Some(id) = global::<ShortcutCapture>().get_untracked().0 else { return false };
    let m = &e.modifiers;
    let code = key_code(e);
    let clear = matches!(code.as_str(), "Backspace" | "Delete");
    if &*e.key != "Escape" {
        if !clear && !prefs::bindable(&code) {
            return true;
        }
        let combo = prefs::combo(m.ctrl || m.cmd, m.shift, m.alt, &code);
        prefs::bind(default_bindings(), &id, (!clear).then_some(combo.as_str()));
        global::<ShortcutGen>().update(|g| g.0 += 1);
    }
    global::<ShortcutCapture>().set(ShortcutCapture(None));
    true
}

pub(super) fn shortcuts_dialog() -> impl IntoElement {
    let close = || {
        global::<ShortcutCapture>().set(ShortcutCapture(None));
        global::<ShortcutsOpen>().set(ShortcutsOpen(false));
    };
    // The panel holds the keyboard while a new key is awaited (the chips do not take the focus).
    let me = nsh_core::element::element_ref();
    // The bindings are read once per change, not per row: listing them builds the menus.
    let shown = || {
        if !global::<ShortcutsOpen>().get().0 {
            return Vec::new();
        }
        let _ = global::<ShortcutGen>().get();
        let filter = global::<ShortcutFilter>().get().0.to_lowercase();
        let all = prefs::bindings(default_bindings()).into_iter();
        all.filter(|b| b.label.to_lowercase().contains(&filter)).take(SHORTCUT_ROWS).map(|b| (b.id, b.label, b.keys)).collect::<Vec<_>>()
    };
    let row = move |item: ReadSignal<(String, String, Vec<String>)>, _: ReadSignal<usize>| {
        let keys = move || {
            let (id, _, keys) = item.get();
            if global::<ShortcutCapture>().get().0.as_deref() == Some(&id) {
                return "Press a key…".to_owned();
            }
            if keys.is_empty() { "—".to_owned() } else { keys.iter().map(|k| prefs::display(k)).collect::<Vec<_>>().join(", ") }
        };
        view()
            .flex_row()
            .justify_between()
            .items_center()
            .gap(px(PAD))
            .child(text(move || item.get().1).text_color(rgb(MUTED())))
            .child(chip(keys, || false, move || {
                global::<ShortcutCapture>().set(ShortcutCapture(Some(item.get_untracked().0)));
                me.focus();
            }))
    };
    let list = view().flex_col().gap(px(GAP)).min_w(px(520.0)).child(each(shown, |r: &(String, String, Vec<String>)| r.clone(), row));
    let search = nsh_core::element::input()
        .label("Search shortcuts")
        .value(|| global::<ShortcutFilter>().get().0)
        .on_change(|t: &str| global::<ShortcutFilter>().set(ShortcutFilter(t.to_owned())))
        .h(px(FIELD_H))
        .px_2()
        .bg(rgb(BTN()))
        .border_1()
        .border_color(rgb(BORDER()));
    let p = panel()
        .element_ref(&me)
        .focusable(true)
        .on_key_down(|e: &nsh_core::KeyEvent| {
            capture_shortcut(e);
        })
        .child(closable_heading(|| "Keyboard Shortcuts".into(), close))
        .child(search)
        .child(scroll().h(px(DIALOG_BODY_MAX)).child(list))
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(GAP))
                .child(chip(|| "Reset all".into(), || false, || {
                    prefs::reset_keys();
                    global::<ShortcutGen>().update(|g| g.0 += 1);
                })),
        );
    overlay(|| global::<ShortcutsOpen>().get().0, "Keyboard Shortcuts", close, p)
}
