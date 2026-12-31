//! 視窗外框:停駐面板的顯示、版面的保存與還原、滾輪、格線設定。

use super::*;

/// View > Show Rulers and Show Statusbar (every document shares them, like GIMP's window-wide settings).
#[derive(Clone, PartialEq)]
pub(super) struct Chrome {
    pub(super) rulers: bool,
    pub(super) statusbar: bool,
    pub(super) menubar: bool,
    pub(super) scrollbars: bool,
    /// Window menu: the toolbox column, the tool options and layers panels, and "Hide Docks" (all three at once).
    pub(super) toolbox: bool,
    pub(super) tool_options: bool,
    pub(super) layers: bool,
    /// Window menu: keep the Channels / Paths sections open even while there is nothing in them.
    pub(super) channels: bool,
    pub(super) paths: bool,
    /// Window menu: the Undo History and Histogram sections (off until asked for).
    pub(super) undo_history: bool,
    pub(super) histogram: bool,
    /// Window menu: the Navigation, Pointer and Sample Points sections (off until asked for).
    pub(super) navigation: bool,
    pub(super) pointer: bool,
    pub(super) sample_points: bool,
    pub(super) selection_editor: bool,
    pub(super) colormap: bool,
    pub(super) brushes: bool,
    pub(super) gradients: bool,
    pub(super) palettes: bool,
    pub(super) patterns: bool,
    pub(super) dynamics: bool,
    pub(super) mypaint_brushes: bool,
    pub(super) fonts: bool,
    pub(super) presets: bool,
    pub(super) document_history: bool,
    pub(super) buffers: bool,
    pub(super) templates: bool,
    pub(super) error_console: bool,
    pub(super) dashboard: bool,
    pub(super) device_status: bool,
    /// Window menu: the Images section (the open documents).
    pub(super) images: bool,
    pub(super) hide_docks: bool,
}

impl Default for Chrome {
    fn default() -> Self {
        Self { rulers: true, statusbar: true, menubar: true, scrollbars: true, toolbox: true, tool_options: true, layers: true, channels: false, paths: false, undo_history: false, histogram: false, navigation: false, pointer: false, sample_points: false, selection_editor: false, colormap: false, brushes: false, gradients: false, palettes: false, patterns: false, dynamics: false, mypaint_brushes: false, fonts: false, presets: false, document_history: false, buffers: false, templates: false, error_console: false, dashboard: false, device_status: false, images: false, hide_docks: false }
    }
}

pub(super) fn docks_shown() -> bool {
    !global::<Chrome>().get().hide_docks
}

/// The panel switches in the order they are saved.
pub(super) fn chrome_flags(c: &mut Chrome) -> [&mut bool; 30] {
    [&mut c.rulers, &mut c.statusbar, &mut c.toolbox, &mut c.tool_options, &mut c.layers, &mut c.channels, &mut c.paths, &mut c.undo_history, &mut c.histogram, &mut c.navigation, &mut c.pointer, &mut c.sample_points, &mut c.selection_editor, &mut c.colormap, &mut c.brushes, &mut c.gradients, &mut c.palettes, &mut c.patterns, &mut c.dynamics, &mut c.mypaint_brushes, &mut c.fonts, &mut c.presets, &mut c.document_history, &mut c.buffers, &mut c.templates, &mut c.error_console, &mut c.dashboard, &mut c.device_status, &mut c.images, &mut c.hide_docks]
}

thread_local! {
    /// Each input device's own tool, colours and options (GIMP's `devicerc`).
    pub(super) static DEVICES: RefCell<std::collections::BTreeMap<&'static str, work_state::State>> = const { RefCell::new(std::collections::BTreeMap::new()) };
}

/// The pointer changed from `from` to `to`: each keeps its own tool.
pub(super) fn switch_device(from: &'static str, to: &'static str) {
    if no_document() {
        return;
    }
    DEVICES.with_borrow_mut(|d| d.insert(from, session().tool_state()));
    let state = DEVICES.with_borrow(|d| d.get(to).cloned()).unwrap_or_else(|| work_state::load(&format!("device.{to}")));
    if !state.is_empty() {
        session().restore_tool_state(&state);
        refresh_model();
    }
}

/// The view toggles of a new image start as they were left.
pub(super) const VIEW_TOGGLES: [(fn(&app_core::Model) -> bool, fn(bool) -> Intent); 10] = [
    (|m| m.show_selection, Intent::ShowSelection),
    (|m| m.show_grid, Intent::ShowGrid),
    (|m| m.snap_to_grid, Intent::SnapToGrid),
    (|m| m.snap_to_canvas, Intent::SnapToCanvas),
    (|m| m.snap_to_path, Intent::SnapToPath),
    (|m| m.snap_to_bbox, Intent::SnapToBbox),
    (|m| m.snap_to_equidistance, Intent::SnapToEquidistance),
    (|m| m.snap_to_guides, Intent::SnapToGuides),
    (|m| m.show_all, Intent::ShowAll),
    (|m| !m.hide_guides, Intent::ShowGuides),
];

pub(super) fn restore_view(s: &Session) {
    let Some(saved) = prefs::get("layout.view") else { return };
    for ((get, set), bit) in VIEW_TOGGLES.iter().zip(saved.chars()) {
        let on = bit == '1';
        if get(&s.model()) != on {
            s.dispatch(set(on));
        }
    }
}

/// What the program remembers between runs: tools, colours, panels, window and view toggles.
pub(super) fn save_work_state() {
    let flag = |b: bool| if b { '1' } else { '0' };
    if !no_document() {
        work_state::save("state", &session().tool_state());
        let m = model();
        prefs::set("layout.view", Some(&VIEW_TOGGLES.iter().map(|t| flag((t.0)(&m))).collect::<String>()));
        DEVICES.with_borrow_mut(|d| {
            d.insert(global::<LastDevice>().get_untracked().0, session().tool_state());
            d.iter().for_each(|(name, state)| work_state::save(&format!("device.{name}"), state));
        });
    }
    let mut chrome = global::<Chrome>().get_untracked();
    // Quitting in fullscreen saves the window's own settings, not the fullscreen ones.
    if global::<ViewShow>().get_untracked().fullscreen {
        let w = OTHER_SHOW.get();
        (chrome.menubar, chrome.statusbar, chrome.rulers, chrome.scrollbars) = (w.menubar, w.statusbar, w.rulers, w.scrollbars);
    }
    prefs::set("layout.chrome", Some(&chrome_flags(&mut chrome).iter().map(|b| flag(**b)).collect::<String>()));
    prefs::set("layout.folded", Some(&global::<Folded>().get_untracked().0.to_string()));
    prefs::set("layout.side-width", Some(&global::<SideWidth>().get_untracked().0.to_string()));
    if let Some(w) = MAIN_WINDOW.with_borrow(|w| w.as_ref().and_then(|w| w.state())) {
        let b = w.placement.bounds;
        let maximized = u8::from(w.placement.mode == nsh_core::desktop::WindowMode::Maximized);
        prefs::set("layout.window", Some(&format!("{},{},{},{},{maximized}", b.origin.x.0, b.origin.y.0, b.size.width.0, b.size.height.0)));
    }
}

pub(super) fn restore_layout() {
    if let Some(saved) = prefs::get("layout.chrome") {
        set_chrome(|c| chrome_flags(c).into_iter().zip(saved.chars()).for_each(|(b, v)| *b = v == '1'));
    }
    if let Some(folded) = prefs::get("layout.folded").and_then(|v| v.parse().ok()) {
        global::<Folded>().set(Folded(folded));
    }
    if let Some(width) = prefs::get("layout.side-width").and_then(|v| v.parse().ok()) {
        global::<SideWidth>().set(SideWidth(width));
    }
}

thread_local! {
    /// The program's window, to read and restore where it was.
    pub(super) static MAIN_WINDOW: RefCell<Option<nsh_core::element::desktop::WindowRef>> = const { RefCell::new(None) };
}

/// Called while the window renders; the first time it goes back to its saved place.
pub(super) fn keep_window() {
    let window = nsh_core::element::desktop::current_window();
    if MAIN_WINDOW.replace(Some(window.clone())).is_some() {
        return;
    }
    let titled = window.clone();
    nsh_core::element::reactive::effect(move || {
        let _ = global::<ShortcutGen>().get();
        let mut attributes = nsh_core::desktop::WindowAttributes::default();
        attributes.title = Some(window_title());
        titled.set(attributes);
    });
    let saved = prefs::get("layout.window").map(|v| v.split(',').filter_map(|n| n.parse::<f32>().ok()).collect::<Vec<_>>());
    if let Some(&[x, y, w, h, maximized]) = saved.as_deref() {
        let mut placement = nsh_core::desktop::WindowPlacement::default();
        placement.bounds = nsh_core::Bounds::new(nsh_core::geometry::point(px(x), px(y)), nsh_core::Size::new(px(w), px(h)));
        if maximized == 1.0 {
            placement.mode = nsh_core::desktop::WindowMode::Maximized;
        }
        window.set_placement(placement);
    }
}

pub(super) fn quit_program() {
    save_work_state();
    nsh_core::element::desktop::quit();
}

pub(super) fn set_chrome(f: impl FnOnce(&mut Chrome)) {
    let mut c = global::<Chrome>().get();
    f(&mut c);
    global::<Chrome>().set(c);
}

#[derive(Debug, PartialEq)]
pub(super) enum WheelAction {
    Zoom(f32),
    /// How far the image moves on screen.
    Pan(f32, f32),
    /// Tool size and opacity steps (GIMP's `controllerrc`: Ctrl+Alt and Alt scroll).
    Size(f64),
    Opacity(f64),
}

/// GIMP's wheel (`gimpdisplayshell-tool-events.c` `GDK_SCROLL`, `gimp_scroll_adjustment_values`,
/// `GIMP_ZOOM_SMOOTH`): Ctrl zooms by 1.1 a notch, otherwise the view scrolls, with Shift swapping the axes. A notch
/// scrolls `min(page / 2, page^(2/3))`; a precision device (touchpad, tablet gestures) scrolls by its own points.
pub(super) fn wheel_action((dx, dy): (f32, f32), precise: bool, control: bool, shift: bool, alt: bool, page: (f32, f32)) -> WheelAction {
    let notch = if precise { 48.0 } else { 3.0 };
    if alt && !shift {
        let up = if dy < 0.0 { 1.0 } else { -1.0 };
        return if control { WheelAction::Size(up) } else { WheelAction::Opacity(up * 0.01) };
    }
    if control {
        let n = dy / notch;
        return WheelAction::Zoom(if n < 0.0 { 1.0 - 0.1 * n } else { 1.0 / (1.0 + 0.1 * n) });
    }
    let (x, y) = if shift { (dy, dx) } else { (dx, dy) };
    let unit = |page: f32| if precise { 1.0 } else { (page / 2.0).min(page.powf(2.0 / 3.0)) / notch };
    WheelAction::Pan(-x * unit(page.0), -y * unit(page.1))
}

/// Window menu: the dockable panels (only the ones this front end has) and "Hide Docks". GIMP also lists the open images here;
/// menus are static, so that list is the Images panel.
pub(super) fn window_entries() -> Vec<Entry> {
    let chrome_check = |label: &str, get: fn(&Chrome) -> bool, flip: fn(&mut Chrome)| check_entry(label, move || get(&global::<Chrome>().get()), move || set_chrome(flip));
    let mut entries = vec![
        chrome_check("Toolbox", |c| c.toolbox, |c| c.toolbox = !c.toolbox),
        chrome_check("Tool Options", |c| c.tool_options, |c| c.tool_options = !c.tool_options),
        chrome_check("Layers", |c| c.layers, |c| c.layers = !c.layers),
        chrome_check("Channels", |c| c.channels, |c| c.channels = !c.channels),
        chrome_check("Paths", |c| c.paths, |c| c.paths = !c.paths),
        chrome_check("Selection Editor", |c| c.selection_editor, |c| c.selection_editor = !c.selection_editor),
        chrome_check("Colormap", |c| c.colormap, |c| c.colormap = !c.colormap),
        chrome_check("Brushes", |c| c.brushes, |c| c.brushes = !c.brushes),
        chrome_check("Gradients", |c| c.gradients, |c| c.gradients = !c.gradients),
        chrome_check("Palettes", |c| c.palettes, |c| c.palettes = !c.palettes),
        chrome_check("Patterns", |c| c.patterns, |c| c.patterns = !c.patterns),
        chrome_check("Fonts", |c| c.fonts, |c| c.fonts = !c.fonts),
        chrome_check("Dynamics", |c| c.dynamics, |c| c.dynamics = !c.dynamics),
        chrome_check("MyPaint Brushes", |c| c.mypaint_brushes, |c| c.mypaint_brushes = !c.mypaint_brushes),
        chrome_check("Tool Presets", |c| c.presets, |c| c.presets = !c.presets),
        chrome_check("Images", |c| c.images, |c| c.images = !c.images),
        chrome_check("Document History", |c| c.document_history, |c| c.document_history = !c.document_history),
        chrome_check("Buffers", |c| c.buffers, |c| c.buffers = !c.buffers),
        chrome_check("Templates", |c| c.templates, |c| c.templates = !c.templates),
        chrome_check("Error Console", |c| c.error_console, |c| c.error_console = !c.error_console),
        chrome_check("Dashboard", |c| c.dashboard, |c| c.dashboard = !c.dashboard),
        chrome_check("Device Status", |c| c.device_status, |c| c.device_status = !c.device_status),
        chrome_check("Navigation", |c| c.navigation, |c| c.navigation = !c.navigation),
        chrome_check("Pointer", |c| c.pointer, |c| c.pointer = !c.pointer),
        chrome_check("Sample Points", |c| c.sample_points, |c| c.sample_points = !c.sample_points),
        chrome_check("Histogram", |c| c.histogram, |c| c.histogram = !c.histogram),
        chrome_check("Undo History", |c| c.undo_history, |c| c.undo_history = !c.undo_history),
        Entry::Sep,
        chrome_check("Hide Docks", |c| c.hide_docks, |c| c.hide_docks = !c.hide_docks),
    ];
    // A development page: every `ui` control in every state.
    if std::env::var_os("CANVAS_GALLERY").is_some() {
        entries.push(Entry::Sep);
        entries.push(entry("UI Gallery", || global::<GalleryOpen>().set(GalleryOpen(true))));
    }
    entries
}

/// The canvas size the fields show: the typed one, or the image's.
pub(super) fn canvas_size(d: &CanvasDraft) -> (i64, i64) {
    let (w, h) = session().image_size();
    (d.w.unwrap_or(w as f64).round() as i64, d.h.unwrap_or(h as f64).round() as i64)
}

/// What the Image > Configure Grid fields hold: `None` until one is edited (the fields then show the image's grid).
#[derive(Clone, Default, PartialEq)]
pub(super) struct GridDraft(pub(super) Option<gimp_engine::Grid>);

pub(super) fn grid_draft() -> gimp_engine::Grid {
    global::<GridDraft>().get().0.unwrap_or_else(|| model().grid)
}

/// What the Image > Guides fields hold (position in pixels, and in percent of the image size).
#[derive(Clone, PartialEq)]
pub(super) struct GuideDraft {
    pub(super) position: f64,
    pub(super) percent: f64,
}

impl Default for GuideDraft {
    fn default() -> Self {
        Self { position: 0.0, percent: 50.0 }
    }
}

#[cfg(test)]
mod wheel_tests {
    use super::{WheelAction, wheel_action};

    #[test]
    fn the_wheel_scrolls_and_control_zooms_like_gimp() {
        let page = (1000.0, 512.0);
        // One notch down (3 lines): the view goes down, so the image moves up by 512^(2/3) = 64.
        let WheelAction::Pan(x, y) = wheel_action((0.0, 3.0), false, false, false, false, page) else { panic!("not a pan") };
        assert!(x == 0.0 && (y + 64.0).abs() < 0.01, "{x} {y}");
        let WheelAction::Pan(x, y) = wheel_action((0.0, 3.0), false, false, true, false, page) else { panic!("not a pan") };
        assert!((x + 100.0).abs() < 0.01 && y == 0.0, "shift scrolls sideways: {x} {y}");
        assert_eq!(wheel_action((10.0, -20.0), true, false, false, false, page), WheelAction::Pan(-10.0, 20.0));
        assert_eq!(wheel_action((0.0, -3.0), false, true, false, false, page), WheelAction::Zoom(1.1));
        assert_eq!(wheel_action((0.0, -3.0), false, true, false, true, page), WheelAction::Size(1.0));
        assert_eq!(wheel_action((0.0, 3.0), false, false, false, true, page), WheelAction::Opacity(-0.01));
    }
}
