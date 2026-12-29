//! NSH front-end for the shared application layer (`app-core`): toolbox, property bar, layer panel and a GPU-view canvas.
//!
//! The canvas is a GPU view: tiles are pulled from the engine and drawn on NSH's render thread (see `renderer`).
//! The UI thread owns input, the view model and (in scenario mode) the scripted workload.
//!
//! Input: left-drag paints (live preview while dragging, one undo step on release); right-drag pans; wheel zooms at the cursor.
//! Env: `CANVAS_SCENARIO=1` runs the scripted workload, writes `bench-nsh-app.txt`, then exits; `CANVAS_SIZE=WxH`.

mod editors;
mod help;
mod sysstat;
mod icons;
mod panel;
mod renderer;
#[allow(non_snake_case)]
mod theme;
#[cfg(all(windows, target_pointer_width = "64"))]
pub mod print;
mod ui;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use app_core::scripts::{Script, Spyro};
use app_core::color_scales;
use app_core::prefs::{self, Binding};
use app_core::tool::ViewTurn;
use app_core::tool::action::clamp_pan;
use app_core::tool::builtin::magnify::MAGNIFY;
use app_core::tool::builtin::{align_tool, bucket_fill, cage_tool, clone_tool, color_picker, crop_tool, flip_tool, foreground_tool, free_select, iscissors, gradient, magnify, measure_tool, move_tool, mypaint_tool, npd_tool, paint, path_tool, quad_tool, shape_tool, retouch_tool, seamless_tool, select, text_tool, transform_tool, warp_tool};
use app_core::tool::{ToolId, ViewAction};
use app_core::{DropPlace, Intent, LayerLock, LayerRow, Model, Scenario, Session, StabilizerKind, Tab, Viewport, Workspace, image_size_from_env};
use icons::icon;
use nsh_base::{ColorChannel, ColorPickerEvent, ColorSpace, SliderValue, button, color_area, color_field, color_picker as color_picker_widget, color_slider, number_input, popover, slider};
use theme::*;
use ui::*;
// 兩個 glob(NSH 的 prelude 與 `ui`)都有 `text`,指定用會翻譯的那個。
use ui::text;
use nsh_core::element::ImageSrc;
use nsh_core::geometry::{Axis, Bounds, Points};
use nsh_core::file_dialog::FileFilter;
use nsh_core::{JsonValue, element::desktop::window as app_window, prelude::*};
use nsh_gpu::GpuViewExt;
use renderer::CanvasRenderer;
use app_core::work_state;

static WORKSPACE: OnceLock<Workspace> = OnceLock::new();
static STARTUP: OnceLock<Instant> = OnceLock::new();
static INITIAL_OPEN: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());

pub fn start_timing() {
    if std::env::var_os("CANVAS_STARTUP").is_some() {
        STARTUP.get_or_init(Instant::now);
    }
}

pub fn startup_mark(stage: &str) {
    if let Some(start) = STARTUP.get() {
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let memory = sysstat::read().map(|s| format!(", working set {} MiB", s.used >> 20)).unwrap_or_default();
        eprintln!("startup {ms:.1} ms {stage}{memory}");
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    #[test]
    fn deferred_open_loads_the_first_tab() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/1x1.png");
        assert!(workspace().is_empty());
        INITIAL_OPEN.lock().unwrap().push(path);
        let config = nsh_engine::EngineConfig {
            viewport: nsh_core::Size::new(px(1280.0), px(800.0)),
            ..nsh_engine::EngineConfig::new(nsh_testing::windowed_root::<App>())
        };
        let mut app = nsh_testing::Headless::start(config).unwrap();
        app.first_render().unwrap();
        app.wait_for("1x1").unwrap();
        assert_eq!(workspace().len(), 1);
    }
}

/// Why `--open` fell back to the demo document.
static OPEN_ERROR: OnceLock<String> = OnceLock::new();

/// The open documents (tabs), shared by the UI thread and the render thread.
pub fn workspace() -> &'static Workspace {
    WORKSPACE.get_or_init(|| match start_session() {
        Some(s) => {
            prepare_session(&s);
            Workspace::new(s)
        }
        // Start without a document: File > New / Open add the first one.
        None => Workspace::empty(Session::new_blank((1, 1), Default::default(), Default::default(), None, gimp_engine::PixelFormat::RGBA8, gimp_engine::ColorSpace::SRGB, None)),
    })
}

/// The active document's session (a cheap shared handle).
pub fn session() -> Session {
    workspace().active()
}

static USER_BRUSH_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// 使用者筆刷資料夾(設定資料夾裡的 `brushes`);編輯器存的筆刷也寫在這裡。
pub fn set_user_brush_dir(dir: std::path::PathBuf) {
    let _ = USER_BRUSH_DIR.set(dir);
}

/// Brush files: the built-in ones, then `GIMP_RUST_BRUSHES` (else a `brushes` folder next to where the program runs),
/// then the user's folder.
fn prepare_session(s: &Session) {
    apply_display(s);
    // A new tab goes on with the tool in use; the first one with what was saved at the last quit.
    let current = WORKSPACE.get().filter(|w| !w.is_empty()).map(|w| w.active().tool_state());
    s.restore_tool_state(&current.unwrap_or_else(|| work_state::load("state")));
    restore_view(s);
    let dir = std::env::var_os("GIMP_RUST_BRUSHES").map(std::path::PathBuf::from).unwrap_or_else(|| "brushes".into());
    s.load_builtin_brushes();
    if let Some(extra) = folder_pref("folder-brushes") {
        s.load_brush_dir(&extra);
    }
    // 使用者資料夾最後讀:同名的以它為準,之後存檔也寫到它(`brush_dir` 是最後讀的那個)。
    for dir in [Some(&dir), USER_BRUSH_DIR.get()].into_iter().flatten() {
        let n = s.load_brush_dir(dir);
        if n > 0 {
            eprintln!("{n} brushes loaded from {}", dir.display());
        }
    }
}

/// View > color management settings shared by every document (GIMP keeps the profiles in the preferences).
struct DisplayPrefs {
    monitor: Option<Vec<u8>>,
    /// GIMP's `display-profile-from-gdk` (off by default): use the profile the system assigns to the screen.
    system_monitor: bool,
    soft_proof: bool,
    gamut_check: bool,
    clip_warning: bool,
    /// Out of gamut warning colour, sRGB (GIMP's `out-of-gamut-color`).
    alarm: [u8; 3],
    /// Document to monitor (GIMP's `display-rendering-intent`, `display-use-black-point-compensation`). The soft-proofing
    /// profile, intent and compensation belong to each image (`Model::simulation`).
    intent: gimp_engine::RenderingIntent,
    bpc: bool,
    unmanaged: bool,
}

/// Bumped whenever `DISPLAY` changes, so check marks that read it redraw.
#[derive(Clone, Default, PartialEq)]
struct DisplayRev(u64);

fn display_pref<T>(read: impl Fn(&DisplayPrefs) -> T) -> T {
    let _ = global::<DisplayRev>().get();
    read(&DISPLAY.lock().unwrap())
}

static DISPLAY: Mutex<DisplayPrefs> = Mutex::new(DisplayPrefs {
    monitor: None,
    system_monitor: false,
    soft_proof: false,
    gamut_check: false,
    clip_warning: false,
    alarm: gimp_engine::SoftProof { gamut_check: false, alarm: [255, 0, 255] }.alarm,
    intent: gimp_engine::RenderingIntent::RelativeColorimetric,
    bpc: true,
    unmanaged: false,
});

/// The ICC profile Windows assigns to the primary screen (`GetICMProfileW`).
// ponytail: primary screen only, and read again on every change of the display settings.
#[cfg(windows)]
fn system_monitor_profile() -> Option<Vec<u8>> {
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDC(window: isize) -> isize;
        fn ReleaseDC(window: isize, dc: isize) -> i32;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn GetICMProfileW(dc: isize, len: *mut u32, name: *mut u16) -> i32;
    }
    let mut name = [0u16; 1024];
    let mut len = name.len() as u32;
    // SAFETY: the device context is released, and `len` is the size of `name` in characters.
    let found = unsafe {
        let dc = GetDC(0);
        let found = GetICMProfileW(dc, &mut len, name.as_mut_ptr()) != 0;
        ReleaseDC(0, dc);
        found
    };
    let end = name.iter().position(|&c| c == 0)?;
    found.then(|| std::fs::read(std::ffi::OsString::from_wide(&name[..end])).ok()).flatten()
}

#[cfg(not(windows))]
fn system_monitor_profile() -> Option<Vec<u8>> {
    None
}

fn apply_display(s: &Session) {
    let p = DISPLAY.lock().unwrap();
    let soft_proof = p.soft_proof.then_some(gimp_engine::SoftProof { gamut_check: p.gamut_check, alarm: p.alarm });
    s.dispatch(Intent::SetDisplayColor(gimp_engine::DisplayColor { monitor_profile: if p.system_monitor { system_monitor_profile() } else { p.monitor.clone() }, intent: p.intent, black_point_compensation: p.bpc, soft_proof, unmanaged: p.unmanaged, clip_warning: p.clip_warning }));
}

/// 目前的色域警告色(測試用)。
#[doc(hidden)]
pub fn display_alarm() -> [u8; 3] {
    DISPLAY.lock().unwrap().alarm
}

/// Changes the shared display settings, then applies them to every open document.
fn set_display(change: impl FnOnce(&mut DisplayPrefs)) {
    change(&mut DISPLAY.lock().unwrap());
    global::<DisplayRev>().set(DisplayRev(global::<DisplayRev>().get().0 + 1));
    for s in workspace().sessions() {
        apply_display(&s);
    }
    refresh_model();
}

/// Runs `future` on the engine thread without tying it to the current owner. A task made from a menu entry's press
/// handler would end with the menu (an owner disposed as soon as the entry is chosen), so a file dialog's answer
/// would never arrive; this one lives until it finishes.
fn spawn_detached(future: impl std::future::Future<Output = ()> + 'static) {
    let _ = nsh_core::element::create_root(|| spawn(future));
}

/// Picks one ICC profile file and hands its file name and bytes to `then`.
fn pick_profile(title: &'static str, then: impl FnOnce(String, Vec<u8>) + 'static) {
    spawn_detached(async move {
        let picked = FileDialog::new().title(tr(title)).button_label(tr("Select")).filter(FileFilter::new(tr("ICC color profile"), ["icc", "icm"])).open_file().await;
        match picked {
            Ok(Some(path)) => match std::fs::read(&path) {
                Ok(bytes) => then(path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()), bytes),
                Err(e) => global::<FileStatus>().set(FileStatus(format!("Reading the profile failed: {}: {e}", path.display()))),
            },
            Ok(None) => {}
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Choosing the profile failed: {e}"))),
        }
    });
}

/// The arguments that name files: everything that is not an option or an option's value.
fn file_arguments<'a>(mut args: impl Iterator<Item = &'a String>) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    while let Some(a) = args.next() {
        if a == "--open" || a == "--new" {
            args.next();
        } else if !a.starts_with("--") {
            files.push(a.into());
        }
    }
    files
}

/// 單一執行個體(GIMP 預設也是):之後啟動的程式把命令列交給這一個就結束,這裡把檔案打開。
/// `--new-instance` 另開一個(見 `main.rs`)。
fn open_later_launches() {
    spawn_detached(async {
        loop {
            let launch = nsh_core::element::next_second_instance().await;
            // 相對路徑以後啟動那一方的工作目錄為準。
            let cwd = std::path::PathBuf::from(&launch.cwd);
            let paths: Vec<_> = file_arguments(launch.args.iter()).into_iter().map(|p| cwd.join(p)).collect();
            if !paths.is_empty() {
                open_paths(paths).await;
            }
        }
    });
}

/// The document to start on: `--open`, `--new`, or the demo image when a benchmark runs; `None` = no document.
fn start_session() -> Option<Session> {
    {
        let (w, h) = image_size_from_env();
        let t = Instant::now();
        let args: Vec<String> = std::env::args().collect();
        // Plain arguments are files to open (the file manager's "Open with").
        INITIAL_OPEN.lock().unwrap().extend(file_arguments(args.iter().skip(1)));
        if let Some(path) = args.iter().position(|a| a == "--open").and_then(|i| args.get(i + 1)) {
            // Keep benchmark timing and the --new fallback deterministic.
            if std::env::var_os("CANVAS_SCENARIO").is_none() && std::env::var_os("CANVAS_BENCH").is_none() && !args.iter().any(|a| a == "--new") {
                INITIAL_OPEN.lock().unwrap().push(path.into());
                return None;
            }
            match Session::open(path.into()) {
                Ok(s) => return Some(s),
                Err(e) => {
                    eprintln!("cannot open {path}: {e}");
                    let _ = OPEN_ERROR.set(format!("Cannot open {path}: {e}"));
                }
            }
        }
        if let Some(spec) = args.iter().position(|a| a == "--new").and_then(|i| args.get(i + 1)) {
            if let Some((size, res, unit, transparent)) = parse_new_spec(spec) {
                let bg = (!transparent).then_some(gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 });
                return Some(Session::new_blank(size, res, unit, bg, gimp_engine::PixelFormat::RGBA8, gimp_engine::ColorSpace::SRGB, None));
            }
            eprintln!("bad --new value: {spec}");
        }
        // The benchmarks need the demo image.
        if std::env::var_os("CANVAS_SCENARIO").is_none() && std::env::var_os("CANVAS_BENCH").is_none() {
            return None;
        }
        let s = Session::new(w, h);
        eprintln!("session ready in {:.0} ms ({w}x{h})", t.elapsed().as_secs_f32() * 1e3);
        Some(s)
    }
}

/// `WxH@PPI:unit:bg` (File > New starts another window with this): `bg` is `white` or `transparent`.
fn new_spec(size: (u32, u32), res: gimp_engine::Resolution, unit: gimp_engine::Unit, transparent: bool) -> String {
    format!("{}x{}@{}:{}:{}", size.0, size.1, res.x, unit.abbreviation(), if transparent { "transparent" } else { "white" })
}

fn parse_new_spec(spec: &str) -> Option<((u32, u32), gimp_engine::Resolution, gimp_engine::Unit, bool)> {
    let (size, rest) = spec.split_once('@')?;
    let (w, h) = size.split_once('x')?;
    let mut it = rest.split(':');
    let ppi: f64 = it.next()?.parse().ok()?;
    let unit = gimp_engine::Unit::ALL.into_iter().find(|u| Some(u.abbreviation()) == it.next())?;
    let transparent = it.next()? == "transparent";
    let range = gimp_engine::model::MIN_RESOLUTION..=gimp_engine::model::MAX_RESOLUTION;
    if !range.contains(&ppi) {
        return None;
    }
    let (w, h): (u32, u32) = (w.parse().ok()?, h.parse().ok()?);
    (w >= 1 && h >= 1).then_some(((w, h), gimp_engine::Resolution { x: ppi, y: ppi }, unit, transparent))
}

/// Settings > Layout fields: `None` until edited (the fields then show the document's values).
#[derive(Clone, Default, PartialEq)]
struct LayoutDraft {
    w: Option<f64>,
    h: Option<f64>,
    xres: Option<f64>,
    yres: Option<f64>,
    unit: Option<gimp_engine::Unit>,
}

#[derive(Clone, Default, PartialEq)]
struct SettingsOpen(bool);

/// Image > Print Size is showing.
#[derive(Clone, Default, PartialEq)]
struct PrintSizeOpen(bool);

/// Image > Convert color profile: the target profile (name and bytes; `None` = built-in sRGB), intent and black point compensation.
/// The defaults are GIMP's (`image-convert-profile-intent`, `image-convert-profile-black-point-compensation`).
#[derive(Clone, PartialEq)]
struct ConvertDraft {
    profile: Option<(String, Vec<u8>)>,
    intent: gimp_engine::RenderingIntent,
    bpc: bool,
}

impl Default for ConvertDraft {
    fn default() -> Self {
        let (intent, bpc) = conversion_defaults();
        Self { profile: None, intent, bpc }
    }
}

#[derive(Clone, Default, PartialEq)]
struct ConvertOpen(bool);

#[derive(Clone, Default, PartialEq)]
struct DisplayOpen(bool);

/// View > Transparency: `transparency-type` (0 light, 1 mid-tone, 2 dark, 3 white only, 4 gray only, 5 black only) and
/// `transparency-size` (0 small, 1 medium, 2 large) of `gimpdisplayconfig.c`; the defaults are GIMP's.
#[derive(Clone, PartialEq)]
struct Checks(usize, usize);

/// `transparency-custom-color1/2` as 0xRRGGBB; the defaults are `GIMP_CHECKS_CUSTOM_COLOR1/2` (the mid-tone greys).
#[derive(Clone, PartialEq)]
struct CheckColors([u32; 2]);

impl Default for CheckColors {
    fn default() -> Self {
        Self([0x999999, 0x666666])
    }
}

fn check_rgb(c: [u32; 2]) -> [[f32; 3]; 2] {
    c.map(|c| [(c >> 16 & 255) as f32 / 255.0, (c >> 8 & 255) as f32 / 255.0, (c & 255) as f32 / 255.0])
}

impl Default for Checks {
    fn default() -> Self {
        Self(1, 1)
    }
}

/// The width of the right-hand panel column, which the user drags (`SIDE_W` at first).
#[derive(Clone, PartialEq)]
struct SideWidth(f32);

/// The width of the right-hand column, for the tests of dragging its handle.
pub fn side_width() -> f32 {
    f32::from_bits(SIDE_WIDTH_SEEN.load(std::sync::atomic::Ordering::Relaxed))
}

/// The last width the handle set (a signal cannot be read from a test's thread).
static SIDE_WIDTH_SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

impl Default for SideWidth {
    fn default() -> Self {
        Self(SIDE_W)
    }
}

/// A brush dynamics response curve being edited: the option's name and label and the editor.
#[derive(Clone, Default, PartialEq)]
struct ResponseCurve(Option<(String, String, app_core::curve_editor::CurveEditor)>);

/// Colors > Curves: whether the dialog is open, and the curves being edited (kept between openings).
#[derive(Clone, Default, PartialEq)]
struct CurvesOpen(bool);

#[derive(Clone, Default, PartialEq)]
struct CurvesDraft(app_core::curve_editor::CurveEditor);

/// The Colors / Filters dialog that is open (`None` = closed). Every filter with options opens it; the values are the menu's
/// draft ([`ColorDraft`]), so they stay between openings.
#[derive(Clone, Default)]
struct AdjustOpen(Option<Rc<DialogSpec>>);

impl PartialEq for AdjustOpen {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

/// The filter of the active layer's stack whose values the open dialog is changing (`None` = the dialog adds a filter).
#[derive(Clone, Default, PartialEq)]
struct EffectEdit(Option<(gimp_engine::LayerId, gimp_engine::EffectId)>);

thread_local! {
    /// Every filter dialog by its procedure, so a filter in the stack can reopen it.
    static DIALOGS: RefCell<std::collections::BTreeMap<&'static str, Rc<DialogSpec>>> = RefCell::default();
}

/// Shows the values being chosen: a new filter (kept editable unless "Merge filter" is on) or the one being edited.
fn preview_values(label: &'static str, proc: &'static str, args: Vec<(&'static str, f64)>) {
    if let Some((layer, effect)) = global::<EffectEdit>().get_untracked().0 {
        session().preview_effect_edit(label, layer, effect, Some(args));
    } else if color_value("filter", "merge", 0.0) != 0.0 {
        session().preview_procedure(label, proc, Some(args));
    } else {
        session().preview_effect(label, proc, args);
    }
}

/// "Merge filter", off by default as in GIMP; an edited filter stays where it is.
fn merge_toggle(again: impl Fn() + 'static) -> impl IntoElement {
    let again = Rc::new(again);
    // 直排加置中:核取方塊在 Curves 的按鈕列裡要和按鈕對齊。
    view().flex_col().justify_center().child(when(
        || global::<EffectEdit>().get().0.is_none(),
        move || {
            let again = again.clone();
            check_box(|| "Merge filter".into(), || color_value("filter", "merge", 0.0) != 0.0, move || {
                set_color_value("filter", "merge", if color_value("filter", "merge", 0.0) != 0.0 { 0.0 } else { 1.0 });
                again();
            })
        },
    ))
}

/// Whether the filter of this procedure has a dialog to edit it with.
fn editable_effect(proc: &str) -> bool {
    proc == "gimp:curves" || DIALOGS.with(|d| d.borrow().contains_key(proc))
}

/// Reopens the dialog of a filter in the stack with its current values.
fn edit_effect(layer: gimp_engine::LayerId, effect: gimp_engine::EffectId, proc: &str) {
    let args = session().effect_args(layer, effect);
    let value = |key: &str| args.iter().find(|(k, _)| k == key).map(|&(_, v)| v);
    if proc == "gimp:curves" {
        let mut d = global::<CurvesDraft>().get();
        d.0.load(&args);
        global::<CurvesDraft>().set(d);
        global::<EffectEdit>().set(EffectEdit(Some((layer, effect))));
        global::<CurvesOpen>().set(CurvesOpen(true));
    } else if let Some(spec) = DIALOGS.with(|d| d.borrow().get(proc).cloned()) {
        for (key, default) in spec.keys() {
            set_color_value(spec.filter, key, value(key).unwrap_or(default));
        }
        global::<EffectEdit>().set(EffectEdit(Some((layer, effect))));
        global::<AdjustOpen>().set(AdjustOpen(Some(spec)));
    }
}

/// A picker of the filter dialog is waiting for a click on the image (the dialog is hidden meanwhile).
#[derive(Clone, Default, PartialEq)]
struct AdjustPick(Option<PickTarget>);

/// What a click on the image sets (`gimp_filter_tool_add_color_picker`).
#[derive(Clone, Copy, PartialEq)]
enum PickTarget {
    Levels(app_core::levels_pick::Pick),
    /// A colour option; the empty key is Color to Alpha's red, green and blue sliders.
    Color(&'static str),
    /// Color to Alpha's thresholds: the largest channel difference from its colour (`threshold_picked`).
    Threshold(&'static str),
    /// A centre: the x and y keys, and whether they are fractions of the layer (GEGL's relative coordinates) or pixels.
    Point(&'static str, &'static str, bool),
}

/// The presets row: a serial that changes with the stored list, and the preset last chosen (the one Delete removes).
#[derive(Clone, Default, PartialEq)]
struct PresetState {
    serial: u64,
    selected: Option<String>,
}

/// The next drag on the image changes the open dialog's brightness and contrast.
#[derive(Clone, Default, PartialEq)]
struct AdjustDrag(bool);

/// What a filter's option beyond the sliders is: a choice of one (title, choices) or an on / off switch (label).
#[derive(Clone)]
enum ExtraWidget {
    Choice(String, Vec<(String, f64)>),
    Toggle(String),
    /// A choice of one of the image's layers (title, whether "None" is allowed). The list is read while the dialog is
    /// shown: the menus are built before the layers they will offer exist.
    Layer(String, bool),
    /// One number of Convolution Matrix; all of them show together as the 5 × 5 grid.
    Cell,
}

/// The layers a filter's second input can be (`ExtraWidget::Layer`).
fn input_layers(optional: bool) -> Vec<(String, f64)> {
    let layers = model().layers.clone();
    let none = optional.then(|| ("None".to_owned(), 0.0));
    none.into_iter().chain(layers.iter().filter(|l| !l.group).map(|l| (l.name.clone(), l.id.0 as f64))).collect()
}

/// One choice or switch of a filter: the key it is sent under, its default and how it is shown.
#[derive(Clone)]
struct Extra {
    key: &'static str,
    default: f64,
    widget: ExtraWidget,
}

/// A filter's dialog: label, draft prefix, procedure, sliders, choices and switches. `histogram` lists the parameters that are
/// bins (0–255) to draw as lines over the layer's histogram (Levels, Threshold). `ranges` (Hue-Saturation's colour ranges,
/// Levels' channels) make `ranged` sliders per range: the first range uses the plain key, range N the key `name-N`, and a
/// choice of the range (draft key `range`) says which one the sliders show.
struct DialogSpec {
    label: &'static str,
    filter: &'static str,
    proc: &'static str,
    params: Vec<ColorParam>,
    ranged: Vec<ColorParam>,
    ranges: &'static [&'static str],
    extras: Vec<Extra>,
    histogram: Option<&'static [&'static str]>,
    /// Levels: the Auto button and the black, gray and white point pickers.
    levels_tools: bool,
    /// 通用對話框:欄位照這個順序(程序宣告的參數順序,即 GEGL 的順序)。其他對話框留空。
    declared: Vec<&'static str>,
}

fn range_key(range: usize, name: &'static str) -> &'static str {
    if range == 0 { name } else { leak_str(format!("{name}-{range}")) }
}

impl DialogSpec {
    /// Every draft key with its default: the plain parameters, every range's sliders and the extras.
    fn keys(&self) -> Vec<(&'static str, f64)> {
        let mut k: Vec<_> = self.params.iter().map(|&(k, _, d, _)| (k, d)).collect();
        for r in 0..self.ranges.len() {
            k.extend(self.ranged.iter().map(|&(n, _, d, _)| (range_key(r, n), d)));
        }
        k.extend(self.extras.iter().map(|e| (e.key, e.default)));
        k
    }
    /// The procedure's arguments from the draft.
    fn args(&self) -> Vec<(&'static str, f64)> {
        self.keys().into_iter().map(|(k, d)| (k, self.value(k, d))).collect()
    }
    /// A draft value. A layer that is not there (any more) falls back to "None", or to the active layer when the input is
    /// required.
    fn value(&self, key: &'static str, default: f64) -> f64 {
        let v = color_value(self.filter, key, default);
        match self.extras.iter().find(|e| e.key == key).map(|e| &e.widget) {
            Some(&ExtraWidget::Layer(_, optional)) if !input_layers(optional).iter().any(|c| c.1 == v) => {
                if optional { 0.0 } else { model().layers.iter().find(|l| l.active).map_or(0.0, |l| l.id.0 as f64) }
            }
            _ => v,
        }
    }
    /// The arguments with the blending options that differ from their defaults (GIMP's Blending Options).
    fn blended_args(&self) -> Vec<(&'static str, f64)> {
        let mut args = self.args();
        for (key, default) in [("filter-opacity", 100.0), ("filter-mode", replace_mode())] {
            let v = color_value(self.filter, key, default);
            if v != default {
                args.push((key, v));
            }
        }
        let clip = color_value(self.filter, "filter-clip", clip_default(self.proc));
        // 沒給就是裁切;編輯堆疊裡的濾鏡時一律送出,才能改回裁切。
        if clip != 1.0 || global::<EffectEdit>().get_untracked().0.is_some() {
            args.push(("filter-clip", clip));
        }
        args
    }
    /// Shows the result on the canvas; with Split view only on one side of the layer.
    fn preview(&self) {
        let mut args = self.blended_args();
        if global::<EffectEdit>().get_untracked().0.is_none() && color_value(self.filter, "split", 0.0) != 0.0 {
            args.push(("split-side", color_value(self.filter, "split-side", 1.0)));
            args.push(("split-at", color_value(self.filter, "split-at", 50.0) / 100.0));
        }
        preview_values(self.label, self.proc, args);
    }
    /// Sets one draft value and shows the result.
    fn set(&self, key: &'static str, v: f64) {
        set_color_value(self.filter, key, v);
        if self.proc == "gimp:newsprint" {
            let group = key.trim_end_matches(|c: char| c.is_ascii_digit());
            if ["pattern", "period", "angle"].contains(&group) && color_value(self.filter, newsprint_lock(group), 0.0) != 0.0 {
                for (other, _) in self.keys().into_iter().filter(|k| k.0.trim_end_matches(|c: char| c.is_ascii_digit()) == group) {
                    set_color_value(self.filter, other, v);
                }
            }
        }
        self.preview();
    }
    fn reset(&self) {
        let mut d = global::<ColorDraft>().get();
        for (k, v) in self.keys().into_iter().chain([("filter-opacity", 100.0), ("filter-mode", replace_mode()), ("filter-clip", clip_default(self.proc))]) {
            d.0.insert(color_key(self.filter, k), v);
        }
        global::<ColorDraft>().set(d);
        self.preview();
    }
    /// The range the sliders show.
    fn range(&self) -> usize {
        (color_value(self.filter, "range", 0.0) as usize).min(self.ranges.len().saturating_sub(1))
    }
}

/// The draft key of one Newsprint lock (not a parameter of the filter).
fn newsprint_lock(group: &str) -> &'static str {
    match group {
        "pattern" => "lock-pattern",
        "period" => "lock-period",
        _ => "lock-angle",
    }
}

/// Levels' *Edit these settings as Curves*.
fn levels_as_curves(a: &DialogSpec) {
    let value = |range: usize, name: &'static str, default: f64| color_value(a.filter, range_key(range, name), default);
    let levels = std::array::from_fn(|r| {
        [value(r, "low-input", 0.0) / 255.0, value(r, "high-input", 255.0) / 255.0, value(r, "gamma", 1.0), value(r, "low-output", 0.0) / 255.0, value(r, "high-output", 255.0) / 255.0]
    });
    session().preview_procedure(a.label, a.proc, None);
    global::<AdjustOpen>().set(AdjustOpen(None));
    let editor = app_core::curve_editor::CurveEditor::from_levels(levels);
    preview_values("Curves", "gimp:curves", editor.args());
    global::<CurvesDraft>().set(CurvesDraft(editor));
    global::<CurvesOpen>().set(CurvesOpen(true));
}

/// Brightness-Contrast's *Edit these settings as Levels*.
fn brightness_contrast_as_levels(a: &DialogSpec) {
    let [low_in, high_in, low_out, high_out] = app_core::levels_pick::from_brightness_contrast(color_value(a.filter, "brightness", 0.0) / 127.0, color_value(a.filter, "contrast", 0.0) / 127.0);
    let Some(levels) = DIALOGS.with_borrow(|d| d.get("gimp:levels").cloned()) else { return };
    session().preview_procedure(a.label, a.proc, None);
    levels.reset();
    for (key, v) in [("low-input", low_in), ("high-input", high_in), ("low-output", low_out), ("high-output", high_out)] {
        set_color_value(levels.filter, key, v * 255.0);
    }
    global::<EffectEdit>().set(EffectEdit(None));
    levels.preview();
    global::<AdjustOpen>().set(AdjustOpen(Some(levels)));
}

/// A slider step that suits a range: whole numbers for wide ones, a hundredth of the width rounded down to a power of ten otherwise.
fn slider_step(range: (f64, f64)) -> f64 {
    let span = range.1 - range.0;
    if span >= 50.0 { 1.0 } else { 10f64.powf((span / 200.0).log10().floor()) }
}

/// The pointer's place on the curve graph (0..1, y up) while it is pressed; the readout shows it.
#[derive(Clone, Default, PartialEq)]
struct CurvesCursor(Option<(f64, f64)>);
/// The nib editor's handle is being dragged.
#[derive(Clone, Default, PartialEq)]
struct NibDrag(bool);
/// Curves is waiting for a colour from the image (its dialog is hidden meanwhile).
#[derive(Clone, Default, PartialEq)]
struct CurvesPick(bool);

/// File > New fields. The size is kept in pixels; the fields show it in `unit` (a resolution change keeps the pixels,
/// as GIMP's template editor does).
#[derive(Clone, PartialEq)]
struct NewDraft {
    /// The built-in template the fields still match (`None` = custom).
    template: Option<usize>,
    w: f64,
    h: f64,
    xres: f64,
    yres: f64,
    /// X and Y resolution follow each other.
    linked: bool,
    unit: gimp_engine::Unit,
    /// The unit the resolution fields count pixels per (`Inch` = ppi); only the fields' face, the document keeps ppi.
    res_unit: gimp_engine::Unit,
    fill: app_core::new_image::Fill,
    comment: String,
    /// Colour space: grayscale instead of RGB.
    gray: bool,
    /// Precision.
    depth: Depth,
    /// Gamma: linear light instead of perceptual (sRGB).
    linear: bool,
    /// The color profile (name and bytes); `None` = built-in sRGB (grayscale: built-in grayscale).
    profile: Option<(String, Vec<u8>)>,
    /// The soft-proofing profile of the new image; `None` = no soft-proofing profile.
    simulation: Option<(String, Vec<u8>)>,
    /// Rendering intent and black point compensation of that profile (GIMP's template defaults).
    sim_intent: gimp_engine::RenderingIntent,
    sim_bpc: bool,
    advanced: bool,
    /// The size asked for is above `(pref_value("max-new-image-size", NEW_IMAGE_CONFIRM_MB) as u64 * (1 << 20))` and the question is showing.
    confirm: bool,
}

/// New Image 的精度(GIMP 的 Precision 欄位)。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Depth {
    U8,
    U16,
    F16,
    F32,
    U32,
    F64,
}

impl Depth {
    fn name(self) -> &'static str {
        match self {
            Depth::U8 => "8-bit integer",
            Depth::U16 => "16-bit integer",
            Depth::F16 => "16-bit floating point",
            Depth::F32 => "32-bit floating point",
            Depth::U32 => "32-bit integer",
            Depth::F64 => "64-bit floating point",
        }
    }
}

impl NewDraft {
    /// The pixel format the new document gets.
    fn format(&self) -> gimp_engine::PixelFormat {
        use gimp_engine::PixelFormat as F;
        match (self.gray, self.depth) {
            (false, Depth::U8) => F::RGBA8,
            (true, Depth::U8) => F::GRAY_A8,
            (false, Depth::U16) => F::RGBA16,
            (true, Depth::U16) => F::GRAY_A16,
            (false, Depth::F16) => F::new(gimp_engine::ColorModel::Rgb, gimp_engine::Precision::F16, gimp_engine::AlphaMode::Straight),
            (true, Depth::F16) => F::new(gimp_engine::ColorModel::Gray, gimp_engine::Precision::F16, gimp_engine::AlphaMode::Straight),
            (false, Depth::F32) => F::RGBA_F32,
            (false, Depth::U32) => F::new(gimp_engine::ColorModel::Rgb, gimp_engine::Precision::U32, gimp_engine::AlphaMode::Straight),
            (true, Depth::U32) => F::new(gimp_engine::ColorModel::Gray, gimp_engine::Precision::U32, gimp_engine::AlphaMode::Straight),
            (false, Depth::F64) => F::new(gimp_engine::ColorModel::Rgb, gimp_engine::Precision::F64, gimp_engine::AlphaMode::Straight),
            (true, Depth::F64) => F::new(gimp_engine::ColorModel::Gray, gimp_engine::Precision::F64, gimp_engine::AlphaMode::Straight),
            (true, Depth::F32) => F::new(gimp_engine::ColorModel::Gray, gimp_engine::Precision::F32, gimp_engine::AlphaMode::Straight),
        }
    }

    /// The transfer function the pixels are stored with.
    fn color_space(&self) -> gimp_engine::ColorSpace {
        // 浮點只配線性(GIMP 的浮點預設,引擎也只接受這個)。
        if self.linear { gimp_engine::ColorSpace::LINEAR_SRGB } else { gimp_engine::ColorSpace::SRGB }
    }

    /// What the engine stores per pixel: RGBA, 1 or 2 bytes a channel.
    fn bytes_per_pixel(&self) -> u64 {
        match self.depth {
            Depth::U8 => 4,
            Depth::U16 => 8,
            Depth::F16 | Depth::F32 | Depth::U32 | Depth::F64 => 16,
        }
    }
}

impl Default for NewDraft {
    fn default() -> Self {
        // GIMP's default template: 1920 × 1080 pixels at 300 ppi, filled with the background colour.
        // Preferences > New Image overrides the size, resolution, fill and colour space.
        let number = |key: &str, fallback: f64| prefs::get(key).and_then(|v| v.parse::<f64>().ok()).unwrap_or(fallback);
        let res = number("new-resolution", 300.0);
        let fill = NEW_FILLS[(number("new-fill", 0.0) as usize).min(NEW_FILLS.len() - 1)].1;
        Self { comment: String::new(), template: None, w: number("new-width", 1920.0), h: number("new-height", 1080.0), xres: res, yres: res, linked: true, unit: gimp_engine::Unit::Pixel, res_unit: gimp_engine::Unit::Inch, fill, gray: number("new-gray", 0.0) == 1.0, depth: Depth::U8, linear: false, profile: None, simulation: None, sim_intent: Default::default(), sim_bpc: false, advanced: false, confirm: false }
    }
}

/// The fills Preferences > New Image offers (the first is GIMP's default).
const NEW_FILLS: [(&str, app_core::new_image::Fill); 4] = [
    ("Background color", app_core::new_image::Fill::Background),
    ("Foreground color", app_core::new_image::Fill::Foreground),
    ("White", app_core::new_image::Fill::White),
    ("Transparency", app_core::new_image::Fill::Transparent),
];

/// GIMP asks before making an image whose layer needs more than this (`max-new-image-size`, 128 MiB).
const NEW_IMAGE_CONFIRM_MB: f64 = 128.0;
/// Beyond this the image is refused (the engine keeps every filled tile in memory).
const NEW_IMAGE_MAX_BYTES: u64 = 1 << 32;

#[derive(Clone, Default, PartialEq)]
struct NewOpen(bool);

/// New Image 對話框正在編輯的使用者範本:原名稱與目前輸入的名稱(`None` = 一般的新增影像)。
#[derive(Clone, Default, PartialEq)]
struct TemplateEdit(Option<(String, String)>);

/// UI-thread viewport in points. `None` = not touched by the user yet, show "fit".
#[derive(Clone, Default, PartialEq)]
struct Vp(Option<[f32; 3]>);

#[derive(Clone, Default, PartialEq)]
struct ViewSize(f32, f32);

#[derive(Clone, Default, PartialEq)]
struct Drag(Option<(f32, f32)>);

#[derive(Clone, Default, PartialEq)]
struct Hud(String);

#[derive(Clone, Default, PartialEq)]
struct ModelSig(Model);

/// Rubber band of the selection drag in image coordinates: `[kind (0 rect, 1 ellipse, 2 rounded rect), x0, y0, x1, y1, radius]`.
#[derive(Clone, Default, PartialEq)]
struct Rubber(Option<[f32; 6]>);

/// Lines and handles of the active tool in image coordinates (the transform tools' outline).
#[derive(Clone, Default, PartialEq)]
struct Guides {
    lines: Vec<Vec<[f32; 2]>>,
    /// 變形網格的線段,每條 4 個數 `x0, y0, x1, y1`,單位是四分之一影像像素。
    mesh: Vec<i32>,
    handles: Vec<[f32; 3]>,
    /// The rectangle that is not darkened (`[x0, y0, x1, y1]`), image coordinates.
    shade: Option<[f32; 5]>,
    /// Translucent filled rectangles (`[x0, y0, x1, y1]`): the Text tool's selected characters.
    fills: Vec<[f32; 4]>,
    /// The Text tool's insertion point (a segment `[x0, y0, x1, y1]`, image coordinates): a solid bar, not marching ants.
    caret: Option<[f32; 4]>,
    /// 選取的螞蟻線要平移多少(移動選取的拖曳中)。
    ant_shift: [f32; 2],
}

/// The typed values of the active tool's pending operation.
#[derive(Clone, Default, PartialEq)]
struct Fields(Vec<app_core::tool::ToolField>);

/// A colour chooser is open: letters typed into its field are not tool shortcuts.
#[derive(Clone, Default, PartialEq)]
struct ChooserOpen(bool);

/// The unit of the Scale and Canvas size fields; physical units go through the image resolution.
#[derive(Clone, Copy, Default, PartialEq)]
enum SizeUnit {
    #[default]
    Pixel,
    Percent,
    Physical(gimp_engine::Unit),
}

impl SizeUnit {
    /// `pixels` as the field shows it; `whole` is the current size in pixels.
    fn show(self, pixels: f64, whole: u32) -> f64 {
        match self {
            SizeUnit::Pixel => pixels,
            SizeUnit::Percent => pixels * 100.0 / whole.max(1) as f64,
            SizeUnit::Physical(u) => u.from_pixels(pixels, model().resolution.x),
        }
    }

    /// The typed value in whole pixels.
    fn pixels(self, typed: f64, whole: u32) -> f64 {
        let v = match self {
            SizeUnit::Pixel => typed,
            SizeUnit::Percent => typed / 100.0 * whole as f64,
            SizeUnit::Physical(u) => u.to_pixels(typed, model().resolution.x),
        };
        v.round().max(1.0)
    }
}

fn size_unit_entries(current: impl Fn() -> SizeUnit + Clone + 'static, set: impl Fn(SizeUnit) + Clone + 'static) -> Vec<Entry> {
    use gimp_engine::Unit as U;
    [("Pixels", SizeUnit::Pixel), ("Percent", SizeUnit::Percent)]
        .into_iter()
        .chain([("Inches", U::Inch), ("Millimeters", U::Millimeter), ("Centimeters", U::Centimeter), ("Points", U::Point), ("Picas", U::Pica)].map(|(n, u)| (n, SizeUnit::Physical(u))))
        .map(|(name, unit)| {
            let (current, set) = (current.clone(), set.clone());
            check_entry(name, move || current() == unit, move || set(unit))
        })
        .collect()
}

/// What the Image > Canvas size fields hold: the size follows the image until the user types one.
#[derive(Clone, Default, PartialEq)]
struct CanvasDraft {
    w: Option<f64>,
    h: Option<f64>,
    ox: f64,
    oy: f64,
    /// The dialog's chain (`keep-aspect`, off by default): typing one size sets the other in the image's ratio.
    keep: bool,
    /// What the size fields are written in.
    unit: SizeUnit,
}

// 重新打開對話框時沿用上次的選擇(`gimpdialogconfig.c` 記的那些),尺寸與位移照目前影像重來。
impl CanvasDraft {
    fn reopened() -> Self {
        Self { unit: global::<Self>().get_untracked().unit, ..Self::default() }
    }
}

impl NewLayerDraft {
    fn reopened() -> Self {
        Self { size: Default::default(), offset: Default::default(), ..global::<Self>().get_untracked() }
    }
}

impl ConvertDraft {
    fn reopened() -> Self {
        let last = global::<Self>().get_untracked();
        Self { intent: last.intent, bpc: last.bpc, ..Self::default() }
    }
}

/// What the Layer > Layer boundary size fields hold: the size follows the active layer until the user types one.
#[derive(Clone, Default, PartialEq)]
struct LayerBoundsDraft {
    w: Option<f64>,
    h: Option<f64>,
    ox: f64,
    oy: f64,
}

/// The layer size the fields show: the typed one, or the active layer's.
fn layer_bounds_size(d: &LayerBoundsDraft) -> (i64, i64) {
    let (w, h) = active_layer().map_or((1, 1), |l| (l.size.w, l.size.h));
    (d.w.unwrap_or(w as f64).round() as i64, d.h.unwrap_or(h as f64).round() as i64)
}

/// What the Scale image / Scale layer fields hold: the size follows the image or layer until one is typed; with the
/// aspect ratio kept (the default, GIMP's chained fields) the other side follows the typed one.
#[derive(Clone, Default, PartialEq)]
struct ScaleDraft {
    w: Option<f64>,
    h: Option<f64>,
    unlinked: bool,
    /// `None` = cubic (GIMP's default `interpolation-type`).
    interpolation: Option<gimp_engine::Interpolation>,
    /// What the size fields are written in.
    unit: SizeUnit,
    /// Image only: the new resolution in ppi (`None` = keep).
    resolution: Option<f64>,
}

#[derive(Clone, Default, PartialEq)]
struct ImageScaleDraft(ScaleDraft);
#[derive(Clone, Default, PartialEq)]
struct LayerScaleDraft(ScaleDraft);

fn scale_size(d: &ScaleDraft, (w, h): (u32, u32)) -> (i64, i64) {
    let (w, h) = (w.max(1) as f64, h.max(1) as f64);
    let (x, y) = match (d.w, d.h) {
        (Some(x), Some(y)) => (x, y),
        (Some(x), None) => (x, if d.unlinked { h } else { h * x / w }),
        (None, Some(y)) => (if d.unlinked { w } else { w * y / h }, y),
        (None, None) => (w, h),
    };
    ((x.round() as i64).max(1), (y.round() as i64).max(1))
}

/// The entries of Image > Scale image and Layer > Scale layer.
fn scale_entries(
    draft: fn() -> ScaleDraft,
    set_draft: fn(ScaleDraft),
    current: fn() -> (u32, u32),
    label: &'static str,
    run: fn(u32, u32, gimp_engine::Interpolation) -> Intent,
) -> Vec<Entry> {
    use gimp_engine::Interpolation as I;
    let field = |name: &'static str, height: bool| {
        Entry::Field(
            name,
            Rc::new(move || {
                let (d, c) = (draft(), current());
                let s = scale_size(&d, c);
                let (v, whole) = if height { (s.1, c.1) } else { (s.0, c.0) };
                d.unit.show(v as f64, whole)
            }),
            Rc::new(move |v| {
                let mut d = draft();
                let c = current();
                let v = d.unit.pixels(v, if height { c.1 } else { c.0 });
                let (side, other) = if height { (&mut d.h, &mut d.w) } else { (&mut d.w, &mut d.h) };
                *side = Some(v);
                if !d.unlinked {
                    *other = None;
                }
                set_draft(d);
            }),
            (0.001, 262_144.0),
        )
    };
    let mut entries = vec![
        field("New width", false),
        field("New height", true),
        check_entry("Keep aspect ratio", move || !draft().unlinked, move || {
            let mut d = draft();
            // Keep what the fields show when the chain is opened.
            let s = scale_size(&d, current());
            d.unlinked = !d.unlinked;
            if d.w.is_some() || d.h.is_some() {
                (d.w, d.h) = (Some(s.0 as f64), Some(s.1 as f64));
            }
            set_draft(d);
        }),
        Entry::Sub("Unit".into(), size_unit_entries(move || draft().unit, move |unit| {
            let mut d = draft();
            d.unit = unit;
            set_draft(d);
        })),
        Entry::Sep,
    ];
    for (name, kind) in [("None", I::None), ("Linear", I::Linear), ("Cubic", I::Cubic), ("NoHalo", I::NoHalo), ("LoHalo", I::LoHalo)] {
        entries.push(check_entry(&format!("Interpolation: {name}"), move || draft().interpolation.unwrap_or(I::Cubic) == kind, move || {
            let mut d = draft();
            d.interpolation = Some(kind);
            set_draft(d);
        }));
    }
    entries.push(Entry::Sep);
    entries.push(entry(label, move || {
        let d = draft();
        let (w, h) = scale_size(&d, current());
        dispatch(run(w as u32, h as u32, d.interpolation.unwrap_or(I::Cubic)));
        if let Some(ppi) = d.resolution {
            dispatch(Intent::SetResolution(gimp_engine::Resolution { x: ppi, y: ppi }, model().unit));
        }
        set_draft(ScaleDraft { unlinked: d.unlinked, interpolation: d.interpolation, unit: d.unit, ..ScaleDraft::default() });
    }));
    entries
}

fn image_scale_entries() -> Vec<Entry> {
    let mut entries = scale_entries(
        || global::<ImageScaleDraft>().get().0,
        |d| global::<ImageScaleDraft>().set(ImageScaleDraft(d)),
        || session().image_size(),
        "Scale image",
        |width, height, interpolation| Intent::ScaleImage { width, height, interpolation },
    );
    // Above the fields' "Scale image" button: the resolution is applied with it.
    entries.insert(
        2,
        Entry::Field(
            "Resolution (ppi)",
            Rc::new(|| global::<ImageScaleDraft>().get().0.resolution.unwrap_or_else(|| model().resolution.x)),
            Rc::new(|v| {
                let mut d = global::<ImageScaleDraft>().get().0;
                d.resolution = Some(v);
                global::<ImageScaleDraft>().set(ImageScaleDraft(d));
            }),
            (gimp_engine::model::MIN_RESOLUTION, gimp_engine::model::MAX_RESOLUTION),
        ),
    );
    entries
}

fn layer_scale_entries() -> Vec<Entry> {
    scale_entries(
        || global::<LayerScaleDraft>().get().0,
        |d| global::<LayerScaleDraft>().set(LayerScaleDraft(d)),
        || active_layer().map_or((1, 1), |l| (l.size.w, l.size.h)),
        "Scale layer",
        |width, height, interpolation| Intent::ScaleLayer { width, height, interpolation },
    )
}

/// View > Show Rulers and Show Statusbar (every document shares them, like GIMP's window-wide settings).
#[derive(Clone, PartialEq)]
struct Chrome {
    rulers: bool,
    statusbar: bool,
    menubar: bool,
    scrollbars: bool,
    /// Window menu: the toolbox column, the tool options and layers panels, and "Hide Docks" (all three at once).
    toolbox: bool,
    tool_options: bool,
    layers: bool,
    /// Window menu: keep the Channels / Paths sections open even while there is nothing in them.
    channels: bool,
    paths: bool,
    /// Window menu: the Undo History and Histogram sections (off until asked for).
    undo_history: bool,
    histogram: bool,
    /// Window menu: the Navigation, Pointer and Sample Points sections (off until asked for).
    navigation: bool,
    pointer: bool,
    sample_points: bool,
    selection_editor: bool,
    colormap: bool,
    brushes: bool,
    gradients: bool,
    palettes: bool,
    patterns: bool,
    dynamics: bool,
    mypaint_brushes: bool,
    fonts: bool,
    presets: bool,
    document_history: bool,
    buffers: bool,
    templates: bool,
    error_console: bool,
    dashboard: bool,
    device_status: bool,
    /// Window menu: the Images section (the open documents).
    images: bool,
    hide_docks: bool,
}

impl Default for Chrome {
    fn default() -> Self {
        Self { rulers: true, statusbar: true, menubar: true, scrollbars: true, toolbox: true, tool_options: true, layers: true, channels: false, paths: false, undo_history: false, histogram: false, navigation: false, pointer: false, sample_points: false, selection_editor: false, colormap: false, brushes: false, gradients: false, palettes: false, patterns: false, dynamics: false, mypaint_brushes: false, fonts: false, presets: false, document_history: false, buffers: false, templates: false, error_console: false, dashboard: false, device_status: false, images: false, hide_docks: false }
    }
}

fn docks_shown() -> bool {
    !global::<Chrome>().get().hide_docks
}

/// The panel switches in the order they are saved.
fn chrome_flags(c: &mut Chrome) -> [&mut bool; 30] {
    [&mut c.rulers, &mut c.statusbar, &mut c.toolbox, &mut c.tool_options, &mut c.layers, &mut c.channels, &mut c.paths, &mut c.undo_history, &mut c.histogram, &mut c.navigation, &mut c.pointer, &mut c.sample_points, &mut c.selection_editor, &mut c.colormap, &mut c.brushes, &mut c.gradients, &mut c.palettes, &mut c.patterns, &mut c.dynamics, &mut c.mypaint_brushes, &mut c.fonts, &mut c.presets, &mut c.document_history, &mut c.buffers, &mut c.templates, &mut c.error_console, &mut c.dashboard, &mut c.device_status, &mut c.images, &mut c.hide_docks]
}

thread_local! {
    /// Each input device's own tool, colours and options (GIMP's `devicerc`).
    static DEVICES: RefCell<std::collections::BTreeMap<&'static str, work_state::State>> = const { RefCell::new(std::collections::BTreeMap::new()) };
}

/// The pointer changed from `from` to `to`: each keeps its own tool.
fn switch_device(from: &'static str, to: &'static str) {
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
const VIEW_TOGGLES: [(fn(&app_core::Model) -> bool, fn(bool) -> Intent); 10] = [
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

fn restore_view(s: &Session) {
    let Some(saved) = prefs::get("layout.view") else { return };
    for ((get, set), bit) in VIEW_TOGGLES.iter().zip(saved.chars()) {
        let on = bit == '1';
        if get(&s.model()) != on {
            s.dispatch(set(on));
        }
    }
}

/// What the program remembers between runs: tools, colours, panels, window and view toggles.
fn save_work_state() {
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

fn restore_layout() {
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
    static MAIN_WINDOW: RefCell<Option<nsh_core::element::desktop::WindowRef>> = const { RefCell::new(None) };
}

/// Called while the window renders; the first time it goes back to its saved place.
fn keep_window() {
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

fn quit_program() {
    save_work_state();
    nsh_core::element::desktop::quit();
}

fn set_chrome(f: impl FnOnce(&mut Chrome)) {
    let mut c = global::<Chrome>().get();
    f(&mut c);
    global::<Chrome>().set(c);
}

#[derive(Debug, PartialEq)]
enum WheelAction {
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
fn wheel_action((dx, dy): (f32, f32), precise: bool, control: bool, shift: bool, alt: bool, page: (f32, f32)) -> WheelAction {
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

/// Window menu: the dockable panels (only the ones this front end has) and "Hide Docks". GIMP also lists the open images here;
/// menus are static, so that list is the Images panel.
fn window_entries() -> Vec<Entry> {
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
fn canvas_size(d: &CanvasDraft) -> (i64, i64) {
    let (w, h) = session().image_size();
    (d.w.unwrap_or(w as f64).round() as i64, d.h.unwrap_or(h as f64).round() as i64)
}

/// What the Image > Configure Grid fields hold: `None` until one is edited (the fields then show the image's grid).
#[derive(Clone, Default, PartialEq)]
struct GridDraft(Option<gimp_engine::Grid>);

fn grid_draft() -> gimp_engine::Grid {
    global::<GridDraft>().get().0.unwrap_or_else(|| model().grid)
}

/// What the Image > Guides fields hold (position in pixels, and in percent of the image size).
#[derive(Clone, PartialEq)]
struct GuideDraft {
    position: f64,
    percent: f64,
}

impl Default for GuideDraft {
    fn default() -> Self {
        Self { position: 0.0, percent: 50.0 }
    }
}

/// Offset dialog: the next drag on the image sets the offset (`gimpoffsettool.c`), with the dialog out of the way.
#[derive(Clone, Default, PartialEq)]
struct OffsetDrag(bool);

/// The offset shown on the canvas while it is being chosen.
fn preview_offset() {
    let (d, i) = (global::<OffsetDraft>().get_untracked(), global::<OffsetOpen>().get_untracked().0.unwrap_or(0));
    // Radio order (wrap, background, transparent) to `GimpOffsetType` (0 colour, 1 transparent, 2 wrap).
    let kind = [2.0, 0.0, 1.0][usize::from(i)];
    session().preview_procedure("Offset", "gimp:offset", Some(vec![("x", d.x), ("y", d.y), ("type", kind)]));
}

fn close_offset() {
    session().preview_procedure("Offset", "gimp:offset", None);
    global::<OffsetOpen>().set(OffsetOpen(None));
}

/// What the Layer > Offset fields hold.
#[derive(Clone, Default, PartialEq)]
struct OffsetDraft {
    x: f64,
    y: f64,
}

/// Values typed into the Colors menu fields, by `"<filter>.<parameter>"`; missing keys read as the filter's default.
#[derive(Clone, Default, PartialEq)]
struct ColorDraft(std::collections::BTreeMap<&'static str, f64>);

/// Zoom of the view in percent (reported by the render thread).
#[derive(Clone, Default, PartialEq)]
struct ZoomPct(f32);

/// The colour panel edits the background colour instead of the foreground.
#[derive(Clone, Default, PartialEq)]
struct EditBg(bool);

/// The tool panel shows its Settings tab (instead of Color) when the tool has both.
#[derive(Clone, Default, PartialEq)]
struct ShowSettings(bool);

/// No document is open (the tab strip is empty).
/// 沒開影像時文件區中央的兩個入口(名稱和「檔案」選單的項目分開,避免重名)。
fn empty_state() -> impl IntoElement {
    view()
        .flex_1()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(GAP))
        .child(primary_chip(|| "New image…".into(), open_new_image))
        .child(chip(|| "Open image…".into(), || false, open_files))
}

fn no_document() -> bool {
    global::<Tabs>().get().0.is_empty()
}

/// The tools that paint with the colours: their panel has a Color tab next to Settings.
fn uses_color() -> bool {
    !global::<Hand>().get().0
        && model().tool_id.as_ref().is_some_and(|t| matches!(t.0.as_str(), paint::PAINTBRUSH | paint::PENCIL | paint::AIRBRUSH | paint::INK | mypaint_tool::MYPAINT | bucket_fill::BUCKET_FILL | gradient::GRADIENT | text_tool::TEXT | color_picker::COLOR_PICKER))
}

/// The tool each toolbox group last showed (index into its tools).
#[derive(Clone, Default, PartialEq)]
struct Recent([usize; GROUPS.len()]);

/// 工具列分組改過幾次;工具列依它重建。
#[derive(Clone, Default, PartialEq)]
struct ToolboxRev(u64);

/// Toolbox groups: one button each, showing the tool used last; the property bar's first slot switches within a group.
const GROUPS: [&[&str]; 20] = [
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

fn tool_icon(id: &str) -> &'static str {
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
type Toolbox = Vec<(&'static str, bool)>;

static TOOLBOX: Mutex<Option<Toolbox>> = Mutex::new(None);

fn default_toolbox() -> Toolbox {
    GROUPS.iter().flat_map(|g| g.iter().enumerate().map(|(i, &id)| (id, i > 0))).collect()
}

/// 設定檔的格式:組之間用 `,`,組內用 `|`。不認得的工具丟掉,缺的各自成一組接在後面。
fn parse_toolbox(text: &str) -> Toolbox {
    let known = default_toolbox();
    let mut out: Toolbox = Vec::new();
    for group in text.split(',') {
        let mut joined = false;
        for name in group.split('|') {
            if let Some(&(id, _)) = known.iter().find(|k| k.0 == name) {
                if !out.iter().any(|o| o.0 == id) {
                    out.push((id, joined));
                    joined = true;
                }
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

fn toolbox() -> Toolbox {
    TOOLBOX.lock().unwrap().get_or_insert_with(|| prefs::get("toolbox").map_or_else(default_toolbox, |t| parse_toolbox(&t))).clone()
}

/// `None` = 回到預設排列。
fn set_toolbox(toolbox: Option<Toolbox>) {
    let text = toolbox.as_ref().map(|t| {
        t.iter().enumerate().map(|(i, &(id, joined))| if i == 0 { id.to_owned() } else { format!("{}{id}", if joined { '|' } else { ',' }) }).collect::<String>()
    });
    prefs::set("toolbox", text.as_deref());
    *TOOLBOX.lock().unwrap() = Some(toolbox.unwrap_or_else(default_toolbox));
    // 組的編號變了:各組「最近用的工具」重來。
    global::<Recent>().set(Recent::default());
    global::<ToolboxRev>().set(ToolboxRev(global::<ToolboxRev>().get_untracked().0 + 1));
}

fn tool_groups() -> Vec<Vec<&'static str>> {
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

fn group_of(id: &str) -> Option<usize> {
    tool_groups().iter().position(|g| g.contains(&id))
}

fn active_group() -> Option<usize> {
    if global::<Hand>().get().0 { return None; }
    model().tool_id.as_ref().and_then(|t| group_of(&t.0))
}

#[derive(Clone, Default, PartialEq)]
struct Hand(bool);

/// Space is held: the pointer pans.
#[derive(Clone, Default, PartialEq)]
struct Panning(bool);

#[derive(Clone, Default, PartialEq)]
struct Hover(Option<[f32; 2]>);
/// 指標移動時 Ctrl 是否按著:仿製與修復此時是在取來源,不受可畫範圍限制。
#[derive(Clone, Copy, Default, PartialEq)]
struct SourcePick(bool);

/// 繪圖或填色工具的指標是否停在畫不到的地方(游標換成「禁止」)。
fn unpaintable_under_pointer() -> bool {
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
fn tool_hover(e: &MouseEvent) {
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
struct SampleDrag(Option<(gimp_engine::SamplePointId, f32, f32)>);

#[derive(Clone, Default, PartialEq)]
struct FileStatus(String);

/// Files being opened or reverted: how many, and how often the user cancelled. A load that was cancelled runs to its end
/// (the loaders take no interruption) and its result is dropped.
#[derive(Clone, Copy, Default, PartialEq)]
struct Loading {
    count: u32,
    cancelled: u32,
}

/// `load_session_with`, or `None` when the user cancelled while it ran.
async fn load_cancellable(path: std::path::PathBuf, options: Vec<(String, gimp_engine::Value)>) -> Option<Result<Session, String>> {
    let before = global::<Loading>().get_untracked();
    global::<Loading>().set(Loading { count: before.count + 1, ..before });
    let loaded = load_session_with(path, options).await;
    let after = global::<Loading>().get_untracked();
    global::<Loading>().set(Loading { count: after.count - 1, ..after });
    (after.cancelled == before.cancelled).then_some(loaded)
}

/// Which side panel sections are folded: the layers (mask 2).
#[derive(Clone, Default, PartialEq)]
struct Folded(u32);

/// The layer groups the layers panel shows collapsed (layer ids).
#[derive(Clone, Default, PartialEq)]
struct Collapsed(Vec<u64>);

/// The layer rows the panel lists: all rows except those inside a collapsed group.
fn visible_layer_rows() -> Vec<LayerRow> {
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

/// The UI gallery (a development page, see `ui::gallery`) is showing.
#[derive(Clone, Default, PartialEq)]
struct GalleryOpen(bool);

/// The "discard changes?" question is showing.
#[derive(Clone, Default, PartialEq)]
struct CloseOpen(bool);

/// What the close question is about.
#[derive(Clone, Default, PartialEq)]
enum CloseTarget {
    /// One tab.
    Tab(usize),
    /// File > Revert of one tab.
    Revert(usize),
    /// Every tab (the program stays open).
    AllTabs,
    /// The whole window.
    #[default]
    Window,
}

/// The revision and overview serial of every document that is not the active one (the Images panel's thumbnails).
#[derive(Clone, Default, PartialEq)]
struct BackgroundDocs(Vec<(u64, u64)>);

/// The tab strip: every document and the index of the active one.
#[derive(Clone, Default, PartialEq)]
struct Tabs(Vec<Tab>, usize);

/// 「Save and close」:存完(不再有未存的修改)才關掉那個分頁。
#[derive(Clone, Copy, Default, PartialEq)]
struct CloseAfterSave(Option<usize>);

fn save_and_close() {
    global::<CloseOpen>().set(CloseOpen(false));
    let CloseTarget::Tab(i) = global::<CloseTarget>().get() else { return };
    let Some(session) = workspace().sessions().get(i).cloned() else { return };
    workspace().activate(i);
    global::<CloseAfterSave>().set(CloseAfterSave(Some(session.key())));
    refresh_model();
    save_xcf();
}

fn close_saved_tab() {
    let Some(key) = global::<CloseAfterSave>().get_untracked().0 else { return };
    let ws = workspace();
    let at = ws.sessions().iter().position(|s| s.key() == key);
    if at.is_none_or(|i| ws.tabs().get(i).is_some_and(|t| !t.dirty)) {
        global::<CloseAfterSave>().set(CloseAfterSave(None));
        if let Some(i) = at {
            ws.close(i);
        }
    }
}

fn ask_close(target: CloseTarget) {
    global::<CloseTarget>().set(target);
    global::<CloseOpen>().set(CloseOpen(true));
}

/// Closes the window, asking first when any document has unsaved changes.
fn request_close() {
    if workspace().tabs().iter().any(|t| t.dirty) {
        ask_close(CloseTarget::Window);
    } else {
        quit_program();
    }
}

/// Closes one tab (asking first when it has unsaved changes); closing the last one leaves the program open without a document, as GIMP does.
fn close_tab(index: usize) {
    let ws = workspace();
    if ws.tabs().get(index).is_some_and(|t| t.dirty) {
        ask_close(CloseTarget::Tab(index));
    } else {
        ws.close(index);
    }
}

/// File > Revert (GIMP's `file_revert_cmd_callback`): loads the file again in the same tab, asking first when there is
/// something to lose.
fn ask_revert() {
    let index = global::<Tabs>().get().1;
    if workspace().tabs().get(index).is_some_and(|t| t.dirty) {
        ask_close(CloseTarget::Revert(index));
    } else {
        revert(index);
    }
}

/// Loads in the background; the tab is found again when the file is ready (tabs may have moved meanwhile).
fn revert(index: usize) {
    let Some(old) = workspace().sessions().get(index).cloned() else { return };
    let Some(path) = old.revert_path() else {
        global::<FileStatus>().set(FileStatus("There is no file to revert to".into()));
        return;
    };
    global::<FileStatus>().set(FileStatus(format!("Reverting to {}", path.display())));
    spawn_detached(async move {
        let Some(loaded) = load_cancellable(path.clone(), Vec::new()).await else {
            global::<FileStatus>().set(FileStatus("Revert cancelled".into()));
            return;
        };
        let note = match loaded {
            Ok(s) => match workspace().sessions().iter().position(|d| d.is_same(&old)) {
                Some(index) => {
                    workspace().replace(index, s);
                    refresh_model();
                    format!("Reverted to {}", path.display())
                }
                None => "Revert cancelled: the image was closed".to_owned(),
            },
            Err(e) => format!("Revert failed: {e}"),
        };
        global::<FileStatus>().set(FileStatus(note));
    });
}

/// Opens a file as a ready-to-show document without blocking the UI thread.
async fn load_session_with(path: std::path::PathBuf, options: Vec<(String, gimp_engine::Value)>) -> Result<Session, String> {
    let loaded = blocking(move || {
        let s = Session::open_with(path, options).map_err(|e| e.to_string())?;
        prepare_session(&s);
        Ok(s)
    })
    .await;
    loaded.unwrap_or_else(|_| Err("the loader stopped unexpectedly".to_owned()))
}

/// File > Overwrite: exports over the imported file.
fn overwrite_source() {
    let note = match session().overwrite_path() {
        None => "There is no imported file to overwrite".to_owned(),
        // The same metadata choice as in Export As, so overwriting does not bring back what was left out.
        Some(path) => match session().export_with(path.clone(), global::<ExportChoices>().get_untracked().metadata()) {
            Ok(()) => format!("Exported {}", path.display()),
            Err(e) => format!("Export failed: {e}"),
        },
    };
    global::<FileStatus>().set(FileStatus(note));
}

/// A file name the dialog cannot use; true when it was chosen for saving (GIMP "Extension Mismatch").
#[derive(Clone, Default, PartialEq)]
struct Mismatch(Option<bool>);

fn is_xcf(path: &std::path::Path) -> bool {
    app_core::is_xcf_path(path)
}

fn mismatch_dialog() -> impl IntoElement {
    let saving = || global::<Mismatch>().get().0 == Some(true);
    let close = || global::<Mismatch>().set(Mismatch(None));
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "File Extension Mismatch".into()))
        .child(text(move || if saving() { "The given filename cannot be used for saving" } else { "The given filename cannot be used for exporting" }.to_owned()).text_color(rgb(TEXT())))
        .child(text(move || if saving() {
            "You can use this dialog to save to the GIMP XCF format. Use File > Export to export to other file formats."
        } else {
            "You can use this dialog to export to various file formats. If you want to save the image to the GIMP XCF format, use File > Save instead."
        }.to_owned()).text_color(rgb(MUTED())))
        .child(button_row()
            .child(chip(|| "Other dialog".into(), || false, move || {
                let was_saving = saving();
                close();
                if was_saving { export_image() } else { save_xcf_as() }
            }))
            .child(primary_chip(|| "OK".into(), close)));
    overlay(|| global::<Mismatch>().get().0.is_some(), "Extension mismatch", close, content)
}

/// File > Save a Copy.
fn save_copy() {
    if workspace().is_empty() {
        return;
    }
    spawn_detached(async move {
        let picked = FileDialog::new()
            .title(tr("Save a Copy"))
            .button_label(tr("Save"))
            .file_name(format!("{} copy.xcf", model().doc_name))
            .filter(FileFilter::new(tr("GIMP image"), ["xcf", "gz", "bz2", "xz", "xcfgz", "xcfbz2", "xcfxz"]))
            .save_file()
            .await;
        match picked {
            Ok(Some(mut path)) => {
                if path.extension().is_none() {
                    path.set_extension("xcf");
                }
                if !is_xcf(&path) {
                    return global::<Mismatch>().set(Mismatch(Some(true)));
                }
                global::<FileStatus>().set(FileStatus(String::new()));
                session().save_copy(path);
            }
            Ok(None) => {}
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Save failed: {e}"))),
        }
    });
}

/// File > Close All: every tab, asking first when any has unsaved changes.
fn close_all_tabs() {
    if workspace().tabs().iter().any(|t| t.dirty) {
        ask_close(CloseTarget::AllTabs);
    } else {
        close_every_tab();
    }
}

fn close_every_tab() {
    let ws = workspace();
    for i in (0..ws.tabs().len()).rev() {
        ws.close(i);
    }
}

fn confirm_close() {
    global::<CloseOpen>().set(CloseOpen(false));
    match global::<CloseTarget>().get() {
        CloseTarget::Tab(i) => {
            workspace().close(i);
        }
        CloseTarget::AllTabs => close_every_tab(),
        CloseTarget::Revert(i) => revert(i),
        CloseTarget::Window => quit_program(),
    }
}


/// GIMP `gimp_image_init`:紅色 50%。
fn quick_mask_color() -> gimp_engine::Rgba {
    model().quick_mask_color.unwrap_or(gimp_engine::Rgba { r: 1.0, g: 0.0, b: 0.0, a: 0.5 })
}

/// View > Flip and Rotate of the active display; kept per image with the viewport (`swap_view`).
#[derive(Clone, Default, PartialEq)]
struct Turn(ViewTurn);

/// The other View menu settings of the canvas (GIMP `GimpDisplayOptions`: both boundaries are on by default).
#[derive(Clone, PartialEq)]
struct ViewShow {
    /// View > Shade unpaintable area。
    mute: bool,
    layer_boundary: bool,
    canvas_boundary: bool,
    /// Padding colour: `None` from the theme, else the colour (0..1).
    padding: Option<[f32; 3]>,
    /// Which padding entry is checked: 0 theme, 1 light check, 2 dark check, 3 foreground colour.
    padding_mode: u8,
    fullscreen: bool,
    sample_points: bool,
    /// View > Dot for Dot is off: "100%" shows the image at its physical size (by its resolution).
    physical_size: bool,
    /// View > Display Filters, in the order they were switched on: three bits each from the low end, 1..3 colour
    /// deficiency (protan, deutan, tritan), 4 gamma, 5 contrast.
    filters: u32,
    gamma: f32,
    contrast: f32,
    exposure: f32,
}

impl Default for ViewShow {
    fn default() -> Self {
        Self { mute: true, layer_boundary: true, canvas_boundary: true, padding: None, padding_mode: 0, fullscreen: false, sample_points: true, physical_size: false, filters: 0, gamma: 1.0, contrast: 1.0, exposure: 0.0 }
    }
}

/// A canvas position as the pointer reports it, in the unturned view the viewport maps to.
fn unturned(x: f32, y: f32) -> (f32, f32) {
    let size = global::<ViewSize>().get_untracked();
    global::<Turn>().get_untracked().0.unturn((x, y), (size.0, size.1))
}

/// The other way, for what is placed over the canvas.
fn turned(x: f32, y: f32) -> (f32, f32) {
    let size = global::<ViewSize>().get();
    global::<Turn>().get().0.turn((x, y), (size.0, size.1))
}

fn set_padding(mode: u8) {
    let checks = global::<Checks>().get_untracked();
    let pair = renderer::checks_of(checks.0, 0, check_rgb(global::<CheckColors>().get_untracked().0));
    let padding = match mode {
        1 => Some([pair[0], pair[1], pair[2]]),
        2 => Some([pair[3], pair[4], pair[5]]),
        3 => {
            Some(model().foreground.map(|v| v as f32 / 255.0))
        }
        4 => {
            let c = prefs::get("padding-color").and_then(|v| u32::from_str_radix(&v, 16).ok()).unwrap_or(0x808080);
            Some([16, 8, 0].map(|at| ((c >> at) & 0xff) as f32 / 255.0))
        }
        _ => None,
    };
    global::<ViewShow>().update(|v| (v.padding, v.padding_mode) = (padding, mode));
}

/// The view settings that fullscreen and the normal window each keep for themselves (`GimpDisplayOptionsFullscreen`).
#[derive(Clone, Copy)]
struct ShowSet {
    menubar: bool,
    statusbar: bool,
    rulers: bool,
    scrollbars: bool,
    layer_boundary: bool,
    canvas_boundary: bool,
    sample_points: bool,
    padding: Option<[f32; 3]>,
    padding_mode: u8,
}

/// GIMP's fullscreen defaults: nothing but the image, on black.
const FULLSCREEN_SHOW: ShowSet = ShowSet { menubar: false, statusbar: false, rulers: false, scrollbars: false, layer_boundary: false, canvas_boundary: false, sample_points: false, padding: Some([0.0; 3]), padding_mode: u8::MAX };

thread_local! {
    /// The set of the mode that is not showing.
    static OTHER_SHOW: Cell<ShowSet> = const { Cell::new(FULLSCREEN_SHOW) };
}

fn swap_show() {
    let (chrome, view) = (global::<Chrome>().get_untracked(), global::<ViewShow>().get_untracked());
    let next = OTHER_SHOW.replace(ShowSet { menubar: chrome.menubar, statusbar: chrome.statusbar, rulers: chrome.rulers, scrollbars: chrome.scrollbars, layer_boundary: view.layer_boundary, canvas_boundary: view.canvas_boundary, sample_points: view.sample_points, padding: view.padding, padding_mode: view.padding_mode });
    set_chrome(|c| (c.menubar, c.statusbar, c.rulers, c.scrollbars) = (next.menubar, next.statusbar, next.rulers, next.scrollbars));
    global::<ViewShow>().update(|v| (v.layer_boundary, v.canvas_boundary, v.sample_points, v.padding, v.padding_mode) = (next.layer_boundary, next.canvas_boundary, next.sample_points, next.padding, next.padding_mode));
}

fn toggle_fullscreen() {
    swap_show();
    let on = !global::<ViewShow>().get_untracked().fullscreen;
    global::<ViewShow>().update(|v| v.fullscreen = on);
    nsh_core::element::desktop::current_window().set_mode(if on { nsh_core::desktop::WindowMode::FullScreen } else { nsh_core::desktop::WindowMode::Normal });
}

fn view_menu_entries() -> Vec<Entry> {
    let rotate = |label: &str, degrees: f32| entry(label, move || global::<Turn>().update(|t| t.0.rotate(degrees)));
    let padding = |label: &str, mode: u8| check_entry(label, move || global::<ViewShow>().get().padding_mode == mode, move || set_padding(mode));
    needs_doc(vec![
        Entry::Sub(
            "Flip and Rotate".into(),
            vec![
                check_entry("Flip horizontally", || global::<Turn>().get().0.flip_h, || global::<Turn>().update(|t| t.0.flip(true))),
                check_entry("Flip vertically", || global::<Turn>().get().0.flip_v, || global::<Turn>().update(|t| t.0.flip(false))),
                Entry::Sep,
                rotate("Rotate 15° clockwise", 15.0),
                rotate("Rotate 15° counter-clockwise", -15.0),
                rotate("Rotate 90° clockwise", 90.0),
                rotate("Rotate 90° counter-clockwise", -90.0),
                rotate("Rotate 180°", 180.0),
                Entry::Sep,
                Entry::Field("Rotation angle", Rc::new(|| global::<Turn>().get().0.angle as f64), Rc::new(|v| global::<Turn>().update(|t| t.0.angle = (v as f32).rem_euclid(360.0))), (-360.0, 360.0)),
                entry("Reset flip and rotate", || global::<Turn>().set(Turn::default())),
            ],
        ),
        entry("Shrink wrap", shrink_wrap),
        check_entry("Shade unpaintable area", || global::<ViewShow>().get().mute, || global::<ViewShow>().update(|v| v.mute = !v.mute)),
        check_entry("Show layer boundary", || global::<ViewShow>().get().layer_boundary, || global::<ViewShow>().update(|v| v.layer_boundary = !v.layer_boundary)),
        check_entry("Show canvas boundary", || global::<ViewShow>().get().canvas_boundary, || global::<ViewShow>().update(|v| v.canvas_boundary = !v.canvas_boundary)),
        check_entry("Show sample points", || global::<ViewShow>().get().sample_points, || global::<ViewShow>().update(|v| v.sample_points = !v.sample_points)),
        Entry::Sub("Padding Color".into(), vec![padding("From theme", 0), padding("Light check color", 1), padding("Dark check color", 2), padding("Foreground color", 3), entry("Custom…", || global::<ColorAsk>().set(ColorAsk(3)))]),
        check_entry("Fullscreen", || global::<ViewShow>().get().fullscreen, toggle_fullscreen),
        Entry::Sub("Display Filters".into(), display_filter_entries()),
        check_entry("Dot for dot", || !global::<ViewShow>().get().physical_size, toggle_dot_for_dot),
        Entry::Sep,
    ])
}

/// The stack of filters as a list, first applied first.
fn filter_stack(mut code: u32) -> Vec<u8> {
    std::iter::from_fn(|| {
        let k = (code & 7) as u8;
        code >>= 3;
        (k != 0).then_some(k)
    })
    .collect()
}

/// Switches a filter on (on top of the stack) or off.
fn toggle_filter(code: u32, kind: u8) -> u32 {
    let mut stack = filter_stack(code);
    match stack.iter().position(|k| *k == kind) {
        Some(at) => drop(stack.remove(at)),
        None => stack.push(kind),
    }
    stack.iter().rev().fold(0, |code, k| (code << 3) | u32::from(*k))
}

/// GIMP's Display Filters stack; each kind once here, without Clip Warning (8-bit display values never clip).
fn display_filter_entries() -> Vec<Entry> {
    let kind = |label: &str, k: u8| check_entry(label, move || filter_stack(global::<ViewShow>().get().filters).contains(&k), move || global::<ViewShow>().update(|v| v.filters = toggle_filter(v.filters, k)));
    vec![
        check_entry("No filter", || global::<ViewShow>().get().filters == 0, || global::<ViewShow>().update(|v| v.filters = 0)),
        kind("Protanopia", 1),
        kind("Deuteranopia", 2),
        kind("Tritanopia", 3),
        kind("Gamma", 4),
        kind("High contrast", 5),
        kind("ACES RRT", 6),
        Entry::Sep,
        Entry::Field("Gamma value", Rc::new(|| global::<ViewShow>().get().gamma as f64), Rc::new(|x| global::<ViewShow>().update(|v| v.gamma = x as f32)), (0.01, 10.0)),
        Entry::Field("Contrast cycles", Rc::new(|| global::<ViewShow>().get().contrast as f64), Rc::new(|x| global::<ViewShow>().update(|v| v.contrast = x as f32)), (0.01, 10.0)),
        Entry::Field("ACES exposure", Rc::new(|| global::<ViewShow>().get().exposure as f64), Rc::new(|x| global::<ViewShow>().update(|v| v.exposure = x as f32)), (-10.0, 10.0)),
    ]
}

/// The zoom that counts as 100%. With Dot for Dot off (`gimp_display_shell_scale_set_dot_for_dot`) an image inch covers
/// a screen inch: the monitor resolution (Preferences > Display, GIMP's default 96) over the image's resolution (non-square
/// pixels use the horizontal value).
fn view_unit() -> f32 {
    if global::<ViewShow>().get().physical_size { (pref_value("monitor-resolution", 96.0) / session().model().resolution.x) as f32 } else { 1.0 }
}

/// The zoom percentage stays, the pixels on screen change.
fn toggle_dot_for_dot() {
    let mut v = effective_vp();
    let size = global::<ViewSize>().get();
    let old = view_unit();
    global::<ViewShow>().update(|s| s.physical_size = !s.physical_size);
    let factor = view_unit() / old;
    (v.pan_x, v.pan_y) = (size.0 / 2.0 - (size.0 / 2.0 - v.pan_x) * factor, size.1 / 2.0 - (size.1 / 2.0 - v.pan_y) * factor);
    v.zoom *= factor;
    store_vp(v);
}

fn effective_vp() -> Viewport {
    let size = global::<ViewSize>().get();
    match global::<Vp>().get().0 {
        Some([zoom, pan_x, pan_y]) => Viewport { zoom, pan_x, pan_y },
        None => {
            let (iw, ih) = session().image_size();
            // Preferences > Display 的初始縮放:貼合視窗或 1:1(置中)。
            if pref_index("initial-zoom", 0) == 1 {
                let zoom = view_unit();
                return Viewport { zoom, pan_x: (size.0 - iw as f32 * zoom) / 2.0, pan_y: (size.1 - ih as f32 * zoom) / 2.0 };
            }
            fit_with_margin(iw as f32, ih as f32, size.0, size.1, FIT_MARGIN)
        }
    }
}

/// 符合視窗時四周留 `margin`,貼邊的控制點才抓得到(GIMP 是貼滿,這裡刻意不同)。
pub(crate) fn fit_with_margin(iw: f32, ih: f32, w: f32, h: f32, margin: f32) -> Viewport {
    let mut v = Viewport::fit(iw, ih, (w - 2.0 * margin).max(1.0), (h - 2.0 * margin).max(1.0));
    v.pan_by(margin, margin);
    v
}

/// The part of the image the canvas shows, in image pixels; `None` before the canvas has a size.
fn visible_rect() -> Option<gimp_engine::Rect> {
    let size = global::<ViewSize>().get_untracked();
    let (w, h) = (size.0, size.1);
    let (iw, ih) = session().image_size();
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let vp = effective_vp();
    let (x0, y0) = vp.screen_to_image(0.0, 0.0);
    let (x1, y1) = vp.screen_to_image(w, h);
    let clamp = |v: f32, max: u32| v.clamp(0.0, max as f32) as u32;
    let (left, top) = (clamp(x0.min(x1), iw), clamp(y0.min(y1), ih));
    let (right, bottom) = (clamp(x0.max(x1), iw), clamp(y0.max(y1), ih));
    Some(gimp_engine::Rect::new(left as i32, top as i32, right - left, bottom - top))
}

fn store_vp(v: Viewport) {
    remember_zoom(v.zoom);
    global::<Vp>().set(Vp(Some([v.zoom, v.pan_x, v.pan_y])));
}

thread_local! {
    /// View > Revert Zoom (`gimp_display_shell_scale_save_revert_values`): the viewport before the last zoom change,
    /// and when zooming last happened. Changes closer than `SCALE_TIMEOUT` (2 s) count as one.
    static REVERT_ZOOM: Cell<(Option<[f32; 3]>, Option<Instant>)> = const { Cell::new((None, None)) };
}

fn remember_zoom(new_zoom: f32) {
    let Some(old @ [zoom, ..]) = global::<Vp>().get_untracked().0 else { return };
    if zoom == new_zoom {
        return;
    }
    let (saved, last) = REVERT_ZOOM.get();
    let keep = last.is_some_and(|t| t.elapsed().as_secs() < 2);
    REVERT_ZOOM.set((if keep { saved } else { Some(old) }, Some(Instant::now())));
}

fn revert_zoom() {
    let (Some([zoom, pan_x, pan_y]), _) = REVERT_ZOOM.get() else { return };
    // Reverting saves the current one, so a second revert goes back.
    REVERT_ZOOM.set((REVERT_ZOOM.get().0, None));
    store_vp(Viewport { zoom, pan_x, pan_y });
}

/// Stores a viewport the user scrolled or zoomed, keeping the image reachable.
fn store_user_vp(mut v: Viewport) {
    let size = global::<ViewSize>().get();
    let (iw, ih) = session().image_size();
    clamp_pan(&mut v, (size.0, size.1), (iw as f32, ih as f32));
    store_vp(v);
}

/// Every image keeps its own zoom, scroll, flip and rotation (GIMP keeps them per display): stores the ones of the image
/// being left and brings back those of the image now shown, which starts whole the first time.
fn swap_view(ws: &Workspace) {
    thread_local! {
        static SHOWN: RefCell<Option<Session>> = const { RefCell::new(None) };
        static VIEWS: RefCell<Vec<(Session, Vp, Turn)>> = const { RefCell::new(Vec::new()) };
    }
    let (now, open) = (ws.active(), ws.sessions());
    let left = SHOWN.replace(Some(now.clone()));
    VIEWS.with_borrow_mut(|views| {
        if let Some(left) = left.filter(|s| !s.is_same(&now)) {
            views.retain(|v| !v.0.is_same(&left));
            views.push((left, global::<Vp>().get_untracked(), global::<Turn>().get_untracked()));
        }
        views.retain(|v| open.iter().any(|s| s.is_same(&v.0)));
        let (vp, turn) = views.iter().find(|v| v.0.is_same(&now)).map_or_else(Default::default, |v| (v.1.clone(), v.2.clone()));
        global::<Vp>().set(vp);
        global::<Turn>().set(turn);
    });
}

/// The tab being dragged along the tab strip.
#[derive(Clone, Copy)]
struct TabDrag(usize);

/// Pumps engine events and publishes the model to the UI signal when it changed.
fn refresh_model() {
    // Another document became the active one: show it whole, and drop what belonged to the previous one.
    thread_local! {
        static LAST_EPOCH: Cell<u64> = const { Cell::new(0) };
    }
    let ws = workspace();
    let switched = LAST_EPOCH.replace(ws.epoch()) != ws.epoch();
    if switched {
        swap_view(&ws);
        REVERT_ZOOM.set((None, None));
        global::<Drag>().set(Drag(None));
        global::<LayoutDraft>().set(LayoutDraft::default());
        global::<GridDraft>().set(GridDraft(None));
        global::<CanvasDraft>().set(CanvasDraft::reopened());
        global::<LayerBoundsDraft>().set(LayerBoundsDraft::default());
    }
    let tabs = Tabs(ws.tabs(), ws.active_index());
    if global::<Tabs>().get() != tabs {
        global::<Tabs>().set(tabs);
    }
    let s = session();
    s.pump();
    close_saved_tab();
    thread_local! {
        static CLOCK: Instant = Instant::now();
    }
    s.tool_tick(CLOCK.with(|c| c.elapsed().as_millis() as u64));
    // The documents in the background: their events (a task that finishes after the tab was switched away) still have
    // to be applied, and the Images panel redraws a thumbnail when any of them changed.
    let others: Vec<(u64, u64)> = ws
        .sessions()
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != ws.active_index())
        .map(|(_, o)| {
            o.pump();
            let m = o.model();
            (m.revision, m.overview_serial)
        })
        .collect();
    if global::<BackgroundDocs>().get().0 != others {
        global::<BackgroundDocs>().set(BackgroundDocs(others));
    }
    // A crop changes the image size: show the whole image again instead of an arbitrary part of the old one.
    thread_local! {
        static LAST_SIZE: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    }
    let size = s.image_size();
    if LAST_SIZE.replace(size) != size {
        global::<Vp>().set(Vp(None));
    }
    // Zoom requests of the active tool.
    for action in s.take_view_actions() {
        apply_view_action(action);
    }
    // The tool clears its band when a result arrives, which happens without any pointer event.
    publish_rubber();
    let m = s.model();
    // Remember which tool each toolbox group showed last.
    if let Some(t) = &m.tool_id {
        if let Some(g) = group_of(&t.0) {
            let i = tool_groups()[g].iter().position(|x| *x == t.0).unwrap_or(0);
            let recent = global::<Recent>();
            if recent.get().0[g] != i {
                let mut all = recent.get().0;
                all[g] = i;
                recent.set(Recent(all));
            }
        }
    }
    // Two documents can be at the same serial (a new one starts where the empty default does).
    if switched || global::<ModelSig>().get().0.serial != m.serial {
        global::<ModelSig>().set(ModelSig(m));
    }
}

fn dispatch(intent: Intent) {
    // 檔案提示(「Opened …」)蓋在引擎訊息之上:下一個動作就收掉,否則這個動作的錯誤看不到。
    if !global::<FileStatus>().get_untracked().0.is_empty() {
        global::<FileStatus>().set(FileStatus(String::new()));
    }
    match intent {
        // The system clipboard is where Paste takes its picture from, so it is read first (`gimp_clipboard`).
        Intent::Paste { .. } | Intent::PasteInto | Intent::PasteIntoInPlace => spawn_detached(async move {
            take_system_image().await;
            session().dispatch(match intent {
                // GIMP 把貼上的圖置中於目前看得到的範圍。
                Intent::Paste { floating, in_place: false } => match visible_rect() {
                    Some(view) => Intent::PasteInView { floating, view },
                    None => intent,
                },
                _ => intent,
            });
            if session().take_preview_cancelled() {
                close_preview_dialogs();
            }
            refresh_model();
        }),
        _ => {
            let copies = matches!(intent, Intent::Copy | Intent::Cut | Intent::CopyVisible);
            session().dispatch(intent);
            if session().take_preview_cancelled() {
                close_preview_dialogs();
            }
            refresh_model();
            if copies {
                offer_system_image();
            }
        }
    }
}

/// 濾鏡預覽因為別的編輯被取消:關掉預覽它的對話框(GIMP 的濾鏡工具被 HALT 時一起消失)。
fn close_preview_dialogs() {
    global::<AdjustOpen>().set(AdjustOpen(None));
    global::<AdjustPick>().set(AdjustPick(None));
    global::<AdjustDrag>().set(AdjustDrag(false));
    global::<CurvesOpen>().set(CurvesOpen(false));
    global::<CurvesPick>().set(CurvesPick(false));
    global::<OffsetOpen>().set(OffsetOpen(None));
    global::<OffsetDrag>().set(OffsetDrag(false));
}

/// The system clipboard's image as it was after our last copy or paste: while it is unchanged, Paste uses the engine's
/// own clipboard, which keeps the precision and the position.
static SYSTEM_IMAGE: Mutex<Option<String>> = Mutex::new(None);

/// Off for headless tests: only a real platform answers a read of the system clipboard's image.
static SYSTEM_EXCHANGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

#[doc(hidden)]
pub fn disable_system_clipboard() {
    SYSTEM_EXCHANGE.store(false, std::sync::atomic::Ordering::Relaxed);
}

// ponytail: encodes and decodes on the UI thread; move to a worker if large copies feel slow.
fn offer_system_image() {
    if !SYSTEM_EXCHANGE.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Some(png) = app_core::system_clipboard::clipboard_png() else { return };
    nsh_core::element::set_clipboard_image(app_core::system_clipboard::png_data_uri(&png));
    spawn_detached(async {
        let image = nsh_core::element::clipboard_image().await;
        *SYSTEM_IMAGE.lock().unwrap() = image.map(|i| i.url);
    });
}

async fn take_system_image() {
    if !SYSTEM_EXCHANGE.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Some(image) = nsh_core::element::clipboard_image().await else { return };
    if SYSTEM_IMAGE.lock().unwrap().as_deref() == Some(image.url.as_str()) {
        return;
    }
    let Some((extension, bytes)) = app_core::system_clipboard::decode_data_uri(&image.url) else { return };
    if app_core::system_clipboard::set_clipboard_image_file(&bytes, extension).is_ok() {
        *SYSTEM_IMAGE.lock().unwrap() = Some(image.url);
    }
}

// ---- input trace (CANVAS_TRACE=1): how fast the pointer events arrive and how long they take to reach the screen ----

fn trace_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CANVAS_TRACE").is_some())
}

/// When the newest pointer event arrived, and for every upload since then how old that event was.
static LAST_INPUT: Mutex<Option<Instant>> = Mutex::new(None);
static UPLOAD_LAGS: Mutex<Vec<f32>> = Mutex::new(Vec::new());

/// Called by the renderer after it uploaded tiles: records how old the newest pointer event was.
pub(crate) fn note_upload() {
    if !trace_on() {
        return;
    }
    if let Some(t) = *LAST_INPUT.lock().unwrap() {
        UPLOAD_LAGS.lock().unwrap().push(t.elapsed().as_secs_f32() * 1000.0);
    }
}

thread_local! {
    /// (arrival time, position in points, time spent dispatching it in ms) of every pointer event of the open stroke.
    static TRACE: RefCell<Vec<(Instant, (f32, f32), f32, f64)>> = const { RefCell::new(Vec::new()) };
}

fn percentile(v: &mut [f32], p: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() - 1) as f32 * p) as usize]
}

fn write_trace() {
    let ev = TRACE.with(|t| std::mem::take(&mut *t.borrow_mut()));
    let mut lags = std::mem::take(&mut *UPLOAD_LAGS.lock().unwrap());
    if ev.len() < 2 {
        return;
    }
    let span = ev.last().unwrap().0.duration_since(ev[0].0).as_secs_f32().max(1e-3);
    let mut gaps: Vec<f32> = ev.windows(2).map(|w| w[1].0.duration_since(w[0].0).as_secs_f32() * 1000.0).collect();
    let mut dist: Vec<f32> =
        ev.windows(2).map(|w| ((w[1].1.0 - w[0].1.0).powi(2) + (w[1].1.1 - w[0].1.1).powi(2)).sqrt()).collect();
    let mut disp: Vec<f32> = ev.iter().map(|e| e.2).collect();
    // How far handling falls behind the pointer: arrival time against the time the system stamped on the event.
    let mut late: Vec<f32> = ev.iter().map(|e| (e.0.duration_since(ev[0].0).as_secs_f64() * 1000.0 - (e.3 - ev[0].3)) as f32).collect();
    let least = late.iter().copied().fold(f32::MAX, f32::min);
    late.iter_mut().for_each(|v| *v -= least);
    let slow = gaps.iter().filter(|g| **g > 20.0).count();
    let text = format!(
        "pointer events {} in {:.2} s = {:.0} events/s\n\
         gap between events (ms): p50 {:.1}  p95 {:.1}  max {:.1}  ({} gaps over 20 ms)\n\
         distance between events (points): p50 {:.1}  p95 {:.1}  max {:.1}\n\
         UI thread per event (ms): p50 {:.2}  p95 {:.2}  max {:.2}\n\
         events waiting in the queue (ms behind): p50 {:.0}  p95 {:.0}  max {:.0}\n\
         newest event age at upload (ms), {} uploads: p50 {:.1}  p95 {:.1}  max {:.1}\n",
        ev.len(),
        span,
        ev.len() as f32 / span,
        percentile(&mut gaps.clone(), 0.5),
        percentile(&mut gaps.clone(), 0.95),
        percentile(&mut gaps, 1.0),
        slow,
        percentile(&mut dist.clone(), 0.5),
        percentile(&mut dist.clone(), 0.95),
        percentile(&mut dist, 1.0),
        percentile(&mut disp.clone(), 0.5),
        percentile(&mut disp.clone(), 0.95),
        percentile(&mut disp, 1.0),
        percentile(&mut late.clone(), 0.5),
        percentile(&mut late.clone(), 0.95),
        percentile(&mut late, 1.0),
        lags.len(),
        percentile(&mut lags.clone(), 0.5),
        percentile(&mut lags.clone(), 0.95),
        percentile(&mut lags, 1.0),
    );
    eprintln!("{text}");
    // Append (one block per stroke, numbered) so several strokes in one session are all kept.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open("stroke-trace.txt") {
        use std::io::Write;
        let _ = writeln!(file, "--- stroke {n} ---\n{text}");
    }
}

/// Touch events (the mouse is reported as a touch too) drive every tool through the tool framework: a real press
/// event, every sample the platform merged, and for a pen its pressure and tilt. A right-button drag (pan) produces no
/// touch events at all, so panning stays on the mouse events.
fn tool_touch(e: &nsh_core::TouchEvent) {
    use app_core::tool::{Button, Mods, PointerSample, PointerSource, RawPointer};
    use nsh_core::{PointerType, TouchPhase};
    let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
    if workspace().is_empty() {
        return;
    }
    let vp = effective_vp();
    let pos = (p.page.x.0, p.page.y.0);
    if e.phase == TouchPhase::Start {
        // A brush locked to the view follows its rotation and flip.
        session().set_view_turn(global::<Turn>().get_untracked().0);
    }
    if global::<Hand>().get().0 || global::<Panning>().get_untracked().0 {
        let drag = global::<Drag>();
        match e.phase {
            TouchPhase::Start => drag.set(Drag(Some(pos))),
            TouchPhase::Move => {
                if let Some((x, y)) = drag.get().0 {
                    let mut v = vp;
                    v.pan_by(pos.0 - x, pos.1 - y);
                    store_user_vp(v);
                }
                drag.set(Drag(Some(pos)));
            }
            _ => drag.set(Drag(None)),
        }
        return;
    }
    // Device Status:最後一次輸入的裝置;只在換裝置時更新。
    let device = match p.pointer_type {
        PointerType::Mouse => "Mouse",
        PointerType::Pen if p.eraser => "Pen eraser",
        PointerType::Pen => "Pen",
        _ => "Touch",
    };
    if global::<LastDevice>().get_untracked().0 != device {
        switch_device(global::<LastDevice>().get_untracked().0, device);
        global::<LastDevice>().set(LastDevice(device));
    }
    global::<Hover>().set(Hover(match e.phase {
        TouchPhase::Cancel => None,
        TouchPhase::End if !matches!(p.pointer_type, PointerType::Mouse) => None,
        _ => Some(unturned(p.location.x.0, p.location.y.0).into()),
    }));
    let img = |x: f32, y: f32| {
        let (x, y) = unturned(x, y);
        vp.screen_to_image(x, y)
    };
    // Curves' Pick: drag on the image, the release reads the colour (Shift adds a point, Ctrl one on every channel).
    if global::<CurvesPick>().get_untracked().0 {
        if e.phase == TouchPhase::End {
            let (x, y) = img(p.location.x.0, p.location.y.0);
            let at = (x.floor() as i32, y.floor() as i32);
            if let Some(c) = session().layer_color_at(at) {
                let has_alpha = model().layers.iter().any(|l| l.active && l.has_alpha);
                let mut d = global::<CurvesDraft>().get();
                d.0.pick([c.r as f64, c.g as f64, c.b as f64], has_alpha.then_some(c.a as f64));
                if e.modifiers.shift || e.modifiers.ctrl {
                    d.0.add_picked(e.modifiers.ctrl);
                    preview_values("Curves", "gimp:curves", d.0.args());
                }
                global::<CurvesDraft>().set(d);
            }
        }
        if matches!(e.phase, TouchPhase::End | TouchPhase::Cancel) {
            global::<CurvesPick>().set(CurvesPick(false));
        }
        return;
    }
    if global::<OffsetDrag>().get_untracked().0 {
        thread_local! {
            static FROM: Cell<Option<(f32, f32, f64, f64)>> = const { Cell::new(None) };
        }
        let (x, y) = img(p.location.x.0, p.location.y.0);
        match e.phase {
            TouchPhase::Start => {
                let d = global::<OffsetDraft>().get_untracked();
                FROM.set(Some((x, y, d.x, d.y)));
            }
            TouchPhase::Move => {
                let Some((x0, y0, dx, dy)) = FROM.get() else { return };
                global::<OffsetDraft>().set(OffsetDraft { x: (dx + f64::from(x - x0)).round(), y: (dy + f64::from(y - y0)).round() });
                preview_offset();
            }
            _ => {
                FROM.set(None);
                global::<OffsetDrag>().set(OffsetDrag(false));
            }
        }
        return;
    }
    // Brightness-Contrast's drag (`gimp_brightness_contrast_tool_motion`): right raises the contrast, up the brightness, one
    // step per image pixel.
    if global::<AdjustDrag>().get_untracked().0 {
        thread_local! {
            static FROM: Cell<Option<(f32, f32, f64, f64)>> = const { Cell::new(None) };
        }
        let (x, y) = img(p.location.x.0, p.location.y.0);
        let Some(a) = global::<AdjustOpen>().get_untracked().0 else { return };
        let value = |key: &'static str| color_value(a.filter, key, 0.0);
        if a.proc != "gimp:brightness-contrast" {
            // 簡化版的畫面控制:暈影按下處是中心、拖出去的距離是半徑;線性動態模糊拖出的線是長度與角度。
            let Some(layer) = active_layer() else { return };
            let (w, h) = (layer.size.w.max(1) as f32, layer.size.h.max(1) as f32);
            let (lx, ly) = (x - layer.offset.x as f32, y - layer.offset.y as f32);
            match e.phase {
                TouchPhase::Start => {
                    FROM.set(Some((lx, ly, 0.0, 0.0)));
                    if a.proc == "gimp:vignette" {
                        set_color_value(a.filter, "x", f64::from(lx / w));
                        a.set("y", f64::from(ly / h));
                    }
                }
                TouchPhase::Move => {
                    let Some((x0, y0, ..)) = FROM.get() else { return };
                    let (dx, dy) = (lx - x0, ly - y0);
                    if a.proc == "gimp:vignette" {
                        // `gegl:vignette` 的半徑 1 = 到角落的距離(影像對角線的一半)。
                        a.set("radius", f64::from((dx * dx + dy * dy).sqrt() / ((w * w + h * h).sqrt() / 2.0)).clamp(0.0, 3.0));
                    } else {
                        set_color_value(a.filter, "length", f64::from((dx * dx + dy * dy).sqrt()).min(1000.0));
                        a.set("angle", f64::from((-dy).atan2(dx).to_degrees()));
                    }
                }
                _ => {
                    FROM.set(None);
                    global::<AdjustDrag>().set(AdjustDrag(false));
                }
            }
            return;
        }
        match e.phase {
            TouchPhase::Start => FROM.set(Some((x, y, value("brightness"), value("contrast")))),
            TouchPhase::Move => {
                let Some((x0, y0, brightness, contrast)) = FROM.get() else { return };
                a.set("brightness", (brightness + f64::from(y0 - y)).round().clamp(-127.0, 127.0));
                a.set("contrast", (contrast + f64::from(x - x0)).round().clamp(-127.0, 127.0));
            }
            _ => {
                FROM.set(None);
                global::<AdjustDrag>().set(AdjustDrag(false));
            }
        }
        return;
    }
    // A Levels picker takes the next press on the image; the rest of that press never reaches the tool.
    thread_local! {
        static PICK_PRESS: Cell<bool> = const { Cell::new(false) };
    }
    if let (Some(target), TouchPhase::Start) = (global::<AdjustPick>().get_untracked().0, e.phase) {
        let (x, y) = img(p.location.x.0, p.location.y.0);
        PICK_PRESS.set(true);
        global::<AdjustPick>().set(AdjustPick(None));
        if let Some(a) = global::<AdjustOpen>().get_untracked().0 {
            adjust_picked(&a, target, (x, y));
        }
        return;
    }
    if PICK_PRESS.get() {
        if matches!(e.phase, TouchPhase::End | TouchPhase::Cancel) {
            PICK_PRESS.set(false);
        }
        return;
    }
    let mouse = p.pointer_type == PointerType::Mouse;
    // A device without pressure reports 0.5 while down (DOM convention); the engine wants 1.0 for those.
    let pressure = |v: f32| if mouse { 1.0 } else { v };
    let raw = RawPointer {
        pos: img(p.location.x.0, p.location.y.0),
        screen_pos: (p.page.x.0, p.page.y.0),
        mods: Mods { shift: e.modifiers.shift, ctrl: e.modifiers.ctrl, alt: e.modifiers.alt },
        time_us: (e.timestamp * 1000.0) as u64,
        source: match p.pointer_type {
            PointerType::Mouse => PointerSource::Mouse,
            PointerType::Pen if p.eraser => PointerSource::Eraser,
            PointerType::Pen => PointerSource::Pen,
            _ => PointerSource::Touch,
        },
        pressure: pressure(p.pressure),
        tilt: (p.tilt_x, p.tilt_y),
        image_per_screen: 1.0 / vp.zoom.max(1e-4),
        coalesced: p
            .coalesced
            .iter()
            .map(|c| PointerSample {
                pos: img(c.location.x.0, c.location.y.0),
                pressure: pressure(c.pressure),
                tilt: (c.tilt_x, c.tilt_y),
                time_us: (c.timestamp * 1000.0) as u64,
            })
            .collect(),
    };
    let arrived = Instant::now();
    let s = session();
    // The Text tool: pressing on the active text layer puts the insertion point there (Shift extends the selection),
    // dragging selects.
    if model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT)
        && matches!(e.phase, TouchPhase::Start | TouchPhase::Move)
    {
        // A press on one of the box's handles (or Alt inside the box) drags the box: no caret or selection from it.
        thread_local! {
            static ON_HANDLE: Cell<bool> = const { Cell::new(false) };
        }
        if e.phase == TouchPhase::Start {
            let on = active_layer().filter(|l| l.text.is_some()).is_some_and(|l| {
                let rect = (l.offset.x as f32, l.offset.y as f32, (l.offset.x + l.size.w as i32) as f32, (l.offset.y + l.size.h as i32) as f32);
                let inside = raw.pos.0 >= rect.0 && raw.pos.0 < rect.2 && raw.pos.1 >= rect.1 && raw.pos.1 < rect.3;
                text_tool::handle_at(rect, raw.pos, text_tool::handle_size(1.0 / vp.zoom.max(1e-4))).is_some() || (e.modifiers.alt && inside)
            });
            ON_HANDLE.set(on);
        }
        if !ON_HANDLE.get() {
        if let (Some(layer), Some(i)) = (active_layer().filter(|l| l.text.is_some()), s.text_index_at(raw.pos.0, raw.pos.1)) {
            // Presses in quick succession on the same spot: the second selects the word, the third the line
            // (`gimp_text_tool_editor_button_press`); the drag that follows leaves that selection alone.
            thread_local! {
                static CLICKS: Cell<(f64, (f32, f32), u8)> = const { Cell::new((-1e9, (0.0, 0.0), 0)) };
            }
            if e.phase == TouchPhase::Start {
                let (t, at, n) = CLICKS.get();
                let near = (raw.pos.0 - at.0).abs() <= 4.0 && (raw.pos.1 - at.1).abs() <= 4.0;
                CLICKS.set((e.timestamp, raw.pos, if near && e.timestamp - t < 500.0 && n < 3 { n + 1 } else { 1 }));
            }
            let clicks = CLICKS.get().2;
            let text = layer.text.as_ref().map_or("", |t| t.text.as_str());
            let c = match (e.phase, clicks) {
                (TouchPhase::Start, 2) => {
                    let (lo, hi) = app_core::text_edit::word_at(text, i);
                    app_core::text_edit::Caret { anchor: lo, caret: hi }
                }
                (TouchPhase::Start, 3) => {
                    let (lo, hi) = app_core::text_edit::line_at(text, i);
                    app_core::text_edit::Caret { anchor: lo, caret: hi }
                }
                (_, 2 | 3) => text_caret(layer.id, text),
                _ => {
                    let anchor = match (e.phase, TEXT_CARET.get()) {
                        (TouchPhase::Start, Some((l, c))) if l == layer.id && e.modifiers.shift => c.anchor,
                        (TouchPhase::Start, _) => i,
                        (_, Some((l, c))) if l == layer.id => c.anchor,
                        _ => i,
                    };
                    app_core::text_edit::Caret { anchor, caret: i }
                }
            };
            TEXT_CARET.set(Some((layer.id, c)));
            // The transparent input holds the keyboard and the selection the typing replaces.
            focus_text_field(Some((layer.text.as_ref().map_or("", |t| t.text.as_str()), c)));
        }
        }
    }
    // The Move tool also grabs sample points (`gimp_move_tool`: guides and sample points near the pointer); dropping one
    // outside the image removes it.
    if model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::move_tool::MOVE) {
        let drag = global::<SampleDrag>();
        match (e.phase, drag.get().0) {
            (TouchPhase::Start, _) => {
                let points = if global::<ViewShow>().get_untracked().sample_points { model().sample_points } else { vec![] };
                let grab = points.iter().find(|sp| {
                    let (dx, dy) = ((sp.x as f32 + 0.5 - raw.pos.0) * vp.zoom, (sp.y as f32 + 0.5 - raw.pos.1) * vp.zoom);
                    (dx * dx + dy * dy).sqrt() <= 8.0
                });
                if let Some(sp) = grab {
                    drag.set(SampleDrag(Some((sp.id, sp.x as f32 + 0.5, sp.y as f32 + 0.5))));
                    return;
                }
            }
            (TouchPhase::Move, Some((id, _, _))) => {
                drag.set(SampleDrag(Some((id, raw.pos.0, raw.pos.1))));
                return;
            }
            (TouchPhase::End, Some((id, _, _))) => {
                drag.set(SampleDrag(None));
                let (w, h) = s.image_size();
                let (x, y) = (raw.pos.0.floor() as i32, raw.pos.1.floor() as i32);
                dispatch(if x >= 0 && y >= 0 && x < w as i32 && y < h as i32 { Intent::MoveSamplePoint(id, x, y) } else { Intent::RemoveSamplePoint(id) });
                return;
            }
            (TouchPhase::Cancel, Some(_)) => {
                drag.set(SampleDrag(None));
                return;
            }
            _ => {}
        }
    }
    // 籠套與 N 點變形的移動只看最新位置,而每次處理要幾十毫秒:逐一處理會在系統佇列裡排隊,畫面照著拖過的
    // 路線慢慢重播。只留最新的一個,由 8 ms 的定時器取出(見 `latest_move`)。筆畫類工具每個取樣都要,不能這樣做。
    let latest_only = model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::npd_tool::NPOINT_DEFORM || t.0 == app_core::tool::builtin::cage_tool::CAGE);
    if e.phase != TouchPhase::Move {
        flush_move();
    }
    match e.phase {
        TouchPhase::Start => {
            if trace_on() {
                UPLOAD_LAGS.lock().unwrap().clear();
            }
            s.pointer_down(&raw, Button::Primary);
        }
        TouchPhase::Move => {
            if trace_on() {
                *LAST_INPUT.lock().unwrap() = Some(arrived);
            }
            if latest_only {
                let raw = raw.clone();
                latest_move(move || session().pointer_moved(&raw));
            } else {
                s.pointer_moved(&raw);
            }
        }
        TouchPhase::End => {
            s.pointer_up(&raw, Button::Primary);
            if trace_on() {
                write_trace();
            }
        }
        TouchPhase::Cancel => s.pointer_lost(&raw),
    }
    // A mouse sends hundreds of moves a second; redrawing the panels for each one falls behind the pointer, so during
    // a drag the 8 ms UI tick publishes the model instead.
    if e.phase != TouchPhase::Move {
        publish_rubber();
        refresh_model();
    }
    // The whole cost of the event on the UI thread, the panels that redraw with the model included.
    if trace_on() && e.phase == TouchPhase::Move {
        let ms = arrived.elapsed().as_secs_f32() * 1000.0;
        TRACE.with(|t| t.borrow_mut().push((arrived, (p.location.x.0, p.location.y.0), ms, e.timestamp)));
    }
    // The Text tool: after a click the transparent input holds the keyboard, whether there is a layer or only a pending frame.
    if e.phase == TouchPhase::End && model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT) && (s.text_pending() || active_layer().is_some_and(|l| l.text.is_some())) {
        focus_text_field(None);
    }
}

fn arrow_dir(code: &str) -> Option<app_core::tool::Dir> {
    use app_core::tool::Dir;
    match code {
        "ArrowLeft" => Some(Dir::Left),
        "ArrowRight" => Some(Dir::Right),
        "ArrowUp" => Some(Dir::Up),
        "ArrowDown" => Some(Dir::Down),
        _ => None,
    }
}

fn send_arrow(dir: app_core::tool::Dir, shift: bool, pressed: bool) {
    use app_core::tool::{Key, KeyEvent, Mods};
    let s = session();
    s.set_view_scale(1.0 / effective_vp().zoom.max(1e-4));
    s.tool_key(&KeyEvent { key: Key::Arrow(dir), mods: Mods { shift, ctrl: false, alt: false }, pressed });
    refresh_model();
}

/// The toggle key (Ctrl) went down or up: the tools that react to it (Measure's orientation) hear it.
fn send_modifier(pressed: bool, e: &nsh_core::KeyEvent) {
    use app_core::tool::{ModKey, Mods};
    session().modifier_changed(ModKey::Ctrl, pressed, Mods { shift: e.modifiers.shift, ctrl: pressed, alt: e.modifiers.alt });
    refresh_model();
}

/// Releasing an arrow ends the move it started.
fn handle_key_up(e: &nsh_core::KeyEvent) {
    thread_local! {
        static LAST_UP: Cell<f64> = const { Cell::new(-1.0) };
    }
    if matches!(&*e.code, "ControlLeft" | "ControlRight") && LAST_UP.replace(e.timestamp) != e.timestamp {
        send_modifier(false, e);
    }
    if matches!(&*e.code, "ControlLeft" | "ControlRight") && global::<LayerSwitch>().get_untracked().0 {
        global::<LayerSwitch>().set(LayerSwitch(false));
    }
    if &*e.code == "Space" {
        global::<Panning>().set(Panning(false));
        global::<Drag>().set(Drag(None));
        if let Some(previous) = SPACE_TOOL.take() {
            set_tool(&previous);
        }
    }
    if let Some(dir) = arrow_dir(&e.code)
        && LAST_UP.replace(e.timestamp) != e.timestamp
    {
        send_arrow(dir, e.modifiers.shift, false);
    }
}

thread_local! {
    /// The tool to return to when the space bar that switched to Move is released.
    static SPACE_TOOL: std::cell::RefCell<Option<ToolId>> = const { std::cell::RefCell::new(None) };
    /// The Text tool's insertion point and selection, with the layer they belong to.
    /// The Text tool's transparent input has the keyboard.
    static TEXT_FOCUS: Cell<bool> = const { Cell::new(false) };
    static TEXT_CARET: Cell<Option<(gimp_engine::LayerId, app_core::text_edit::Caret)>> = const { Cell::new(None) };
}

/// The insertion point of text layer `id`; a layer that has none yet gets one at the end of its text.
fn text_caret(id: gimp_engine::LayerId, text: &str) -> app_core::text_edit::Caret {
    match TEXT_CARET.get() {
        Some((l, c)) if l == id => c,
        _ => app_core::text_edit::Caret::at(text.chars().count()),
    }
}

/// A two-finger rotation by `clockwise` degrees on screen: it turns a pending Rotate, Unified or 3D Transform, else
/// the view. GIMP's rotate gesture only ever turns the view.
fn gesture_rotate(clockwise: f32) {
    // A view flipped once shows a turn of the image the other way round.
    let view = global::<Turn>().get_untracked().0;
    if session().turn_tool(if view.flip_h != view.flip_v { -clockwise } else { clockwise }) {
        refresh_model();
    } else {
        global::<Turn>().update(|t| t.0.rotate(clockwise));
    }
}

/// Keyboard: the active tool gets the key first (Escape cancels a stroke); otherwise GIMP's default shortcuts: each
/// tool's own (from the registry), X swap colours, D default colours (`context-actions.c`).
fn handle_key(e: &nsh_core::KeyEvent, on_canvas: bool) {
    use app_core::tool::{Key, KeyEvent, Mods};
    thread_local! {
        /// The handler sits on two views (canvas and root) so it works wherever the focus is; a key that bubbles
        /// through both is handled once.
        static LAST_KEY: Cell<f64> = const { Cell::new(-1.0) };
    }
    // Held arrows keep moving; every other key acts once.
    if (e.repeat && !e.code.starts_with("Arrow")) || LAST_KEY.replace(e.timestamp) == e.timestamp {
        return;
    }
    // The shortcuts dialog takes the key it is waiting for; no shortcut acts while it is open.
    if global::<ShortcutsOpen>().get_untracked().0 {
        capture_shortcut(e);
        return;
    }
    if matches!(&*e.code, "ControlLeft" | "ControlRight") && !e.repeat {
        send_modifier(true, e);
        return;
    }
    // The Curves dialog takes the arrow keys and Delete for its selected point.
    if global::<CurvesOpen>().get().0 || global::<ResponseCurve>().get().0.is_some() {
        return;
    }
    // Pan mode: the tool must not receive keys.
    if global::<Hand>().get().0 {
        return;
    }
    if &*e.key == "F11" && !e.repeat {
        toggle_fullscreen();
        return;
    }
    // Without a document only the menu items that need none have something to act on (the menus are dimmed the same way).
    if no_document() {
        let combo = prefs::combo(e.modifiers.ctrl || e.modifiers.cmd, e.modifiers.shift, e.modifiers.alt, &key_code(e));
        if let Some(action) = bound_action(&combo).filter(|a| a.starts_with("menu:")) {
            run_action(&action);
        }
        return;
    }
    // Wacom's two-finger rotation arrives as Alt+F13 (clockwise) and Alt+F14, several presses per gesture.
    if e.modifiers.alt && matches!(&*e.code, "F13" | "F14") {
        gesture_rotate(if &*e.code == "F13" { 5.0 } else { -5.0 });
        return;
    }
    if e.modifiers.ctrl && e.modifiers.alt && &*e.code == "KeyF" {
        show_in_file_manager();
        return;
    }
    let m = &e.modifiers;
    let s = session();
    if &*e.key == "Escape" {
        let ev = KeyEvent { key: Key::Escape, mods: Mods { shift: m.shift, ctrl: m.ctrl, alt: m.alt }, pressed: true };
        s.tool_key(&ev);
        refresh_model();
        return;
    }
    if m.ctrl && &*e.code == "KeyH" && !global::<ChooserOpen>().get().0 {
        s.tool_key(&KeyEvent { key: Key::Char('h'), mods: Mods { shift: false, ctrl: true, alt: false }, pressed: true });
        refresh_model();
        return;
    }
    // Ctrl with the arrows and the delete keys moves and deletes by words in the text being edited.
    if m.ctrl && !m.alt && matches!(&*e.key, "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Backspace" | "Delete")
        && model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT)
        && !global::<ChooserOpen>().get().0
        && let Some(layer) = active_layer().filter(|l| l.text.is_some())
    {
        let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
        let along = layer.text.as_ref().is_some_and(|t| t.direction.is_vertical());
        let key = match &*e.key {
            "ArrowUp" if along => "ArrowLeft",
            "ArrowDown" if along => "ArrowRight",
            key => key,
        };
        if let Some((t, c)) = app_core::text_edit::apply_key(&text, text_caret(layer.id, &text), &format!("Ctrl+{key}"), m.shift) {
            TEXT_CARET.set(Some((layer.id, c)));
            if t != text { dispatch(Intent::SetLayerText(t)) } else { refresh_model() }
            return;
        }
    }
    // Shortcuts with Ctrl or Alt work even while text is being typed (the tool gets the first chance at Undo, see
    // `Session::dispatch`).
    let combo = prefs::combo(m.ctrl || m.cmd, m.shift, m.alt, &key_code(e));
    if (m.ctrl || m.cmd || m.alt) && !global::<ChooserOpen>().get().0 {
        // While text is being edited the clipboard keys are the text's, never the layer's.
        let editing = model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT) && active_layer().is_some_and(|l| l.text.is_some());
        if editing && matches!(combo.as_str(), "Ctrl+KeyA" | "Ctrl+KeyC" | "Ctrl+KeyX" | "Ctrl+KeyV") {
            if let Some(layer) = active_layer().filter(|_| combo == "Ctrl+KeyA") {
                let end = layer.text.as_ref().map_or(0, |t| t.text.chars().count());
                TEXT_CARET.set(Some((layer.id, app_core::text_edit::Caret { anchor: 0, caret: end })));
                refresh_model();
            }
        } else if let Some(action) = bound_action(&combo) {
            run_action(&action);
            return;
        }
    }
    // Ctrl+V in the Text tool: the clipboard's text replaces the selection (the side panel's input pastes by itself).
    if (m.ctrl || m.cmd) && !m.alt && !m.shift && &*e.code == "KeyV" && !global::<ChooserOpen>().get().0 {
        if model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT) && active_layer().is_some_and(|l| l.text.is_some()) {
            spawn_detached(async move {
                let clip = nsh_core::element::clipboard_text().await.replace("\r\n", "\n").replace('\r', "\n");
                let Some(layer) = active_layer().filter(|l| l.text.is_some()) else { return };
                if clip.is_empty() {
                    return;
                }
                let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
                let (lo, hi) = text_caret(layer.id, &text).range();
                let chars: Vec<char> = text.chars().collect();
                let (lo, hi) = (lo.min(chars.len()), hi.min(chars.len()));
                let new: String = chars[..lo].iter().chain(clip.chars().collect::<Vec<_>>().iter()).chain(chars[hi..].iter()).collect();
                let at = lo + clip.chars().count();
                TEXT_CARET.set(Some((layer.id, app_core::text_edit::Caret::at(at))));
                dispatch(Intent::SetLayerText(new));
            });
        }
        return;
    }
    if m.ctrl || m.alt || m.cmd || global::<ChooserOpen>().get().0 {
        return;
    }
    // The Text tool edits the active text layer (insertion point, selection with Shift+arrows; see `app_core::text_edit`).
    if model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT) {
        // An empty frame waiting for its first character: the tool makes the layer from it.
        if s.text_pending() {
            let mut chars = e.key.chars();
            let key = match (&*e.key, chars.next(), chars.next()) {
                ("Escape", _, _) => Some(Key::Escape),
                (_, Some(c), None) => Some(Key::Char(c)),
                _ => None,
            };
            if let Some(key) = key {
                s.tool_key(&KeyEvent { key, mods: Mods { shift: m.shift, ctrl: false, alt: false }, pressed: true });
                // The layer must exist before the next key arrives, or that key would find no text layer (and be taken for a
                // tool shortcut): wait for the one command that makes it.
                s.host().executor().flush();
                s.pump();
                refresh_model();
                return;
            }
        }
        if let Some(layer) = active_layer().filter(|l| l.text.is_some()) {
            let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
            let state = text_caret(layer.id, &text);
            // Up and Down keep the horizontal position, which the character columns of `apply_key` cannot.
            // In vertical text they go along the column, which is what Left and Right do for `apply_key`.
            let along = layer.text.as_ref().is_some_and(|t| t.direction.is_vertical());
            let vertical = match &*e.key {
                "ArrowUp" if !along => s.text_index_vertical(state.caret, false),
                "ArrowDown" if !along => s.text_index_vertical(state.caret, true),
                _ => None,
            };
            if let Some(i) = vertical {
                TEXT_CARET.set(Some((layer.id, app_core::text_edit::Caret { anchor: if m.shift { state.anchor } else { i }, caret: i })));
                refresh_model();
                return;
            }
            let key = match &*e.key {
                "ArrowUp" if along => "ArrowLeft",
                "ArrowDown" if along => "ArrowRight",
                key => key,
            };
            if let Some((t, c)) = app_core::text_edit::apply_key(&text, state, key, m.shift) {
                TEXT_CARET.set(Some((layer.id, c)));
                if t != text {
                    dispatch(Intent::SetLayerText(t));
                } else {
                    refresh_model();
                }
                return;
            }
        }
    }
    // GIMP's `space-bar-action` (pan): while Space is held the pointer pans, with or without the button.
    if &*e.code == "Space" && !m.ctrl && !m.alt && !m.cmd {
        space_pressed();
        return;
    }
    // Applies what the active tool holds (rotate, scale).
    if &*e.key == "Enter" {
        let ev = KeyEvent { key: Key::Enter, mods: Mods { shift: m.shift, ctrl: false, alt: false }, pressed: true };
        s.tool_key(&ev);
        refresh_model();
        return;
    }
    // Arrow keys go to the active tool (the move tool nudges the layer).
    if let Some(dir) = arrow_dir(&e.code) {
        send_arrow(dir, m.shift, true);
        return;
    }
    // By physical key, so the shortcuts do not depend on the keyboard layout.
    // Tab moves the focus everywhere but on the canvas, where it is GIMP's "Hide Docks".
    if &*e.key == "Tab" && !on_canvas {
        return;
    }
    if let Some(action) = bound_action(&combo) {
        run_action(&action);
    }
}

fn set_tool(id: &ToolId) {
    if let Some(now) = model().tool_id.filter(|now| now != id) {
        PREVIOUS_TOOL.set(Some(now));
    }
    global::<Hand>().set(Hand(false));
    global::<Drag>().set(Drag(None));
    session().set_tool(id);
    refresh_model();
}

/// Changes an option of the active tool.
fn set_option(name: &str, value: gimp_engine::Value) {
    if name == "shape-type" {
        if let gimp_engine::Value::String(shape) = &value {
            global::<LastShape>().set(LastShape(Some(shape.clone())));
        }
    }
    session().set_tool_option(name, value);
    refresh_model();
}

fn set_stabilizer(k: StabilizerKind) {
    set_option("stabilizer", gimp_engine::Value::String(app_core::tool::builtin::options::stabilizer_name(k).into()));
}

/// Hands the active tool's rubber band to the renderer (`[kind, x0, y0, x1, y1, radius]`, kind 0 rectangle, 1 ellipse,
/// 2 rectangle with rounded corners).
fn publish_rubber() {
    use app_core::tool::OverlayShape;
    let s = session();
    let band = s.host().overlay().shapes.iter().find_map(|(_, shape)| match *shape {
        OverlayShape::Rect { from, to } => Some([0.0, from.0, from.1, to.0, to.1, 0.0]),
        OverlayShape::Ellipse { from, to } => Some([1.0, from.0, from.1, to.0, to.1, 0.0]),
        OverlayShape::RoundRect { from, to, radius } => Some([2.0, from.0, from.1, to.0, to.1, radius]),
        _ => None,
    });
    let mut guides = Guides::default();
    for (_, shape) in &s.host().overlay().shapes {
        match shape {
            // 以四分之一像素為單位的整數:整數的序列化遠比浮點數快,上萬條線時差很多。
            OverlayShape::Mesh(lines) => guides.mesh.extend(lines.iter().flatten().map(|v| (v * 4.0).round() as i32)),
            OverlayShape::Polyline { points, closed } => {
                let mut line: Vec<[f32; 2]> = points.iter().map(|p| [p.0, p.1]).collect();
                line.extend(closed.then(|| line.first().copied()).flatten());
                guides.lines.push(line);
            }
            OverlayShape::Handle { at, kind } => guides.handles.push([at.0, at.1, match kind {
                app_core::tool::HandleKind::Square => 0.0,
                app_core::tool::HandleKind::Circle => 1.0,
                app_core::tool::HandleKind::Selected => 2.0,
            }]),
            OverlayShape::Crosshair { at } => guides.handles.push([at.0, at.1, 0.0]),
            OverlayShape::ShiftSelection { by } => guides.ant_shift = [by.0, by.1],
            OverlayShape::Shade { keep, opacity } => guides.shade = Some([keep.0 .0, keep.0 .1, keep.1 .0, keep.1 .1, *opacity]),
            _ => {}
        }
    }
    // The Text tool's insertion point (a line) and selection (a filled box per row), on the active text layer.
    if model().tool_id.as_ref().is_some_and(|t| t.0 == app_core::tool::builtin::text_tool::TEXT) {
        // While the box is dragged its new bounds are the tool's overlay (drawn above), so the layer's own frame waits.
        let dragging_box = session().host().overlay().shapes.iter().any(|(_, sh)| matches!(sh, app_core::tool::OverlayShape::Rect { .. }));
        if let Some(layer) = active_layer().filter(|l| l.text.is_some()).filter(|_| !session().text_pending() && !dragging_box) {
            let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
            let c = text_caret(layer.id, &text);
            let s = session();
            // The text box: the layer's bounds, dashed like a guide.
            let (x0, y0, x1, y1) = (layer.offset.x as f32, layer.offset.y as f32, (layer.offset.x + layer.size.w as i32) as f32, (layer.offset.y + layer.size.h as i32) as f32);
            guides.lines.push(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]);
            // The handles of the box (`text_tool::handle_rects`): squares outside the corners and edges, a crosshair in the middle.
            let side = text_tool::handle_size(1.0 / effective_vp().zoom.max(1e-4));
            for (h, r) in text_tool::handle_rects((x0, y0, x1, y1), side) {
                if h == text_tool::BoxHandle::Center {
                    guides.handles.push([(r.0 + r.2) / 2.0, (r.1 + r.3) / 2.0, 4.0]);
                } else {
                    guides.lines.push(vec![[r.0, r.1], [r.2, r.1], [r.2, r.3], [r.0, r.3], [r.0, r.1]]);
                }
            }
            if let Some((x, y, h)) = s.text_caret_rect(c.caret) {
                // Vertical text: the insertion point lies across the column.
                let vertical = layer.text.as_ref().is_some_and(|t| t.direction.is_vertical());
                guides.caret = Some(if vertical { [x, y, x + h, y] } else { [x, y, x, y + h] });
            }
            let (lo, hi) = c.range();
            if lo != hi {
                // Row by row: from the start of the selection to the end of its row, and so on.
                let chars: Vec<char> = text.chars().collect();
                let mut from = lo;
                while from < hi {
                    let to = chars[from..hi].iter().position(|ch| *ch == '\n').map_or(hi, |p| from + p);
                    if let (Some(a), Some(b)) = (s.text_caret_rect(from), s.text_caret_rect(to)) {
                        let vertical = layer.text.as_ref().is_some_and(|t| t.direction.is_vertical());
                        guides.fills.push(if vertical { [a.0, a.1, a.0 + a.2, b.1] } else { [a.0, a.1, b.0, b.1 + b.2] });
                    }
                    from = to + 1;
                }
            }
        }
    }
    // The sample points (a point being dragged follows the pointer).
    let dragged = global::<SampleDrag>().get().0;
    let shown = global::<ViewShow>().get().sample_points;
    for sp in model().sample_points.into_iter().filter(|_| shown) {
        let (x, y) = match dragged {
            Some((id, x, y)) if id == sp.id => (x, y),
            _ => (sp.x as f32 + 0.5, sp.y as f32 + 0.5),
        };
        guides.handles.push([x, y, 3.0]);
    }
    // The visible paths; the Paths tool draws the one it edits itself.
    let editing = model().tool_id.as_ref().is_some_and(|t| t.0 == path_tool::PATH);
    for p in model().paths.iter().filter(|p| p.visible && !(p.active && editing)) {
        for stroke in &p.strokes {
            let mut line: Vec<[f32; 2]> = stroke.flatten().into_iter().map(|p| [p.0, p.1]).collect();
            line.extend(stroke.closed.then(|| line.first().copied()).flatten());
            guides.lines.push(line);
        }
    }
    // The image's guides; the ones a drag holds are drawn from the drag's own overlay.
    if !model().hide_guides {
        let (w, h) = s.image_size();
        let held = s.dragged_guides();
        for g in model().guides.iter().filter(|g| !held.contains(&g.id)) {
            let p = g.position as f32;
            guides.lines.push(match g.orientation {
                gimp_engine::Orientation::Horizontal => vec![[0.0, p], [w as f32, p]],
                gimp_engine::Orientation::Vertical => vec![[p, 0.0], [p, h as f32]],
            });
        }
    }
    if global::<Rubber>().get().0 != band {
        global::<Rubber>().set(Rubber(band));
    }
    let pending = Pending(s.pending());
    let unclosed = Unclosed(s.unclosed());
    if global::<Unclosed>().get() != unclosed {
        global::<Unclosed>().set(unclosed);
    }
    if global::<Pending>().get() != pending {
        global::<Pending>().set(pending);
    }
    let fields = s.tool_fields();
    if global::<Fields>().get().0 != fields {
        // A field that disappears never reports its blur.
        if fields.is_empty() {
            global::<ChooserOpen>().set(ChooserOpen(false));
        }
        global::<Fields>().set(Fields(fields));
    }
    if global::<Guides>().get() != guides {
        global::<Guides>().set(guides);
    }
}

/// One typed value of the pending operation: a label and a number field.
fn field_widget(item: ReadSignal<app_core::tool::ToolField>, _index: ReadSignal<usize>) -> impl IntoElement {
    let now = item.get_untracked();
    panel::number_row(now.label, "", move || round3(item.get().value), (now.min, now.max), move |v| {
        session().set_tool_field(item.get_untracked().name, v);
        refresh_model();
    })
}

/// The rotation centre as one of nine places on the frame (GIMP's pivot selector).
fn pivot_selector() -> impl IntoElement {
    let row = |first: u8| {
        let cell = move |n: u8, label: &'static str| {
            control!(button(), || BTN())
                .on_press(move || {
                    session().set_tool_field("pivot", f64::from(first + n));
                    refresh_model();
                })
                .child(text(label).text_color(rgb(TEXT())))
        };
        const MARKS: [[&str; 3]; 3] = [["↖", "↑", "↗"], ["←", "•", "→"], ["↙", "↓", "↘"]];
        let marks = MARKS[usize::from(first / 3)];
        view().flex_row().gap(px(SWATCH_GAP)).child(cell(0, marks[0])).child(cell(1, marks[1])).child(cell(2, marks[2]))
    };
    view().flex_col().gap(px(SWATCH_GAP)).child(row(0)).child(row(3)).child(row(6))
}

/// Something waits for Enter or Escape (see `Session::pending`).
#[derive(Clone, Default, PartialEq)]
struct Pending(bool);

/// The tool is still placing the points of an area: `Some(whether it can be closed)`.
#[derive(Clone, Copy, Default, PartialEq)]
struct Unclosed(Option<bool>);

/// Cancel / Apply, floating at the bottom of the canvas while an operation waits; the same as Escape / Enter.
fn pending_bar() -> impl IntoElement {
    let action = |label: &'static str, key: app_core::tool::Key| {
        control!(button(), || BTN())
            .h(px(PANEL_H))
            .flex_row()
            .items_center()
            .on_press(move || {
                use app_core::tool::{KeyEvent, Mods};
                global::<ChooserOpen>().set(ChooserOpen(false));
                session().tool_key(&KeyEvent { key, mods: Mods::default(), pressed: true });
                refresh_model();
            })
            .child(text(move || label.to_string()).text_color(rgb(TEXT())))
    };
    when(
        || !no_document() && !global::<Hand>().get().0 && global::<Pending>().get().0,
        move || {
            view().absolute().left_0().right_0().bottom_4().flex_row().justify_center().child(
                view()
                    .flex_row()
                    .gap(px(GAP))
                    .p(px(GAP))
                    .bg(rgb(PANEL()))
                    .border_1()
                    .border_color(rgb(BORDER()))
                    .child(action("Cancel", app_core::tool::Key::Escape))
                    .child(when(|| global::<Unclosed>().get().0.is_none(), move || action("Apply", app_core::tool::Key::Enter)))
                    .child(when(
                        || global::<Unclosed>().get().0.is_some(),
                        || {
                            control!(button(), || BTN())
                                .h(px(PANEL_H))
                                .flex_row()
                                .items_center()
                                .on_press(|| {
                                    session().close_shape();
                                    refresh_model();
                                })
                                .child(text("Close cage").text_color(rgb(if global::<Unclosed>().get().0 == Some(true) { TEXT() } else { MUTED() })))
                        },
                    )),
            )
        },
    )
}

/// The pending operation's values.
fn pending_fields() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(PANEL_GAP))
        .child(each(|| global::<Fields>().get().0, |f: &app_core::tool::ToolField| f.name, field_widget))
        .child(when(|| global::<Fields>().get().0.iter().any(|f| f.name == "center-x"), pivot_selector))
        .child(when(
            || model().tool_id.as_ref().is_some_and(|t| t.0 == "gimp:rect-select" || t.0 == "gimp:ellipse-select"),
            || {
                control!(button(), || BTN())
                    .on_press(|| {
                        session().set_tool_field("auto-shrink", 0.0);
                        refresh_model();
                    })
                    .child(text("Auto shrink").text_color(rgb(TEXT())))
            },
        ))
}

/// One option of the active tool in the property bar: a toggle, a choice, or a number typed into an input.
/// Values that went through `f32` would otherwise fill the field with digits.
fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// The options the panel has no component of its own for: a line of text, and a response curve.
fn option_widget(item: ReadSignal<app_core::OptionRow>, _index: ReadSignal<usize>) -> impl IntoElement {
    use app_core::OptionValue;
    // A line of text typed in, applied as it changes.
    let line = view()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .child(text(move || item.get().label).text_color(rgb(TEXT())))
        .child(
            nsh_core::element::input()
                .label(move || item.get().label)
                .value(move || match item.get().value {
                    OptionValue::Text(t) => t,
                    _ => String::new(),
                })
                .on_change(move |t: &str| {
                    session().set_tool_option(&item.get_untracked().name, gimp_engine::Value::String(t.to_owned()));
                    refresh_model();
                })
                .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
                .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
                .flex_1()
                .h(px(PANEL_H))
                .px_2()
                .rounded(px(RADIUS))
                .bg(rgb(BTN()))
                .border_1()
                .border_color(rgb(BORDER()))
                .text_color(rgb(TEXT())),
        );
    // A response curve is edited on a graph, not typed.
    let is_curve = move || item.get().name.ends_with("-curve");
    let curve = view().child(chip(
        move || format!("{}…", item.get().label),
        || false,
        move || {
            let row = item.get_untracked();
            if let OptionValue::Text(text) = row.value {
                let editor = app_core::curve_editor::CurveEditor::from_text(&text);
                global::<ResponseCurve>().set(ResponseCurve(Some((row.name.to_string(), row.label.to_string(), editor))));
            }
        },
    ));
    view()
        .child(when(move || !is_curve() && matches!(item.get().value, OptionValue::Text(_)), move || line.clone()))
        .child(when(move || is_curve(), move || curve.clone()))
}

/// One value of a choice option: `(option, value, label, selected)`.
fn choice_button(item: ReadSignal<(String, String, String, bool)>, _index: ReadSignal<usize>) -> impl IntoElement {
    control!(
        nsh_base::radio().checked(move || item.get().3).on_change(move |_: &bool| set_option(&item.get().0, gimp_engine::Value::String(item.get().1))),
        move || if item.get().3 { BTN_ON() } else { BTN() }
    )
    .child(text(move || item.get().2).text_color(move || rgb(fg_on(item.get().3))))
}

/// Twenty common colours, two rows of ten.
const PALETTE: [u32; 20] = [
    0x000000, 0xffffff, 0x7f7f7f, 0xc3c3c3, 0x880015, 0xed1c24, 0xff7f27, 0xfff200, 0xffc90e, 0xb97a57, //
    0x22b14c, 0xb5e61d, 0x00a2e8, 0x99d9ea, 0x3f48cc, 0x7092be, 0xa349a4, 0xc8bfe7, 0xffaec9, 0xefe4b0,
];

/// The text of the active text layer, `None` when the active layer is not one.
fn active_text() -> Option<String> {
    model().layers.iter().find(|l| l.active).and_then(|l| l.text.as_ref().map(|t| t.text.clone()))
}

/// The selection of a text input (UTF-16 units) becomes the Text tool's selection: the style buttons and the canvas follow it.
fn caret_from_input(s: &nsh_core::element::Selection) {
    let Some(layer) = active_layer().filter(|l| l.text.is_some()) else { return };
    let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
    let at = |u: u32| {
        let mut n = 0u32;
        text.chars().take_while(|c| { let keep = n < u; n += c.len_utf16() as u32; keep }).count()
    };
    let c = app_core::text_edit::Caret { anchor: at(s.start), caret: at(s.end) };
    if TEXT_CARET.get() != Some((layer.id, c)) {
        TEXT_CARET.set(Some((layer.id, c)));
        refresh_model();
    }
}

thread_local! {
    /// The transparent input over the canvas that receives the typing of the Text tool (see `text_field`).
    static TEXT_FIELD: Cell<Option<nsh_core::element::ElementRef>> = const { Cell::new(None) };
}

/// How far the transparent input is moved from the text box so that its own caret is where the engine's insertion point is: the
/// input method puts its candidate window at the input's caret, and the input lays the text out with its own font and wrapping.
#[derive(Clone, Default, PartialEq)]
struct CaretShift(f32, f32);

/// The text being composed by an input method (empty when none): drawn at the insertion point, underlined.
#[derive(Clone, Default, PartialEq)]
struct Preedit(String);

/// Where the Text tool's box is on screen, relative to the canvas, with the text's size in screen pixels: the active text layer's
/// box, or the pending frame's insertion point. `None` when the tool is not in use.
fn text_box_on_screen() -> Option<(f32, f32, f32, f32, f32)> {
    if no_document() || !model().tool_id.as_ref().is_some_and(|t| t.0 == text_tool::TEXT) {
        return None;
    }
    let (vp, s) = (effective_vp(), session());
    if s.text_pending() {
        let at = s.host().overlay().shapes.iter().find_map(|(_, shape)| match shape {
            app_core::tool::OverlayShape::Polyline { points, .. } => points.first().copied(),
            _ => None,
        })?;
        let size = s.host().option_values().and_then(|(_, o)| o.float("font-size")).unwrap_or(24.0) as f32 * vp.zoom;
        return Some((at.0 * vp.zoom + vp.pan_x, at.1 * vp.zoom + vp.pan_y, 200.0, size * 1.3, size));
    }
    let layer = active_layer().filter(|l| l.text.is_some())?;
    let size = layer.text.as_ref().map_or(24.0, |t| t.size) * vp.zoom;
    Some((layer.offset.x as f32 * vp.zoom + vp.pan_x, layer.offset.y as f32 * vp.zoom + vp.pan_y, (layer.size.w as f32 * vp.zoom).max(40.0), (layer.size.h as f32 * vp.zoom).max(size), size))
}

/// Text entered in `text_field`: the first characters make the layer of a pending frame, then it is the layer's text.
fn text_field_changed(t: &str) {
    let s = session();
    s.preview_preedit(0, 0, "");
    if s.text_pending() {
        use app_core::tool::{Key, KeyEvent, Mods};
        let Some(first) = t.chars().find(|c| !c.is_control()) else { return };
        s.tool_key(&KeyEvent { key: Key::Char(first), mods: Mods { shift: false, ctrl: false, alt: false }, pressed: true });
        s.host().executor().flush();
        s.pump();
        refresh_model();
        if t.chars().count() > 1 {
            dispatch(Intent::SetLayerText(t.to_owned()));
        }
    } else if active_layer().is_some_and(|l| l.text.is_some()) {
        if t.trim().is_empty() {
            s.text_emptied();
            s.host().executor().flush();
            s.pump();
            refresh_model();
            focus_text_field(None);
        } else {
            dispatch(Intent::SetLayerText(t.to_owned()));
        }
    }
}

/// The input method composes `text` at the insertion point: it goes into the layer for the screen only, underlined. With no
/// layer yet (a pending frame) it is drawn at the insertion point by `preedit_view`.
fn composition_changed(text: &str) {
    global::<Preedit>().set(Preedit(text.to_owned()));
    let s = session();
    if s.text_pending() {
        return;
    }
    let Some(layer) = active_layer().filter(|l| l.text.is_some()) else { return };
    let plain = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
    let c = text_caret(layer.id, &plain);
    s.preview_preedit(c.anchor.min(c.caret), c.anchor.max(c.caret), text);
}

/// Puts the selection of the Text tool into the transparent input and gives it the keyboard.
fn focus_text_field(select: Option<(&str, app_core::text_edit::Caret)>) {
    let Some(field) = TEXT_FIELD.get() else { return };
    if let Some((text, c)) = select {
        let u = |n: usize| text.chars().take(n).map(|ch| ch.len_utf16() as u32).sum::<u32>();
        field.set_selection(u(c.anchor), u(c.caret));
    } else if session().text_pending() {
        // The input still holds the text of the layer edited before: the first typed characters replace it.
        field.select_all();
    }
    field.focus();
}

/// Space went down (GIMP's `space-bar-action`).
fn space_pressed() {
    match pref_index("space-action", 0) {
        0 => global::<Panning>().set(Panning(true)),
        1 => {
            // Held: the Move tool; released: the tool that was in use.
            if SPACE_TOOL.with_borrow(Option::is_none) {
                SPACE_TOOL.set(model().tool_id);
                set_tool(&ToolId(app_core::tool::builtin::move_tool::MOVE.into()));
            }
        }
        _ => {}
    }
}

thread_local! {
    static SPACE_KEY: std::cell::RefCell<Option<nsh_core::element::KeyBindingHandle>> = const { std::cell::RefCell::new(None) };
}

/// A button, layer row or tab that was clicked keeps the keyboard focus, and Space would press it again instead of panning
/// (GIMP's canvas takes Space). A control focused with the keyboard still gets its Space, as do text inputs.
fn bind_space_key() {
    use nsh_core::{element::KeyOptions, keymap::OverFocused};
    let options = KeyOptions { over_focused: OverFocused::Pointer, repeat: true, ..Default::default() };
    let handle = nsh_core::element::on_key_with_handle("space", options, |_| {
        if !global::<ChooserOpen>().get_untracked().0 {
            space_pressed();
        }
    });
    SPACE_KEY.with(|k| *k.borrow_mut() = Some(handle));
}

thread_local! {
    static TEXT_KEYS: std::cell::RefCell<Vec<nsh_core::element::KeyBindingHandle>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The keys the transparent input would use for itself (its own undo, the arrows, ...) that the Text tool does differently, as
/// `gimptexttool-editor.c`: Ctrl+Z / Y undo and redo the document, Ctrl+B / I / U style the selection, Up and Down follow the
/// layout of the engine (wrapped lines, the same horizontal position). They fire inside the input (`When::Always`); while it has
/// no focus they pass through, so the shortcuts keep working elsewhere.
fn bind_text_keys() {
    use app_core::text_markup::StyleChange;
    use nsh_core::{element::KeyOptions, keymap::{OverFocused, When}};
    let options = KeyOptions { when: When::Always, over_focused: OverFocused::Always, pass_through: true, repeat: true, ..Default::default() };
    let mut handles = Vec::new();
    let mut bind = |stroke: &'static str, action: fn()| {
        handles.push(nsh_core::element::on_key_with_handle(stroke, options, move |_| {
            if TEXT_FOCUS.get() {
                action();
            }
        }));
    };
    bind("mod+z", || dispatch(Intent::Undo));
    bind("mod+shift+z", || dispatch(Intent::Redo));
    bind("mod+y", || dispatch(Intent::Redo));
    bind("mod+b", || apply_text_style(StyleChange::Bold));
    bind("mod+i", || apply_text_style(StyleChange::Italic));
    bind("mod+u", || apply_text_style(StyleChange::Underline));
    bind("up", || move_text_caret_vertically(false));
    bind("down", || move_text_caret_vertically(true));
    TEXT_KEYS.with(|k| *k.borrow_mut() = handles);
}

/// Whether the bindings of `bind_text_keys` take their keys (the input has the focus) or let them through.
fn set_text_keys(focused: bool) {
    TEXT_KEYS.with(|k| k.borrow().iter().for_each(|h| h.set_pass_through(!focused)));
}

/// Up / Down in the Text tool: the insertion point goes one line up or down in the engine's layout.
fn move_text_caret_vertically(down: bool) {
    let Some(layer) = active_layer().filter(|l| l.text.is_some()) else { return };
    let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
    let state = text_caret(layer.id, &text);
    // In vertical text Up and Down go along the column: the previous or next character.
    let along = layer.text.as_ref().is_some_and(|t| t.direction.is_vertical());
    let next = if along { Some(if down { (state.caret + 1).min(text.chars().count()) } else { state.caret.saturating_sub(1) }) } else { session().text_index_vertical(state.caret, down) };
    if let Some(i) = next {
        let c = app_core::text_edit::Caret::at(i);
        TEXT_CARET.set(Some((layer.id, c)));
        focus_text_field(Some((&text, c)));
        refresh_model();
    }
}

/// A transparent input over the canvas: the input method, the typing, the selection keys and copy / cut / paste of the Text tool
/// come from it (as in `nsh_base::otp_input`: the input is there for the keyboard, what the user sees is drawn by the engine).
/// GIMP does the same with a `GtkIMContext` (`gimptexttool-editor.c`: key presses go to the input method first).
fn text_field() -> impl IntoElement {
    let field = nsh_core::element::element_ref();
    TEXT_FIELD.set(Some(field));
    bind_text_keys();
    bind_space_key();
    let geometry = || text_box_on_screen();
    nsh_core::element::input()
        .element_ref(&field)
        .multiline(true)
        .absolute()
        .left(move || Length::from(px(geometry().map_or(-10000.0, |g| turned(g.0, g.1).0 + global::<CaretShift>().get().0))))
        .top(move || Length::from(px(geometry().map_or(-10000.0, |g| turned(g.0, g.1).1 + global::<CaretShift>().get().1))))
        .w(move || px(geometry().map_or(1.0, |g| g.2)))
        .h(move || px(geometry().map_or(1.0, |g| g.3)))
        .p_0()
        .border(px(0.0))
        .bg(nsh_core::color::transparent_black())
        .text_color(nsh_core::color::transparent_black())
        .selection_color(nsh_core::color::transparent_black())
        .caret(false)
        .pointer_events(nsh_core::PointerEvents::None)
        .label("Text")
        .value(|| if session().text_pending() { String::new() } else { active_text().unwrap_or_default() })
        .on_change(|t: &str| text_field_changed(t))
        .on_selection_change(caret_from_input)
        .on_caret_move(|c: &nsh_core::element::CaretEvent| {
            // The input's caret (in its own coordinates) is where it is drawn: move the input so that it lands on the engine's.
            let (Some(g), Some(target)) = (text_box_on_screen(), caret_on_screen()) else { return };
            let shift = global::<CaretShift>().get();
            // The field itself stays upright; only its caret (where the input method shows up) is put on the turned caret.
            let (corner, target) = (turned(g.0, g.1), turned(target.0, target.1));
            let at = (corner.0 + shift.0 + c.bounds.origin.x.0, corner.1 + shift.1 + c.bounds.origin.y.0);
            let d = (target.0 - at.0, target.1 - at.1);
            if d.0.abs() > 0.5 || d.1.abs() > 0.5 {
                global::<CaretShift>().set(CaretShift(shift.0 + d.0, shift.1 + d.1));
            }
        })
        .on_composition_change(|c: &nsh_core::element::Composition| composition_changed(&c.text))
        // Up and Down follow the engine's layout (wrapped lines, the same horizontal position), not the input's own.
        .on_focus(|| {
            TEXT_FOCUS.set(true);
            set_text_keys(true);
            global::<ChooserOpen>().set(ChooserOpen(true));
        })
        .on_blur(|| {
            TEXT_FOCUS.set(false);
            set_text_keys(false);
            global::<ChooserOpen>().set(ChooserOpen(false));
        })
}

/// The insertion point on the screen: `(x, y, line height, font size)`.
fn caret_on_screen() -> Option<(f32, f32, f32, f32)> {
    let (vp, s) = (effective_vp(), session());
    if s.text_pending() {
        let (l, t, _, h, size) = text_box_on_screen()?;
        return Some((l, t, h, size));
    }
    let layer = active_layer().filter(|l| l.text.is_some())?;
    let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
    let (x, y, h) = s.text_caret_rect(text_caret(layer.id, &text).caret)?;
    Some((x * vp.zoom + vp.pan_x, y * vp.zoom + vp.pan_y, h * vp.zoom, layer.text.as_ref().map_or(24.0, |t| t.size) * vp.zoom))
}

/// The text composed before there is a layer, at the insertion point, underlined (see `composition_changed`).
fn preedit_view() -> impl IntoElement {
    when(
        || !global::<Preedit>().get().0.is_empty() && session().text_pending(),
        || {
            text(|| global::<Preedit>().get().0)
                .text_color(rgb(TEXT()))
                .text_size(|| Length::from(px(caret_on_screen().map_or(14.0, |c| c.3))))
                .underline()
                .bg(rgb(PANEL()))
                .absolute()
                .left(|| Length::from(px(caret_on_screen().map_or(0.0, |c| turned(c.0, c.1).0))))
                .top(|| Length::from(px(caret_on_screen().map_or(0.0, |c| turned(c.0, c.1).1))))
        },
    )
}

/// Text tool > Open text file: the file's UTF-8 content replaces the layer's text.
fn open_text_file() {
    spawn_detached(async move {
        match FileDialog::new().title(tr("Open Text File")).button_label(tr("Open")).open_file().await {
            Ok(Some(path)) => match std::fs::read_to_string(&path) {
                Ok(text) => dispatch(Intent::SetLayerText(text)),
                Err(e) => global::<FileStatus>().set(FileStatus(format!("Open failed: {e}"))),
            },
            Ok(None) => {}
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Open failed: {e}"))),
        }
    });
}

/// The Text tool's text: typed into this input and applied to the layer as it changes (the engine merges the steps of one
/// editing run into one undo step).
fn text_input() -> impl IntoElement {
    nsh_core::element::input()
        .placeholder(tr("Layer text"))
        .multiline(true)
        .value(|| active_text().unwrap_or_default())
        .on_change(|t: &str| dispatch(Intent::SetLayerText(t.to_owned())))
        // The selection made here is the one the style buttons act on (UTF-16 units to characters).
        .on_selection_change(caret_from_input)
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
        .w_full()
        .min_h(px(FIELD_H * 2.0))
        .p_2()
        .bg(rgb(BTN()))
        .border_1()
        .border_color(rgb(BORDER()))
        .text_color(rgb(TEXT()))
}

/// The Color tab: saturation / brightness area with the hue slider, the common colours, the two colours with a hex field
/// and the picker, and the alpha. It edits the foreground colour, or the background after pressing that swatch. The alpha
/// belongs to the colour (painting multiplies it with the brush), so the painting tools have no opacity option of their own.
/// One row of the colour history, padded with empty places so the swatches keep the palette's width.
fn color_history() -> Vec<(usize, Option<[u8; 3]>)> {
    // Read through the model so the row follows each refresh.
    let _ = model().revision;
    let used = app_core::color_history::colors();
    if used.is_empty() {
        return Vec::new();
    }
    (0..10).map(|i| (i, used.get(i).copied())).collect()
}

/// 顏色面板的選色器(GIMP 的 color selector 分頁)。
#[derive(Clone, Copy, Default, PartialEq)]
enum Picker {
    #[default]
    Area,
    Wheel,
    Watercolor,
}

/// 色輪與水彩圖的邊長(面板寬扣掉內距)。
const SELECTOR_SIZE: u32 = 200;

/// 色輪最後設定的 HSV 與它得到的顏色:灰色沒有色相,顏色沒被別處改掉時沿用。
#[derive(Clone, Copy, Default, PartialEq)]
struct WheelHsv(Option<([u8; 3], [f64; 3])>);

/// 水彩的壓力(GIMP 的 `pressure_adjust`,滑桿 0..200,100 是 1 倍)。
#[derive(Clone, Copy, PartialEq)]
struct WaterPressure(f64);

impl Default for WaterPressure {
    fn default() -> Self {
        Self(100.0)
    }
}

/// 正在色輪的環(`true`)或三角形上拖曳;水彩:上一個點。
#[derive(Clone, Copy, Default, PartialEq)]
struct SelectorDrag {
    ring: bool,
    last: (f64, f64),
}

fn edited_rgb() -> [u8; 3] {
    let m = model();
    if global::<EditBg>().get().0 { m.background } else { m.foreground }
}

fn wheel_hsv() -> [f64; 3] {
    let now = edited_rgb();
    match global::<WheelHsv>().get().0 {
        Some((rgb, hsv)) if rgb == now => hsv,
        _ => app_core::color_selectors::rgb_to_hsv(now.map(|v| f64::from(v) / 255.0)),
    }
}

/// 換掉正在編輯的顏色,保留 Alpha。
fn set_edited(rgb: [f64; 3]) {
    let (s, bg) = (session(), global::<EditBg>().get().0);
    let a = if bg { s.host().background() } else { s.host().foreground() }.a;
    let [r, g, b] = rgb.map(|v| v as f32);
    s.set_color(bg, gimp_engine::Rgba { r, g, b, a });
    refresh_model();
}

/// 色相環只產生一次:同一個 `ImageSrc` 不會重新載入。
fn wheel_ring() -> ImageSrc {
    thread_local! {
        static RING: ImageSrc = ImageSrc::rgba(SELECTOR_SIZE, SELECTOR_SIZE, app_core::color_selectors::ring_image(SELECTOR_SIZE));
    }
    RING.with(Clone::clone)
}

/// 目前色相的 S/V 三角形(RGB 在三個頂點之間線性內插)與兩個標記。
fn wheel_overlay() -> Painter {
    use app_core::color_selectors as cs;
    use nsh_core::canvas::{CanvasGradient, Composite};
    let size = f64::from(SELECTOR_SIZE);
    let hsv = wheel_hsv();
    let [h, s, v] = cs::triangle(size, hsv[0]);
    let at = |(x, y): (f64, f64)| nsh_core::geometry::point(px(x as f32), px(y as f32));
    let path = move |p: Painter| p.begin_path().move_to(px(h.0 as f32), px(h.1 as f32)).line_to(px(s.0 as f32), px(s.1 as f32)).line_to(px(v.0 as f32), px(v.1 as f32)).close_path();
    // 一個頂點的權重:對邊上是 0、頂點上是 1,垂直於對邊線性增加。
    let weight = |top: (f64, f64), a: (f64, f64), b: (f64, f64), color: nsh_core::Hsla| {
        let d = (b.0 - a.0, b.1 - a.1);
        let t = ((top.0 - a.0) * d.0 + (top.1 - a.1) * d.1) / (d.0 * d.0 + d.1 * d.1);
        CanvasGradient::linear(at((a.0 + d.0 * t, a.1 + d.1 * t)), at(top)).add_color_stop(nsh_core::geometry::Percentage(0.0), rgb(0x000000)).add_color_stop(nsh_core::geometry::Percentage(1.0), color)
    };
    let [r, g, b] = cs::hsv_to_rgb(hsv[0], 1.0, 1.0).map(|c| (c * 255.0).round() as u32);
    // 黑底上把「純色的權重」與「白的權重」相加,就是三個頂點之間的內插。
    let mut p = path(Painter::new()).fill_color(rgb(0x000000)).fill().composite(Composite::Lighter);
    p = path(p).fill_style(weight(h, s, v, rgb(r << 16 | g << 8 | b).into())).fill();
    p = path(p).fill_style(weight(v, h, s, rgb(0xffffff).into())).fill().composite(Composite::SourceOver);
    for (i, (x, y)) in cs::marks(size, hsv).into_iter().enumerate() {
        // 三角形裡的標記在亮色上用黑圈。
        let color = if i == 1 && hsv[2] > 0.5 { 0x000000 } else { 0xffffff };
        p = p.stroke_color(rgb(color)).line_width(px(1.6)).begin_path().arc(px(x as f32), px(y as f32), px(4.0), 0.0, std::f32::consts::TAU).stroke();
    }
    p
}

fn color_wheel() -> impl IntoElement {
    use app_core::color_selectors as cs;
    let size = f64::from(SELECTOR_SIZE);
    view()
        .w(px(SELECTOR_SIZE as f32))
        .h(px(SELECTOR_SIZE as f32))
        .relative()
        .test_id("color-wheel")
        .child(image(wheel_ring).w_full().h_full())
        .child(canvas(wheel_overlay).absolute().top_0().left_0().w_full().h_full())
        .on_touch(move |e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            if !matches!(e.phase, TouchPhase::Start | TouchPhase::Move) {
                flush_move();
                return;
            }
            let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
            let (x, y) = (f64::from(p.location.x.0), f64::from(p.location.y.0));
            let mut drag = global::<SelectorDrag>().get_untracked();
            if e.phase == TouchPhase::Start {
                drag.ring = cs::in_ring(size, x, y);
                global::<SelectorDrag>().set(drag);
            }
            // 拖曳中只套用最新的位置(見 `latest_move`);按下時立即套用。
            let apply = move || {
                let mut hsv = wheel_hsv();
                if drag.ring {
                    hsv[0] = cs::hue_at(size, x, y);
                } else {
                    (hsv[1], hsv[2]) = cs::sv_at(size, hsv[0], x, y);
                }
                let rgb = cs::hsv_to_rgb(hsv[0], hsv[1], hsv[2]);
                set_edited(rgb);
                global::<WheelHsv>().set(WheelHsv(Some((edited_rgb(), hsv))));
            };
            if e.phase == TouchPhase::Move {
                latest_move(apply);
            } else {
                apply();
            }
        })
}

fn watercolor() -> impl IntoElement {
    let size = f64::from(SELECTOR_SIZE);
    let palette = view()
        .w(px(SELECTOR_SIZE as f32))
        .h(px(SELECTOR_SIZE as f32))
        .test_id("watercolor")
        .child(image(|| ImageSrc::rgba(SELECTOR_SIZE, SELECTOR_SIZE, app_core::color_selectors::water_image(SELECTOR_SIZE, SELECTOR_SIZE))).w_full().h_full())
        .on_touch(move |e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            if !matches!(e.phase, TouchPhase::Start | TouchPhase::Move) {
                return;
            }
            let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
            let at = (f64::from(p.location.x.0) / size, f64::from(p.location.y.0) / size);
            let mut drag = global::<SelectorDrag>().get_untracked();
            // 點一下放固定的量,拖曳依移動的距離(GIMP 再乘筆壓)。Shift 是擦掉。
            let much = if e.phase == TouchPhase::Start { 0.05 } else { (at.0 - drag.last.0).hypot(at.1 - drag.last.1) };
            drag.last = at;
            global::<SelectorDrag>().set(drag);
            let much = much * global::<WaterPressure>().get_untracked().0 / 100.0;
            set_edited(app_core::color_selectors::add_pigment(edited_rgb().map(|v| f64::from(v) / 255.0), e.modifiers.shift, at.0, at.1, much));
        });
    view()
        .flex_col()
        .gap(px(GAP))
        .child(palette)
        .child(panel::slider_row("Pressure", "", || global::<WaterPressure>().get().0, (0.0, 200.0), 200.0, 1.0, |v| global::<WaterPressure>().set(WaterPressure(v.clamp(0.0, 200.0)))))
}

/// Which sliders the Color tab shows, and the values last set with them: a colour without saturation has no hue (and CMYK has
/// many spellings), so the sliders keep what was set for as long as the colour is still the one they made.
#[derive(Clone, Copy, Default, PartialEq)]
struct Scales {
    scale: color_scales::Scale,
    set: Option<([f32; 3], [f32; 4])>,
}

fn scale_values() -> [f32; 4] {
    let m = model();
    let [r, g, b] = if global::<EditBg>().get().0 { m.background } else { m.foreground };
    let (scales, rgb) = (global::<Scales>().get(), [r, g, b].map(|v| f32::from(v) / 255.0));
    match scales.set {
        // The model holds bytes.
        Some((set, values)) if set.iter().zip(rgb).all(|(a, b)| (a - b).abs() < 1.0 / 255.0) => values,
        _ => scales.scale.values(rgb),
    }
}

/// One channel of the colour being edited (GIMP's FG/BG editor scales).
fn scale_slider(label: &'static str, max: f64, channel: usize) -> impl IntoElement {
    panel::slider_row(label, "", move || f64::from(scale_values()[channel]).round(), (0.0, max), max, 1.0, move |v| {
        let (s, bg) = (session(), global::<EditBg>().get().0);
        let scale = global::<Scales>().get().scale;
        let c = if bg { s.host().background() } else { s.host().foreground() };
        let mut values = scale_values();
        values[channel] = v.clamp(0.0, max) as f32;
        let [r, g, b] = scale.rgb(values);
        global::<Scales>().set(Scales { scale, set: Some(([r, g, b], values)) });
        s.set_color(bg, gimp_engine::Rgba { r, g, b, a: c.a });
        refresh_model();
    })
}

/// The choice of scales and their sliders.
fn scale_sliders() -> impl IntoElement {
    use color_scales::Scale;
    let modes = [("RGB", Scale::Rgb), ("LCh", Scale::Lch), ("HSV", Scale::Hsv), ("CMYK", Scale::Cmyk)];
    let chips = panel::segmented("Color scale", modes.into_iter().map(|(name, scale)| {
        (name, Box::new(move || global::<Scales>().get().scale == scale) as Box<dyn Fn() -> bool>, Box::new(move || global::<Scales>().set(Scales { scale, set: None })) as Box<dyn Fn()>)
    }).collect());
    let mut column = view().flex_col().gap(px(PANEL_GAP)).child(chips);
    for (_, scale) in modes {
        column = column.child(when(
            move || global::<Scales>().get().scale == scale,
            move || {
                let mut sliders = view().flex_col().gap(px(PANEL_GAP));
                for (channel, &(label, max)) in scale.channels().iter().enumerate() {
                    sliders = sliders.child(scale_slider(label, max, channel));
                }
                sliders
            },
        ));
    }
    column
}

fn color_panel() -> impl IntoElement {
    let editing_bg = || global::<EditBg>().get().0;
    let color_of = |background: bool| {
        let m = model();
        let [r, g, b] = if background { m.background } else { m.foreground };
        rgb(u32::from_be_bytes([0, r, g, b]))
    };
    let alpha = move || {
        let m = model();
        if editing_bg() { m.background_alpha } else { m.foreground_alpha }
    };
    let swatch = move |background: bool| {
        view()
            .focusable(true)
            .w(px(PANEL_H))
            .h(px(PANEL_H))
            .border_2()
            .border_color(move || rgb(if editing_bg() == background { ON_ACCENT() } else { BORDER() }))
            .bg(move || color_of(background))
            .drag_value(move || {
                let m = model();
                nsh_core::DragValue::new(DragColor(if background { m.background } else { m.foreground }))
            })
            .on_press(move || global::<EditBg>().set(EditBg(background)))
    };
    // Sets the colour being edited, keeping its alpha.
    let set_rgb = move |r: f32, g: f32, b: f32| {
        session().set_color(editing_bg(), gimp_engine::Rgba { r, g, b, a: alpha() });
        refresh_model();
    };
    // The whole grid is one component (`GAP` to its neighbours); the swatches in it are `SWATCH_GAP` apart.
    let mut swatches = view().flex_col().gap(px(PANEL_TIGHT));
    for line in PALETTE.chunks(10) {
        let mut row = view().flex_row().gap(px(PANEL_TIGHT));
        for &c in line {
            row = row.child(view().focusable(true).label(format!("#{c:06x}")).drag_value(nsh_core::DragValue::new(DragColor(rgb_bytes(c)))).flex_1().h(px(24.0)).bg(rgb(c)).on_press(move || {
                let [_, r, g, b] = c.to_be_bytes();
                set_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
            }));
        }
        swatches = swatches.child(row);
    }
    color_picker_widget()
        .value(move || Some(Hsla::from(color_of(editing_bg()))))
        .on_change(move |e: &ColorPickerEvent| {
            if let ColorPickerEvent::Change(value, _) = e {
                let c = nsh_core::Rgba::from(*value);
                set_rgb(c.r, c.g, c.b);
            }
        })
        .child(
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .p(px(PANEL_PAD))
                .child(panel::segmented("Color picker", [("Area", Picker::Area), ("Wheel", Picker::Wheel), ("Watercolor", Picker::Watercolor)].into_iter().map(|(name, picker)| {
                    (name, Box::new(move || global::<Picker>().get() == picker) as Box<dyn Fn() -> bool>, Box::new(move || global::<Picker>().set(picker)) as Box<dyn Fn()>)
                }).collect()))
                .child(when(
                    || global::<Picker>().get() == Picker::Area,
                    || 
                    view()
                        .flex_row()
                        .gap(px(PANEL_GAP))
                        // 選色圓圈超出色彩區的部分直接裁掉,不另留邊距。
                        .child(color_area().accessibility_label("Saturation and brightness").flex_1().h(px(150.0)).overflow_hidden().thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).border_2().border_color(rgb(ON_ACCENT()))))
                        .child(
                            color_slider()
                                .color_space(ColorSpace::Hsb)
                                .channel(ColorChannel::Hue)
                                .axis(Axis::Vertical)
                                .accessibility_label("Hue")
                                .w(px(18.0))
                                .h(px(150.0))
                                .items_center()
                                .track_style(|s| s.w(px(10.0)).h(px(150.0)).rounded(px(5.0)))
                                .thumb_style(|s| s.size(px(14.0)).rounded(px(7.0)).border_2().border_color(rgb(ON_ACCENT()))),
                        ),
                ))
                .child(when(|| global::<Picker>().get() == Picker::Wheel, color_wheel))
                .child(when(|| global::<Picker>().get() == Picker::Watercolor, watercolor))
                .child(swatches)
                // GIMP's Color History: the colours painted with, newest first.
                .child(when(
                    || !color_history().is_empty(),
                    move || {
                        view().flex_row().gap(px(PANEL_TIGHT)).child(each(color_history, |c: &(usize, Option<[u8; 3]>)| (c.0, c.1), move |c: ReadSignal<(usize, Option<[u8; 3]>)>, _| {
                            let color = move || c.get().1;
                            view()
                                .focusable(true)
                                .label(move || color().map_or_else(String::new, |[r, g, b]| format!("History #{r:02x}{g:02x}{b:02x}")))
                                .flex_1()
                                .h(px(24.0))
                                .bg(move || color().map_or_else(|| rgb(PANEL()), |[r, g, b]| rgb(u32::from_be_bytes([0, r, g, b]))))
                                .on_press(move || {
                                    if let Some([r, g, b]) = c.get_untracked().1 {
                                        set_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
                                    }
                                })
                        }))
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(PANEL_GAP))
                        .child(swatch(false))
                        .child(swatch(true))
                        .child(
                            color_field().accessibility_label("Hex colour").flex_1().h(px(PANEL_H)).px_2().rounded(px(RADIUS)).bg(rgb(BTN())).border_1().border_color(rgb(BORDER())).text_color(rgb(TEXT())),
                        )
                        .child(button()
                            .w(px(PANEL_H))
                            .h(px(PANEL_H))
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .bg(move || rgb(if model().tool_id.as_ref().is_some_and(|t| t.0 == color_picker::COLOR_PICKER) { BTN_ON() } else { BTN() }))
                            .text_color(move || rgb(fg_on(model().tool_id.as_ref().is_some_and(|t| t.0 == color_picker::COLOR_PICKER))))
                            .on_press(|| set_tool(&ToolId::new(color_picker::COLOR_PICKER)))
                            .tooltip(hint(|| "Color Picker".into()))
                            .child(icon_fg("picker", 20.0, || model().tool_id.as_ref().is_some_and(|t| t.0 == color_picker::COLOR_PICKER)))),
                )
                .child(scale_sliders())
                .child(panel::slider_row("Alpha", "%", move || (alpha() * 100.0).round() as f64, (0.0, 100.0), 100.0, 1.0, move |v| {
                    let s = session();
                    let c = if editing_bg() { s.host().background() } else { s.host().foreground() };
                    s.set_color(editing_bg(), gimp_engine::Rgba { a: (v / 100.0) as f32, ..c });
                    refresh_model();
                })),
        )
}

/// The Settings tab: the tool (and the others of its group), then its options one under the other.
/// The Text tool's style buttons: bold, italic, underline, strike, bigger, smaller, sub- and superscript, the foreground colour and
/// clear. On the characters selected on the canvas (Shift+arrows or a drag); without a selection they set the style of the next
/// typed characters, as GIMP's do. A button shows as on when the whole selection has the style (`app_core::text_markup`).
/// The selection `[from, to)` of the active text layer (`from == to`: none).
fn text_selection() -> Option<(usize, usize)> {
    let layer = active_layer().filter(|l| l.text.is_some())?;
    let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
    Some(text_caret(layer.id, &text).range())
}

/// A style button or shortcut: the selection takes it, without a selection the next typed characters do.
fn apply_text_style(change: app_core::text_markup::StyleChange) {
    let Some((lo, hi)) = text_selection() else { return };
    dispatch(if lo == hi { Intent::PendingTextStyle(change) } else { Intent::StyleLayerText(lo, hi, change) });
    // A button press took the keyboard focus: typing goes on in the text.
    focus_text_field(None);
}

/// A style button (lit while the selection, or the next typed characters, has the style).
fn style_button(label: &'static str, change: impl Fn() -> app_core::text_markup::StyleChange + Clone + 'static) -> impl IntoElement {
    let on = {
        let change = change.clone();
        move || model().layers.len() > 0 && text_selection().is_some_and(|(lo, hi)| session().text_style_active(lo, hi, change()))
    };
    let glyph = match label {
        "Bold" => "bold",
        "Italic" => "italic",
        "Underline" => "underline",
        "Strike" => "strikethrough",
        "Subscript" => "subscript",
        "Superscript" => "superscript",
        "Bigger" => "text-bigger",
        _ => "text-smaller",
    };
    view().flex_row().flex_1().min_w(px(PANEL_H)).child(panel::icon_toggle(glyph, label, on, move || apply_text_style(change())))
}

/// 選取字元的數值樣式(任意字級、基線、字距):按 Enter 套用到選取範圍。
fn style_value(label: &'static str, min: f64, max: f64, change: impl Fn(f64) -> app_core::text_markup::StyleChange + 'static) -> impl IntoElement {
    let shown = signal(0.0f64);
    panel::number_row(label, "", move || shown.get(), (min, max), move |v| {
        shown.set(v);
        apply_text_style(change(v));
    })
}

/// The quick style bar over the text box while the Text tool edits a text layer (the same buttons as the tool panel's).
fn text_quick_bar() -> impl IntoElement {
    use app_core::text_markup::StyleChange;
    when(
        || text_box_on_screen().is_some() && !session().text_pending() && active_layer().is_some_and(|l| l.text.is_some()),
        || {
            view()
                .flex_row()
                .gap(px(MENU_PAD))
                .p(px(MENU_PAD))
                .absolute()
                .left(|| Length::from(px(text_box_on_screen().map_or(0.0, |g| turned(g.0, g.1).0))))
                .top(|| Length::from(px((text_box_on_screen().map_or(0.0, |g| turned(g.0, g.1).1) - 48.0).max(0.0))))
                .bg(rgb(PANEL()))
                .border_1()
                .border_color(rgb(BORDER()))
                .child(style_button("Bold", || StyleChange::Bold))
                .child(style_button("Italic", || StyleChange::Italic))
                .child(style_button("Underline", || StyleChange::Underline))
                .child(style_button("Strike", || StyleChange::Strike))
                .child(style_button("Bigger", || StyleChange::Bigger))
                .child(style_button("Smaller", || StyleChange::Smaller))
                // Font, size and alignment of the whole layer, the Text tool's own options.
                .child(quick_font())
                .child(each(
                    || vec![size_unit("font-size")],
                    |u: &gimp_engine::Unit| u.abbreviation(),
                    |u: ReadSignal<gimp_engine::Unit>, _: ReadSignal<usize>| {
                        let unit = u.get_untracked();
                        let ppi = || model().resolution.y;
                        named_number_field_h(Some("Font size".into()), FIELD_S, PANEL_H, move || text_option_float("font-size").map(|v| round3(unit.from_pixels(v, ppi()))), Some(unit.from_pixels(1.0, ppi())), Some(unit.from_pixels(8192.0, ppi())), move |v| set_text_option("font-size", gimp_engine::Value::Float(unit.to_pixels(v, ppi()))))
                    },
                ))
                .child(quick_align())
        },
    )
}

fn text_option(name: &str) -> Option<app_core::OptionValue> {
    model().tool_options.into_iter().find(|o| o.name == name).map(|o| o.value)
}

fn text_option_float(name: &str) -> Option<f64> {
    match text_option(name)? {
        app_core::OptionValue::Float { value, .. } => Some(round3(value)),
        _ => None,
    }
}

fn set_text_option(name: &str, value: gimp_engine::Value) {
    set_option(name, value);
    // The control took the keyboard focus: typing goes on in the text.
    focus_text_field(None);
}

/// 文字對齊(浮動列與工具面板共用):一組三顆圖示按鈕。
fn quick_align() -> impl IntoElement {
    let options = [("justify-left", "Left", "left"), ("justify-center", "Center", "center"), ("justify-right", "Right", "right")]
        .into_iter()
        .map(|(glyph, label, value)| {
            let on: Box<dyn Fn() -> bool> = Box::new(move || matches!(text_option("justify"), Some(app_core::OptionValue::Choice { current, .. }) if current == value));
            let press: Box<dyn Fn()> = Box::new(move || set_text_option("justify", gimp_engine::Value::String(value.into())));
            (glyph, label, on, press)
        })
        .collect();
    panel::icon_segments("Justify", options)
}

fn quick_font() -> impl IntoElement {
    let entries = session()
        .fonts()
        .map(<[String]>::to_vec)
        .unwrap_or_default()
        .into_iter()
        .map(|name| {
            entry(name.clone().as_str(), move || {
                dispatch(Intent::SelectFont(name.clone()));
                focus_text_field(None);
            })
        })
        .collect();
    native_select("Text font", select_trigger(160.0, || model().font).h(px(PANEL_H)), entries)
}

fn text_style_row() -> impl IntoElement {
    use app_core::text_markup::StyleChange;
    // The selection `[from, to)` of the active text layer (`from == to`: none).
    use text_selection as selection;
    use style_button as button;
    let row = || view().flex_row().gap(px(PANEL_GAP));
    view()
        .flex_col()
        .gap(px(PANEL_GAP))
        .child(row()
            .child(button("Bold", || StyleChange::Bold))
            .child(button("Italic", || StyleChange::Italic))
            .child(button("Underline", || StyleChange::Underline))
            .child(button("Strike", || StyleChange::Strike))
            .child(button("Subscript", || StyleChange::Subscript))
            .child(button("Superscript", || StyleChange::Superscript)))
        .child(row().child(button("Bigger", || StyleChange::Bigger)).child(button("Smaller", || StyleChange::Smaller)))
        .child(style_value("Selection size (pt)", 0.0, 1000.0, |v| StyleChange::Size((v * 1024.0).round() as u32)))
        .child(style_value("Baseline (pt)", -1000.0, 1000.0, |v| StyleChange::Rise((v * 1024.0).round() as i32)))
        .child(style_value("Kerning (pt)", -100.0, 100.0, |v| StyleChange::Spacing((v * 1024.0).round() as i32)))
        .child(row()
            .child(chip(|| "Foreground".into(), || false, move || apply_text_style(StyleChange::Color(model().foreground))))
            .child(chip(
                || "Clear".into(),
                || false,
                || {
                    if let Some((lo, hi)) = selection().filter(|(lo, hi)| lo != hi) {
                        dispatch(Intent::StyleLayerText(lo, hi, StyleChange::Clear));
                    }
                },
            )))
}

fn settings_panel(labels: Rc<HashMap<String, String>>) -> impl IntoElement {
    let float_controls = view()
        .flex_row()
        .flex_wrap()
        .justify_end()
        .gap(px(GAP))
        .child(chip(|| "Anchor".into(), || false, || dispatch(Intent::AnchorFloating)))
        .child(chip(|| "Cancel float".into(), || false, || dispatch(Intent::CancelFloating)));
    let brush = || !global::<Hand>().get().0 && model().has_brush;
    let brush_side = (labels.clone(), float_controls.clone());
    let other = move || view()
        .flex_col()
        .gap(px(PANEL_GROUP_GAP))
        .p(px(PANEL_PAD))
        .child(panel_title(labels.clone()))
        // Ink and MyPaint have no brush fields, but they paint with symmetry too.
        .child(when(|| !global::<Hand>().get().0 && model().tool_id.as_ref().is_some_and(|t| matches!(t.0.as_str(), paint::INK | mypaint_tool::MYPAINT)), mirror_options))
        .child(when(|| !global::<Hand>().get().0 && active_text().is_some() && !session().text_pending() && model().tool_id.as_ref().is_some_and(|t| t.0 == text_tool::TEXT), text_input))
        .child(when(|| active_text().is_some() && model().tool_id.as_ref().is_some_and(|t| t.0 == text_tool::TEXT), || view().flex_row().justify_end().child(chip(|| "Open text file…".into(), || false, open_text_file))))
        .child(when(|| !global::<Hand>().get().0 && active_text().is_some() && !session().text_pending() && model().tool_id.as_ref().is_some_and(|t| t.0 == text_tool::TEXT), text_style_row))
        .child(view().flex_row().flex_wrap().gap(px(PANEL_GAP)).child(each(
            || if global::<Hand>().get().0 { vec![] } else { model().tool_options },
            option_key,
            panel_option,
        )))
        .child(when(|| !global::<Hand>().get().0 && model().tool_id.as_ref().is_some_and(|t| t.0 == paint::INK), nib_editor))
        .child(when(|| !global::<Hand>().get().0 && model().tool_id.as_ref().is_some_and(|t| t.0 == MAGNIFY), zoom_controls))
        .child(when(|| !global::<Hand>().get().0 && model().tool_id.as_ref().is_some_and(|t| t.0 == path_tool::PATH), vector_layer_button))
        .child(when(|| !global::<Hand>().get().0 && !model().tool_info.is_empty(), info_window))
        .child(when(|| !global::<Hand>().get().0 && model().tool_id.as_ref().is_some_and(|t| t.0 == align_tool::ALIGN), align_buttons))
        .child(when(|| !global::<Fields>().get().0.is_empty(), pending_fields))
        .child(when(|| !global::<Hand>().get().0, tool_actions))
        .child(when(|| model().layers.iter().any(|l| l.floating), {
            let float_controls = float_controls.clone();
            move || float_controls.clone()
        }));
    view()
        .flex_col()
        .child(when(brush, move || brush_panel(brush_side.0.clone(), brush_side.1.clone())))
        .child(when(move || !brush(), other))
}

/// 標題列:工具名稱(同組有多個時是下拉),右邊是重設。
fn panel_title(labels: Rc<HashMap<String, String>>) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .child(view().flex_row().child(when(|| global::<Hand>().get().0, || view().h(px(PANEL_H)).flex_col().justify_center().child(text(|| "Pan").text_color(rgb(TEXT()))))).child(tool_switcher(labels)))
        .child(when(|| !global::<Hand>().get().0 && !model().tool_options.is_empty(), reset_button))
}

fn reset_button() -> impl IntoElement {
    button()
        .accessibility_label(tr("Reset"))
        .tooltip(hint(|| "Reset".into()))
        .w(px(PANEL_H))
        .h(px(PANEL_H))
        .flex_row()
        .items_center()
        .justify_center()
        .text_color(rgb(MUTED()))
        .hover(|s| s.bg(rgb(HOVER())))
        .on_press(move || {
            session().reset_tool_options(false);
            refresh_model();
        })
        .child(icon("undo", 16.0))
}

/// 動作列:工具自己的按鈕,最後是全部重設。漸層的停駐點指令很多,按了才展開。
fn tool_actions() -> impl IntoElement {
    let stops = signal(false);
    let is = |id: &'static str| move || model().tool_id.as_ref().is_some_and(|t| t.0 == id);
    let gradient = is(app_core::tool::builtin::gradient::GRADIENT);
    view()
        .flex_col()
        .gap(px(PANEL_GROUP_GAP))
        .child(when(move || gradient() && stops.get(), stop_color_button))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .justify_end()
                .gap(px(PANEL_GAP))
                .child(when(gradient, move || chip(|| "Stop colors…".into(), move || stops.get(), move || stops.set(!stops.get_untracked()))))
                .child(when(is(warp_tool::WARP), animate_button))
                .child(when(is(app_core::tool::builtin::crop_tool::CROP), shrink_button))
                .child(when(is(app_core::tool::builtin::transform_tool::ROTATE), readjust_button))
                .child(when(is(measure_tool::MEASURE), straighten_button))
                .child(when(|| !model().tool_options.is_empty(), || chip(|| "Reset all".into(), || false, || {
                    session().reset_tool_options(true);
                    refresh_model();
                }))),
        )
}

/// 顏色選項:一列色塊,點了彈出選色器。
fn color_option(item: ReadSignal<app_core::OptionRow>) -> impl IntoElement {
    use app_core::OptionValue;
    let current = move || match item.get().value {
        OptionValue::Color(c) => c,
        _ => gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
    };
    let bytes = move || {
        let c = current();
        ((c.r * 255.0).round() as u32) << 16 | ((c.g * 255.0).round() as u32) << 8 | (c.b * 255.0).round() as u32
    };
    let pick = move |c: gimp_engine::Rgba| {
        session().set_tool_option(&item.get_untracked().name, gimp_engine::Value::Color(c));
        refresh_model();
    };
    let label = intern(&item.get_untracked().label);
    let mut grid = view().flex_col().gap(px(SWATCH_GAP));
    for line in PALETTE.chunks(10) {
        let mut row = view().flex_row().gap(px(SWATCH_GAP));
        for &c in line {
            row = row.child(view().focusable(true).label(format!("#{c:06x}")).drag_value(nsh_core::DragValue::new(DragColor(rgb_bytes(c)))).flex_1().h(px(20.0)).bg(rgb(c)).on_press(move || {
                let [_, r, g, b] = c.to_be_bytes();
                pick(gimp_engine::Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 });
            }));
        }
        grid = grid.child(row);
    }
    let content = view()
        .flex_col()
        .w(px(240.0))
        .p(px(PAD))
        .gap(px(GAP))
        .child(
            color_picker_widget()
                .value(move || Some(Hsla::from(rgb(bytes()))))
                .on_change(move |e: &ColorPickerEvent| {
                    if let ColorPickerEvent::Change(value, _) = e {
                        let c = nsh_core::Rgba::from(*value);
                        pick(gimp_engine::Rgba { r: c.r, g: c.g, b: c.b, a: 1.0 });
                    }
                })
                .child(
                    view()
                        .flex_row()
                        .gap(px(GAP))
                        .child(color_area().accessibility_label("Saturation and brightness").flex_1().h(px(120.0)).overflow_hidden().thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).border_2().border_color(rgb(ON_ACCENT()))))
                        .child(
                            color_slider()
                                .color_space(ColorSpace::Hsb)
                                .channel(ColorChannel::Hue)
                                .axis(Axis::Vertical)
                                .accessibility_label("Hue")
                                .w(px(18.0))
                                .h(px(120.0))
                                .items_center()
                                .track_style(|s| s.w(px(10.0)).h(px(120.0)).rounded(px(5.0)))
                                .thumb_style(|s| s.size(px(14.0)).rounded(px(7.0)).border_2().border_color(rgb(ON_ACCENT()))),
                        ),
                ),
        )
        .child(labelled_hex_field(PANEL_LABEL_W, "Color code", bytes, move |c| {
            let [_, r, g, b] = c.to_be_bytes();
            pick(gimp_engine::Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 });
        }))
        .child(grid);
    let trigger = button().accessibility_label(tr(label)).w_full().h(px(PANEL_H)).border_1().border_color(rgb(BORDER())).bg(move || rgb(bytes()));
    let long = panel::is_long(label);
    let mut row = view().flex_row().items_center().gap(px(PANEL_GAP));
    if !long {
        row = row.child(view().w(px(panel::label_w())).flex_none().child(text(move || label).text_color(rgb(MUTED()))));
    }
    let row = row
        .child(view().flex_1().min_w(px(0.0)).flex_col().child(popup(label, signal(false), trigger, content)))
        .child(
            // 文字與圖示在按鈕上,用途寫在提示裡。
            control!(button(), || BTN())
                .flex_row()
                .items_center()
                .gap(px(PANEL_TIGHT))
                .tooltip(hint(|| "Use the current foreground color".into()))
                .on_press(move || {
                    // `host()` 是鎖,要先放掉,`pick` 會再上鎖。
                    let fg = session().host().foreground();
                    pick(fg);
                })
                .child(icon("picker", 16.0))
                .child(text(|| "Foreground").text_color(rgb(TEXT()))),
        );
    let mut out = view().flex_col().gap(px(PANEL_TITLE_GAP));
    if long {
        out = out.child(text(move || label).text_color(rgb(MUTED())));
    }
    out.child(row)
}

/// 換工具時同名選項的範圍與清單可能不同,所以鍵值連工具一起算。
fn option_key(o: &app_core::OptionRow) -> String {
    format!("{}/{}", model().tool_id.map(|t| t.0).unwrap_or_default(), o.name)
}

/// Side of the nib editor, in pixels.
const NIB_SIZE: u32 = 128;

/// The ink nib's shape, aspect ratio and angle (degrees) from the tool options.
fn nib_options() -> (String, f32, f32) {
    let options = model().tool_options;
    let find = |name: &str| options.iter().find(|o| o.name == name).map(|o| o.value.clone());
    let number = |name: &str, default: f32| match find(name) {
        Some(app_core::OptionValue::Float { value, .. }) => value as f32,
        _ => default,
    };
    let shape = match find("blob-type") {
        Some(app_core::OptionValue::Choice { current, .. }) => current,
        _ => "circle".into(),
    };
    (shape, number("blob-aspect", 1.0).max(1.0), number("blob-angle", 0.0))
}

/// Where the handle is, from the middle of the editor (`gimp_blob_editor_get_handle`).
fn nib_handle(aspect: f32, degrees: f32) -> (f32, f32) {
    let r = 0.85 * (NIB_SIZE / 2) as f32 * aspect / 10.0;
    let (sin, cos) = degrees.to_radians().sin_cos();
    (r * cos, r * sin)
}

/// The blob with its handle (`gimpblobeditor.c` `gimp_blob_editor_draw_blob`).
fn nib_picture() -> Painter {
    let (shape, aspect, degrees) = nib_options();
    let n = NIB_SIZE as f32;
    let middle = n / 2.0;
    let radius = 0.9 * middle;
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (hx, hy) = nib_handle(aspect, degrees);
    // 圖形的座標(長軸為 u)轉到畫面上。
    let at = |u: f32, v: f32| (px(middle + u * radius * cos - v * radius / aspect * sin), px(middle + u * radius * sin + v * radius / aspect * cos));
    // 外框 1 px,畫布比 `NIB_SIZE` 小 2。
    let inner = (n - 2.0) / n;
    let mut p = Painter::new().scale(inner, inner).fill_color(rgb(BG())).fill_rect(px(0.0), px(0.0), px(n), px(n)).fill_color(rgb(TEXT())).begin_path();
    let corners: &[(f32, f32)] = match shape.as_str() {
        "square" => &[(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)],
        "diamond" => &[(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)],
        _ => &[],
    };
    if corners.is_empty() {
        p = p.ellipse(
            nsh_core::geometry::point(px(middle), px(middle)),
            nsh_core::geometry::size(px(radius), px(radius / aspect)),
            nsh_core::geometry::Radians(degrees.to_radians()),
            nsh_core::geometry::Radians(0.0),
            nsh_core::geometry::Radians(std::f32::consts::TAU),
            false,
        );
    } else {
        for (i, &(u, v)) in corners.iter().enumerate() {
            let (x, y) = at(u, v);
            p = if i == 0 { p.move_to(x, y) } else { p.line_to(x, y) };
        }
        p = p.close_path();
    }
    let (x, y) = (middle + hx, middle + hy);
    p.fill()
        .fill_color(rgb(TEXT()))
        .fill_rect(px(x - 5.0), px(y - 5.0), px(10.0), px(10.0))
        .fill_color(rgb(BG()))
        .fill_rect(px(x - 4.0), px(y - 4.0), px(8.0), px(8.0))
}

/// GIMP's blob editor: dragging the handle sets the nib's aspect ratio and angle (`gimp_blob_editor_motion_notify`).
fn nib_editor() -> impl IntoElement {
    view()
        .relative()
        .w(px(NIB_SIZE as f32))
        .h(px(NIB_SIZE as f32))
        .border_1()
        .border_color(|| rgb(BORDER()))
        .test_id("nib-editor")
        .child(canvas(nib_picture).w_full().h_full())
        .on_touch(|e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            let Some(point) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
            let middle = (NIB_SIZE / 2) as f32;
            let (x, y) = (point.location.x.0 - middle, point.location.y.0 - middle);
            match e.phase {
                TouchPhase::Start => {
                    let (_, aspect, degrees) = nib_options();
                    let (hx, hy) = nib_handle(aspect, degrees);
                    global::<NibDrag>().set(NibDrag((x - hx).abs() <= 5.0 && (y - hy).abs() <= 5.0));
                }
                TouchPhase::Move if global::<NibDrag>().get().0 && x * x + y * y > 0.0 => {
                    let aspect = (10.0 * x.hypot(y) / middle / 0.85).clamp(1.0, 10.0);
                    latest_move(move || {
                        set_option("blob-aspect", gimp_engine::Value::Float((f64::from(aspect) * 100.0).round() / 100.0));
                        set_option("blob-angle", gimp_engine::Value::Float(y.atan2(x).to_degrees().round() as f64));
                    });
                }
                TouchPhase::Move => {}
                _ => {
                    flush_move();
                    global::<NibDrag>().set(NibDrag(false));
                }
            }
        })
}

/// The tool's info window (the Measure tool's Distance, Angle, Width, Height): label and value, one row each.
fn info_window() -> impl IntoElement {
    view().flex_col().gap(px(GAP)).child(each(
        || model().tool_info,
        |r: &(String, String)| r.0.clone(),
        |item: ReadSignal<(String, String)>, _| {
            view()
                .flex_row()
                .justify_between()
                .gap(px(GAP))
                .child(text(move || item.get().0).text_color(rgb(MUTED())))
                .child(if is_user_name(&item.get_untracked()) {
                    raw_text(move || item.get().1).text_color(rgb(TEXT())).into_element()
                } else {
                    text(move || item.get().1).text_color(rgb(TEXT())).into_element()
                })
        },
    ))
}

/// 資訊列的值是不是使用者取的名稱(對齊工具列出的圖層與路徑)。
fn is_user_name((label, value): &(String, String)) -> bool {
    match label.as_str() {
        "Layers" => true,
        "Also" => !value.contains("guide(s)"),
        "Reference" => !value.starts_with("Click") && !value.contains(" guide at "),
        _ => false,
    }
}

/// The panel of the active tool: Color and Settings tabs for a tool that paints, else just its settings.
fn tool_panel(labels: Rc<HashMap<String, String>>) -> impl IntoElement {
    // NSH's `tabs` / `tab`: the selected state and the arrow keys are the component's; the underline slides like the
    // document tabs'.
    let tab = |label: &'static str, settings: bool| {
        let on = move || global::<ShowSettings>().get().0 == settings;
        nsh_base::tab()
            .selected(on)
            .flex_1()
            .h(px(FIELD_H))
            .flex_row()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(rgb(HOVER())))
            .active(|s| s.bg(rgb(PRESSED())))
            .focus_visible(|s| s.bg(rgb(HOVER())))
            .on_press(move |_: &()| global::<ShowSettings>().set(ShowSettings(settings)))
            .child(text(move || label).text_color(move || rgb(if on() { TEXT() } else { MUTED() })))
    };
    let tabs = move || {
        nsh_base::tabs()
            .orientation(Axis::Horizontal)
            .accessibility_label("Tool panel")
            .flex_row()
            .indicator_style(|s| s.bottom_0().h(px(UNDERLINE)).bg(rgb(BTN_ON())))
            .child(tab("Color", false))
            .child(tab("Settings", true))
    };
    let settings_shown = || !uses_color() || global::<ShowSettings>().get().0;
    view()
        // 沒拖過分隔條:工具選項與圖層區平分。拖過就用那個高度,放不下時讓給圖層區的最小高度。
        .flex_grow(|| if tool_height().is_some() { 0.0 } else { 1.0 })
        .flex_shrink(1.0)
        .basis(|| px(tool_height().unwrap_or(0.0)))
        .flex_col()
        .min_h(px(TOOL_PANEL_MIN))
        .on_layout(|b: &nsh_core::Bounds<nsh_core::Points>| TOOL_LAID.set(b.size.height.0))
        .child(when(uses_color, move || tabs()))
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .child(when(move || !settings_shown(), color_panel))
                .child(when(settings_shown, move || settings_panel(labels.clone()))),
        )
}

/// The height the splitter was dragged to; `None` until it is (then the saved one, then the default share).
#[derive(Clone, Default, PartialEq)]
struct ToolHeight(Option<f32>);

thread_local! {
    /// The tool panel's height as laid out, where a drag of the splitter starts from.
    static TOOL_LAID: Cell<f32> = const { Cell::new(0.0) };
    /// The pointer's height and the panel's when the drag started.
    static SPLIT_FROM: Cell<(f32, f32)> = const { Cell::new((0.0, 0.0)) };
}

fn tool_height() -> Option<f32> {
    global::<ToolHeight>().get().0.or_else(|| prefs::get("tool-panel-height").and_then(|v| v.parse().ok()))
}

/// Between the tool panel and the layers panel: drag to share the height.
fn split_handle() -> impl IntoElement {
    view()
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(SPLIT_H))
        .bg(rgb(BG()))
        .border_t_1()
        .border_b_1()
        .border_color(rgb(BORDER()))
        .cursor(nsh_core::Cursor::NsResize)
        .test_id("panel-splitter")
        .child(view().w(px(32.0)).h(px(3.0)).rounded(px(2.0)).bg(rgb(HOVER_EDGE())))
        .on_touch(|e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            let Some(point) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
            match e.phase {
                TouchPhase::Start => SPLIT_FROM.set((point.page.y.0, TOOL_LAID.get())),
                TouchPhase::Move => {
                    let (y, height) = SPLIT_FROM.get();
                    global::<ToolHeight>().set(ToolHeight(Some((height + point.page.y.0 - y).max(TOOL_PANEL_MIN).round())));
                }
                _ => {
                    // What the layout allowed, not how far the pointer went.
                    if let Some(h) = global::<ToolHeight>().get_untracked().0 {
                        let h = h.min(TOOL_LAID.get().max(TOOL_PANEL_MIN)).round();
                        global::<ToolHeight>().set(ToolHeight(Some(h)));
                        prefs::set("tool-panel-height", Some(&h.to_string()));
                    }
                }
            }
        })
}

fn model() -> Model {
    global::<ModelSig>().get().0
}

/// The standard number field (`FIELD_S` or `FIELD_L` wide; the height, padding, colours and border are `theme`'s field
/// standard, which the hex field shares). Keys typed in it are not tool shortcuts. `set` gets the typed number.
fn number_field(width: f32, value: impl Fn() -> Option<f64> + 'static, min: Option<f64>, max: Option<f64>, set: impl Fn(f64) + 'static) -> impl IntoElement {
    named_number_field(None, width, value, min, max, set)
}

/// [`number_field`] with the name screen readers say; a visible label beside a field does not name it.
fn named_number_field(name: Option<SharedString>, width: f32, value: impl Fn() -> Option<f64> + 'static, min: Option<f64>, max: Option<f64>, set: impl Fn(f64) + 'static) -> impl IntoElement {
    named_number_field_h(name, width, FIELD_H, value, min, max, set)
}

fn named_number_field_h(name: Option<SharedString>, width: f32, height: f32, value: impl Fn() -> Option<f64> + 'static, min: Option<f64>, max: Option<f64>, set: impl Fn(f64) + 'static) -> impl IntoElement {
    number_input()
        .accessibility_label(name)
        .value(value)
        .min(min)
        .max(max)
        .input_style(move |s| s.w(px(width)).h(px(height)).px_2().rounded(px(RADIUS)).text_color(rgb(TEXT())).bg(rgb(BTN())).border_1().border_color(rgb(BORDER())))
        .on_change(move |v: &Option<f64>| {
            if let Some(v) = *v {
                set(v);
            }
        })
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
}

/// 尺寸欄位:可輸入算式與單位(`1920/2`、`2in+5mm`)。單純的數字邊打邊套用,算式在按 Enter 或離開欄位時計算。
/// `per_inch` 是欄位單位每英吋幾個。
fn size_field(label: &'static str, per_inch: impl Fn() -> f64 + Clone + 'static, value: impl Fn() -> Option<f64> + 'static, min: f64, max: f64, set: impl Fn(f64) + Clone + 'static) -> impl IntoElement {
    let draft = nsh_core::element::reactive::signal(None::<String>);
    let commit = {
        let (per_inch, set) = (per_inch.clone(), set.clone());
        move || {
            if let Some(text) = draft.get_untracked() {
                if let Some(v) = app_core::size_entry::evaluate(&text, per_inch(), session().model().resolution.x) {
                    set(v.clamp(min, max));
                }
                draft.set(None);
            }
        }
    };
    let submit = commit.clone();
    nsh_core::element::input()
        .label(label)
        .value(move || draft.get().unwrap_or_else(|| value().map_or_else(String::new, |v| v.to_string())))
        .on_change(move |t: &str| {
            draft.set(Some(t.to_owned()));
            if let Ok(v) = t.trim().parse::<f64>() {
                if (min..=max).contains(&v) {
                    set(v);
                }
            }
        })
        .on_submit(move |_: &str| submit())
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(move || {
            commit();
            global::<ChooserOpen>().set(ChooserOpen(false));
        })
        .w(px(FIELD_L))
        .h(px(FIELD_H))
        .px_2()
        .rounded(px(RADIUS))
        .bg(rgb(BTN()))
        .border_1()
        .border_color(rgb(BORDER()))
        .text_color(rgb(TEXT()))
}

/// 像素欄位的 `per_inch`:影像的解析度(沒有影像時 300)。
fn image_ppi() -> f64 {
    if no_document() { 300.0 } else { model().resolution.x }
}

/// A label, a slider and a number field with the same value: `value` and `set` are in the field's unit.
fn value_field(
    label: &'static str,
    unit: &'static str,
    value: impl Fn() -> f64 + Clone + 'static,
    range: (f64, f64),
    slider_max: f64,
    set: impl Fn(f64) + Clone + 'static,
) -> impl IntoElement {
    value_field_step(label, unit, value, range, slider_max, 1.0, set)
}

/// [`value_field`] whose slider moves in `step`s (a gamma needs finer ones than whole numbers).
fn value_field_step(
    label: &'static str,
    unit: &'static str,
    value: impl Fn() -> f64 + Clone + 'static,
    range: (f64, f64),
    slider_max: f64,
    step: f64,
    set: impl Fn(f64) + Clone + 'static,
) -> impl IntoElement {
    let (shown, on_slider) = (value.clone(), value);
    let (set_field, set_slider) = (set.clone(), set);
    let label_name = label.to_owned();
    let mut row = view().flex_row().items_center().gap(px(GAP));
    if !label.is_empty() {
        row = row.child(view().w(px(96.0)).child(text(move || label).text_color(rgb(MUTED()))));
    }
    row.child(
            slider()
                .accessibility_label(if label_name.is_empty() { "Alpha".to_owned() } else { label_name })
                .min(range.0)
                .max(slider_max)
                .step(step)
                .value(move || Some(SliderValue::Single(on_slider().min(slider_max))))
                // 有些設定直接在介面執行緒上重算(圖層或濾鏡的不透明度):逐一套用會排隊,只套用最新的值。
                .on_change(move |v: &SliderValue| {
                    let (set, to) = (set_slider.clone(), v.start());
                    latest_move(move || set(to));
                })
                .flex_1()
                .mx(px(6.0))
                .h(px(16.0))
                .justify_center()
                .track_style(|s| s.h(px(4.0)).rounded(px(2.0)).bg(rgb(BORDER())))
                .range_style(|s| s.bg(rgb(BTN_ON())))
                .thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).bg(rgb(ON_ACCENT()))),
        )
        .child(
            named_number_field((!label.is_empty()).then(|| label.into()), FIELD_S, move || Some(shown()), Some(range.0), Some(range.1), set_field),
        )
        .child(view().w(px(16.0)).child(text(move || unit).text_color(rgb(MUTED()))))
}

/// One row of a menu.
#[derive(Clone)]
enum Entry {
    Item(String, Rc<dyn Fn()>),
    /// An item with a check mark in front while `checked` holds.
    Check(String, Rc<dyn Fn() -> bool>, Rc<dyn Fn()>),
    Sep,
    /// The entry works on a document: dimmed and inert while there is none.
    NeedsDoc(Box<Entry>),
    /// A number: label, current value, setter, range.
    Field(&'static str, Rc<dyn Fn() -> f64>, Rc<dyn Fn(f64)>, (f64, f64)),
    /// A group of entries that cascades beside its row.
    Sub(String, Vec<Entry>),
}

fn entry(label: &str, run: impl Fn() + 'static) -> Entry {
    Entry::Item(label.to_owned(), Rc::new(run))
}

/// Marks every entry of a menu (or part of one) as working on a document.
fn needs_doc(entries: Vec<Entry>) -> Vec<Entry> {
    entries.into_iter().map(|e| if matches!(e, Entry::Sep) { e } else { Entry::NeedsDoc(Box::new(e)) }).collect()
}

fn check_entry(label: &str, checked: impl Fn() -> bool + 'static, run: impl Fn() + 'static) -> Entry {
    Entry::Check(label.to_owned(), Rc::new(checked), Rc::new(run))
}

fn intent_entry(label: &str, intent: Intent) -> Entry {
    entry(label, move || dispatch(intent.clone()))
}

/// The active layer, if any.
fn active_layer() -> Option<LayerRow> {
    model().layers.into_iter().find(|l| l.active)
}

/// `trigger` opens a popup holding `content`; `open` lets the content close it.
fn popup(name: &'static str, open: Signal<bool>, trigger: impl IntoElement + 'static, content: impl IntoElement + 'static) -> impl IntoElement {
    popover()
        .accessibility_label(name)
        .open(move || Some(open.get()))
        .on_open_change(move |e: &nsh_base::PopoverEvent| {
            if let nsh_base::PopoverEvent::OpenChange(now, _) = e {
                open.set(*now);
            }
        })
        .popup_style(|s| s.bg(rgb(PANEL())).p(px(MENU_PAD)).border_1().border_color(rgb(BORDER())))
        .trigger(trigger)
        .child(content)
}

/// A menu: its `trigger` opens a list of `entries`, choosing one runs it and closes the menu; `open` is a signal the caller
/// can also set.
fn dropdown_with(open: Signal<bool>, trigger: impl IntoElement + 'static, entries: Vec<Entry>) -> impl IntoElement {
    let mut list = view().flex_col().min_w(px(200.0));
    for e in entries {
        let (e, gated) = match e {
            Entry::NeedsDoc(inner) => (*inner, true),
            e => (e, false),
        };
        let usable = move || !gated || !no_document();
        let color = move || rgb(if usable() { TEXT() } else { MUTED() });
        list = match e {
            Entry::Item(label, run) => {
                let row = move |hover: bool| {
                    let (label, run) = (label.clone(), run.clone());
                    let b = button().flex_row().px(px(MENU_ITEM_PX)).py(px(MENU_ITEM_PY)).on_press(move || {
                        if usable() {
                            run();
                            open.set(false);
                        }
                    });
                    let b = if hover { b.hover(|s| s.bg(rgb(HOVER()))) } else { b };
                    b.child(text(move || label.clone()).text_color(color))
                };
                let row = Rc::new(row);
                let row2 = row.clone();
                list.child(when(usable, move || row(true))).child(when(move || !usable(), move || row2(false)))
            }
            Entry::Check(label, checked, run) => {
                let row = move |hover: bool| {
                    let (label, checked, run) = (label.clone(), checked.clone(), run.clone());
                    let b = button().flex_row().items_center().gap(px(GAP)).px(px(MENU_ITEM_PX)).py(px(MENU_ITEM_PY)).on_press(move || {
                        if usable() {
                            run();
                            open.set(false);
                        }
                    });
                    let b = if hover { b.hover(|s| s.bg(rgb(HOVER()))) } else { b };
                    b.child(view().w(px(14.0)).h(px(14.0)).text_color(color).child(when(move || checked(), || icon("check", 14.0))))
                        .child(text(move || label.clone()).text_color(color))
                };
                let row = Rc::new(row);
                let row2 = row.clone();
                list.child(when(usable, move || row(true))).child(when(move || !usable(), move || row2(false)))
            }
            Entry::Sep => list.child(view().py(px(4.0)).child(view().h(px(1.0)).bg(rgb(BORDER())))),
            Entry::Field(label, get, set, range) => list.child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(GAP))
                    .px(px(MENU_ITEM_PX))
                    .py(px(4.0))
                    .child(text(move || label).text_color(rgb(MUTED())))
                    // Without a document there is nothing to edit: an empty slot keeps the row's width.
                    .child(when(move || !usable(), || view().w(px(FIELD_L)).h(px(FIELD_H))))
                    .child(when(usable, move || number_field(FIELD_L, { let get = get.clone(); move || Some(get()) }, Some(range.0), Some(range.1), { let set = set.clone(); move |v| set(v) }))),
            ),
            Entry::NeedsDoc(_) | Entry::Sub(..) => list,
        };
    }
    popup("Tools in group", open, trigger, list)
}

/// The menu bar's drop-down on NSH's own `Menu`: the same `entries`, but the popup, rows, check marks, keyboard and
/// accessibility roles are the component's (rows are styled through the app's `theme`). Pilot; other drop-downs still use
/// [`dropdown_with`].
fn native_dropdown(trigger: impl IntoElement + 'static, entries: Vec<Entry>) -> impl IntoElement {
    nsh_base::menu()
        .popup_style(|s| s.bg(rgb(PANEL())).p(px(MENU_PAD)).border_1().border_color(rgb(BORDER())).min_w(px(200.0)))
        .trigger(trigger)
        .child(menu_rows(entries))
}

/// The rows of a menu or of one of its submenus.
fn menu_rows(entries: Vec<Entry>) -> Vec<AnyElement> {
    macro_rules! row {
        ($item:expr) => {
            $item.flex_row().items_center().gap(px(GAP)).px(px(MENU_ITEM_PX)).py(px(MENU_ITEM_PY)).hover(|s| s.bg(rgb(HOVER())))
        };
    }
    entries
        .into_iter()
        .filter_map(|e| {
            let (e, gated) = match e {
                Entry::NeedsDoc(inner) => (*inner, true),
                e => (e, false),
            };
            let off = move || gated && no_document();
            let color = move || rgb(if off() { MUTED() } else { TEXT() });
            Some(match e {
                Entry::Item(label, run) => {
                    row!(nsh_base::menu_item().disabled(off)).on_select(move || run()).child(text(move || label.clone()).text_color(color)).into_element()
                }
                Entry::Check(label, checked, run) => row!(nsh_base::menu_item().disabled(off).checked({
                    let checked = checked.clone();
                    move || Some(checked())
                }))
                .on_select(move || run())
                .child(view().w(px(14.0)).h(px(14.0)).text_color(color).child(when(move || checked(), || icon("check", 14.0))))
                .child(text(move || label.clone()).text_color(color))
                .into_element(),
                Entry::Sep => nsh_base::menu_separator().my(px(4.0)).h(px(1.0)).bg(rgb(BORDER())).into_element(),
                Entry::Field(label, get, set, range) => {
                    // Not a menu item: a number field needs the keys a menu item would take for itself.
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(GAP))
                        .px(px(MENU_ITEM_PX))
                        .py(px(4.0))
                        .child(text(move || label).text_color(rgb(MUTED())))
                        .child(number_field(FIELD_L, { let get = get.clone(); move || Some(get()) }, Some(range.0), Some(range.1), move |v| set(v)))
                        .into_element()
                }
                Entry::Sub(label, entries) => {
                    // A document menu's submenu works on a document too.
                    let entries = if gated { needs_doc(entries) } else { entries };
                    let trigger = |chevron: &'static str| {
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(GAP))
                            .px(px(MENU_ITEM_PX))
                            .py(px(6.0))
                            .hover(|s| s.bg(rgb(HOVER())))
                            .child(text(label.clone()).text_color(color))
                            .child(view().text_color(color).child(icon(chevron, 14.0)))
                    };
                    nsh_base::submenu().disabled(off).trigger(trigger("chevron-right")).back(trigger("chevron-right")).child(menu_rows(entries)).into_element()
                }
                Entry::NeedsDoc(_) => return None,
            })
        })
        .collect()
}

/// A form drop-down on NSH's `select` (a combobox for screen readers: typeahead, Up/Down, Return, Escape). `entries` are
/// the same `Entry` items as [`dropdown_with`]'s; only items count here. The value stays unset (controlled, none) because the
/// current choice lives in the caller's draft, so every choice is a change and runs its closure, the chosen row included.
fn native_select(name: &'static str, trigger: impl IntoElement + 'static, entries: Vec<Entry>) -> impl IntoElement {
    let mut items = Vec::new();
    let mut runs: Vec<Rc<dyn Fn()>> = Vec::new();
    for e in entries {
        if let Entry::Item(label, run) = e {
            items.push(nsh_base::SelectItem::new(runs.len().to_string(), tr(&label)));
            runs.push(run);
        }
    }
    nsh_base::select()
        .accessibility_label(name)
        .items(items)
        .value(None::<SharedString>)
        .popup_style(|s| s.bg(rgb(PANEL())).p(px(MENU_PAD)).border_1().border_color(rgb(BORDER())).min_w(px(200.0)))
        .item_class(format!("px-3 py-1.5 focus:bg-[#{:06x}]", HOVER()))
        .item_style(|s| s.text_color(rgb(TEXT())))
        .on_change(move |v: &Option<SharedString>| {
            if let Some(run) = v.as_deref().and_then(|i| i.parse::<usize>().ok()).and_then(|i| runs.get(i)) {
                run();
            }
        })
        .trigger(trigger)
}

/// The group the active tool belongs to shows its own way to pick a variant: the tools of the group, or the brush.
fn tool_switcher(labels: Rc<HashMap<String, String>>) -> impl IntoElement {
    let mut row = view().flex_row().items_center();
    // 組數最多是工具數;超出目前組數的格子永遠不會顯示。
    for g in 0..default_toolbox().len() {
        let labels = labels.clone();
        row = row.child(when(move || active_group() == Some(g), move || switcher_for(g, labels.clone())));
    }
    row
}

fn switcher_for(g: usize, labels: Rc<HashMap<String, String>>) -> impl IntoElement {
    let tools = tool_groups()[g].clone();

    let label_of = {
        let labels = labels.clone();
        move || model().tool_id.as_ref().and_then(|t| labels.get(&t.0).cloned()).unwrap_or_default()
    };
    let slot = |label: Box<dyn Fn() -> String>| {
        view().flex_row().items_center().gap(px(GAP)).h(px(PANEL_H)).text_color(rgb(TEXT())).child(text(move || label()).text_color(rgb(TEXT())))
    };
    let holder = view().flex_row().items_center();
    if tools.len() > 1 {
        let entries = tools
            .iter()
            .map(|id| {
                let id = *id;
                entry(labels.get(id).map_or(id, String::as_str), move || set_tool(&ToolId::new(id)))
            })
            .collect();
        holder.child(native_select("Tool in group", slot(Box::new(label_of)).child(icon("chevron", 16.0)), entries))
    } else {
        holder.child(slot(Box::new(label_of)))
    }
}

/// The settings of a tool that paints with a brush, laid out as `docs/panel-ui-guideline.md` says: title, brush,
/// numbers, switches, choices, actions.
fn brush_panel(labels: Rc<HashMap<String, String>>, float_controls: impl IntoElement + Clone + 'static) -> impl IntoElement {
    let reset = |all: bool| {
        session().reset_tool_options(all);
        refresh_model();
    };
    view()
        .flex_col()
        .gap(px(PANEL_GROUP_GAP))
        .p(px(PANEL_PAD))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(tool_switcher(labels))
                .child(
                    button()
                        .accessibility_label(tr("Reset"))
                        .tooltip(hint(|| "Reset".into()))
                        .w(px(PANEL_H))
                        .h(px(PANEL_H))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(MUTED()))
                        .hover(|s| s.bg(rgb(HOVER())))
                        .on_press(move || reset(false))
                        .child(icon("undo", 16.0)),
                ),
        )
        .child(brush_picker())
        .child(brush_numbers())
        .child(view().flex_row().flex_wrap().gap(px(PANEL_GAP)).child(each(|| model().tool_options.into_iter().filter(|o| !beside_numbers(&o.name)).collect::<Vec<_>>(), option_key, panel_option)))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap_x(px(PANEL_GAP))
                .gap_y(px(PANEL_TIGHT))
                .child(panel::check_cell(|| "Lock to view".into(), || model().brush_lock_to_view, || set_option("lock-to-view", gimp_engine::Value::Bool(!model().brush_lock_to_view))))
                // The airbrush always builds up its own way (no "Incremental" in GIMP either).
                .child(when(|| !is_source_tool() && !model().tool_id.as_ref().is_some_and(|t| t.0 == paint::AIRBRUSH), || {
                    panel::check_cell(|| "Incremental".into(), || model().brush_incremental, || set_option("incremental", gimp_engine::Value::Bool(!model().brush_incremental)))
                })),
        )
        .child(mirror_options())
        // Clone, Heal and the retouch tools have no stabilizer (their own options are listed with the tool's).
        .child(when(|| !is_source_tool(), stabilizer_row))
        .child(brush_editor())
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .justify_end()
                .gap(px(PANEL_GAP))
                .child(chip(|| "New brush".into(), || false, || {
                    session().new_brush();
                    refresh_model();
                }))
                // GIMP 各欄旁的重設鈕:大小、長寬比、角度、間距、硬度回到目前筆刷的原生值。
                .child(chip(|| "Reset to brush values".into(), || false, || {
                    for name in app_core::tool::builtin::options::LINKED.map(|l| l.0) {
                        session().reset_to_brush(name);
                    }
                    refresh_model();
                }))
                .child(chip(|| "Reset all".into(), || false, move || reset(true))),
        )
        .child(when(|| !global::<Fields>().get().0.is_empty(), pending_fields))
        .child(when(|| !model().tool_info.is_empty(), info_window))
        .child(when(|| model().layers.iter().any(|l| l.floating), move || float_controls.clone()))
}

/// The brush library as a grid of thumbnails, with the picked brush's name under it.
fn brush_picker() -> impl IntoElement {
    let shown = |name: &str| if name == "round" { "Round".to_string() } else { name.to_string() };
    let tile = move |name: String| {
        let (checked, pick, thumb) = (name.clone(), name.clone(), name.clone());
        let src = move || {
            // An edited brush keeps its name, so the thumbnail follows the brush settings.
            let spec = model().brush_specs.iter().find(|s| s.name == thumb).map(|s| s.to_vbr()).unwrap_or_default();
            let key = format!("{thumb}\n{spec}");
            BRUSH_TIPS.with(|c| c.borrow_mut().entry(key).or_insert_with(|| brush_tip(&thumb)).clone())
        };
        let border = name.clone();
        let picture: AnyElement = if session().brush_mask(&name).is_some() {
            image(src).w(px(PANEL_TILE - 8.0)).h(px(PANEL_TILE - 8.0)).into_element()
        } else {
            view().w(px(18.0)).h(px(18.0)).rounded(px(9.0)).bg(rgb(0x000000)).into_element()
        };
        nsh_base::radio()
            .checked(move || model().brush_name == checked)
            .on_change(move |_: &bool| dispatch(Intent::PickBrush(pick.clone())))
            .accessibility_label(tr(shown(&name)))
            .flex_none()
            .w(px(PANEL_TILE))
            .h(px(PANEL_TILE))
            .flex_row()
            .items_center()
            .justify_center()
            .bg(rgb(0xffffff))
            .border_2()
            .border_color(move || rgb(if model().brush_name == border { BTN_ON() } else { BORDER() }))
            .focus_visible(|s| s.border_color(rgb(TEXT())))
            .child(picture)
    };
    // 超過三列時格子區自己捲動;每列幾格由右欄寬度決定。
    let height = move || {
        let inner = global::<SideWidth>().get().0 - 2.0 * PANEL_PAD;
        let cols = (((inner + PANEL_TIGHT) / (PANEL_TILE + PANEL_TIGHT)).floor() as usize).max(1);
        let n = model().brush_names.len().div_ceil(cols).clamp(1, 3) as f32;
        px(n * PANEL_TILE + (n - 1.0) * PANEL_TIGHT)
    };
    view()
        .flex_col()
        .gap(px(PANEL_TIGHT))
        .child(scroll().h(height).child(nsh_base::radio_group().accessibility_label(tr("Brush")).flex_row().flex_wrap().gap(px(PANEL_TIGHT)).child(each(
            || model().brush_names.clone(),
            |n: &String| n.clone(),
            move |name: ReadSignal<String>, _: ReadSignal<usize>| tile(name.get_untracked()),
        ))))
        .child(text(move || shown(&model().brush_name)).text_color(rgb(MUTED())))
}

/// Size, opacity, hardness, spacing, aspect ratio and angle of the brush.
fn brush_numbers() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(PANEL_GAP))
        .child(panel::slider_row("Size", "px", || model().brush_size as f64, (1.0, 1000.0), 200.0, 1.0, |v| set_option("size", gimp_engine::Value::Float(v))))
        // A painting tool's opacity is the alpha of its colour (Color tab); the eraser has no colour.
        .child(when(
            || !uses_color(),
            || panel::slider_row("Opacity", "%", || (model().brush_opacity * 100.0).round() as f64, (0.0, 100.0), 100.0, 1.0, |v| set_option("opacity", gimp_engine::Value::Float(v / 100.0))),
        ))
        .child(panel::slider_row("Hardness", "%", || (model().brush_hardness * 100.0).round() as f64, (0.0, 100.0), 100.0, 1.0, |v| set_option("hardness", gimp_engine::Value::Float(v / 100.0))))
        .child(panel::slider_row("Spacing", "%", || (model().brush_spacing * 100.0).round() as f64, (1.0, 5000.0), 200.0, 1.0, |v| set_option("spacing", gimp_engine::Value::Float(v / 100.0))))
        .child(panel::slider_row("Aspect ratio", "", || round3(model().brush_aspect as f64), (-20.0, 20.0), 20.0, 0.1, |v| set_option("aspect-ratio", gimp_engine::Value::Float(v))))
        .child(panel::slider_row("Angle", "°", || round3(model().brush_angle as f64), (-180.0, 180.0), 180.0, 1.0, |v| set_option("angle", gimp_engine::Value::Float(v))))
        .child(view().flex_col().gap(px(PANEL_GAP)).child(each(|| model().tool_options.into_iter().filter(|o| beside_numbers(&o.name)).collect::<Vec<_>>(), option_key, panel_option)))
}

/// 噴槍最常調的速率與流量排在角度下面,不跟其他工具選項放在後面。
fn beside_numbers(name: &str) -> bool {
    matches!(name, "rate" | "flow") && model().tool_id.as_ref().is_some_and(|t| t.0 == paint::AIRBRUSH)
}

/// The unit chosen next to a size option (`font-size-unit`); pixels without one.
fn size_unit(name: &str) -> gimp_engine::Unit {
    use gimp_engine::Unit;
    match text_option(&format!("{name}-unit")) {
        Some(app_core::OptionValue::Choice { current, .. }) => match current.as_str() {
            "pt" => Unit::Point,
            "mm" => Unit::Millimeter,
            "in" => Unit::Inch,
            _ => Unit::Pixel,
        },
        _ => Unit::Pixel,
    }
}

/// A size stored in pixels, shown and typed in `unit` through the image resolution (GIMP uses the vertical one).
fn sized_row(item: ReadSignal<app_core::OptionRow>, unit: gimp_engine::Unit) -> AnyElement {
    let row = item.get_untracked();
    let app_core::OptionValue::Float { min, max, .. } = row.value else { return view().into_element() };
    let ppi = || model().resolution.y;
    let shown = move |px: f64| round3(unit.from_pixels(px, ppi()));
    let range = (shown(min), shown(max));
    let value = move || match item.get().value {
        app_core::OptionValue::Float { value, .. } => shown(value),
        _ => range.0,
    };
    let set = move |v: f64| set_option(&item.get_untracked().name, gimp_engine::Value::Float(unit.to_pixels(v, ppi())));
    let suffix = match unit {
        gimp_engine::Unit::Point => "pt",
        gimp_engine::Unit::Millimeter => "mm",
        gimp_engine::Unit::Inch => "in",
        _ => "px",
    };
    panel::slider_row(intern(&row.label), suffix, value, range, range.1, slider_step(range), set).into_element()
}

/// One option of a tool, in the order of its specs; neighbouring switches share a row. The kinds the guideline has no
/// layout for (text, response curve) use [`option_widget`].
fn panel_option(item: ReadSignal<app_core::OptionRow>, index: ReadSignal<usize>) -> AnyElement {
    use app_core::OptionValue;
    let row = item.get_untracked();
    let label = intern(&row.label);
    match row.value {
        OptionValue::Bool(_) => panel::check_cell(
            move || item.get().label.to_string(),
            move || matches!(item.get().value, OptionValue::Bool(true)),
            move || {
                if let OptionValue::Bool(b) = item.get_untracked().value {
                    set_option(&item.get_untracked().name, gimp_engine::Value::Bool(!b));
                }
            },
        )
        .into_element(),
        // 文字大小與外框寬度照旁邊的單位顯示。
        OptionValue::Float { .. } if matches!(&*row.name, "font-size" | "outline-width") => {
            let name = row.name.to_string();
            view()
                .w_full()
                .child(each(
                    move || vec![size_unit(&name)],
                    |u: &gimp_engine::Unit| u.abbreviation(),
                    move |u: ReadSignal<gimp_engine::Unit>, _: ReadSignal<usize>| sized_row(item, u.get_untracked()),
                ))
                .into_element()
        }
        OptionValue::Float { min, max, slider, .. } => {
            let value = move || match item.get().value {
                OptionValue::Float { value, .. } => round3(value),
                _ => min,
            };
            let set = move |v| set_option(&item.get_untracked().name, gimp_engine::Value::Float(v));
            let field: AnyElement = if slider {
                panel::slider_row(label, panel::unit_of(&row.name), value, (min, max), max, slider_step((min, max)), set).into_element()
            } else {
                panel::number_row(label, panel::unit_of(&row.name), value, (min, max), set).into_element()
            };
            view().w_full().child(field).into_element()
        }
        // 文字對齊:和浮動列用同一組圖示按鈕。
        OptionValue::Choice { .. } if row.name == "justify" => view().w_full().flex_col().gap(px(PANEL_TITLE_GAP)).child(text(move || label).text_color(rgb(MUTED()))).child(quick_align()).into_element(),
        OptionValue::Choice { ref choices, .. } => {
            let current = move || match item.get().value {
                OptionValue::Choice { current, choices } => choices.into_iter().find(|c| c.0 == current).map(|c| c.1).unwrap_or_default(),
                _ => String::new(),
            };
            // 三個以內、名稱短的用分段按鈕,其餘下拉。
            let short = choices.len() <= 3 && choices.iter().all(|c| tr(&c.1).chars().count() <= 8);
            let field: AnyElement = if short {
                let options = choices
                    .iter()
                    .map(|(value, name)| {
                        let (value, pick) = (value.clone(), value.clone());
                        let on = move || matches!(item.get().value, OptionValue::Choice { ref current, .. } if *current == value);
                        let press = move || set_option(&item.get_untracked().name, gimp_engine::Value::String(pick.clone()));
                        (intern(name), Box::new(on) as Box<dyn Fn() -> bool>, Box::new(press) as Box<dyn Fn()>)
                    })
                    .collect();
                view().flex_col().gap(px(PANEL_TITLE_GAP)).child(text(move || label).text_color(rgb(MUTED()))).child(panel::segmented(label, options)).into_element()
            } else {
                let entries = choices
                    .iter()
                    .map(|(value, name)| {
                        let value = value.clone();
                        entry(name.as_str(), move || set_option(&item.get_untracked().name, gimp_engine::Value::String(value.clone())))
                    })
                    .collect();
                panel::dropdown_row(label, current, entries).into_element()
            };
            view().w_full().child(field).into_element()
        }
        OptionValue::Color(_) => view().w_full().child(color_option(item)).into_element(),
        _ => view().w_full().child(option_widget(item, index)).into_element(),
    }
}

fn stabilizer_row() -> impl IntoElement {
    const KINDS: [(&str, StabilizerKind); 4] = [("Raw", StabilizerKind::Raw), ("Curve", StabilizerKind::Curve), ("Smooth", StabilizerKind::Smooth), ("Smooth+Curve", StabilizerKind::SmoothCurve)];
    let current = || KINDS.iter().find(|k| k.1 == model().stabilizer).map_or("", |k| k.0).to_string();
    panel::dropdown_row("Stabilizer", current, KINDS.iter().map(|&(name, kind)| entry(name, move || set_stabilizer(kind))).collect())
}

/// Moves a mirror axis (document pixels; GIMP ignores positions outside the image).
fn set_mirror_axis(x: Option<f64>, y: Option<f64>) {
    let (w, h) = session().image_size();
    let mut m = model().mirror;
    if let Some(x) = x.filter(|x| (0.0..w as f64).contains(x)) {
        m.x = x;
    }
    if let Some(y) = y.filter(|y| (0.0..h as f64).contains(y)) {
        m.y = y;
    }
    dispatch(Intent::SetMirror(m));
}

/// A switch of the mirror symmetry (the axes sit in the middle of the canvas until moved).
fn mirror_check(label: &'static str, field: fn(&mut gimp_engine::command::Mirror) -> &mut bool, get: fn(&gimp_engine::command::Mirror) -> bool) -> impl IntoElement {
    panel::check_cell(
        move || label.to_string(),
        move || get(&model().mirror),
        move || {
            let mut m = model().mirror;
            *field(&mut m) = !get(&m);
            // GIMP has one symmetry at a time.
            (m.tiling, m.mandala) = (None, None);
            dispatch(Intent::SetMirror(m));
        },
    )
}

/// The brush editor (`gimpbrusheditor.c`): the values of the picked generated brush.
fn brush_editor() -> impl IntoElement {
    fn spec() -> Option<app_core::brush_spec::BrushSpec> {
        let m = model();
        m.brush_specs.into_iter().find(|s| s.name == m.brush_name)
    }
    fn change(edit: impl FnOnce(&mut app_core::brush_spec::BrushSpec)) {
        if let Some(mut s) = spec() {
            edit(&mut s);
            session().save_brush(s);
            refresh_model();
        }
    }
    when(
        || spec().is_some(),
        || {
            let field = |label: &'static str, range: (f64, f64), step: f64, get: fn(&app_core::brush_spec::BrushSpec) -> f64, set: fn(&mut app_core::brush_spec::BrushSpec, f64)| {
                panel::slider_row(label, "", move || spec().map_or(range.0, |s| get(&s)), range, range.1, step, move |v| change(|s| set(s, v)))
            };
            let shapes = [("Circle", "circle"), ("Square", "square"), ("Diamond", "diamond")];
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .child(text(|| "Brush editor").text_color(rgb(TEXT())))
                .child(panel::segmented("Brush shape", shapes.into_iter().map(|(label, value)| {
                    let on = move || spec().is_some_and(|s| s.shape == value);
                    let press = move || change(|s| s.shape = value.into());
                    (label, Box::new(on) as Box<dyn Fn() -> bool>, Box::new(press) as Box<dyn Fn()>)
                }).collect()))
                .child(field("Radius", (0.1, 1000.0), 1.0, |s| s.radius, |s, v| s.radius = v))
                .child(field("Spikes", (2.0, 20.0), 1.0, |s| s.spikes as f64, |s, v| s.spikes = v.round() as u32))
                .child(field("Brush hardness", (0.0, 1.0), 0.01, |s| s.hardness, |s, v| s.hardness = v))
                .child(field("Brush aspect", (1.0, 20.0), 0.1, |s| s.aspect_ratio, |s, v| s.aspect_ratio = v))
                .child(field("Brush angle", (0.0, 180.0), 1.0, |s| s.angle, |s, v| s.angle = v))
                .child(field("Brush spacing", (1.0, 1000.0), 1.0, |s| s.spacing as f64, |s, v| s.spacing = v.round() as u32))
        },
    )
}

fn is_source_tool() -> bool {
    model().tool_id.as_ref().is_some_and(|t| matches!(t.0.as_str(), clone_tool::CLONE | clone_tool::HEAL | clone_tool::PERSPECTIVE_CLONE | retouch_tool::SMUDGE | retouch_tool::CONVOLVE | retouch_tool::DODGE_BURN))
}

/// Symmetry painting: every paint tool has it (`gimpsymmetry-mirror.c`).
fn mirror_options() -> impl IntoElement {
    let switches = || view().flex_row().flex_wrap().gap_x(px(PANEL_GAP)).gap_y(px(PANEL_TIGHT));
    view()
        .flex_col()
        .gap(px(PANEL_GAP))
        .child(text(|| "Symmetry").text_color(rgb(TEXT())))
        .child(
            switches()
                .child(mirror_check("Horizontal", |m| &mut m.horizontal, |m| m.horizontal))
                .child(mirror_check("Vertical", |m| &mut m.vertical, |m| m.vertical))
                .child(mirror_check("Central", |m| &mut m.point, |m| m.point))
                .child(mirror_check("Keep brush", |m| &mut m.disable_transform, |m| m.disable_transform)),
        )
        .child(when(
            || model().mirror.vertical || model().mirror.point,
            || panel::slider_row("Axis X", "px", || model().mirror.x, (0.0, 100_000.0), session().image_size().0 as f64, 1.0, |v| set_mirror_axis(Some(v), None)),
        ))
        .child(when(
            || model().mirror.horizontal || model().mirror.point,
            || panel::slider_row("Axis Y", "px", || model().mirror.y, (0.0, 100_000.0), session().image_size().1 as f64, 1.0, |v| set_mirror_axis(None, Some(v))),
        ))
        .child(
            switches()
                .child(panel::check_cell(|| "Mandala".into(), || model().mirror.mandala.is_some(), || {
                    let m = model().mirror;
                    let mandala = m.mandala.is_none().then(Default::default);
                    dispatch(Intent::SetMirror(gimp_engine::command::Mirror { mandala, x: m.x, y: m.y, ..Default::default() }));
                }))
                .child(panel::check_cell(|| "Tiling".into(), || model().mirror.tiling.is_some(), || {
                    let m = model().mirror;
                    let tiling = m.tiling.is_none().then(Default::default);
                    dispatch(Intent::SetMirror(gimp_engine::command::Mirror { tiling, ..Default::default() }));
                })),
        )
        .child(when(|| model().mirror.mandala.is_some(), mandala_options))
        .child(when(|| model().mirror.tiling.is_some(), tiling_options))
}

fn mandala_options() -> impl IntoElement {
    let get = || model().mirror.mandala.unwrap_or_default();
    view()
        .flex_col()
        .gap(px(PANEL_GAP))
        .child(panel::slider_row("Points", "", move || get().size as f64, (1.0, 100.0), 100.0, 1.0, move |v| {
            set_mandala(gimp_engine::command::Mandala { size: v.round() as u32, ..get() })
        }))
        .child(panel::check_cell(|| "Kaleidoscope".into(), move || get().kaleidoscope, move || {
            set_mandala(gimp_engine::command::Mandala { kaleidoscope: !get().kaleidoscope, ..get() })
        }))
        // "Disable brush transform" of the mandala (the mirror switches would switch the mandala off).
        .child(panel::check_cell(|| "Keep brush".into(), || model().mirror.disable_transform, || {
            let m = model().mirror;
            dispatch(Intent::SetMirror(gimp_engine::command::Mirror { disable_transform: !m.disable_transform, ..m }));
        }))
        .child(panel::slider_row("Center X", "px", || model().mirror.x, (0.0, 100_000.0), session().image_size().0 as f64, 1.0, |v| set_mirror_axis(Some(v), None)))
        .child(panel::slider_row("Center Y", "px", || model().mirror.y, (0.0, 100_000.0), session().image_size().1 as f64, 1.0, |v| set_mirror_axis(None, Some(v))))
}

fn set_mandala(mandala: gimp_engine::command::Mandala) {
    dispatch(Intent::SetMirror(gimp_engine::command::Mirror { mandala: Some(mandala), ..model().mirror }));
}

fn tiling_options() -> impl IntoElement {
    let field = |label: &'static str, unit: &'static str, max: f64, get: fn(&gimp_engine::command::Tiling) -> f64, set: fn(&mut gimp_engine::command::Tiling, f64)| {
        panel::slider_row(label, unit, move || get(&model().mirror.tiling.unwrap_or_default()), (0.0, max), max, 1.0, move |v| {
            let mut t = model().mirror.tiling.unwrap_or_default();
            set(&mut t, v);
            dispatch(Intent::SetMirror(gimp_engine::command::Mirror { tiling: Some(t), ..model().mirror }));
        })
    };
    let (w, h) = session().image_size();
    view()
        .flex_col()
        .gap(px(PANEL_GAP))
        .child(field("Interval X", "px", w as f64, |t| t.interval_x, |t, v| t.interval_x = v))
        .child(field("Interval Y", "px", h as f64, |t| t.interval_y, |t, v| t.interval_y = v))
        .child(field("Shift", "px", w as f64, |t| t.shift, |t, v| t.shift = v))
        .child(field("Max strokes X", "", 100.0, |t| t.max_x as f64, |t, v| t.max_x = v.round() as u32))
        .child(field("Max strokes Y", "", 100.0, |t| t.max_y as f64, |t, v| t.max_y = v.round() as u32))
}

const RULER: f32 = 22.0;

/// One graduation of a ruler: `label` is set on the major ones. `i` counts minor steps from zero.
#[derive(Clone, PartialEq)]
struct Tick {
    i: i64,
    at: f32,
    label: Option<String>,
}

/// The graduations of a ruler in the document's unit (pixels, or inches, centimetres ... through its resolution): a
/// labelled step of 1, 2 or 5 times a power of ten at least 60 points apart, split into minor steps.
fn ruler_ticks(orientation: gimp_engine::Orientation) -> Vec<Tick> {
    let (vp, size, m) = (effective_vp(), global::<ViewSize>().get(), model());
    // With the view turned or mirrored the rulers keep measuring along the screen, from the left / top of the turned
    // image's bounding box (`gimp_display_shell_rulers_update`).
    let (iw, ih) = session().image_size();
    let turn = global::<Turn>().get().0;
    let corners = [(0.0, 0.0), (iw as f32, 0.0), (0.0, ih as f32), (iw as f32, ih as f32)].map(|(x, y)| turn.turn((x * vp.zoom + vp.pan_x, y * vp.zoom + vp.pan_y), (size.0, size.1)));
    let (len, origin, ppi) = match orientation {
        gimp_engine::Orientation::Horizontal => (size.0, corners.iter().fold(f32::MAX, |a, c| a.min(c.0)), m.resolution.x),
        gimp_engine::Orientation::Vertical => (size.1, corners.iter().fold(f32::MAX, |a, c| a.min(c.1)), m.resolution.y),
    };
    let zoom = vp.zoom as f64;
    if len <= 0.0 || zoom <= 0.0 {
        return Vec::new();
    }
    let unit = m.unit;
    let at = |u: f64| (unit.to_pixels(u, ppi) * zoom) as f32 + origin;
    let per_unit = unit.to_pixels(1.0, ppi) * zoom;
    let min_step = 60.0 / per_unit;
    let power = 10f64.powf(min_step.log10().floor());
    let Some(step) = [1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * power).find(|s| *s >= min_step) else { return Vec::new() };
    let split = if (step / power - 2.0).abs() < 1e-9 { 4 } else { 5 };
    let minor = step / split as f64;
    let digits = (-step.log10().floor()).max(0.0) as usize;
    let from = unit.from_pixels(-(origin as f64) / zoom, ppi);
    let to = unit.from_pixels((len as f64 - origin as f64) / zoom, ppi);
    let (first, last) = ((from / minor).floor() as i64, (to / minor).ceil() as i64);
    (first..=last)
        .map(|i| Tick { i, at: at(i as f64 * minor), label: (i % split == 0).then(|| format!("{:.*}", digits, i as f64 * minor)) })
        .collect()
}

/// A ruler strip with graduations. Dragging from it creates a guide (the top one a horizontal guide, the left one a
/// vertical guide). The strip sits right beside the canvas, so the canvas position is the touch position shifted by the
/// strip's thickness.
fn ruler(orientation: gimp_engine::Orientation) -> impl IntoElement {
    let horizontal = orientation == gimp_engine::Orientation::Horizontal;
    let tick = move |item: ReadSignal<Tick>, _i: ReadSignal<usize>| {
        let t = item.get_untracked();
        let length = if t.label.is_some() { RULER * 0.4 } else { RULER * 0.2 };
        let line = view().absolute().bg(rgb(MUTED()));
        let line = if horizontal { line.left(px(t.at)).bottom_0().w(px(1.0)).h(px(length)) } else { line.top(px(t.at)).right_0().h(px(1.0)).w(px(length)) };
        let mut holder = view().absolute().top_0().left_0().right_0().bottom_0().pointer_events(nsh_core::PointerEvents::None).child(line);
        if let Some(label) = t.label {
            let label = text(move || label.clone()).text_color(rgb(MUTED())).text_xs().absolute();
            holder = holder.child(if horizontal { label.left(px(t.at + 3.0)).top_0() } else { label.top(px(t.at + 1.0)).left_0() });
        }
        holder
    };
    let strip = view().relative().bg(rgb(PANEL()));
    let strip = if horizontal { strip.h(px(RULER)).flex_1() } else { strip.w(px(RULER)) };
    strip
        .child(each(move || ruler_ticks(orientation), |t: &Tick| (t.i, t.at.round() as i32), tick))
        .on_touch(move |e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
            let (x, y) = (p.location.x.0, p.location.y.0);
            let at = match orientation {
                gimp_engine::Orientation::Horizontal => (x, y - RULER),
                gimp_engine::Orientation::Vertical => (x - RULER, y),
            };
            let at = unturned(at.0, at.1);
            let img = effective_vp().screen_to_image(at.0, at.1);
            let s = session();
            if e.phase == TouchPhase::Start {
                SAMPLE_DRAG.set(e.modifiers.shift);
            }
            if SAMPLE_DRAG.get() {
                // Shift-drag from a ruler drops a sample point where it is released (`gimp_sample_point_tool`).
                if e.phase == TouchPhase::End {
                    let (w, h) = s.image_size();
                    let (x, y) = (img.0.floor() as i32, img.1.floor() as i32);
                    if x >= 0 && y >= 0 && x < w as i32 && y < h as i32 {
                        set_chrome(|c| c.sample_points = true);
                        dispatch(Intent::AddSamplePoint { x, y });
                    }
                }
                return;
            }
            match e.phase {
                TouchPhase::Start => {
                    s.guide_new_begin(orientation);
                    s.guide_drag_to(img);
                }
                TouchPhase::Move => s.guide_drag_to(img),
                TouchPhase::End => s.guide_drag_end(img),
                _ => s.guide_drag_cancel(),
            }
        })
}

/// One toolbox group: shows the tool used last in it and picks that tool. A group with several tools has a small
/// triangle in its corner (or a long press) that lists them.
/// 工具列下方的前景 / 背景色塊(GIMP 工具箱的 `gimpfgbgeditor`):按色塊切換顏色面板編輯的那一個,並有對調與
/// 還原預設(快捷鍵 X、D)。
/// The height the toolbox has, from its last layout.
#[derive(Clone, Default, PartialEq)]
struct RailHeight(f32);

/// 一欄放不下所有按鈕(工具組、平移鈕、顏色格、吉祥物)。
fn two_columns() -> bool {
    let _ = global::<ToolboxRev>().get();
    let height = global::<RailHeight>().get().0;
    let shown = |key: &str, default: bool| prefs::get(key).map_or(default, |v| v == "true");
    let cells = tool_groups().len() + 1 + usize::from(shown("toolbox-colors", true)) + usize::from(shown("toolbox-mascot", false));
    height > 0.0 && cells as f32 * (HIT + GAP) + 2.0 * PAD > height
}

fn rail_width() -> f32 {
    if two_columns() { RAIL_W + HIT + GAP } else { RAIL_W }
}

fn toolbox_colors() -> impl IntoElement {
    // 兩欄時色塊與工具按鈕同大、各佔一欄;一欄時受列寬限制。
    let side = if two_columns() { HIT } else { 24.0 };
    let well = move |background: bool, label: &'static str| {
        button()
            .size(px(side))
            .border_1()
            .border_color(move || rgb(if global::<EditBg>().get().0 == background { ON_ACCENT() } else { BORDER() }))
            .bg(move || {
                let m = model();
                let [r, g, b] = if background { m.background } else { m.foreground };
                rgb(u32::from_be_bytes([0, r, g, b]))
            })
            .accessibility_label(label)
            .tooltip(hint(move || label.into()))
            .on_press(move || global::<EditBg>().set(EditBg(background)))
    };
    let action = move |name: &'static str, glyph: &'static str, key: &'static str| {
        button()
            .w(px(side))
            .h(px(24.0))
            .text_size(px(18.0))
            .items_center()
            .justify_center()
            .text_color(rgb(MUTED()))
            .child(text(move || glyph.to_string()))
            .accessibility_label(name)
            .tooltip(hint(move || name.into()))
            .on_press(move || run_action(key))
    };
    // 兩欄時中間的間距與工具按鈕的欄距相同,色塊才會對齊上面兩欄。
    let gap = if two_columns() { GAP } else { 0.0 };
    // 佔滿整列,排在工具按鈕下方。
    view()
        .w_full()
        .flex_col()
        .items_center()
        .gap(px(SWATCH_GAP))
        .child(view().flex_row().gap(px(gap)).child(well(false, "Foreground color")).child(well(true, "Background color")))
        .child(view().flex_row().gap(px(gap)).child(action("Swap colors", "⇄", "swap-colors")).child(action("Default colors", "◩", "default-colors")))
}

/// The shape picked last in the Shape tool, for the toolbox button while another tool is active.
#[derive(Clone, Default, PartialEq)]
struct LastShape(Option<String>);

/// Shape 工具的六種圖形(選項 `shape-type` 的值與顯示名稱)。
const SHAPES: [(&str, &str, &str); 6] = [
    ("line", "Line", "shape-line"),
    ("rectangle", "Rectangle", "shape-rectangle"),
    ("ellipse", "Ellipse", "shape-ellipse"),
    ("polygon", "Polygon", "shape-polygon"),
    ("star", "Star", "shape-star"),
    ("spiral", "Spiral", "shape-spiral"),
];

fn current_shape() -> String {
    let active = model().tool_id.is_some_and(|t| t.0 == shape_tool::SHAPE);
    let option = active.then(|| model().tool_options.into_iter().find(|o| o.name == "shape-type").map(|o| o.value)).flatten();
    match option {
        Some(app_core::OptionValue::Choice { current, .. }) => current,
        _ => global::<LastShape>().get().0.unwrap_or_else(|| "line".into()),
    }
}

fn rail_button(g: usize, labels: &HashMap<String, String>) -> impl IntoElement {
    let tools: Rc<Vec<&'static str>> = Rc::new(tool_groups()[g].clone());
    // 剛重建時 `Recent` 可能還是舊的分組,超出範圍取第一個。
    let current = {
        let tools = tools.clone();
        move || tools[global::<Recent>().get().0[g].min(tools.len() - 1)]
    };
    let mut icons = view().flex_row().items_center().justify_center().label({
        let (labels, current) = (labels.clone(), current.clone());
        move || labels.get(current()).cloned().unwrap_or_default()
    });
    for &id in tools.iter() {
        let current = current.clone();
        if id == shape_tool::SHAPE {
            // 按鈕顯示目前的圖形。
            for (value, _, glyph) in SHAPES {
                let current = current.clone();
                icons = icons.child(when(move || current() == id && current_shape() == value, move || icon_fg(glyph, icon_size(), move || active_group() == Some(g))));
            }
            continue;
        }
        icons = icons.child(when(move || current() == id, move || icon_fg(tool_icon(id), icon_size(), move || active_group() == Some(g))));
    }
    let shown = current;
    let open = signal(false);
    let main = control_look!(button().w(px(HIT)).h(px(HIT)).flex_row().items_center().justify_center(), move || if active_group() == Some(g) { BTN_ON() } else { PANEL() })
        .text_color(move || rgb(fg_on(active_group() == Some(g))))
        .on_press({
            let shown = shown.clone();
            move || set_tool(&ToolId::new(shown()))
        })
        .tooltip(hint({
            let (labels, shown) = (labels.clone(), shown.clone());
            move || labels.get(shown()).cloned().unwrap_or_default()
        }))
        .child(icons);
    let wrapper = view().relative().w(px(HIT)).h(px(HIT));
    let has_shape = tools.contains(&shape_tool::SHAPE);
    if tools.len() == 1 && !has_shape {
        return wrapper.child(main);
    }
    // Shape 工具在小選單裡直接列出各種圖形。
    let entries = tools
        .iter()
        .flat_map(|&id| {
            if id != shape_tool::SHAPE {
                return vec![entry(&labels[id], move || set_tool(&ToolId::new(id)))];
            }
            SHAPES
                .iter()
                .map(|&(value, label, _)| {
                    entry(label, move || {
                        set_tool(&ToolId::new(id));
                        set_option("shape-type", gimp_engine::Value::String(value.into()));
                    })
                })
                .collect()
        })
        .collect();
    let corner = view()
        .focusable(true)
        .label(if has_shape { "Shapes" } else { "Tools in group" })
        .absolute()
        .bottom_0()
        .right_0()
        .w(px(16.0))
        .h(px(16.0))
        .flex_row()
        .items_center()
        .justify_center()
        .text_color(rgb(MUTED()))
        .child(icon("triangle", 7.0));
    wrapper.on_long_press(move || open.set(true)).child(main).child(dropdown_with(open, corner, entries))
}

/// The zoom tool's buttons that act on the whole view at once, set apart from the direction option of click / drag.
/// Measure's "Straighten": rotates the active layer by the measured angle (`gimpmeasureoptions.c`).
fn animate_button() -> impl IntoElement {
    view().flex_row().child(chip(
        || "Create Animation".into(),
        || false,
        || {
            session().tool_command("animate");
            open_animation();
        },
    ))
}

/// Rotate > Readjust:把軸心移到畫面中央,變形本身不變。
fn readjust_button() -> impl IntoElement {
    view().flex_row().child(chip(
        || "Readjust".into(),
        || false,
        || {
            let size = global::<ViewSize>().get();
            let (x, y) = effective_vp().screen_to_image(size.0 / 2.0, size.1 / 2.0);
            session().tool_command(&format!("readjust {x} {y}"));
        },
    ))
}

/// Opens the animation the Warp tool asked for as a new tab.
fn open_animation() {
    match session().take_animation() {
        Some(Ok(s)) => {
            prepare_session(&s);
            workspace().add(s);
        }
        Some(Err(e)) => global::<FileStatus>().set(FileStatus(format!("Animation failed: {e}"))),
        None => {}
    }
}

/// The Align tool's buttons (`gimp_align_options_gui`): align, then distribute.
fn align_buttons() -> impl IntoElement {
    let row = |buttons: &[(&'static str, &'static str, &'static str)]| {
        let mut row = view().flex_row().flex_1();
        for &(glyph, name, command) in buttons {
            row = row.child(panel::icon_toggle(glyph, name, || false, move || session().tool_command(command)));
        }
        row
    };
    let title = |label: &'static str| text(move || label.to_string()).text_color(rgb(MUTED()));
    view()
        .flex_col()
        .gap(px(PANEL_TITLE_GAP))
        .child(title("Align"))
        .child(view().flex_row().gap(px(PANEL_GAP))
            .child(row(&[("align-left", "Left", "align-left"), ("align-center", "Center", "align-center"), ("align-right", "Right", "align-right")]))
            .child(row(&[("align-top", "Top", "align-top"), ("align-middle", "Middle", "align-middle"), ("align-bottom", "Bottom", "align-bottom")])))
        .child(title("Distribute"))
        .child(view().flex_row().gap(px(PANEL_GAP))
            .child(row(&[("distribute-across", "Across", "distribute-horizontally"), ("distribute-down", "Down", "distribute-vertically")]))
            .child(row(&[("gap-across", "Even gaps across", "gap-horizontally"), ("gap-down", "Even gaps down", "gap-vertically")])))
}

fn shrink_button() -> impl IntoElement {
    view().flex_row().child(chip(|| "Auto shrink".into(), || false, || session().tool_command("auto-shrink")))
}

/// Paths: makes a vector layer of the active path, or redraws the active vector layer with the current colours.
fn vector_layer_button() -> impl IntoElement {
    let label = || match model().layers.iter().any(|l| l.active && l.vector.is_some()) {
        true => "Update vector layer".into(),
        false => "New vector layer".into(),
    };
    view()
        .flex_row()
        .flex_wrap()
        .justify_end()
        .gap(px(GAP))
        .child(chip(label, || false, || session().tool_command("vector-layer")))
        .child(chip(|| "Reverse stroke".into(), || false, || session().tool_command("reverse-stroke")))
        .child(chip(|| "Move start here".into(), || false, || session().tool_command("shift-start")))
}

fn straighten_button() -> impl IntoElement {
    view().flex_row().child(chip(|| "Straighten".into(), || false, || session().tool_command("straighten")))
}

/// A fixed colour typed as `#rrggbb` for one of the gradient editor's colour commands (GIMP opens its colour chooser).
fn hex_command_input(label: &'static str, name: &'static str) -> impl IntoElement {
    nsh_core::element::input()
        .label(label)
        .placeholder(tr(label))
        .on_submit(move |t: &str| session().tool_command(&format!("{name} {}", t.trim())))
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
        .w(px(120.0))
        .h(px(PANEL_H))
        .px_2()
        .rounded(px(RADIUS))
        .bg(rgb(BTN()))
        .border_1()
        .border_color(rgb(BORDER()))
        .text_color(rgb(TEXT()))
}

/// A colour chosen in a popup and applied once, with OK (a drag in the picker would otherwise be many undo steps).
fn color_command_picker(label: &'static str, name: &'static str) -> impl IntoElement {
    let open = signal(false);
    let chosen = signal(gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 });
    let bytes = move || {
        let c = chosen.get();
        ((c.r * 255.0).round() as u32) << 16 | ((c.g * 255.0).round() as u32) << 8 | (c.b * 255.0).round() as u32
    };
    let trigger = control!(button(), || BTN()).on_press(move || {
        let fg = session().host().foreground();
        chosen.set(fg);
    });
    let content = view()
        .flex_col()
        .w(px(240.0))
        .p(px(PAD))
        .gap(px(GAP))
        .child(
            color_picker_widget()
                .value(move || Some(Hsla::from(rgb(bytes()))))
                .on_change(move |e: &ColorPickerEvent| {
                    if let ColorPickerEvent::Change(value, _) = e {
                        let c = nsh_core::Rgba::from(*value);
                        chosen.set(gimp_engine::Rgba { r: c.r, g: c.g, b: c.b, a: 1.0 });
                    }
                })
                .child(
                    view()
                        .flex_row()
                        .gap(px(GAP))
                        .child(color_area().accessibility_label("Saturation and brightness").flex_1().h(px(120.0)).thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).border_2().border_color(rgb(ON_ACCENT()))))
                        .child(
                            color_slider()
                                .color_space(ColorSpace::Hsb)
                                .channel(ColorChannel::Hue)
                                .axis(Axis::Vertical)
                                .accessibility_label("Hue")
                                .w(px(18.0))
                                .h(px(120.0))
                                .items_center()
                                .track_style(|s| s.w(px(10.0)).h(px(120.0)).rounded(px(5.0)))
                                .thumb_style(|s| s.size(px(14.0)).rounded(px(7.0)).border_2().border_color(rgb(ON_ACCENT()))),
                        ),
                ),
        )
        .child(primary_chip(|| "OK".into(), move || {
            session().tool_command(&format!("{name} #{:06x}", bytes()));
            open.set(false);
            refresh_model();
        }));
    popup(label, open, trigger.child(text(label).text_color(rgb(TEXT()))), content)
}

/// The gradient editor's commands (`gimpgradienttool-editor.c`): the stop colour and saving; with a midpoint selected, its
/// segment's blending function and coloring type.
fn stop_color_button() -> impl IntoElement {
    let command = |label: &'static str, name: &'static str| chip(move || label.to_owned(), || false, move || session().tool_command(name));
    view()
        .flex_row()
        .flex_wrap()
        .gap(px(GAP))
        .child(command("Stop color from FG", "stop-color"))
        .child(hex_command_input("Stop color", "stop-color"))
        .child(color_command_picker("Pick stop color", "stop-color"))
        .child(color_type_dropdown("Color type", "both"))
        .child(command("Save gradient", "save-gradient"))
        .child(command("Flip", "flip"))
        .child(command("Split at midpoints", "split-midpoint"))
        .child(command("Redistribute handles", "redistribute"))
        .child(command("Blend end colors", "blend-colors"))
        .child(command("Blend end opacity", "blend-opacity"))
        .child(count_dropdown("Replicate", "replicate"))
        .child(count_dropdown("Split uniformly", "split-uniform"))
        .child(when(
            || global::<Fields>().get().0.iter().any(|f| f.name == "position"),
            move || {
                view()
                    .flex_row()
                    .flex_wrap()
                    .w_full()
                    .gap(px(GAP))
                    .child(command("Left from FG", "color-left"))
                    .child(command("Right from FG", "color-right"))
                    .child(hex_command_input("Left color", "color-left"))
                    .child(hex_command_input("Right color", "color-right"))
                    .child(color_command_picker("Pick left color", "color-left"))
                    .child(color_command_picker("Pick right color", "color-right"))
                    .child(color_type_dropdown("Left type", "left"))
                    .child(color_type_dropdown("Right type", "right"))
            },
        ))
        .child(when(
            || global::<Fields>().get().0.iter().any(|f| f.name == "middle-position"),
            move || {
                view()
                    .flex_row()
                    .flex_wrap()
                    .w_full()
                    .gap(px(GAP))
                    .child(command("Linear", "blend-linear"))
                    .child(command("Curved", "blend-curved"))
                    .child(command("Sinusoidal", "blend-sine"))
                    .child(command("Spherical (increasing)", "blend-sphere-increasing"))
                    .child(command("Spherical (decreasing)", "blend-sphere-decreasing"))
                    .child(command("Step", "blend-step"))
                    .child(command("RGB", "color-rgb"))
                    .child(command("HSV (counter-clockwise hue)", "color-hsv-ccw"))
                    .child(command("HSV (clockwise hue)", "color-hsv-cw"))
            },
        ))
}

/// 漸層編輯的份數指令(`replicate-3`、`split-uniform-3`)。
fn count_dropdown(label: &'static str, command: &'static str) -> impl IntoElement {
    let entries = [2usize, 3, 4, 5, 10].into_iter().map(|n| entry(&format!("{n} parts"), move || session().tool_command(&format!("{command}-{n}")))).collect::<Vec<_>>();
    native_dropdown(control!(button(), || BTN()).child(text(move || label.to_string()).text_color(rgb(TEXT()))), entries)
}

/// A gradient stop's colour type, for both sides or one of them.
fn color_type_dropdown(label: &'static str, side: &'static str) -> impl IntoElement {
    let kinds = [("Fixed", "fixed"), ("Foreground", "foreground"), ("Foreground (transparent)", "foreground-transparent"), ("Background", "background"), ("Background (transparent)", "background-transparent")];
    let entries = kinds
        .into_iter()
        .map(|(name, kind)| entry(name, move || session().tool_command(&format!("type-{side}-{kind}"))))
        .collect::<Vec<_>>();
    native_dropdown(control!(button(), || BTN()).child(text(move || label.to_string()).text_color(rgb(TEXT()))), entries)
}

fn zoom_controls() -> impl IntoElement {
    let step = |label: &'static str, action: ViewAction| panel::panel_chip(move || label.to_owned(), || false, move || apply_view_action(action));
    view()
        .flex_row()
        .justify_end()
        .gap(px(PANEL_GAP))
        .child(step("+", ViewAction::Step { out: false }))
        .child(step("−", ViewAction::Step { out: true }))
        .child(step("100%", ViewAction::ActualSize))
}

fn apply_view_action(action: ViewAction) {
    let mut v = effective_vp();
    let size = global::<ViewSize>().get();
    let (iw, ih) = session().image_size();
    // Zoom steps and exact ratios count in the user's zoom: with `zoom / unit` and an image `unit` times as large the
    // screen positions are the same.
    let unit = if matches!(action, ViewAction::Step { .. } | ViewAction::ActualSize | ViewAction::ZoomTo(_)) { view_unit() } else { 1.0 };
    v.zoom /= unit;
    action.apply(&mut v, (size.0, size.1), (iw as f32 * unit, ih as f32 * unit));
    v.zoom *= unit;
    store_vp(v);
    // GIMP「Resize window on zoom」。
    if matches!(action, ViewAction::Step { .. } | ViewAction::ActualSize | ViewAction::ZoomTo(_)) && prefs::get("resize-on-zoom").is_some_and(|v| v == "true") {
        shrink_wrap();
    }
}

/// View > Shrink Wrap(`gimp_display_shell_scale_shrink_wrap`):視窗改成讓畫布剛好放下目前縮放的影像。
/// 最大化或全螢幕時不動;視窗不小於 640×480。
fn shrink_wrap() {
    let Some(window) = MAIN_WINDOW.with_borrow(|w| w.clone()) else { return };
    let Some(state) = window.state() else { return };
    if state.placement.mode != nsh_core::desktop::WindowMode::Normal {
        return;
    }
    let (vp, size) = (effective_vp(), global::<ViewSize>().get_untracked());
    let (iw, ih) = session().image_size();
    let mut placement = state.placement;
    let b = placement.bounds;
    let width = (b.size.width.0 + iw as f32 * vp.zoom - size.0).max(640.0).round();
    let height = (b.size.height.0 + ih as f32 * vp.zoom - size.1).max(480.0).round();
    placement.bounds = nsh_core::Bounds::new(b.origin, nsh_core::Size::new(px(width), px(height)));
    // 影像置中在新的畫布。
    let canvas = (size.0 + width - b.size.width.0, size.1 + height - b.size.height.0);
    store_vp(Viewport { zoom: vp.zoom, pan_x: (canvas.0 - iw as f32 * vp.zoom) / 2.0, pan_y: (canvas.1 - ih as f32 * vp.zoom) / 2.0 });
    window.set_placement(placement);
}

/// Preferences > Display 的視窗標題格式(GIMP 的 Image Window Title 預設組)。
fn window_title() -> String {
    const APP: &str = "GIMP Rust";
    if no_document() {
        return APP.into();
    }
    let m = model();
    let doc = if m.doc_name == "Untitled" { app_core::i18n::tr("Untitled").to_string() } else { m.doc_name.clone() };
    let name = format!("{}{doc}", if m.dirty { "*" } else { "" });
    match pref_index("title-format", 0) {
        1 => format!("{name} \u{2013} {:.0}% \u{2013} {APP}", effective_vp().zoom / view_unit() * 100.0),
        2 => {
            let (w, h) = session().image_size();
            format!("{name} \u{2013} {w}\u{d7}{h} px, {} layers \u{2013} {APP}", m.layers.len())
        }
        _ => format!("{name} \u{2013} {APP}"),
    }
}

thread_local! {
    /// Mask chips of one document revision.
    static MASK_THUMBS: RefCell<((usize, u64), HashMap<u64, ImageSrc>)> = RefCell::new(((0, 0), HashMap::new()));
    /// Layer thumbnails of one document revision.
    static THUMBS: RefCell<((usize, u64), HashMap<u64, ImageSrc>)> = RefCell::new(((0, 0), HashMap::new()));
}

/// Preferences > Display 的圖層預覽大小。
fn thumb_size() -> f32 {
    [24.0, THUMB, 52.0][pref_index("layer-preview-size", 1).min(2)]
}

/// Composites straight-alpha RGBA8 `pixels` (`w` wide) over the transparency checkerboard (`checks`: two greys), in 4-pixel cells.
fn over_checks(pixels: &mut [u8], w: u32, checks: &[f32; 7]) {
    for (i, p) in pixels.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let at = ((x / 4 + y / 4) & 1) as usize * 3;
        let a = p[3] as f32 / 255.0;
        for (k, c) in p[..3].iter_mut().enumerate() {
            *c = (*c as f32 * a + checks[at + k] * 255.0 * (1.0 - a)).round() as u8;
        }
        p[3] = 255;
    }
}

/// The layer's thumbnail (the whole layer scaled to fit a square), cached until the document changes.
fn thumbnail(layer: &LayerRow) -> (ImageSrc, f32, f32) {
    let scale = thumb_size() / layer.size.w.max(layer.size.h).max(1) as f32;
    let (w, h) = (((layer.size.w as f32 * scale).round() as u32).max(1), ((layer.size.h as f32 * scale).round() as u32).max(1));
    // The thumbnail shows transparency as the canvas does, so a change of the checkerboard redraws it too.
    let checks = global::<Checks>().get();
    let custom = global::<CheckColors>().get().0;
    let revision = model().revision.wrapping_mul(64).wrapping_add((checks.0 * 4 + checks.1 + pref_index("layer-preview-size", 1) * 64) as u64).wrapping_add(((custom[0] ^ custom[1].rotate_left(8)) as u64) << 32);
    let revision = (session().id(), revision);
    let src = THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        if t.0 != revision {
            *t = (revision, HashMap::new());
        }
        t.1.entry(layer.id.0)
            .or_insert_with(|| {
                let mut pixels = session().layer_preview(layer.id, w, h).unwrap_or_else(|_| vec![0; (w * h * 4) as usize]);
                over_checks(&mut pixels, w, &renderer::checks_of(checks.0, 0, check_rgb(custom)));
                ImageSrc::rgba(w, h, pixels)
            })
            .clone()
    });
    (src, w as f32, h as f32)
}

/// The mask chip of a layer row: the mask itself, in grey.
fn mask_thumbnail(layer: &LayerRow) -> (ImageSrc, f32, f32) {
    let scale = thumb_size() / layer.size.w.max(layer.size.h).max(1) as f32;
    let (w, h) = (((layer.size.w as f32 * scale).round() as u32).max(1), ((layer.size.h as f32 * scale).round() as u32).max(1));
    let revision = (session().id(), model().revision);
    let src = MASK_THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        if t.0 != revision {
            *t = (revision, HashMap::new());
        }
        t.1.entry(layer.id.0).or_insert_with(|| ImageSrc::rgba(w, h, session().mask_preview(layer.id, w, h).unwrap_or_else(|_| vec![0; (w * h * 4) as usize]))).clone()
    });
    (src, w as f32, h as f32)
}

/// The three fixed rotations of the Transform submenus.
fn rotations(make: fn(gimp_engine::Rotation) -> Intent) -> Vec<Entry> {
    vec![
        intent_entry("Rotate 90° clockwise", make(gimp_engine::Rotation::Cw90)),
        intent_entry("Rotate 90° counter-clockwise", make(gimp_engine::Rotation::Ccw90)),
        intent_entry("Rotate 180°", make(gimp_engine::Rotation::Half)),
    ]
}

/// The Layer menu, also the menu of a secondary click on a row of the Layers panel.
/// Layer > Mask > Add layer mask: GIMP's "Initialize layer mask to" choices and "Invert mask".
fn add_mask_entries() -> Vec<Entry> {
    use gimp_engine::command::MaskInit;
    fn add(label: &str, init: MaskInit) -> Entry {
        entry(label, move || dispatch(Intent::AddLayerMask(init, global::<InvertMask>().get_untracked().0)))
    }
    let mut entries = vec![
        add("White (full opacity)", MaskInit::White),
        add("Black (full transparency)", MaskInit::Black),
        add("Selection", MaskInit::FromSelection),
        add("Alpha channel", MaskInit::FromLayerAlpha),
        add("Transfer alpha channel", MaskInit::AlphaTransfer),
        add("Grayscale copy of layer", MaskInit::GrayCopy),
    ];
    // Menus are built once, so the channel is the one selected in the Channels dock (GIMP's default in its dialog),
    // else the first one.
    entries.push(entry("Selected channel", || {
        let channels = model().channels;
        if let Some(c) = channels.iter().find(|c| c.active).or(channels.first()) {
            dispatch(Intent::AddLayerMask(MaskInit::Channel(c.id), global::<InvertMask>().get_untracked().0));
        }
    }));
    entries.push(Entry::Sep);
    entries.push(check_entry("Invert mask", || global::<InvertMask>().get().0, || global::<InvertMask>().set(InvertMask(!global::<InvertMask>().get_untracked().0))));
    entries
}

/// The "Invert mask" check of the add-mask menu, kept as last used.
#[derive(Clone, Default, PartialEq)]
struct InvertMask(bool);

fn layer_menu_entries() -> Vec<Entry> {
    let offset_field = |label: &'static str, y: bool| {
        Entry::Field(
            label,
            Rc::new(move || {
                let d = global::<OffsetDraft>().get();
                if y { d.y } else { d.x }
            }),
            Rc::new(move |v| {
                let mut d = global::<OffsetDraft>().get();
                if y { d.y = v.round() } else { d.x = v.round() }
                global::<OffsetDraft>().set(d);
            }),
            (-262_144.0, 262_144.0),
        )
    };
    let offset_entry = |label: &str, edge: app_core::OffsetEdge| {
        entry(label, move || {
            let d = global::<OffsetDraft>().get();
            dispatch(Intent::OffsetLayer { x: d.x as i32, y: d.y as i32, edge });
        })
    };
    // `gimpoffsettool.c`: half of the drawable's width and / or height.
    let offset_half = |label: &str, x: bool, y: bool| {
        entry(label, move || {
            if let Some(l) = active_layer() {
                let mut d = global::<OffsetDraft>().get();
                if x { d.x = f64::from(l.size.w / 2) }
                if y { d.y = f64::from(l.size.h / 2) }
                global::<OffsetDraft>().set(d);
            }
        })
    };
    let layer_field = |get: fn(&LayerBoundsDraft) -> f64, set: fn(&mut LayerBoundsDraft, f64)| -> (Rc<dyn Fn() -> f64>, Rc<dyn Fn(f64)>) {
        (
            Rc::new(move || get(&global::<LayerBoundsDraft>().get())),
            Rc::new(move |v| {
                let mut d = global::<LayerBoundsDraft>().get();
                set(&mut d, v);
                global::<LayerBoundsDraft>().set(d);
            }),
        )
    };
    let (get_lw, set_lw) = layer_field(|d| layer_bounds_size(d).0 as f64, |d, v| d.w = Some(v));
    let (get_lh, set_lh) = layer_field(|d| layer_bounds_size(d).1 as f64, |d, v| d.h = Some(v));
    let (get_lox, set_lox) = layer_field(|d| d.ox, |d, v| d.ox = v.round());
    let (get_loy, set_loy) = layer_field(|d| d.oy, |d, v| d.oy = v.round());
    needs_doc(vec![
        intent_entry("New layer", Intent::AddLayer),
        entry("New layer…", || {
            global::<NewLayerDraft>().set(NewLayerDraft::reopened());
            global::<NewLayerOpen>().set(NewLayerOpen(true));
        }),
        ask_name(Naming::Layer),
        Entry::Sub("Layer position".into(), {
            let axis = |label: &'static str, y: bool| {
                Entry::Field(
                    label,
                    Rc::new(move || active_layer().map_or(0.0, |l| f64::from(if y { l.offset.y } else { l.offset.x }))),
                    Rc::new(move |v| {
                        if let Some(l) = active_layer() {
                            let mut at = l.offset;
                            if y { at.y = v.round() as i32 } else { at.x = v.round() as i32 }
                            dispatch(Intent::SetLayerPosition(l.id, at));
                        }
                    }),
                    (-262_144.0, 262_144.0),
                )
            };
            vec![axis("X", false), axis("Y", true)]
        }),
        ask_name(Naming::SelectLayers),
        // 面板的列本來就是攤平的(群組內的圖層也各佔一列);到頂 / 到底就停住。
        entry("Select previous layer", || select_layer_at(|i, _| i.saturating_sub(1))),
        entry("Select next layer", || select_layer_at(|i, n| (i + 1).min(n - 1))),
        ask_name(Naming::LayerSet),
        entry("Layer sets…", || global::<LayerSets>().set(LayerSets(Some(session().layer_set_names())))),
        Entry::Sub("Lock and color tag".into(), lock_entries()),
        Entry::Sub("Composite mode".into(), composite_entries()),
        Entry::Sub("Blend space".into(), space_entries(false)),
        Entry::Sub("Composite space".into(), space_entries(true)),
        intent_entry("New from visible", Intent::NewFromVisible),
        intent_entry("New layer group", Intent::AddLayerGroup),
        entry("Duplicate layer", || {
            if let Some(l) = active_layer() {
                dispatch(Intent::DuplicateLayer(l.id));
            }
        }),
        entry("Delete layer", || {
            if let Some(l) = active_layer() {
                dispatch(Intent::RemoveLayer(l.id));
            }
        }),
        entry("Text to Path", || {
            if let Some(l) = active_layer().filter(|l| l.text.is_some()) {
                dispatch(Intent::TextToPath(l.id));
            }
        }),
        entry("Text along Path", || {
            let path = model().paths.iter().find(|p| p.active).map(|p| p.id);
            if let (Some(l), Some(path)) = (active_layer().filter(|l| l.text.is_some()), path) {
                dispatch(Intent::TextAlongPath(l.id, path));
            }
        }),
        intent_entry("Merge down", Intent::MergeDown),
        intent_entry("Merge layer group", Intent::MergeGroup),
        Entry::Sep,
        Entry::Sub(
            "Mask".into(),
            {
                use app_core::MaskFlag;
                use gimp_engine::command::MaskInit;
                let flag = |label: &str, f: fn(&app_core::LayerRow) -> bool, flag: MaskFlag| check_entry(label, move || active_layer().is_some_and(|l| f(&l)), move || dispatch(Intent::ToggleMask(flag)));
                vec![
                    Entry::Sub("Add layer mask".into(), add_mask_entries()),
                    intent_entry("Apply layer mask", Intent::ApplyLayerMask),
                    intent_entry("Delete layer mask", Intent::DeleteLayerMask),
                    entry("Mask from path…", || {
                        // 已經跟著路徑的遮罩帶出目前的羽化值;一般遮罩要先刪除。
                        if let Some(l) = active_layer().filter(|l| !l.has_mask || l.vector_mask.is_some()) {
                            global::<PathMaskDraft>().set(PathMaskDraft(Some(l.vector_mask.map_or(5.0, |v| v.1 as f64))));
                        }
                    }),
                    Entry::Sep,
                    flag("Show layer mask", |l| l.mask_show, MaskFlag::Show),
                    flag("Edit layer mask", |l| l.mask_edit, MaskFlag::Edit),
                    flag("Disable layer mask", |l| !l.mask_apply, MaskFlag::Disable),
                    Entry::Sep,
                    intent_entry("Mask to selection", Intent::MaskToSelection(app_core::SelectionOp::Replace)),
                    intent_entry("Add mask to selection", Intent::MaskToSelection(app_core::SelectionOp::Add)),
                    intent_entry("Subtract mask from selection", Intent::MaskToSelection(app_core::SelectionOp::Subtract)),
                    intent_entry("Intersect mask with selection", Intent::MaskToSelection(app_core::SelectionOp::Intersect)),
                ]
            },
        ),
        Entry::Sub(
            "Transparency".into(),
            vec![
                intent_entry("Add alpha channel", Intent::AddAlphaChannel),
                intent_entry("Remove alpha channel", Intent::RemoveAlphaChannel),
                Entry::Sep,
                intent_entry("Alpha to selection", Intent::AlphaToSelection(app_core::SelectionOp::Replace)),
                intent_entry("Add alpha to selection", Intent::AlphaToSelection(app_core::SelectionOp::Add)),
                intent_entry("Subtract alpha from selection", Intent::AlphaToSelection(app_core::SelectionOp::Subtract)),
                intent_entry("Intersect alpha with selection", Intent::AlphaToSelection(app_core::SelectionOp::Intersect)),
                Entry::Sep,
                color_filter("Threshold alpha", "talpha", "gimp:threshold-alpha", &[("value", "Value", 0.5, (0.0, 1.0))], vec![]),
            ],
        ),
        Entry::Sub(
            "Transform".into(),
            [
                vec![
                    intent_entry("Flip horizontally", Intent::FlipLayer { horizontal: true }),
                    intent_entry("Flip vertically", Intent::FlipLayer { horizontal: false }),
                    Entry::Sep,
                ],
                rotations(Intent::RotateLayer),
                // GIMP `tools-rotate-arbitrary`: the Rotate tool on the layer.
                vec![entry("Arbitrary rotation…", || set_tool(&ToolId::new(app_core::tool::builtin::transform_tool::ROTATE)))],
            ]
            .concat(),
        ),
        Entry::Sub(
            "Stack".into(),
            vec![
                intent_entry("Raise layer", Intent::RaiseLayer),
                intent_entry("Lower layer", Intent::LowerLayer),
                intent_entry("Layer to top", Intent::LayerToTop),
                intent_entry("Layer to bottom", Intent::LayerToBottom),
                entry("Reverse layer order", || run_script(Script::ReverseLayerOrder)),
                Entry::Sep,
                intent_entry("Select previous layer", Intent::SelectAdjacentLayer(app_core::LayerStep::Previous)),
                intent_entry("Select next layer", Intent::SelectAdjacentLayer(app_core::LayerStep::Next)),
                intent_entry("Select top layer", Intent::SelectAdjacentLayer(app_core::LayerStep::Top)),
                intent_entry("Select bottom layer", Intent::SelectAdjacentLayer(app_core::LayerStep::Bottom)),
            ],
        ),
        intent_entry("Layer to image size", Intent::LayersToImageSize),
        intent_entry("Rasterize", Intent::Rasterize),
        intent_entry("Revert Rasterize", Intent::RevertRasterize),
        intent_entry("Reload linked layer", Intent::ReloadLinkLayer),
        intent_entry("Resize layers to selection", Intent::LayersToSelection),
        intent_entry("Crop to content", Intent::CropLayerToContent),
        Entry::Sub("Scale layer".into(), layer_scale_entries()),
        Entry::Sub(
            "Layer boundary size".into(),
            vec![
                Entry::Field("Layer width", get_lw, set_lw, (1.0, 262_144.0)),
                Entry::Field("Layer height", get_lh, set_lh, (1.0, 262_144.0)),
                Entry::Field("Offset X", get_lox, set_lox, (-262_144.0, 262_144.0)),
                Entry::Field("Offset Y", get_loy, set_loy, (-262_144.0, 262_144.0)),
                entry("Center offset", || {
                    let mut d = global::<LayerBoundsDraft>().get();
                    let (w, h) = layer_bounds_size(&d);
                    let (lw, lh) = active_layer().map_or((w, h), |l| (l.size.w as i64, l.size.h as i64));
                    (d.ox, d.oy) = (((w - lw) / 2) as f64, ((h - lh) / 2) as f64);
                    global::<LayerBoundsDraft>().set(d);
                }),
                entry("Resize layer", || {
                    let d = global::<LayerBoundsDraft>().get();
                    let (w, h) = layer_bounds_size(&d);
                    dispatch(Intent::ResizeLayer { width: w.max(1) as u32, height: h.max(1) as u32, offset_x: d.ox as i32, offset_y: d.oy as i32 });
                    global::<LayerBoundsDraft>().set(LayerBoundsDraft::default());
                }),
            ],
        ),
        Entry::Sep,
        entry("Offset…", || global::<OffsetOpen>().set(OffsetOpen(Some(0)))),
        offset_field("Offset X", false),
        offset_field("Offset Y", true),
        offset_half("By width/2, height/2", true, true),
        offset_half("By width/2", true, false),
        offset_half("By height/2", false, true),
        offset_entry("Offset, wrap around", app_core::OffsetEdge::Wrap),
        offset_entry("Offset, fill with background", app_core::OffsetEdge::Background),
        offset_entry("Offset, make transparent", app_core::OffsetEdge::Transparent),
    ])
}

thread_local! {
    /// Ctrl / Shift held when a layer's name was last touched: `button()` presses carry no modifiers.
    static ROW_MODS: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) };
}

fn layer_row(node: ReadSignal<TreeNode>) -> impl IntoElement {
    let item = nsh_core::element::reactive::computed(move || node.get().layer);
    let TreeNode { guides, expandable, .. } = node.get_untracked();
    let now = item.get_untracked();
    let (_, tw, th) = if now.group { (ImageSrc::rgba(1, 1, vec![0; 4]), 0.0, 0.0) } else { thumbnail(&now) };
    // Inside the frame there is a 1 px edge: the picture is that much smaller.
    let (tw, th) = (tw.min(thumb_size() - 2.0), th.min(thumb_size() - 2.0));
    let (_, mw, mh) = if now.has_mask { mask_thumbnail(&now) } else { (ImageSrc::rgba(1, 1, vec![0; 4]), 0.0, 0.0) };
    let (mw, mh) = (mw.min(thumb_size() - 2.0), mh.min(thumb_size() - 2.0));
    let is_group = move || item.get().group;
    let height = layer_row_h();
    let id = now.id;
    // The insertion line above or below the row, or the frame around a group, while a layer is dragged over it.
    let hinted = move |place: DropPlace| global::<DropHint>().get().0 == Some((id.0, place));
    let row = view()
        .drag_value(nsh_core::DragValue::new(id))
        .can_drop(|v: &nsh_core::DragValue| v.downcast_ref::<gimp_engine::LayerId>().is_some())
        .on_drag_over(move |e: &nsh_core::DragEvent| {
            let hint = Some((id.0, drop_place(e, item.get_untracked().group)));
            if global::<DropHint>().get_untracked().0 != hint {
                global::<DropHint>().set(DropHint(hint));
            }
        })
        .on_drag_leave(move |_: &nsh_core::DragEvent| {
            if global::<DropHint>().get_untracked().0.is_some_and(|h| h.0 == id.0) {
                global::<DropHint>().set(DropHint(None));
            }
        })
        .on_drop(move |e: &nsh_core::DragEvent| {
            global::<DropHint>().set(DropHint(None));
            if let Some(&layer) = e.value.downcast_ref::<gimp_engine::LayerId>() {
                dispatch(Intent::DropLayer { layer, target: id, place: drop_place(e, item.get_untracked().group) });
            }
        })
        .relative()
        .flex_row()
        .items_center()
        .h(px(height))
        .border_t_1()
        .border_color(rgb(BORDER()))
        .bg(move || rgb(if item.get().selected { SELECTED() } else { PANEL() }))
        .text_color(rgb(TEXT()))
        .child(eye_cell(move || item.get().visible, height, move |shift| {
            let id = item.get_untracked().id;
            dispatch(if shift { Intent::ShowOnlyLayer(id) } else { Intent::ToggleVisible(id) })
        }))
        // The colour tag sits between the eye column and the tree.
        .child(view().w(px(4.0)).h(px(height - 8.0)).flex_none().bg(move || rgb(if item.get().flags.color_tag != 0 { color_tag(item.get().flags.color_tag) } else if item.get().selected { SELECTED() } else { PANEL() })))
        .child(tree_guides(&guides, height))
        .child(if expandable {
            fold_button(id.0, now.group).into_element()
        } else {
            view().w(px(TREE_INDENT)).flex_none().into_element()
        })
        .child(if now.group {
            view().flex_none().text_color(rgb(MUTED())).child(icon("folder", 20.0)).into_element()
        } else {
            // The frame marks the edit target: the layer's thumbnail, or (with a mask) the mask's beside it.
            thumb_box(
                "Edit the layer",
                move || item.get().has_mask && !item.get().mask_edit && item.get().active,
                move || dispatch(Intent::SelectEditTarget { layer: item.get().id, mask: false }),
                image(move || thumbnail(&item.get()).0).w(px(tw)).h(px(th)),
            )
            .into_element()
        })
        .child(when(move || item.get().has_mask, move || {
            view()
                .flex_row()
                .flex_none()
                .items_center()
                // The mask always moves with its layer.
                .child(view().px(px(1.0)).text_color(rgb(MUTED())).child(icon("link", 14.0)))
                .child(thumb_box(
                    "Edit the layer mask",
                    move || item.get().mask_edit && item.get().active,
                    move || dispatch(Intent::SelectEditTarget { layer: item.get().id, mask: true }),
                    image(move || mask_thumbnail(&item.get()).0).w(px(mw)).h(px(mh)).opacity(if item.get_untracked().mask_apply { 1.0 } else { 0.4 }),
                ))
        }))
        .child(view().flex_1().min_w(px(0.0)).flex_row().pl(px(PANEL_GAP))
                .on_touch(|e: &nsh_core::TouchEvent| {
                    if e.phase == nsh_core::TouchPhase::Start {
                        ROW_MODS.set((e.modifiers.ctrl, e.modifiers.shift));
                    }
                })
                .child(
            button()
                .flex_1()
                .flex_row()
                .items_center()
                .gap(px(GAP))
                .min_w(px(0.0))
                .h(px(height - 2.0))
                .on_press(move || {
                    let id = item.get().id;
                    dispatch(match ROW_MODS.take() {
                        (true, _) => Intent::ToggleLayerSelected(id),
                        (_, true) => Intent::ExtendLayerSelection(id),
                        _ => Intent::SelectLayer(id),
                    })
                })
                .child(view().flex_1().min_w(px(0.0)).overflow_hidden().whitespace_nowrap().child(raw_text(move || item.get().name).text_color(rgb(TEXT()))))
                .child(when(move || item.get().floating, || text(|| "Floating").text_color(rgb(MUTED())))),)
        )
        .child(when(move || is_locked(&item.get()), || view().px(px(PANEL_TIGHT)).text_color(rgb(MUTED())).child(icon("lock", 16.0))))
        // Folded filters still show how many there are.
        .child(when(move || !item.get().effects.is_empty() && global::<Collapsed>().get().0.contains(&id.0), move || view().px(px(PANEL_TIGHT)).child(raw_text(move || format!("fx {}", item.get().effects.len())).italic().text_color(rgb(MUTED())))))
        .child(view().w(px(PANEL_TIGHT)).flex_none())
        // 拖曳中的插入線:落在這一列的上方或下方。
        .child(when(move || hinted(DropPlace::Above), || view().absolute().left(px(0.0)).right(px(0.0)).top(px(0.0)).h(px(2.0)).bg(rgb(BTN_ON()))))
        .child(when(move || hinted(DropPlace::Below), || view().absolute().left(px(0.0)).right(px(0.0)).bottom(px(0.0)).h(px(2.0)).bg(rgb(BTN_ON()))))
        .child(when(move || hinted(DropPlace::Into), || view().absolute().top_0().left_0().right_0().bottom_0().border_2().border_color(rgb(TEXT())).pointer_events(nsh_core::PointerEvents::None)));
    // A secondary click: the row's layer becomes the active one and the Layer menu opens there (GIMP's layers popup).
    nsh_base::context_menu()
        .popup_style(|s| s.bg(rgb(PANEL())).p(px(MENU_PAD)).border_1().border_color(rgb(BORDER())).min_w(px(200.0)))
        .on_open_change(move |e: &nsh_base::ContextMenuEvents| {
            if let nsh_base::ContextMenuEvents::OpenChange(true, _) = e
                && !item.get_untracked().active
            {
                dispatch(Intent::SelectLayer(id));
            }
        })
        .trigger(row)
        .children(menu_rows(layer_menu_entries()))
}

/// A square thumbnail; the accent frame around it says it is what gets edited.
fn thumb_box(name: &'static str, editing: impl Fn() -> bool + 'static, press: impl Fn() + 'static, picture: impl IntoElement + 'static) -> impl IntoElement {
    let side = thumb_size();
    button()
        .accessibility_label(tr(name))
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(side + 4.0))
        .h(px(side + 4.0))
        .border_2()
        .border_color(move || if editing() { rgb(BTN_ON()) } else { rgba(0) })
        .on_press(press)
        .child(view().flex_row().items_center().justify_center().w(px(side)).h(px(side)).bg(rgb(BG())).border_1().border_color(rgb(BORDER())).child(picture))
}

/// The row the dragged layer is over and where it would land.
#[derive(Clone, Default, PartialEq)]
struct DropHint(Option<(u64, DropPlace)>);

/// The upper and lower halves drop above and below; on a group the middle third drops into it.
fn drop_place(e: &nsh_core::DragEvent, group: bool) -> DropPlace {
    let at = e.position.y.0 / e.size.height.0.max(1.0);
    match group {
        true if (1.0 / 3.0..2.0 / 3.0).contains(&at) => DropPlace::Into,
        _ if at < 0.5 => DropPlace::Above,
        _ => DropPlace::Below,
    }
}

fn is_locked(l: &LayerRow) -> bool {
    [LayerLock::Pixels, LayerLock::Position, LayerLock::Alpha, LayerLock::Visibility].into_iter().any(|k| k.is_set(l))
}

/// GIMP's colour tag names; the index is the `GimpColorTag` value.
const COLOR_TAGS: [&str; 9] = ["None", "Blue", "Green", "Yellow", "Orange", "Brown", "Red", "Violet", "Gray"];

/// The Color Tag submenu of a channel or a path.
fn tag_entries(item: gimp_engine::command::TaggedItem, current: impl Fn() -> u8 + Clone + 'static) -> Entry {
    let entries = COLOR_TAGS.iter().enumerate().map(|(i, label)| {
        let current = current.clone();
        check_entry(label, move || current() == i as u8, move || dispatch(Intent::SetItemColorTag(item, i as u8)))
    });
    Entry::Sub("Color Tag".into(), entries.collect())
}

/// The active layer's locks and colour tag (the layers panel's lock button and Layer > Lock / Color Tag).
/// The layer's composite mode (`GimpLayerCompositeMode`).
fn composite_entries() -> Vec<Entry> {
    // "Auto" is the mode's default: Union for Normal, Clip to backdrop for the others.
    [("Auto", false, false, false), ("Union", false, false, true), ("Clip to backdrop", true, false, false), ("Clip to layer", false, true, false), ("Intersection", true, true, false)]
        .into_iter()
        .map(|(name, backdrop, own, union)| {
            check_entry(name, move || active_layer().is_some_and(|l| (l.flags.clip_to_backdrop, l.flags.clip_to_layer) == (backdrop, own) && (backdrop || own || l.flags.union == union)), move || {
                if let Some(l) = active_layer() {
                    dispatch(Intent::SetCompositeMode(l.id, backdrop, own, union));
                }
            })
        })
        .collect()
}

/// The layer's blend or composite space (`GimpLayerColorSpace`; "Auto" is the mode's default).
fn space_entries(composite: bool) -> Vec<Entry> {
    use gimp_engine::BlendSpace;
    [("Auto", None), ("RGB (linear)", Some(BlendSpace::Linear)), ("RGB (perceptual)", Some(BlendSpace::Perceptual))]
        .into_iter()
        .map(|(name, space)| {
            check_entry(name, move || active_layer().is_some_and(|l| if composite { l.flags.composite_space == space } else { l.flags.blend_space == space }), move || {
                if let Some(l) = active_layer() {
                    dispatch(Intent::SetLayerSpace(l.id, composite, space));
                }
            })
        })
        .collect()
}

fn lock_entries() -> Vec<Entry> {
    let lock = |label: &str, kind: LayerLock| {
        check_entry(label, move || active_layer().is_some_and(|l| kind.is_set(&l)), move || {
            if let Some(l) = active_layer() {
                dispatch(Intent::ToggleLock(l.id, kind));
            }
        })
    };
    let tags = COLOR_TAGS.iter().enumerate().map(|(i, label)| {
        check_entry(label, move || active_layer().is_some_and(|l| l.flags.color_tag == i as u8), move || {
            if let Some(l) = active_layer() {
                dispatch(Intent::SetColorTag(l.id, i as u8));
            }
        })
    });
    vec![
        lock("Lock pixels", LayerLock::Pixels),
        lock("Lock position and size", LayerLock::Position),
        lock("Lock alpha channel", LayerLock::Alpha),
        lock("Lock visibility", LayerLock::Visibility),
        Entry::Sep,
        Entry::Sub("Color tag".into(), tags.collect()),
    ]
}

/// One step up (`1`, applied later) or down the stack.
fn move_effect(layer: gimp_engine::LayerId, effect: gimp_engine::EffectId, by: isize) {
    let Some(l) = model().layers.into_iter().find(|l| l.id == layer) else { return };
    let Some(at) = l.effects.iter().position(|e| e.id == effect) else { return };
    let to = at.saturating_add_signed(by).min(l.effects.len() - 1);
    if to != at {
        dispatch(Intent::MoveEffect(layer, effect, to));
    }
}

/// One row of the layers tree: a layer, one of its filters, or the controls of the picked filter.
#[derive(Clone, PartialEq)]
struct TreeNode {
    layer: LayerRow,
    /// The tree lines in front of the row, outermost first.
    guides: Vec<Guide>,
    /// The layer has child layers or filters to fold.
    expandable: bool,
    kind: NodeKind,
}

#[derive(Clone, PartialEq)]
enum NodeKind {
    Layer,
    Effect(gimp_engine::EffectInfo),
    Controls(gimp_engine::EffectId),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Guide {
    Blank,
    /// An ancestor has more siblings below: the line passes through.
    Pipe,
    /// This row, with more siblings below.
    Tee,
    /// This row, the last of its siblings.
    Last,
}

impl Guide {
    /// What the rows below it (its own children) show in this column.
    fn below(self) -> Guide {
        match self {
            Guide::Pipe | Guide::Tee => Guide::Pipe,
            Guide::Blank | Guide::Last => Guide::Blank,
        }
    }
}

/// The filter whose mode, opacity and order are shown under it (layer id, filter id).
#[derive(Clone, Default, PartialEq)]
struct PickedEffect(Option<(u64, gimp_engine::EffectId)>);

/// The rows the layers panel shows: a layer, then its filters (the one applied last on top), then its child layers.
fn tree_nodes() -> Vec<TreeNode> {
    let collapsed = global::<Collapsed>().get().0;
    let picked = global::<PickedEffect>().get().0;
    let rows = visible_layer_rows();
    // Whether a later row is a sibling: same depth, before the tree goes back up.
    let has_next = |i: usize| rows[i + 1..].iter().find(|r| r.depth <= rows[i].depth).is_some_and(|r| r.depth == rows[i].depth);
    let mut open: Vec<bool> = Vec::new();
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let depth = row.depth as usize;
        open.truncate(depth);
        open.resize(depth, false);
        open.push(has_next(i));
        let guides: Vec<Guide> = (1..=depth)
            .map(|k| match (k == depth, open[k]) {
                (true, true) => Guide::Tee,
                (true, false) => Guide::Last,
                (false, true) => Guide::Pipe,
                (false, false) => Guide::Blank,
            })
            .collect();
        let folded = collapsed.contains(&row.id.0);
        let children = row.group && (rows.get(i + 1).is_some_and(|r| r.depth > row.depth) || folded);
        out.push(TreeNode { layer: row.clone(), guides: guides.clone(), expandable: children || !row.effects.is_empty(), kind: NodeKind::Layer });
        if folded {
            continue;
        }
        for (n, effect) in row.effects.iter().rev().enumerate() {
            let last = n + 1 == row.effects.len();
            let mut lines: Vec<Guide> = guides.iter().map(|g| g.below()).collect();
            // The column under the fold button carries the line to the child layers past the filters.
            lines.push(if children { Guide::Pipe } else { Guide::Blank });
            lines.push(if last { Guide::Last } else { Guide::Tee });
            out.push(TreeNode { layer: row.clone(), guides: lines.clone(), expandable: false, kind: NodeKind::Effect(effect.clone()) });
            if picked == Some((row.id.0, effect.id)) {
                let lines = lines.iter().map(|g| g.below()).collect();
                out.push(TreeNode { layer: row.clone(), guides: lines, expandable: false, kind: NodeKind::Controls(effect.id) });
            }
        }
    }
    out
}

/// A row is rebuilt when what it was built from changes; names, states and pictures update in place.
fn tree_key(n: &TreeNode) -> (u64, u64, Vec<Guide>, bool, bool, bool) {
    let part = match &n.kind {
        NodeKind::Layer => 0,
        NodeKind::Effect(e) => e.id.0 as u64 * 2 + 1,
        NodeKind::Controls(e) => e.0 as u64 * 2 + 2,
    };
    (n.layer.id.0, part, n.guides.clone(), n.expandable, n.layer.has_mask, n.layer.group)
}

fn tree_row(node: ReadSignal<TreeNode>, _index: ReadSignal<usize>) -> AnyElement {
    match node.get_untracked().kind {
        NodeKind::Layer => layer_row(node).into_element(),
        NodeKind::Effect(_) => effect_row(node).into_element(),
        NodeKind::Controls(effect) => effect_controls(node, effect).into_element(),
    }
}

fn layer_row_h() -> f32 {
    (thumb_size() + 12.0).max(LAYER_ROW_H)
}

fn tree_guides(guides: &[Guide], height: f32) -> impl IntoElement {
    let mut out = view().flex_row().flex_none();
    for &g in guides {
        let mut column = view().relative().w(px(TREE_INDENT)).h(px(height)).flex_none();
        let line = |h: f32| view().absolute().left(px(TREE_INDENT / 2.0)).top(px(0.0)).w(px(1.0)).h(px(h)).bg(rgb(HOVER_EDGE()));
        if g != Guide::Blank {
            column = column.child(line(if g == Guide::Last { height / 2.0 } else { height }));
        }
        if matches!(g, Guide::Tee | Guide::Last) {
            column = column.child(view().absolute().left(px(TREE_INDENT / 2.0)).top(px(height / 2.0)).w(px(TREE_INDENT / 2.0)).h(px(1.0)).bg(rgb(HOVER_EDGE())));
        }
        out = out.child(column);
    }
    out
}

/// The eye column, fixed at the left edge whatever the depth.
fn eye_cell(shown: impl Fn() -> bool + Clone + 'static, height: f32, press: impl Fn(bool) + 'static) -> impl IntoElement {
    let off = shown.clone();
    view()
        .flex_row()
        .flex_none()
        .h(px(height))
        .child(
            // A plain view: the base button does not pass the press's modifier keys on.
            view()
                .role(nsh_core::AccessibilityRole::Button)
                .label(tr("Show or hide"))
                .flex_row()
                .items_center()
                .justify_center()
                .w(px(PANEL_H))
                .h(px(height))
                .text_color(rgb(MUTED()))
                .hover(|s| s.bg(rgb(HOVER())))
                .on_press(move |e: &nsh_core::PressEvent| press(e.modifiers.shift))
                .child(when(move || shown(), || icon("eye", 18.0)))
                .child(when(move || !off(), || icon("eye-off", 18.0))),
        )
        .child(view().w(px(1.0)).h(px(height)).bg(rgb(BORDER())))
}

fn fold_button(id: u64, group: bool) -> impl IntoElement {
    let label = if group { "Expand or collapse the layer group" } else { "Expand or collapse the filters" };
    let folded = move || global::<Collapsed>().get().0.contains(&id);
    button()
        .accessibility_label(tr(label))
        .tooltip(hint(move || label.into()))
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(TREE_INDENT))
        .h(px(PANEL_H))
        .text_color(rgb(TEXT()))
        .on_press(move || {
            let mut c = global::<Collapsed>().get().0;
            match c.iter().position(|&x| x == id) {
                Some(i) => {
                    c.remove(i);
                }
                None => c.push(id),
            }
            global::<Collapsed>().set(Collapsed(c));
        })
        .child(when(folded, || icon("chevron-right", 14.0)))
        .child(when(move || !folded(), || icon("chevron", 14.0)))
}

/// A non-destructive filter under its layer: eye, name (press for mode, opacity and order), edit, delete.
fn effect_row(node: ReadSignal<TreeNode>) -> impl IntoElement {
    use gimp_engine::Engine;
    let TreeNode { layer, guides, kind, .. } = node.get_untracked();
    let NodeKind::Effect(effect) = kind else { unreachable!("an effect row") };
    let (layer, id) = (layer.id, effect.id);
    let enabled = move || matches!(node.get().kind, NodeKind::Effect(e) if e.enabled);
    let procedure = effect.procedure.to_string();
    let (editable, proc): (bool, Rc<str>) = (editable_effect(&procedure), Rc::from(&*procedure));
    let label = session().engine().procedures().into_iter().find(|p| p.name == procedure).map_or(procedure, |p| p.label);
    let small = |name: &'static str, glyph: &'static str, press: Box<dyn Fn()>| {
        button()
            .accessibility_label(name)
            .tooltip(hint(move || name.into()))
            .flex_row()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(PANEL_H))
            .h(px(PANEL_H))
            .text_color(rgb(MUTED()))
            .hover(|s| s.bg(rgb(HOVER())))
            .on_press(move || press())
            .child(icon(glyph, 16.0))
    };
    let mut row = view()
        .flex_row()
        .items_center()
        .h(px(PANEL_H))
        .child(eye_cell(enabled, PANEL_H, move |_| {
            dispatch(Intent::ShowEffect(layer, id, !enabled()));
        }))
        .child(view().w(px(4.0)).flex_none())
        .child(tree_guides(&guides, PANEL_H))
        .child(view().flex_none().px(px(PANEL_TIGHT)).child(raw_text(|| "fx".to_owned()).italic().text_color(rgb(MUTED()))))
        .child(
            button()
                .flex_1()
                .min_w(px(0.0))
                .h(px(PANEL_H))
                .flex_row()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .on_press(move || {
                    if !active_layer().is_some_and(|l| l.id == layer) {
                        dispatch(Intent::SelectLayer(layer));
                    }
                    let now = Some((layer.0, id));
                    let picked = global::<PickedEffect>().get_untracked().0;
                    global::<PickedEffect>().set(PickedEffect(if picked == now { None } else { now }));
                })
                .child(text(move || label.clone()).text_color(move || rgb(if enabled() { TEXT() } else { MUTED() }))),
        );
    if editable {
        row = row.child(small("Edit filter", "pencil", Box::new(move || edit_effect(layer, id, &proc))));
    }
    row.child(small("Delete filter", "trash", Box::new(move || dispatch(Intent::RemoveEffect(layer, id)))))
        .child(view().w(px(PANEL_TIGHT)).flex_none())
}

/// Order, mode, opacity and merging, under the picked filter.
fn effect_controls(node: ReadSignal<TreeNode>, effect: gimp_engine::EffectId) -> impl IntoElement {
    let TreeNode { layer, .. } = node.get_untracked();
    let (layer, group) = (layer.id, layer.group);
    view()
        .flex_col()
        .gap(px(PANEL_TIGHT))
        .py(px(PANEL_TIGHT))
        .pl(px(PANEL_H + 4.0 + TREE_INDENT))
        .pr(px(PANEL_PAD))
        .child(effect_blend(layer, effect))
        .child(view().flex_row().justify_end().child(if group {
            view().into_element()
        } else {
            chip(|| "Merge filters".into(), || false, move || dispatch(Intent::MergeEffects(layer))).into_element()
        }))
}

/// A filter's blend mode ("Replace" is GIMP's default for filters) and opacity in percent.
fn effect_blend(layer: gimp_engine::LayerId, effect: gimp_engine::EffectId) -> impl IntoElement {
    let current = move || {
        model().layers.into_iter().find(|l| l.id == layer).and_then(|l| l.effects.iter().find(|e| e.id == effect).map(|e| (e.opacity, e.mode))).unwrap_or((1.0, None))
    };
    let modes = move || std::iter::once((None, "Replace")).chain(gimp_engine::BlendMode::LIST.into_iter().map(|(m, n)| (Some(m), n)));
    let entries = modes().map(|(mode, name)| entry(name, move || dispatch(Intent::SetEffectBlend(layer, effect, current().0, mode)))).collect();
    let select = native_select(
        "Filter mode",
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(GAP))
            .h(px(PANEL_H))
            .px_2()
            .bg(rgb(BTN()))
            .border_1()
            .border_color(rgb(BORDER()))
            .text_color(rgb(TEXT()))
            // Long mode names are cut off instead of pushing the chevron out of the box.
            .child(view().flex_1().min_w(px(0.0)).overflow_hidden().whitespace_nowrap().child(text(move || modes().find(|(m, _)| *m == current().1).map_or("Replace", |(_, n)| n).to_owned()).text_color(rgb(TEXT()))))
            .child(icon("chevron", 16.0)),
        entries,
    );
    view()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        // 堆疊由下往上套用,清單由上往下顯示:「上移」= 往後套用。
        .child(flat_button("chevron-up", "Move filter up", || true, move || move_effect(layer, effect, 1)))
        .child(flat_button("chevron", "Move filter down", || true, move || move_effect(layer, effect, -1)))
        .child(view().flex_1().min_w(px(0.0)).flex_col().child(select))
        .child(named_number_field_h(
        None,
        FIELD_S,
        PANEL_H,
        move || Some((current().0 as f64 * 100.0).round()),
        Some(0.0),
        Some(100.0),
        move |v| dispatch(Intent::SetEffectBlend(layer, effect, (v / 100.0) as f32, current().1)),
    ))
    .child(text(|| "%").text_color(rgb(MUTED())))
}

/// Every layer mode. "Pass through" only works on a layer group (the engine refuses it for anything else).
fn blends() -> impl Iterator<Item = (gimp_engine::BlendMode, &'static str)> {
    gimp_engine::BlendMode::LIST.into_iter().chain([(gimp_engine::BlendMode::PassThrough, "Pass through")])
}

const LAYER_ROW_MIN: f32 = 44.0;
/// The Layers section: header, padding, blend row, three layer rows, buttons and the gaps between. The panels below
/// it scroll in what is left, so they cannot squeeze the list away.
const LAYERS_MIN: f32 = 2.0 * PAD + 4.0 * FIELD_H + 3.0 * LAYER_ROW_MIN + 2.0 * GAP;
/// The floor of the tool panel above (tabs and a few options; it scrolls).
const TOOL_PANEL_MIN: f32 = 6.0 * FIELD_H;

/// Blend mode and opacity of the active layer, the scrolling layer list, and the layer buttons that stay at the bottom.
fn layers_panel() -> impl IntoElement {
    let has_layer = || active_layer().is_some();
    let blend_name = || {
        let mode = active_layer().map(|l| l.blend);
        blends().chain(gimp_engine::BlendMode::LEGACY).find(|(m, _)| Some(*m) == mode).map_or("Normal", |(_, n)| n).to_owned()
    };
    let entries = blends()
        .map(|(mode, name)| {
            entry(name, move || {
                if let Some(l) = active_layer() {
                    dispatch(Intent::SetBlend(l.id, mode));
                }
            })
        })
        .chain([Entry::Sub(
            "Legacy".into(),
            gimp_engine::BlendMode::LEGACY
                .into_iter()
                .map(|(mode, name)| {
                    entry(name, move || {
                        if let Some(l) = active_layer() {
                            dispatch(Intent::SetBlend(l.id, mode));
                        }
                    })
                })
                .collect(),
        )])
        .collect();
    let blend = native_dropdown(
        button()
            .accessibility_label("Layer mode")
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(GAP))
            .w_full()
            .h(px(PANEL_H))
            .px_2()
            .bg(rgb(BTN()))
            .border_1()
            .border_color(rgb(BORDER()))
            .text_color(rgb(TEXT()))
            // "… (legacy)" names are longer than the box.
            .child(view().flex_1().min_w(px(0.0)).overflow_hidden().whitespace_nowrap().child(text(move || blend_name()).text_color(rgb(TEXT()))))
            .child(icon("chevron", 16.0)),
        entries,
    );
    let opacity = view()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .child(text(|| "Opacity").text_color(rgb(MUTED())))
        .child(
            named_number_field_h(Some("Opacity".into()), PANEL_NUM_W - PANEL_GROUP_GAP, PANEL_H, || Some(active_layer().map_or(100.0, |l| (l.opacity * 100.0).round() as f64)), Some(0.0), Some(100.0), |v| {
                if let Some(l) = active_layer() {
                    dispatch(Intent::SetOpacity(l.id, (v / 100.0) as f32));
                }
            }),
        )
        .child(text(|| "%").text_color(rgb(MUTED())));
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.0))
        .child(view().flex_row().flex_wrap().items_center().gap(px(PANEL_GAP)).px(px(PANEL_PAD)).py(px(PANEL_GAP)).border_b_1().border_color(rgb(BORDER())).child(view().flex_1().min_w(px(BLEND_MIN_W)).flex_col().child(blend)).child(opacity))
        // One layer row stays visible however little room the panel has.
        .child(scroll().flex_1().min_h(px(LAYER_ROW_MIN)).child(each(move || if no_document() { Vec::new() } else { tree_nodes() }, tree_key, tree_row)))
        .child(
            view()
                .flex_row()
                .flex_none()
                .justify_end()
                .gap(px(PANEL_TIGHT))
                .px(px(PANEL_PAD))
                .py(px(PANEL_TIGHT))
                .border_t_1()
                .border_color(rgb(BORDER()))
                .child(flat_button("plus", "Add a layer", || true, || dispatch(Intent::AddLayer)))
                .child(flat_button("folder", "Add a layer group", || true, || dispatch(Intent::AddLayerGroup)))
                .child(native_dropdown(
                    button().accessibility_label("Lock and color tag").tooltip(hint(|| "Lock and color tag".into())).w(px(PANEL_H)).h(px(PANEL_H)).flex_row().items_center().justify_center().text_color(rgb(TEXT())).hover(|s| s.bg(rgb(HOVER()))).child(icon("lock", 16.0)),
                    needs_doc(lock_entries()),
                ))
                .child(flat_button("pencil", "Rename the layer", has_layer, || open_name(Naming::Layer)))
                .child(flat_button("duplicate", "Duplicate the layer", has_layer, || {
                    if let Some(l) = active_layer() {
                        dispatch(Intent::DuplicateLayer(l.id));
                    }
                }))
                .child(flat_button("trash", "Delete the layer", has_layer, || {
                    if let Some(l) = active_layer() {
                        dispatch(Intent::RemoveLayer(l.id));
                    }
                })),
        )
}

/// A 28 px icon button without a frame, for the layers panel.
fn flat_button(glyph: &'static str, name: &'static str, enabled: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    let on = enabled.clone();
    button()
        .accessibility_label(tr(name))
        .tooltip(hint(move || name.into()))
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(PANEL_H))
        .h(px(PANEL_H))
        .hover(|s| s.bg(rgb(HOVER())))
        .on_press(move || {
            if enabled() {
                press()
            }
        })
        .child(view().text_color(move || rgb(if on() { TEXT() } else { MUTED() })).child(icon(glyph, 16.0)))
}

fn folded(bit: u32) -> bool {
    global::<Folded>().get().0 & bit != 0
}

/// A section title that folds its section when pressed.
/// The Histogram panel's channel and scale (Windows > Dockable Dialogs > Histogram).
#[derive(Clone, PartialEq)]
struct HistoView {
    channel: app_core::HistogramChannel,
    log: bool,
    /// The bins the statistics cover (`gimphistogramview.c` start / end, both inclusive); `None` = all of them.
    /// Dragging over the graph sets it; choosing a channel resets it.
    range: Option<(usize, usize)>,
    /// Show the perceptual (stored) values; off = linear light, the editor's default.
    perceptual: bool,
    /// *Compute unique colors*.
    unique: bool,
}

impl Default for HistoView {
    fn default() -> Self {
        Self { channel: app_core::HistogramChannel::Value, log: false, range: None, perceptual: false, unique: false }
    }
}

const HISTO_COLUMNS: usize = 64;
const HISTO_H: f32 = 96.0;
/// The Navigation picture fits a square of this side.
/// Preferences > Display 的導覽預覽大小。
fn nav_side() -> f32 {
    let _ = global::<ShortcutGen>().get();
    [140.0, 200.0, 260.0][pref_index("nav-size", 1).min(2)]
}

thread_local! {
    /// The Navigation picture as an image source, kept while the overview it was made from stays the same.
    static OVERVIEW_SRC: RefCell<Option<(usize, ImageSrc)>> = const { RefCell::new(None) };
    /// The ruler drag in progress makes a sample point (Shift held when it started) instead of a guide.
    static SAMPLE_DRAG: Cell<bool> = const { Cell::new(false) };
}

thread_local! {
    /// The Images panel's thumbnails, by document index, kept while the overview they were made from stays the same.
    static DOC_THUMBS: RefCell<std::collections::HashMap<usize, (usize, ImageSrc)>> = RefCell::new(Default::default());
}

/// Thumbnail of document `index` and its size on screen (the image's aspect inside `THUMB_SIDE`).
fn doc_thumbnail(index: usize) -> Option<(ImageSrc, f32, f32)> {
    // Redraws when a document in the background changes.
    let _ = global::<BackgroundDocs>().get();
    let o = workspace().sessions().get(index)?.overview()?;
    let key = std::sync::Arc::as_ptr(&o) as usize;
    let scale = THUMB_SIDE / o.w.max(o.h).max(1) as f32;
    let src = DOC_THUMBS.with(|c| {
        let mut c = c.borrow_mut();
        if c.get(&index).is_none_or(|(k, _)| *k != key) {
            c.insert(index, (key, ImageSrc::rgba(o.w, o.h, o.rgba.clone())));
        }
        c[&index].1.clone()
    });
    Some((src, (o.w as f32 * scale).max(1.0), (o.h as f32 * scale).max(1.0)))
}

const THUMB_SIDE: f32 = 40.0;

fn overview_src() -> Option<ImageSrc> {
    let o = session().overview()?;
    let key = std::sync::Arc::as_ptr(&o) as usize;
    OVERVIEW_SRC.with(|c| {
        let mut c = c.borrow_mut();
        if c.as_ref().is_none_or(|(k, _)| *k != key) {
            *c = Some((key, ImageSrc::rgba(o.w, o.h, o.rgba.clone())));
        }
        c.as_ref().map(|(_, s)| s.clone())
    })
}

/// The picture's size on screen: the image's aspect inside `NAV_SIDE`.
fn nav_box() -> (f32, f32) {
    let (w, h) = session().image_size();
    let scale = nav_side() / w.max(h).max(1) as f32;
    ((w as f32 * scale).max(1.0), (h as f32 * scale).max(1.0))
}

/// The part of the image the view shows, as fractions of the image (left, top, right, bottom), clipped to the image.
fn view_fractions() -> [f32; 4] {
    let (iw, ih) = session().image_size();
    let size = global::<ViewSize>().get();
    let vp = effective_vp();
    let (w, h) = global::<Turn>().get().0.bounds((size.0, size.1));
    let (x0, y0) = vp.screen_to_image((size.0 - w) / 2.0, (size.1 - h) / 2.0);
    let (x1, y1) = vp.screen_to_image((size.0 + w) / 2.0, (size.1 + h) / 2.0);
    let f = |v: f32, of: u32| (v / of.max(1) as f32).clamp(0.0, 1.0);
    [f(x0, iw), f(y0, ih), f(x1, iw), f(y1, ih)]
}

/// 畫布的捲軸:滑塊是視野在影像上的範圍(`view_fractions`),按住拖曳把視野中心移到那個位置。
fn scrollbar(horizontal: bool) -> impl IntoElement {
    let length = move || {
        let size = global::<ViewSize>().get();
        if horizontal { size.0 } else { size.1 }
    };
    let part = move || {
        let f = view_fractions();
        if horizontal { (f[0], f[2]) } else { (f[1], f[3]) }
    };
    let start = move || px(part().0 * length());
    let extent = move || px(((part().1 - part().0) * length()).max(SCROLLBAR));
    // 觸控位置相對於手指下的元件,滑塊不能當目標。
    let thumb = view().absolute().bg(rgb(BORDER())).rounded(px(RADIUS)).pointer_events(nsh_core::PointerEvents::None);
    let thumb = if horizontal { thumb.left(start).w(extent).top(px(2.0)).h(px(SCROLLBAR - 4.0)) } else { thumb.top(start).h(extent).left(px(2.0)).w(px(SCROLLBAR - 4.0)) };
    let bar = view().relative().flex_none().bg(rgb(PANEL())).child(thumb);
    let bar = if horizontal { bar.w_full().h(px(SCROLLBAR)) } else { bar.h_full().w(px(SCROLLBAR)) };
    bar.on_touch(move |e: &nsh_core::TouchEvent| {
        use nsh_core::TouchPhase;
        if !matches!(e.phase, TouchPhase::Start | TouchPhase::Move) {
            return;
        }
        let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
        let at = if horizontal { p.location.x.0 } else { p.location.y.0 };
        let fraction = (at / length().max(1.0)).clamp(0.0, 1.0);
        let (iw, ih) = session().image_size();
        let size = global::<ViewSize>().get();
        let mut v = effective_vp();
        if horizontal {
            v.pan_x = size.0 / 2.0 - fraction * iw as f32 * v.zoom;
        } else {
            v.pan_y = size.1 / 2.0 - fraction * ih as f32 * v.zoom;
        }
        store_user_vp(v);
    })
}

/// Navigation: the whole image with a frame around what the view shows; touching it centres the view there.
fn navigation_section() -> impl IntoElement {
    let step = |label: &'static str, action: ViewAction| panel::panel_chip(move || label.to_owned(), || false, move || apply_view_action(action));
    view()
        .flex_col()
        .child(hairline())
        .child(section_header("Navigation", 64))
        .child(when(|| !folded(64), move || {
            let picture = view()
                .relative()
                .w(move || px(nav_box().0))
                .h(move || px(nav_box().1))
                .bg(rgb(BG()))
                .child(image(move || {
                    let _ = model().overview_serial;
                    overview_src().unwrap_or_else(|| ImageSrc::rgba(1, 1, vec![0; 4]))
                }).w_full().h_full())
                .child(
                    view()
                        .absolute()
                        .border_1()
                        .border_color(rgb(TEXT()))
                        .pointer_events(nsh_core::PointerEvents::None)
                        .left(move || px(view_fractions()[0] * nav_box().0))
                        .top(move || px(view_fractions()[1] * nav_box().1))
                        .w(move || { let f = view_fractions(); px(((f[2] - f[0]) * nav_box().0).max(2.0)) })
                        .h(move || { let f = view_fractions(); px(((f[3] - f[1]) * nav_box().1).max(2.0)) }),
                )
                .on_touch(|e: &nsh_core::TouchEvent| {
                    use nsh_core::TouchPhase;
                    if !matches!(e.phase, TouchPhase::Start | TouchPhase::Move) {
                        return;
                    }
                    let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
                    let (bw, bh) = nav_box();
                    let (iw, ih) = session().image_size();
                    let (ix, iy) = ((p.location.x.0 / bw).clamp(0.0, 1.0) * iw as f32, (p.location.y.0 / bh).clamp(0.0, 1.0) * ih as f32);
                    let size = global::<ViewSize>().get();
                    let mut v = effective_vp();
                    (v.pan_x, v.pan_y) = (size.0 / 2.0 - ix * v.zoom, size.1 / 2.0 - iy * v.zoom);
                    store_user_vp(v);
                });
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .p(px(PANEL_PAD))
                .child(view().flex_row().justify_center().child(picture))
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(PANEL_GAP))
                        .child(step("−", ViewAction::Step { out: true }))
                        .child(step("+", ViewAction::Step { out: false }))
                        .child(step("Fit", ViewAction::FitImage))
                        .child(step("100%", ViewAction::ActualSize)),
                )
        }))
}

thread_local! {
    /// The Selection Editor's picture with what it was made for: the selection, the document revision and the size.
    static SELECTION_SRC: RefCell<Option<((u64, u64, u32, u32), ImageSrc)>> = const { RefCell::new(None) };
}

fn selection_src() -> ImageSrc {
    let (w, h) = nav_box();
    let (w, h) = (w.round() as u32, h.round() as u32);
    let key = (model().selection_gen, model().revision, w, h);
    SELECTION_SRC.with(|c| {
        let mut c = c.borrow_mut();
        if c.as_ref().is_none_or(|(k, _)| *k != key) {
            let pixels = session().selection_preview(w, h).unwrap_or_else(|_| vec![0; (w * h * 4) as usize]);
            *c = Some((key, ImageSrc::rgba(w, h, pixels)));
        }
        c.as_ref().map(|(_, s)| s.clone()).expect("just set")
    })
}

/// Selection Editor: the selection mask as a picture (click to select by colour: Shift adds, Ctrl subtracts, both
/// intersect) and the buttons that act on the selection.
fn selection_editor_section() -> impl IntoElement {
    let action = |label: &'static str, press: fn()| panel::panel_chip(move || label.to_owned(), || false, press);
    view()
        .flex_col()
        .child(hairline())
        .child(section_header("Selection Editor", 512))
        .child(when(|| !folded(512), move || {
            let picture = view()
                .w(move || px(nav_box().0))
                .h(move || px(nav_box().1))
                .bg(rgb(BG()))
                .child(image(selection_src).w_full().h_full())
                .on_touch(|e: &nsh_core::TouchEvent| {
                    if e.phase != nsh_core::TouchPhase::Start {
                        return;
                    }
                    let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
                    let (bw, bh) = nav_box();
                    let (iw, ih) = session().image_size();
                    let x = ((p.location.x.0 / bw).clamp(0.0, 1.0) * iw as f32).floor().min(iw as f32 - 1.0) as i32;
                    let y = ((p.location.y.0 / bh).clamp(0.0, 1.0) * ih as f32).floor().min(ih as f32 - 1.0) as i32;
                    let op = match (e.modifiers.shift, e.modifiers.ctrl) {
                        (false, false) => app_core::SelectionOp::Replace,
                        (true, false) => app_core::SelectionOp::Add,
                        (false, true) => app_core::SelectionOp::Subtract,
                        (true, true) => app_core::SelectionOp::Intersect,
                    };
                    dispatch(Intent::SelectByColorAt { x, y, op });
                });
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .p(px(PANEL_PAD))
                .child(view().flex_row().justify_center().child(picture))
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(PANEL_GAP))
                        .child(action("All", || dispatch(Intent::SelectAll)))
                        .child(action("None", || dispatch(Intent::SelectNone)))
                        .child(action("Invert", || dispatch(Intent::SelectInvert)))
                        .child(action("Save to Channel", || dispatch(Intent::SaveToChannel)))
                        .child(action("To Path", || dispatch(Intent::SelectionToPath(trace_options()))))
                        .child(action("Stroke", || dispatch(Intent::StrokeSelection { width: color_value("stroke", "width", 6.0) as u32, style: stroke_style() }))),
                )
        }))
}

thread_local! {
    /// Gradient previews with the colours they were drawn with.
    static STRIPS: RefCell<HashMap<(String, [u8; 8]), ImageSrc>> = RefCell::new(HashMap::new());
    /// Pattern previews by name.
    static TILES: RefCell<HashMap<String, ImageSrc>> = RefCell::new(HashMap::new());
}

fn gradient_row(item: ReadSignal<String>, _index: ReadSignal<usize>) -> impl IntoElement {
    let name = item.get_untracked();
    let picked = name.clone();
    let src = move || {
        let m = model();
        let (fg, bg) = (m.foreground, m.background);
        let key = [fg[0], fg[1], fg[2], (m.foreground_alpha * 255.0) as u8, bg[0], bg[1], bg[2], (m.background_alpha * 255.0) as u8];
        let name = item.get();
        STRIPS.with(|c| {
            c.borrow_mut()
                .entry((name.clone(), key))
                .or_insert_with(|| {
                    let Some(g) = app_core::resources::gradient(&name) else { return ImageSrc::rgba(1, 1, vec![0; 4]) };
                    let color = |c: [u8; 3], a: f32| gimp_engine::Rgba { r: c[0] as f32 / 255.0, g: c[1] as f32 / 255.0, b: c[2] as f32 / 255.0, a };
                    ImageSrc::rgba(96, 16, app_core::resources::gradient_strip(&g, 96, 16, color(fg, m.foreground_alpha), color(bg, m.background_alpha)))
                })
                .clone()
        })
    };
    view()
        .flex_row()
        .items_center()
        .gap(px(PANEL_GAP))
        .px(px(PANEL_PAD))
        .h(px(PANEL_H))
        .bg(move || rgb(if model().gradient == item.get() { SELECTED() } else { PANEL() }))
        .on_press(move || dispatch(Intent::SelectGradient(picked.clone())))
        .child(image(src).w(px(96.0)).h(px(16.0)).flex_shrink_0())
        .child(text(move || item.get()).flex_1().min_w(px(0.0)).truncate().text_color(rgb(TEXT())))
}

/// Gradients: the list with a preview in the current colours; the chosen one is what the Gradient tool draws.
thread_local! {
    /// Brush thumbnails by name.
    static BRUSH_TIPS: RefCell<HashMap<String, ImageSrc>> = RefCell::new(HashMap::new());
}

const BRUSH_TILE: usize = 48;

/// The brush drawn black on white in a `BRUSH_TILE` square, scaled down when larger.
fn brush_tip(name: &str) -> ImageSrc {
    let Some((w, h, mask)) = session().brush_mask(name) else { return ImageSrc::rgba(1, 1, vec![0; 4]) };
    let step = w.max(h).div_ceil(BRUSH_TILE).max(1);
    let (tw, th) = (w.div_ceil(step), h.div_ceil(step));
    let mut px = vec![255u8; BRUSH_TILE * BRUSH_TILE * 4];
    let (ox, oy) = ((BRUSH_TILE - tw) / 2, (BRUSH_TILE - th) / 2);
    for y in 0..th {
        for x in 0..tw {
            let v = 255 - mask[(y * step).min(h - 1) * w + (x * step).min(w - 1)];
            let at = ((y + oy) * BRUSH_TILE + x + ox) * 4;
            px[at..at + 3].fill(v);
        }
    }
    ImageSrc::rgba(BRUSH_TILE as u32, BRUSH_TILE as u32, px)
}

/// Brushes: the library as thumbnails; pressing one picks it for the paint tools.
fn brushes_section() -> impl IntoElement {
    let tile = |item: ReadSignal<String>, _index: ReadSignal<usize>| {
        let picked = item.get_untracked();
        let shown = picked.clone();
        let src = move || {
            // An edited brush keeps its name, so the thumbnail follows the brush settings.
            let spec = model().brush_specs.iter().find(|s| s.name == shown).map(|s| s.to_vbr()).unwrap_or_default();
            let key = format!("{shown}\n{spec}");
            BRUSH_TIPS.with(|c| c.borrow_mut().entry(key).or_insert_with(|| brush_tip(&shown)).clone())
        };
        let name = picked.clone();
        view()
            .w(px(BRUSH_TILE as f32 + 4.0))
            .h(px(BRUSH_TILE as f32 + 4.0))
            .border_2()
            .border_color(move || rgb(if model().brush_name == item.get() { BTN_ON() } else { BORDER() }))
            .tooltip(hint(move || name.clone().into()))
            .on_press(move || dispatch(Intent::PickBrush(picked.clone())))
            .child(image(src).w_full().h_full())
    };
    view().flex_col().child(hairline()).child(section_header("Brushes", 32768)).child(when(
        || !folded(32768),
        move || {
            view()
                .flex_col()
                .child(panel::dock_body().child(view().flex_row().flex_wrap().gap(px(PANEL_TIGHT)).child(each(|| model().brush_names.clone(), |n: &String| n.clone(), tile))))
                .child(panel::dock_bar()
                    .child(flat_button("plus", "New", || true, || session().new_brush()))
                    .child(flat_button("duplicate", "Duplicate", || true, || dispatch(Intent::DuplicateBrush)))
                    .child(dock_delete(|| format!("brush {}", model().brush_name), || dispatch(Intent::DeleteBrush)))
                    .child(flat_button("refresh", "Refresh", || true, || dispatch(Intent::RefreshBrushes)))
                    .child(dock_more(vec![entry("Import…", import_resource)])))
        },
    ))
}

/// GIMP's Copy Location / Refresh of a resource dock; patterns also get Open as Image.
fn resource_entries(kind: app_core::resources::ResourceKind, name: fn() -> String) -> Vec<Entry> {
    use app_core::resources::{resource_file, ResourceKind};
    let file = move || {
        let found = resource_file(kind, &name());
        if found.is_none() {
            global::<FileStatus>().set(FileStatus("This resource has no file of its own".into()));
        }
        found
    };
    let mut list = vec![entry("Copy location", move || {
            let Some(path) = file() else { return };
            let mut item = nsh_core::element::ClipboardItem::default();
            item.text = path.display().to_string();
            let _ = nsh_core::element::set_clipboard_item(item);
        })];
    if kind == ResourceKind::Pattern {
        list.push(entry("Open as image", move || {
            // 圖樣檔不是影像格式:先寫成同名的 PNG 再開。
            let shown = name();
            let Some(p) = app_core::resources::pattern(&shown) else { return };
            let path = std::env::temp_dir().join(format!("{}.png", shown.replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "-")));
            match app_core::system_clipboard::write_png(&path, p.w, p.h, &p.rgba) {
                Ok(()) => spawn_detached(open_paths(vec![path])),
                Err(e) => global::<FileStatus>().set(FileStatus(format!("Open failed: {e}"))),
            }
        }));
    }
    list
}

fn save_gradient_as_pov() {
    let Some(gradient) = app_core::resources::gradient(&model().gradient) else { return };
    spawn_detached(async move {
        let picked = FileDialog::new().title(tr("Save Gradient as POV-Ray")).button_label(tr("Save")).file_name(format!("{}.pov", gradient.name)).filter(FileFilter::new(tr("POV-Ray"), ["pov", "inc"])).save_file().await;
        let result = match picked {
            Ok(Some(path)) => std::fs::write(path, app_core::resources::gradient_to_pov(&gradient)).map_err(|e| e.to_string()),
            Ok(None) => Ok(()),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = result {
            global::<FileStatus>().set(FileStatus(format!("Save failed: {e}")));
        }
    });
}

/// Writes `data` to the file picked in a save dialog; a failure shows in the status bar.
fn save_as(title: &'static str, file_name: String, filter: FileFilter, data: Vec<u8>) {
    spawn_detached(async move {
        let picked = FileDialog::new().title(tr(title)).button_label(tr("Save")).file_name(file_name).filter(filter).save_file().await;
        let result = match picked {
            Ok(Some(path)) => std::fs::write(path, data).map_err(|e| e.to_string()),
            Ok(None) => Ok(()),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = result {
            global::<FileStatus>().set(FileStatus(format!("Save failed: {e}")));
        }
    });
}

fn save_gradient_as_css() {
    let Some(gradient) = app_core::resources::gradient(&model().gradient) else { return };
    save_as("Save Gradient as CSS", format!("{}.css", gradient.name), FileFilter::new(tr("CSS"), ["css"]), app_core::resources::gradient_to_css(&gradient).into_bytes());
}

fn export_palette_as_kpl() {
    let Some(palette) = app_core::resources::palette(&model().palette) else { return };
    save_as("Export as KPL", format!("{}.kpl", palette.name), FileFilter::new(tr("Krita palette"), ["kpl"]), app_core::resources::palette_to_kpl(&palette));
}

fn export_histogram() {
    match session().histogram_csv() {
        Ok(csv) => save_as("Export Histogram", "histogram.csv".into(), FileFilter::new(tr("CSV"), ["csv"]), csv.into_bytes()),
        Err(e) => global::<FileStatus>().set(FileStatus(format!("Export failed: {e}"))),
    }
}

/// What the gradient name field holds until Rename is pressed.
#[derive(Clone, Default, PartialEq)]
struct GradientName(String);

fn import_resource() {
    spawn_detached(async move {
        let picked = FileDialog::new().title(tr("Import")).button_label(tr("Import")).filter(FileFilter::new(tr("Brushes, patterns, gradients and palettes"), ["gbr", "gpb", "gih", "vbr", "pat", "ggr", "gpl", "pal", "act", "aco", "acb", "ase", "css", "sbz"])).open_file().await;
        match picked {
            Ok(Some(path)) => dispatch(Intent::ImportResource(path)),
            Ok(None) => {}
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Import failed: {e}"))),
        }
    });
}

/// GIMP's Import Palette options (its defaults: 256 colours, interval 1).
#[derive(Clone, PartialEq)]
struct PaletteImport {
    open: bool,
    colors: f64,
    interval: f64,
    selection_only: bool,
}

impl Default for PaletteImport {
    fn default() -> Self {
        Self { open: false, colors: 256.0, interval: 1.0, selection_only: false }
    }
}

fn palette_import_dialog() -> impl IntoElement {
    let now = || global::<PaletteImport>().get();
    let edit = |f: &dyn Fn(&mut PaletteImport)| {
        let mut p = global::<PaletteImport>().get_untracked();
        f(&mut p);
        global::<PaletteImport>().set(p);
    };
    let close = move || edit(&|p| p.open = false);
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "Import Palette".into()))
        .child(value_field("Number of colors", "", move || now().colors, (2.0, 10000.0), 1024.0, move |v| edit(&|p| p.colors = v.round())))
        .child(value_field("Interval", "", move || now().interval, (1.0, 128.0), 128.0, move |v| edit(&|p| p.interval = v.round())))
        .child(check_box(|| "Selected pixels only".into(), move || now().selection_only, move || edit(&|p| p.selection_only = !p.selection_only)))
        .child(dialog_buttons(close, || "Import".into(), move || {
            let p = global::<PaletteImport>().get_untracked();
            close();
            dispatch(Intent::PaletteFromImage { colors: p.colors as usize, interval: p.interval as u8, selection_only: p.selection_only });
        }));
    overlay(move || now().open, "Import Palette", close, content)
}

fn gradient_tools() -> impl IntoElement {
    panel::dock_body().child(
        view()
            .flex_row()
            .items_center()
            .gap(px(PANEL_GAP))
            .child(
                panel::field_look(nsh_core::element::input()
                    .label("Gradient name")
                    .value(|| app_core::i18n::tr(&model().gradient).into_owned())
                    .on_change(|t: &str| global::<GradientName>().set(GradientName(t.to_owned())))
                    .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
                    .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false))))
                    .flex_1(),
            )
            .child(flat_button("pencil", "Rename", || true, || {
                let GradientName(name) = global::<GradientName>().get();
                if !name.is_empty() {
                    dispatch(Intent::RenameGradient(name));
                    global::<GradientName>().set(GradientName::default());
                }
            })),
    )
}

fn gradients_section() -> impl IntoElement {
    view().flex_col().child(hairline()).child(section_header("Gradients", 1024)).child(when(
        || !folded(1024),
        || {
            let mut more = vec![
                entry("Import…", import_resource),
                entry("Save as POV-Ray…", save_gradient_as_pov),
                entry("Save as CSS…", save_gradient_as_css),
                // `script-fu-gradient-example` 的預設大小。
                entry("Custom gradient image", || run_script(Script::GradientExample { width: 400, height: 30, reverse: false })),
            ];
            more.extend(resource_entries(app_core::resources::ResourceKind::Gradient, || model().gradient));
            view().flex_col().child(gradient_tools()).child(scroll().h(px(200.0)).child(each(
                || {
                    // A saved gradient becomes the active one: reading it brings the new name into the list.
                    let _ = (model().gradient, global::<ListSerial>().get());
                    app_core::resources::gradients().iter().map(|g| g.name.clone()).collect::<Vec<_>>()
                },
                |n: &String| n.clone(),
                gradient_row,
            )))
            .child(panel::dock_bar()
                .child(flat_button("plus", "New", || true, || dispatch(Intent::NewGradient)))
                .child(flat_button("duplicate", "Duplicate", || true, || dispatch(Intent::DuplicateGradient)))
                .child(dock_delete(|| format!("gradient {}", model().gradient), || dispatch(Intent::DeleteGradient)))
                .child(flat_button("refresh", "Refresh", || true, || {
                    app_core::resources::refresh(app_core::resources::ResourceKind::Gradient);
                    lists_changed();
                }))
                .child(dock_more(more)))
        },
    ))
}

/// The palette whose Delete button was pressed once.
#[derive(Clone, Default, PartialEq)]
struct PaletteDelete(String);

/// Which other resource is waiting for its second Delete press.
#[derive(Clone, Default, PartialEq)]
struct PendingDelete(String);

/// Deleting removes a file, so it takes a second press; `key` names the thing that would go.
/// 刪除資源檔要按兩次:第一次把圖示換成「確認刪除」。
fn dock_delete(key: impl Fn() -> String + Clone + 'static, run: impl Fn() + Clone + 'static) -> impl IntoElement {
    let (armed, idle) = (key.clone(), key.clone());
    let pressed = move || {
        let key = key();
        if global::<PendingDelete>().get_untracked().0 == key {
            global::<PendingDelete>().set(PendingDelete::default());
            run();
        } else {
            global::<PendingDelete>().set(PendingDelete(key));
        }
    };
    let confirm = pressed.clone();
    view()
        .flex_row()
        .child(when(move || global::<PendingDelete>().get().0 == armed(), move || panel::panel_chip(|| "Confirm delete".into(), || false, confirm.clone())))
        .child(when(move || global::<PendingDelete>().get().0 != idle(), move || flat_button("trash", "Delete", || true, pressed.clone())))
}

/// 不常用的指令收在「更多」選單。
fn dock_more(entries: Vec<Entry>) -> impl IntoElement {
    native_dropdown(
        button().accessibility_label(tr("More actions")).tooltip(hint(|| "More actions".into())).w(px(PANEL_H)).h(px(PANEL_H)).flex_row().items_center().justify_center().text_color(rgb(TEXT())).child(icon("more", 16.0)),
        entries,
    )
}


/// The entry "Swap with…" was pressed on; the next swatch pressed trades places with it.
#[derive(Clone, Copy, Default, PartialEq)]
struct SwapFrom(Option<usize>);

/// The colormap of an indexed image: picking a swatch selects the entry and makes it the foreground colour.
fn colormap_section() -> impl IntoElement {
    let swatch = |item: ReadSignal<(usize, [u8; 3])>, _index: ReadSignal<usize>| {
        view()
            .w(px(20.0))
            .h(px(20.0))
            .bg(move || {
                let [r, g, b] = item.get().1;
                rgb(u32::from_be_bytes([0, r, g, b]))
            })
            .border_1()
            .border_color(move || rgb(if model().colormap_entry == Some(item.get().0) { TEXT() } else { BORDER() }))
            .on_press(move || {
                let (index, [r, g, b]) = item.get_untracked();
                if let Some(from) = global::<SwapFrom>().get_untracked().0 {
                    global::<SwapFrom>().set(SwapFrom(None));
                    return dispatch(Intent::SwapColormapEntries(from, index));
                }
                dispatch(Intent::SelectColormapEntry(index));
                let a = |v: u8| v as f32 / 255.0;
                session().set_color(false, gimp_engine::Rgba { r: a(r), g: a(g), b: a(b), a: model().foreground_alpha });
                refresh_model();
            })
    };
    view().flex_col().child(hairline()).child(section_header("Colormap", 65536)).child(when(
        || !folded(65536),
        move || {
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .p(px(PANEL_PAD))
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(PANEL_GAP))
                        .child(panel::panel_chip(|| "Change color".into(), || false, || dispatch(Intent::SetColormapEntry)))
                        .child(panel::panel_chip(|| "Add color".into(), || false, || dispatch(Intent::AddColormapEntry)))
                        .child(panel::panel_chip(|| "Add background".into(), || false, || dispatch(Intent::AddColormapBackground)))
                        .child(panel::panel_chip(|| "Select".into(), || false, || dispatch(Intent::SelectColormapColor)))
                        .child(panel::panel_chip(|| "Swap with…".into(), || global::<SwapFrom>().get().0.is_some(), || global::<SwapFrom>().set(SwapFrom(model().colormap_entry))))
                        .child(panel::panel_chip(|| "Delete".into(), || false, || dispatch(Intent::DeleteColormapEntry))),
                )
                .child(view().flex_row().flex_wrap().gap(px(SWATCH_GAP)).child(each(
                    || model().colormap.into_iter().enumerate().collect::<Vec<_>>(),
                    |&(i, c): &(usize, [u8; 3])| (i, c),
                    swatch,
                )))
        },
    ))
}
/// What the palette name field holds until Rename is pressed.
#[derive(Clone, Default, PartialEq)]
struct PaletteName(String);

/// Sort by a channel, smallest first (`palette-sort.py`); "Reverse order" turns the palette around.
fn palette_sort_entries() -> Vec<Entry> {
    use app_core::resources::SortChannel as C;
    [
        ("Luma", C::Luma, true),
        ("Hue", C::Hue, true),
        ("Saturation", C::Saturation, true),
        ("Value", C::Value, true),
        ("Red", C::Red, true),
        ("Green", C::Green, true),
        ("Blue", C::Blue, true),
        ("Saturation (HSL)", C::SaturationHsl, true),
        ("Lightness (HSL)", C::LightnessHsl, true),
        ("Lightness (LAB)", C::LightnessLab, true),
        ("A-color", C::ALab, true),
        ("B-color", C::BLab, true),
        ("Chroma (LCHab)", C::ChromaLch, true),
        ("Hue (LCHab)", C::HueLch, true),
        ("Random", C::Random, true),
        ("Reverse order", C::Index, false),
    ]
    .into_iter()
    .map(|(name, channel, ascending)| check_entry(name, || false, move || dispatch(Intent::SortPalette(channel, ascending))))
    .collect()
}

/// Palettes: pick a palette, press a colour to make it the foreground (with Ctrl, the background).
fn palettes_section() -> impl IntoElement {
    let entries = || {
        app_core::resources::palettes()
            .iter()
            .map(|p| {
                let name = p.name.clone();
                let on = name.clone();
                check_entry(&p.name, move || model().palette == on, move || dispatch(Intent::SelectPalette(name.clone())))
            })
            .collect::<Vec<_>>()
    };
    let colors = || {
        let m = model();
        // `palette_serial` changes when colours are added.
        let _ = m.palette_serial;
        app_core::resources::palette(&m.palette).map_or(Vec::new(), |p| p.colors.iter().enumerate().map(|(i, c)| (i, c.rgb)).collect())
    };
    let swatch = |item: ReadSignal<(usize, [u8; 3])>, _index: ReadSignal<usize>| {
        view().w(px(20.0)).h(px(20.0)).bg(move || {
            let [r, g, b] = item.get().1;
            rgb(u32::from_be_bytes([0, r, g, b]))
        }).border_1().border_color(move || rgb(if model().palette_color == Some(item.get().0) { TEXT() } else { BORDER() })).on_touch(move |e: &nsh_core::TouchEvent| {
            if e.phase != nsh_core::TouchPhase::Start {
                return;
            }
            dispatch(Intent::SelectPaletteColor(item.get_untracked().0));
            let [r, g, b] = item.get_untracked().1;
            let a = |v: f32| v / 255.0;
            session().set_color(e.modifiers.ctrl, gimp_engine::Rgba { r: a(r as f32), g: a(g as f32), b: a(b as f32), a: if e.modifiers.ctrl { model().background_alpha } else { model().foreground_alpha } });
            refresh_model();
        })
    };
    view().flex_col().child(hairline()).child(section_header("Palettes", 2048)).child(when(
        || !folded(2048),
        move || {
            // The menu is built once, so it is rebuilt when a palette is added.
            let names = || {
                let _ = model().palette;
                vec![app_core::resources::palettes().iter().map(|p| p.name.clone()).collect::<Vec<_>>().join("\n")]
            };
            let more = {
                let mut list = vec![
                    entry("To gradient", || dispatch(Intent::PaletteToGradient { repeating: false })),
                    entry("To repeating gradient", || dispatch(Intent::PaletteToGradient { repeating: true })),
                    entry("Offset…", || open_form("Offset Palette", vec![field("Offset", FieldKind::Number(-10000.0, 10000.0), 1.0)], |v| dispatch(Intent::OffsetPalette(v[0] as i64)))),
                    entry("Export as KPL…", export_palette_as_kpl),
                    entry("Import…", import_resource),
                    entry("From image…", || global::<PaletteImport>().set(PaletteImport { open: true, ..global::<PaletteImport>().get_untracked() })),
                    entry("From gradient", || dispatch(Intent::PaletteFromGradient { colors: global::<PaletteImport>().get_untracked().colors as usize })),
                    Entry::Sep,
                    entry("Add color", || dispatch(Intent::AddForegroundToPalette)),
                    entry("Add background", || dispatch(Intent::AddBackgroundToPalette)),
                    entry("Replace color", || dispatch(Intent::ReplacePaletteColor)),
                    entry("Remove color", || dispatch(Intent::RemovePaletteColor)),
                    Entry::Sep,
                    Entry::Sub("Sort".into(), palette_sort_entries()),
                    Entry::Sub(
                        "Merge with".into(),
                        app_core::resources::palettes()
                            .iter()
                            .map(|p| {
                                let name = p.name.clone();
                                check_entry(&p.name, || false, move || dispatch(Intent::MergePalette(name.clone())))
                            })
                            .collect(),
                    ),
                ];
                list.extend(resource_entries(app_core::resources::ResourceKind::Palette, || model().palette));
                list
            };
            view().flex_col().child(panel::dock_body().child(view().child(each(names, |n: &String| n.clone(), move |_: ReadSignal<String>, _: ReadSignal<usize>| {
                native_dropdown(
                    button().accessibility_label("Palette").h(px(PANEL_H)).px_2().flex_row().items_center().bg(rgb(BTN())).child(text(|| model().palette).text_color(rgb(TEXT()))),
                    entries(),
                )
            }))).child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(PANEL_GAP))
                    .child(
                        panel::field_look(nsh_core::element::input()
                            .label("Palette name")
                            .value(|| app_core::i18n::tr(&model().palette).into_owned())
                            .on_change(|t: &str| global::<PaletteName>().set(PaletteName(t.to_owned())))
                            .flex_1()),
                    )
                    .child(flat_button("pencil", "Rename", || true, || {
                        let PaletteName(name) = global::<PaletteName>().get();
                        if !name.is_empty() {
                            dispatch(Intent::RenamePalette(name));
                            global::<PaletteName>().set(PaletteName::default());
                        }
                    })),
            ).child(
                // The selected colour's name, and how many colours a row holds (0 = as many as fit).
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(PANEL_GAP))
                    .child(
                        panel::field_look(nsh_core::element::input()
                            .label("Color name")
                            .placeholder(tr("Color name"))
                            .value(|| {
                                let _ = model().palette_serial;
                                app_core::resources::palette(&model().palette).and_then(|p| Some(p.colors.get(model().palette_color?)?.name.clone())).unwrap_or_default()
                            })
                            .on_submit(|t: &str| dispatch(Intent::RenamePaletteColor(t.to_owned())))
                            .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
                            .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
                            .flex_1()),
                    )
                    .child(text(|| "Columns").text_color(rgb(MUTED())))
                    .child(named_number_field_h(
                        Some("Columns".into()),
                        FIELD_S,
                        PANEL_H,
                        || {
                            let _ = model().palette_serial;
                            Some(app_core::resources::palette(&model().palette).map_or(0.0, |p| p.columns as f64))
                        },
                        Some(0.0),
                        Some(64.0),
                        |v| dispatch(Intent::SetPaletteColumns(v as u32)),
                    )),
            ).child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(SWATCH_GAP))
                    .max_w(move || {
                        let _ = model().palette_serial;
                        px(match app_core::resources::palette(&model().palette).map_or(0, |p| p.columns) {
                            0 => 10_000.0,
                            n => n as f32 * (20.0 + SWATCH_GAP),
                        })
                    })
                    .child(each(colors, |c: &(usize, [u8; 3])| c.0, swatch)),
            ))
            .child(panel::dock_bar()
                .child(flat_button("plus", "New", || true, || dispatch(Intent::NewPalette)))
                .child(flat_button("duplicate", "Duplicate", || true, || dispatch(Intent::DuplicatePalette)))
                .child(dock_delete(|| format!("palette {}", model().palette), || dispatch(Intent::DeletePalette)))
                .child(flat_button("refresh", "Refresh", || true, || {
                    app_core::resources::refresh(app_core::resources::ResourceKind::Palette);
                    lists_changed();
                }))
                .child(dock_more(more)))
        },
    ))
}

/// Patterns: tiles to choose from; Bucket Fill (Pattern) and Edit > Fill with pattern use the chosen one.
fn patterns_section() -> impl IntoElement {
    let tile = |item: ReadSignal<String>, _index: ReadSignal<usize>| {
        let picked = item.get_untracked();
        let src = move || {
            let name = item.get();
            TILES.with(|c| {
                c.borrow_mut()
                    .entry(name.clone())
                    .or_insert_with(|| match app_core::resources::pattern(&name) {
                        Some(p) => ImageSrc::rgba(p.w, p.h, p.rgba.clone()),
                        None => ImageSrc::rgba(1, 1, vec![0; 4]),
                    })
                    .clone()
            })
        };
        view()
            .w(px(48.0))
            .h(px(48.0))
            .border_2()
            .border_color(move || rgb(if model().pattern == item.get() { BTN_ON() } else { BORDER() }))
            .drag_value(nsh_core::DragValue::new(DragPattern(picked.clone())))
            .on_press(move || dispatch(Intent::SelectPattern(picked.clone())))
            .child(image(src).w_full().h_full())
    };
    view().flex_col().child(hairline()).child(section_header("Patterns", 4096)).child(when(
        || !folded(4096),
        move || {
            // Importing and deleting change the model's pattern, which refreshes the list.
            let names = || {
                let _ = (model().pattern, global::<ListSerial>().get());
                app_core::resources::patterns().iter().map(|p| p.name.clone()).collect::<Vec<_>>()
            };
            let mut more = vec![entry("Import…", import_resource)];
            more.extend(resource_entries(app_core::resources::ResourceKind::Pattern, || model().pattern));
            view()
                .flex_col()
                .child(panel::dock_body()
                    .child(panel::field_look(nsh_core::element::input()
                        .label("Pattern name")
                        .value(|| model().pattern)
                        .on_submit(|t: &str| dispatch(Intent::RenamePattern(t.to_owned())))
                        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
                        .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))))
                    .child(view().flex_row().flex_wrap().gap(px(PANEL_TIGHT)).child(each(names, |n: &String| n.clone(), tile))))
                .child(panel::dock_bar()
                    .child(flat_button("duplicate", "Duplicate", || true, || dispatch(Intent::DuplicatePattern)))
                    .child(dock_delete(|| format!("pattern {}", model().pattern), || dispatch(Intent::DeletePattern)))
                    .child(flat_button("refresh", "Refresh", || true, || {
                        app_core::resources::refresh(app_core::resources::ResourceKind::Pattern);
                        lists_changed();
                    }))
                    .child(dock_more(more)))
        },
    ))
}

/// The Dynamics and MyPaint Brushes docks: one tool option's choices as a list. Pressing one sets it on the active tool,
/// or first switches to `home` when the active tool has no such option (GIMP keeps both in the context instead).
fn choice_section(title: &'static str, bit: u32, home: &'static str, option: &'static str) -> impl IntoElement {
    let active = move || {
        model().tool_options.into_iter().find(|o| o.name == option).and_then(|o| match o.value {
            app_core::OptionValue::Choice { current, .. } => Some(current),
            _ => None,
        })
    };
    let choices = move || {
        // Refreshing and deleting resources change the list.
        let _ = global::<PresetsSerial>().get();
        let info = session().tools().into_iter().find(|t| t.id.0 == home);
        let choices = info.into_iter().flat_map(|t| t.options).find(|o| o.param.name == option).map(|o| match o.widget {
            app_core::tool::OptionWidget::Choice(choices) => choices,
            _ => Vec::new(),
        });
        choices.unwrap_or_default().into_iter().filter_map(|c| match c.value {
            gimp_engine::Value::String(value) => Some((value, c.label.to_string())),
            _ => None,
        }).collect::<Vec<_>>()
    };
    view().flex_col().child(hairline()).child(section_header(title, bit)).child(when(
        move || !folded(bit),
        move || {
            let row = move |item: ReadSignal<(String, String)>, _index: ReadSignal<usize>| {
                panel::panel_chip(
                    move || item.get().1,
                    move || active().is_some_and(|a| a == item.get().0),
                    move || {
                        if active().is_none() {
                            session().set_tool(&app_core::tool::ToolId::new(home));
                        }
                        set_option(option, gimp_engine::Value::String(item.get_untracked().0));
                    },
                )
            };
            // Preferences > Display 的資源檢視:清單是一列一個,格狀是換行排列。
            let list = {
                let _ = global::<ShortcutGen>().get();
                pref_index("resource-view", 0) == 1
            };
            let v = view().gap(px(PANEL_GAP)).p(px(PANEL_PAD));
            let v = if list { v.flex_col() } else { v.flex_row().flex_wrap() };
            v.child(each(choices, |c: &(String, String)| c.0.clone(), row))
        },
    ))
}

/// Refresh and Delete (the chosen brush, when it is one of the user's files).
fn mypaint_buttons() -> impl IntoElement {
    let chosen = || {
        model().tool_options.into_iter().find(|o| o.name == "brush").and_then(|o| match o.value {
            app_core::OptionValue::Choice { current, .. } => Some(current),
            _ => None,
        })
    };
    view().flex_col().child(when(
        || !folded(524288),
        move || {
            panel::dock_bar()
                .child(flat_button("refresh", "Refresh", || true, || {
                    session().refresh_mypaint_brushes(None);
                    presets_changed();
                }))
                .child(when(
                    move || chosen().is_some_and(|c| app_core::mypaint_brushes::deletable(&c)),
                    move || dock_delete(move || format!("mypaint {}", chosen().unwrap_or_default()), move || {
                        if let Some(name) = chosen() {
                            session().refresh_mypaint_brushes(Some(&name));
                            presets_changed();
                        }
                    }),
                ))
        },
    ))
}

/// The saved dynamics under the built-in ones: press to use, New (from the "Custom" settings), Duplicate, Delete, Refresh.
fn saved_dynamics() -> impl IntoElement {
    let row = |item: ReadSignal<String>, _index: ReadSignal<usize>| {
        let picked = item.get_untracked();
        let shown = picked.clone();
        view()
            .flex_row()
            .items_center()
            .gap(px(PANEL_TIGHT))
            .px(px(PANEL_PAD))
            .child(panel::list_row(move || shown.clone(), || false, move || session().apply_dynamics(&picked)))
            .child(flat_button("duplicate", "Duplicate", || true, move || {
                if let Some(d) = app_core::dynamics_files::list().into_iter().find(|d| d.name == item.get_untracked()) {
                    let _ = app_core::dynamics_files::add(app_core::dynamics_files::Dynamics { name: format!("{} copy", d.name), ..d });
                    presets_changed();
                }
            }))
            .child(dock_delete(move || format!("dynamics {}", item.get()), move || {
                let _ = app_core::dynamics_files::remove(&item.get_untracked());
                presets_changed();
            }))
    };
    view().flex_col().child(when(
        || !folded(262144),
        move || {
            let names = || {
                let _ = global::<PresetsSerial>().get();
                app_core::dynamics_files::list().into_iter().map(|d| d.name).collect::<Vec<_>>()
            };
            view().flex_col().child(each(names, |n: &String| n.clone(), row)).child(
                panel::dock_bar()
                    .child(flat_button("plus", "New", || true, || {
                        session().save_dynamics();
                        presets_changed();
                    }))
                    .child(flat_button("refresh", "Refresh", || true, || {
                        app_core::dynamics_files::refresh();
                        presets_changed();
                    })),
            )
        },
    ))
}

/// Counts the preset list's changes, so the panel reads it again.
#[derive(Clone, Default, PartialEq)]
struct PresetsSerial(u64);

fn presets_changed() {
    global::<PresetsSerial>().set(PresetsSerial(global::<PresetsSerial>().get_untracked().0 + 1));
}

/// Tool Presets: pressing a name sets the tool, its options and its brush, pattern and gradient as they were saved.
fn presets_section() -> impl IntoElement {
    let row = |item: ReadSignal<String>, _index: ReadSignal<usize>| {
        let picked = item.get_untracked();
        let shown = picked.clone();
        view()
            .flex_row()
            .items_center()
            .gap(px(PANEL_TIGHT))
            .px(px(PANEL_PAD))
            .child(panel::list_row(move || shown.clone(), || false, move || session().apply_tool_preset(&picked)))
            .child(dock_delete(move || format!("preset {}", item.get()), move || {
                app_core::tool_presets::remove(&item.get_untracked());
                presets_changed();
            }))
            // 窄面板要留位置給名稱:其他指令收進「更多」。
            .child(dock_more(vec![
                entry("Rename", move || {
                    global::<PresetRenaming>().set(PresetRenaming(item.get_untracked()));
                    open_name(Naming::RenamePreset);
                }),
                entry("Copy", move || {
                    app_core::tool_presets::duplicate(&item.get_untracked());
                    presets_changed();
                }),
                entry("Overwrite", move || {
                    session().overwrite_tool_preset(&item.get_untracked());
                    presets_changed();
                }),
            ]))
    };
    view().flex_col().child(hairline()).child(section_header("Tool Presets", 131072)).child(when(
        || !folded(131072),
        move || {
            let names = || {
                let _ = global::<PresetsSerial>().get();
                app_core::tool_presets::list().into_iter().map(|p| p.name).collect::<Vec<_>>()
            };
            view().flex_col().child(each(names, |n: &String| n.clone(), row)).child(panel::dock_bar().child(flat_button("plus", "New", || true, || {
                session().save_tool_preset();
                presets_changed();
            })).child(flat_button("refresh", "Refresh", || true, || {
                app_core::tool_presets::reload();
                presets_changed();
            })))
        },
    ))
}

/// Fonts: the installed font families (read in the background); the chosen one is for the Text tool.
/// The options of Render Font Map (`script-fu-font-map`).
#[derive(Clone, PartialEq)]
struct FontMapDraft {
    filter: String,
    use_name: bool,
    labels: bool,
    active_colors: bool,
}

impl Default for FontMapDraft {
    fn default() -> Self {
        Self { filter: "Sans".into(), use_name: false, labels: true, active_colors: false }
    }
}

fn font_map_controls() -> impl IntoElement {
    let edit = |f: fn(&mut FontMapDraft)| {
        let mut d = global::<FontMapDraft>().get();
        f(&mut d);
        global::<FontMapDraft>().set(d);
    };
    view()
        .flex_col()
        .gap(px(GAP))
        .px(px(PAD))
        .pb(px(PAD))
        .child(view().flex_row().child(comment_input("Font filter", || global::<FontMapDraft>().get().filter, |t| global::<FontMapDraft>().update(|d| d.filter = t.to_owned()))))
        .child(check_box(|| "Use font name as text".into(), || global::<FontMapDraft>().get().use_name, move || edit(|d| d.use_name = !d.use_name)))
        .child(check_box(|| "Labels".into(), || global::<FontMapDraft>().get().labels, move || edit(|d| d.labels = !d.labels)))
        .child(check_box(|| "Active colors".into(), || global::<FontMapDraft>().get().active_colors, move || edit(|d| d.active_colors = !d.active_colors)))
        .child(view().flex_row().child(chip(|| "Render font map".into(), || false, || {
            let d = global::<FontMapDraft>().get_untracked();
            run_script(Script::FontMap { text: "How quickly daft jumping zebras vex.".into(), use_name: d.use_name, labels: d.labels, filter: d.filter, size: 32, border: 10, active_colors: d.active_colors });
        })))
}

fn fonts_section() -> impl IntoElement {
    let row = |item: ReadSignal<String>, _index: ReadSignal<usize>| {
        let picked = item.get_untracked();
        view()
            .px(px(PANEL_PAD))
            .h(px(PANEL_H))
            .flex_row()
            .items_center()
            .bg(move || rgb(if model().font == item.get() { SELECTED() } else { PANEL() }))
            .on_press(move || dispatch(Intent::SelectFont(picked.clone())))
            .child(text(move || item.get()).text_color(rgb(TEXT())))
    };
    view().flex_col().child(hairline()).child(section_header("Fonts", 8192)).child(when(
        || !folded(8192),
        move || {
            view()
                .flex_col()
                .child(font_map_controls())
                .child(scroll().h(px(200.0)).child(each(
                    || {
                        let _ = model().fonts_serial;
                        session().fonts().map(<[String]>::to_vec).unwrap_or_default()
                    },
                    |n: &String| n.clone(),
                    row,
                )))
                .child(panel::dock_bar().child(flat_button("refresh", "Rescan", || true, || session().rescan_fonts())))
        },
    ))
}

/// The image pixel under the pointer, `None` off the image or without a document.
fn pointer_pixel() -> Option<(i32, i32)> {
    let [x, y] = global::<Hover>().get().0?;
    if no_document() {
        return None;
    }
    let (ix, iy) = effective_vp().screen_to_image(x, y);
    let (w, h) = session().image_size();
    let (px, py) = (ix.floor() as i32, iy.floor() as i32);
    (px >= 0 && py >= 0 && px < w as i32 && py < h as i32).then_some((px, py))
}

/// Pointer: the pixel under the cursor and its colour.
fn pointer_section() -> impl IntoElement {
    view()
        .flex_col()
        .child(hairline())
        .child(section_header("Pointer", 128))
        .child(when(|| !folded(128), || {
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .p(px(PANEL_PAD))
                .child(text(|| pointer_pixel().map_or(String::new(), |(x, y)| format!("{x}, {y} px"))).text_color(rgb(TEXT())))
                .child(text(|| {
                    let Some(c) = pointer_pixel().and_then(|at| session().color_at(at)) else { return String::new() };
                    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
                    format!("{}   #{:02X}{:02X}{:02X}", app_core::pick_text(pointer_mode(), c), byte(c.r), byte(c.g), byte(c.b))
                }).text_color(rgb(MUTED())))
                .child(view().child(native_dropdown(
                    button().accessibility_label("Pointer color mode").h(px(PANEL_H)).px_2().flex_row().items_center().bg(rgb(BTN())).child(text(|| pick_mode_name(pointer_mode())).text_color(rgb(TEXT()))),
                    PICK_MODES.iter().map(|&(label, mode)| check_entry(label, move || pointer_mode() == mode, move || set_color_value("pointer", "mode", mode.index() as f64))).collect(),
                )))
        }))
}

const PICK_MODES: [(&str, gimp_engine::ColorPickMode); 10] = [
    ("Pixel", gimp_engine::ColorPickMode::Pixel),
    ("RGB (%)", gimp_engine::ColorPickMode::RgbPercent),
    ("RGB (0..255)", gimp_engine::ColorPickMode::RgbU8),
    ("Grayscale (%)", gimp_engine::ColorPickMode::Grayscale),
    ("HSV", gimp_engine::ColorPickMode::Hsv),
    ("CIE LCh", gimp_engine::ColorPickMode::Lch),
    ("CIE LAB", gimp_engine::ColorPickMode::Lab),
    ("CMYK", gimp_engine::ColorPickMode::Cmyk),
    ("CIE xyY", gimp_engine::ColorPickMode::Xyy),
    ("CIE Yu'v'", gimp_engine::ColorPickMode::Yuv),
];

fn pick_mode_name(mode: gimp_engine::ColorPickMode) -> String {
    PICK_MODES.iter().find(|m| m.1 == mode).map_or_else(String::new, |m| m.0.to_owned())
}

fn pointer_mode() -> gimp_engine::ColorPickMode {
    gimp_engine::ColorPickMode::from_index(color_value("pointer", "mode", gimp_engine::ColorPickMode::RgbU8.index() as f64) as u32)
}

/// One sample point: its number and position, its colour in the chosen mode, a menu for the mode and a button to remove it.
fn sample_point_row(item: ReadSignal<app_core::SamplePointRow>, index: ReadSignal<usize>) -> impl IntoElement {
    let id = item.get_untracked().id;
    let entries = PICK_MODES
        .iter()
        .map(|&(label, mode)| check_entry(label, move || item.get().mode == mode, move || dispatch(Intent::SetSamplePointMode(id, mode))))
        .collect();
    view()
        .flex_col()
        .px(px(PAD))
        .py(px(GAP))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(GAP))
                .child(text(move || format!("{}   {}, {} px", index.get() + 1, item.get().x, item.get().y)).text_color(rgb(TEXT())).flex_1())
                .child(native_dropdown(
                    button().accessibility_label("Sample point mode").tooltip(hint(|| "Sample point mode".into())).w(px(HIT)).h(px(FIELD_H)).flex_row().items_center().justify_center().bg(rgb(BTN())).child(icon("chevron", 16.0)),
                    entries,
                ))
                .child(
                    button()
                        .accessibility_label("Remove sample point").tooltip(hint(|| "Remove sample point".into()))
                        .w(px(HIT))
                        .h(px(FIELD_H))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .on_press(move || dispatch(Intent::RemoveSamplePoint(id)))
                        .child(icon("trash", 16.0)),
                ),
        )
        .child(text(move || {
            let (p, _) = (item.get(), model().revision);
            session().color_at((p.x, p.y)).map_or(String::new(), |c| app_core::pick_text(p.mode, c))
        }).text_color(rgb(MUTED())))
}

/// Sample Points: the points Shift-dragged out of a ruler, each with its colour.
/// Images: the open documents (GIMP's Images dockable); pressing one makes it the active document, the button closes it.
/// Not aligned: no "new view" or "raise".
fn images_section() -> impl IntoElement {
    let row = |item: ReadSignal<(usize, Tab)>, _i: ReadSignal<usize>| {
        let active = move || global::<Tabs>().get().1 == item.get().0;
        button()
            .accessibility_label("Image")
            .flex_row()
            .items_center()
            .gap(px(PANEL_GAP))
            .px(px(PANEL_PAD))
            .h(px(THUMB_SIDE + GAP * 2.0))
            .bg(move || rgb(if active() { SELECTED() } else { PANEL() }))
            .text_color(rgb(TEXT()))
            .on_press(move || {
                workspace().activate(item.get_untracked().0);
                refresh_model();
            })
            .child(
                view().w(px(THUMB_SIDE)).h(px(THUMB_SIDE)).flex_row().items_center().justify_center().child(image(move || {
                    let _ = model().overview_serial;
                    doc_thumbnail(item.get().0).map(|t| t.0).unwrap_or_else(|| ImageSrc::rgba(1, 1, vec![0; 4]))
                }).w(move || px(doc_thumbnail(item.get().0).map_or(1.0, |t| t.1))).h(move || px(doc_thumbnail(item.get().0).map_or(1.0, |t| t.2)))),
            )
            .child(
                raw_text(move || {
                    let t = item.get().1;
                    let name = if t.name == "Untitled" { tr(&t.name) } else { t.name };
                    if t.dirty { format!("• {name}") } else { name }
                })
                .text_color(rgb(TEXT()))
                .flex_1(),
            )
            .child(
                button()
                    .accessibility_label("Close image").tooltip(hint(|| "Close image".into()))
                    .w(px(24.0))
                    .h(px(24.0))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .on_press(move || close_tab(item.get_untracked().0))
                    .child(icon("close", 16.0)),
            )
    };
    view().flex_col().child(hairline()).child(section_header("Images", 16384)).child(when(
        || !folded(16384),
        move || view().flex_col().child(each(|| global::<Tabs>().get().0.into_iter().enumerate().collect::<Vec<_>>(), |t: &(usize, Tab)| t.0, row)),
    ))
}

/// The recent files and named buffers are not signals; the docks read this to rebuild after deleting from them.
#[derive(Clone, Copy, Default, PartialEq)]
struct ListSerial(u32);

fn lists_changed() {
    let n = global::<ListSerial>().get_untracked().0;
    global::<ListSerial>().set(ListSerial(n + 1));
}

/// GIMP's Document History dock: the Open Recent list; pressing a file opens it.
fn document_history_section() -> impl IntoElement {
    let files = || {
        let _ = (global::<ListSerial>().get(), model().overview_serial, global::<Tabs>().get());
        app_core::recent::files()
    };
    let row = |item: ReadSignal<std::path::PathBuf>, _i: ReadSignal<usize>| {
        view()
            .flex_row()
            .items_center()
            .gap(px(PANEL_TIGHT))
            .child(panel::list_row(
                move || item.get().file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                || false,
                move || spawn_detached(open_paths(vec![item.get_untracked()])),
            ))
            .child(flat_button("close", "Remove", || true, move || {
                app_core::recent::remove(&item.get_untracked());
                lists_changed();
            }))
    };
    view().flex_col().child(hairline()).child(section_header("Document History", 1048576)).child(when(
        || !folded(1048576),
        move || {
            view()
                .flex_col()
                .child(panel::dock_body().gap(px(PANEL_TIGHT)).child(each(files, |f: &std::path::PathBuf| f.clone(), row)))
                .child(panel::dock_bar().child(panel::panel_chip(|| "Clear invalid".into(), || false, || {
                    app_core::recent::remove_missing();
                    lists_changed();
                })).child(panel::panel_chip(|| "Clear history".into(), || false, || {
                    app_core::recent::clear();
                    lists_changed();
                })))
        },
    ))
}

/// GIMP's Buffers dock: the named buffers (Edit > Buffer > Copy Named).
fn buffers_section() -> impl IntoElement {
    let names = || {
        let _ = (global::<ListSerial>().get(), global::<BuffersOpen>().get(), model().overview_serial);
        app_core::buffer_names()
    };
    let row = |item: ReadSignal<String>, _i: ReadSignal<usize>| {
        let paste = move |floating: bool| dispatch(Intent::PasteNamed { name: item.get_untracked(), floating });
        view()
            .drag_value(nsh_core::DragValue::new(DragBuffer(item.get_untracked())))
            .flex_row()
            .items_center()
            .gap(px(PANEL_TIGHT))
            .child(panel::list_row(move || item.get(), || false, move || paste(true)))
            .child(flat_button("trash", "Delete", || true, move || {
                app_core::delete_buffer(&item.get_untracked());
                lists_changed();
            }))
            .child(dock_more(vec![
                entry("Paste", move || paste(true)),
                entry("As new layer", move || paste(false)),
                entry("In place", move || dispatch(Intent::PasteNamedInPlace(item.get_untracked()))),
                entry("Into selection", move || dispatch(Intent::PasteNamedInto(item.get_untracked()))),
                entry("As new image", move || match Session::from_buffer(&item.get_untracked()) {
                    Ok(s) => {
                        prepare_session(&s);
                        workspace().add(s);
                    }
                    Err(e) => global::<FileStatus>().set(FileStatus(format!("Paste failed: {e}"))),
                }),
            ]))
    };
    view().flex_col().child(hairline()).child(section_header("Buffers", 2097152)).child(when(
        || !folded(2097152),
        move || panel::dock_body().gap(px(PANEL_TIGHT)).child(each(names, |n: &String| n.clone(), row)),
    ))
}

fn sample_points_section() -> impl IntoElement {
    view()
        .flex_col()
        .child(hairline())
        .child(section_header("Sample Points", 256))
        .child(when(|| !folded(256), || view().flex_col().child(each(|| model().sample_points, |p: &app_core::SamplePointRow| p.id.0, sample_point_row))))
}

/// The graph's columns: each takes four bins (their maximum), as a height in 0..1 of the channel's maximum.
/// The histogram the dock shows (linear or perceptual).
fn dock_histogram() -> Option<std::sync::Arc<app_core::Histogram>> {
    session().dock_histogram(!global::<HistoView>().get().perceptual)
}

fn histogram_columns() -> Vec<(usize, f32)> {
    let _ = model().histogram_serial;
    let ch = global::<HistoView>().get();
    let Some(h) = dock_histogram() else { return Vec::new() };
    let max = h.maximum(ch.channel);
    if max <= 0.0 {
        return (0..HISTO_COLUMNS).map(|i| (i, 0.0)).collect();
    }
    let per = h.len() / HISTO_COLUMNS;
    // `gimphistogramview.c`: the logarithmic scale draws log(value) against log(max).
    let scale = |v: f64| if ch.log { if v > 1.0 { v.ln() / max.ln().max(f64::MIN_POSITIVE) } else { 0.0 } } else { v / max };
    (0..HISTO_COLUMNS)
        .map(|i| {
            let v = (i * per..(i + 1) * per).map(|b| h.value(ch.channel, b)).fold(0.0, f64::max);
            (i, scale(v).clamp(0.0, 1.0) as f32)
        })
        .collect()
}

fn histogram_stats() -> String {
    let _ = model().histogram_serial;
    let ch = global::<HistoView>().get().channel;
    let Some(h) = dock_histogram() else { return String::new() };
    let last = h.len() - 1;
    let rgb = ch == app_core::HistogramChannel::Rgb;
    // As the editor: RGB combines three histograms, so pixel counts are divided by three.
    let div = if rgb { 3.0 } else { 1.0 };
    let (start, end) = global::<HistoView>().get().range.unwrap_or((0, last));
    let (pixels, count) = (h.count(ch, 0, last) / div, h.count(ch, start, end) / div);
    format!(
        "{} {:.3}   {} {:.3}   {} {:.3}\n{} {}   {} {}   {} {:.1}",
        app_core::i18n::tr("Mean"),
        h.mean(ch, start, end),
        app_core::i18n::tr("Std dev"),
        h.std_dev(ch, start, end),
        app_core::i18n::tr("Median"),
        h.median(ch, start, end),
        app_core::i18n::tr("Pixels"),
        pixels as u64,
        app_core::i18n::tr("Count"),
        count as u64,
        app_core::i18n::tr("Percentile"),
        if pixels > 0.0 { 100.0 * count / pixels } else { 0.0 },
    )
}

fn histogram_section() -> impl IntoElement {
    use app_core::HistogramChannel as Ch;
    let channels: [(&'static str, Ch); 7] = [("Value", Ch::Value), ("R", Ch::Red), ("G", Ch::Green), ("B", Ch::Blue), ("A", Ch::Alpha), ("Lum", Ch::Luminance), ("RGB", Ch::Rgb)];
    let mut chips = view().flex_row().flex_wrap().gap(px(PANEL_GAP));
    for (label, ch) in channels {
        let shown = move || match ch {
            Ch::Value => true,
            Ch::Alpha => active_layer().is_some_and(|l| l.has_alpha),
            // 灰階影像只有 Value 與 Alpha。
            _ => !model().gray,
        };
        chips = chips.child(when(shown, move || {
            panel::panel_chip(move || label.to_owned(), move || global::<HistoView>().get().channel == ch, move || global::<HistoView>().set(HistoView { channel: ch, range: None, ..global::<HistoView>().get() }))
        }));
    }
    let tint = || match global::<HistoView>().get().channel {
        Ch::Red => CH_RED(),
        Ch::Green => CH_GREEN(),
        Ch::Blue => CH_BLUE(),
        _ => MUTED(),
    };
    view()
        .flex_col()
        .child(hairline())
        .child(section_header("Histogram", 16))
        .child(when(|| !folded(16), move || {
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .p(px(PANEL_PAD))
                .child(chips.clone())
                .child(
                    view()
                        .flex_row()
                        .items_end()
                        .h(px(HISTO_H))
                        .bg(rgb(BG()))
                        // Dragging over the graph picks the bins the statistics cover (`gimp_histogram_view_button_press` / motion / release).
                        .on_touch(|e: &nsh_core::TouchEvent| {
                            use nsh_core::TouchPhase;
                            let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
                            let bins = dock_histogram().map_or(app_core::HISTOGRAM_BINS, |h| h.len());
                            let bin = ((p.location.x.0 / (global::<SideWidth>().get().0 - 2.0 * PAD) * bins as f32) as i64).clamp(0, bins as i64 - 1) as usize;
                            let v = global::<HistoView>().get();
                            let range = match (e.phase, v.range) {
                                (TouchPhase::Start, _) => Some((bin, bin)),
                                (TouchPhase::Move, Some((s, _))) => Some((s, bin)),
                                (TouchPhase::End, Some((s, _))) => Some((s.min(bin), s.max(bin))),
                                (TouchPhase::Cancel, _) => None,
                                (_, r) => r,
                            };
                            global::<HistoView>().set(HistoView { range, ..v });
                        })
                        .child(each(histogram_columns, |c: &(usize, f32)| c.0, move |item: ReadSignal<(usize, f32)>, _| {
                            let col = move || item.get().0;
                            let inside = move || {
                                let per = dock_histogram().map_or(app_core::HISTOGRAM_BINS, |h| h.len()) / HISTO_COLUMNS;
                                global::<HistoView>().get().range.is_none_or(|(a, b)| {
                                    let (a, b) = (a.min(b), a.max(b));
                                    col() * per <= b && (col() + 1) * per > a
                                })
                            };
                            view().flex_1().h(move || px((item.get().1 * HISTO_H).max(0.0))).bg(move || rgb(if inside() { tint() } else { BORDER() }))
                        })),
                )
                .child(view().flex_row().child(panel::check_cell(|| "Logarithmic".to_owned(), || global::<HistoView>().get().log, || global::<HistoView>().set(HistoView { log: !global::<HistoView>().get().log, ..global::<HistoView>().get() }))))
                .child({
                    let flip = |f: fn(&mut HistoView)| {
                        let mut v = global::<HistoView>().get();
                        f(&mut v);
                        v.range = None;
                        global::<HistoView>().set(v);
                    };
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(PANEL_GAP))
                        .child(panel::check_cell(|| "Perceptual".to_owned(), || global::<HistoView>().get().perceptual, move || flip(|v| v.perceptual = !v.perceptual)))
                        .child(panel::check_cell(|| "Unique colors".to_owned(), || global::<HistoView>().get().unique, move || flip(|v| v.unique = !v.unique)))
                })
                .child(text(histogram_stats).text_color(rgb(MUTED())))
                .child(when(|| global::<HistoView>().get().unique, || {
                    text(|| {
                        let _ = model().histogram_serial;
                        session().unique_colors().map_or_else(|| "Unique colors …".to_owned(), |n| format!("Unique colors {n}"))
                    })
                    .text_color(rgb(MUTED()))
                }))
        }))
}

/// One Undo History row: the state's name, dimmed once undone, highlighted while current.
fn history_row(item: ReadSignal<(usize, gimp_engine::HistoryId, String)>, _index: ReadSignal<usize>) -> impl IntoElement {
    let at = move || item.get().0;
    // The step's picture, once it has been computed.
    let picture = move || {
        let _ = model().overview_serial;
        session().history_thumbnail(item.get().1)
    };
    let source = move || picture().map(|o| ImageSrc::rgba(o.w, o.h, o.rgba.clone()));
    button()
        .flex_row()
        .items_center()
        .gap(px(PANEL_GAP))
        .px(px(PANEL_PAD))
        .h(px(32.0))
        .child(view().w(px(28.0)).h(px(28.0)).flex_row().items_center().justify_center().child(when(
            move || picture().is_some(),
            move || {
                let size = move || picture().map_or((28.0, 28.0), |o| {
                    let k = 28.0 / o.w.max(o.h).max(1) as f32;
                    ((o.w as f32 * k).max(1.0), (o.h as f32 * k).max(1.0))
                });
                image(move || source().unwrap_or_else(|| ImageSrc::rgba(1, 1, vec![0; 4]))).w(move || Length::from(px(size().0))).h(move || Length::from(px(size().1)))
            },
        )))
        .bg(move || rgb(if model().history_current == at() { SELECTED() } else { PANEL() }))
        .on_press(move || dispatch(Intent::GotoHistory(item.get().1)))
        .child(text(move || item.get().2).text_color(move || rgb(if at() <= model().history_current { TEXT() } else { MUTED() })))
}

/// Rows of the Undo History: the initial state (index 0), then every step with its 1-based position.
fn history_rows() -> Vec<(usize, gimp_engine::HistoryId, String)> {
    let m = model();
    // Starts computing the current step's picture.
    let _ = session().overview();
    std::iter::once((0, m.history_initial, "Original".to_owned())).chain(m.history.iter().enumerate().map(|(i, (id, label))| (i + 1, *id, label.clone()))).collect()
}

fn history_section() -> impl IntoElement {
    view()
        .flex_col()
        .child(hairline())
        .child(section_header("Undo History", 8))
        .child(when(|| !folded(8), || {
            scroll().h(px(160.0)).child(each(|| if no_document() { Vec::new() } else { history_rows() }, |r: &(usize, gimp_engine::HistoryId, String)| r.0, history_row))
        }))
}

/// One custom channel: the eye, its name (focusing it makes the channel the edit target; edit the name and press Enter
/// to rename) and a menu with the selection operations, the overlay attributes, Duplicate and Delete.
/// The "Select first / previous / next / last" entries of a channel or path list; `run` gets the chooser.
fn list_steps<Id: Copy + 'static>(run: fn(&dyn Fn(&[(Id, bool)]) -> Option<Id>)) -> Vec<Entry> {
    ["First", "Previous", "Next", "Last"]
        .into_iter()
        .enumerate()
        .map(|(which, label)| {
            entry(label, move || {
                run(&|list: &[(Id, bool)]| {
                    let last = list.len().checked_sub(1)?;
                    let at = list.iter().position(|e| e.1).unwrap_or(0);
                    let to = [0, at.saturating_sub(1), (at + 1).min(last), last][which];
                    Some(list[to].0)
                })
            })
        })
        .collect()
}

fn channel_row(item: ReadSignal<app_core::ChannelRow>, _index: ReadSignal<usize>) -> impl IntoElement {
    let id = item.get_untracked().id;
    let row = move || model().channels.into_iter().find(|c| c.id == id);
    let to_selection = move |label: &str, op: app_core::SelectionOp| intent_entry(label, Intent::ChannelToSelection(id, op));
    let set_color = move |label: &str, (r, g, b): (f32, f32, f32)| {
        entry(label, move || {
            let a = row().map_or(0.5, |c| c.color.a);
            dispatch(Intent::SetChannelProps { channel: id, visible: None, color: Some(gimp_engine::Rgba { r, g, b, a }), show_masked: None });
        })
    };
    let attributes = vec![
        Entry::Field(
            "Opacity (%)",
            Rc::new(move || row().map_or(50.0, |c| (c.color.a as f64 * 100.0).round())),
            Rc::new(move |v| {
                if let Some(c) = row() {
                    dispatch(Intent::SetChannelProps { channel: id, visible: None, color: Some(gimp_engine::Rgba { a: (v / 100.0) as f32, ..c.color }), show_masked: None });
                }
            }),
            (0.0, 100.0),
        ),
        check_entry(
            "Color covers unselected areas",
            move || row().is_some_and(|c| c.show_masked),
            move || dispatch(Intent::SetChannelProps { channel: id, visible: None, color: None, show_masked: Some(!row().is_some_and(|c| c.show_masked)) }),
        ),
        Entry::Sep,
        check_entry("Lock pixels", move || row().is_some_and(|c| c.lock_pixels), move || {
            dispatch(Intent::SetChannelLock { channel: id, pixels: Some(!row().is_some_and(|c| c.lock_pixels)), position: None })
        }),
        check_entry("Lock position", move || row().is_some_and(|c| c.lock_position), move || {
            dispatch(Intent::SetChannelLock { channel: id, pixels: None, position: Some(!row().is_some_and(|c| c.lock_position)) })
        }),
        Entry::Sep,
        set_color("Black", (0.0, 0.0, 0.0)),
        set_color("White", (1.0, 1.0, 1.0)),
        set_color("Red", (1.0, 0.0, 0.0)),
        set_color("Green", (0.0, 1.0, 0.0)),
        set_color("Blue", (0.0, 0.0, 1.0)),
        set_color("Yellow", (1.0, 1.0, 0.0)),
    ];
    let entries = vec![
        to_selection("Channel to Selection", app_core::SelectionOp::Replace),
        to_selection("Add to Selection", app_core::SelectionOp::Add),
        to_selection("Subtract from Selection", app_core::SelectionOp::Subtract),
        to_selection("Intersect with Selection", app_core::SelectionOp::Intersect),
        Entry::Sep,
        Entry::Sub("Channel Attributes".into(), attributes),
        tag_entries(gimp_engine::command::TaggedItem::Channel(id), move || row().map_or(0, |c| c.color_tag)),
        intent_entry("Raise Channel", Intent::MoveChannel(id, -1)),
        intent_entry("Lower Channel", Intent::MoveChannel(id, 1)),
        intent_entry("Raise Channel to Top", Intent::MoveChannel(id, -100_000)),
        intent_entry("Lower Channel to Bottom", Intent::MoveChannel(id, 100_000)),
        Entry::Sub("Select".into(), list_steps(|to| {
            let ids: Vec<_> = model().channels.iter().map(|c| (c.id, c.active)).collect();
            if let Some(id) = to(&ids) {
                dispatch(Intent::SelectChannel(Some(id)));
            }
        })),
        intent_entry("Duplicate Channel", Intent::DuplicateChannel(id)),
        intent_entry("Delete Channel", Intent::DeleteChannel(id)),
    ];
    view()
        .drag_value(nsh_core::DragValue::new(DragChannel(id)))
        .flex_row()
        .items_center()
        .gap(px(PANEL_GAP))
        .px(px(PANEL_PAD))
        .h(px(LAYER_ROW_H))
        .bg(move || rgb(if item.get().active { SELECTED() } else { PANEL() }))
        .child(when(move || item.get().color_tag != 0, move || view().w(px(4.0)).h(px(36.0)).bg(move || rgb(color_tag(item.get().color_tag)))))
        .child(
            button()
                .accessibility_label("Channel visibility").tooltip(hint(|| "Channel visibility".into()))
                .text_color(rgb(TEXT()))
                .w(px(HIT))
                .h(px(PANEL_H))
                .flex_row()
                .items_center()
                .justify_center()
                .on_press(move || dispatch(Intent::SetChannelProps { channel: id, visible: Some(!item.get().visible), color: None, show_masked: None }))
                .child(when(move || item.get().visible, move || icon("eye", 16.0)))
                .child(when(move || !item.get().visible, move || icon("eye-off", 16.0))),
        )
        .child(
            nsh_core::element::input()
                .value(move || item.get().name)
                .placeholder(tr("Channel name"))
                .on_submit(move |name: &str| dispatch(Intent::RenameChannel(id, name.to_owned())))
                .on_focus(move || {
                    global::<ChooserOpen>().set(ChooserOpen(true));
                    dispatch(Intent::SelectChannel(Some(id)));
                })
                .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
                .flex_1()
                .h(px(PANEL_H))
                .px_2()
                .rounded(px(RADIUS))
                .bg(rgb(BTN()))
                .border_1()
                .border_color(rgb(BORDER()))
                .text_color(rgb(TEXT())),
        )
        .child(native_dropdown(
            button().accessibility_label("Channel menu").tooltip(hint(|| "Channel menu".into())).w(px(HIT)).h(px(PANEL_H)).flex_row().items_center().justify_center().bg(rgb(BTN())).child(icon("chevron", 16.0)),
            entries,
        ))
}

/// One path: the eye, its name (focusing it makes it the path the Paths tool edits; edit the name and press Enter to
/// rename) and a menu with Path to Selection, Fill Path, Stroke Path, Duplicate and Delete.
fn path_row(item: ReadSignal<app_core::PathRow>, _index: ReadSignal<usize>) -> impl IntoElement {
    let id = item.get_untracked().id;
    let to_selection = move |label: &str, op: app_core::SelectionOp| intent_entry(label, Intent::PathToSelection(id, op));
    let entries = vec![
        to_selection("Path to Selection", app_core::SelectionOp::Replace),
        to_selection("Add to Selection", app_core::SelectionOp::Add),
        to_selection("Subtract from Selection", app_core::SelectionOp::Subtract),
        to_selection("Intersect with Selection", app_core::SelectionOp::Intersect),
        Entry::Sep,
        intent_entry("Fill Path", Intent::FillPath(id)),
        entry("Stroke Path", move || dispatch(Intent::StrokePath(id, color_value("stroke", "width", 6.0) as u32, stroke_style()))),
        Entry::Sep,
        intent_entry("Raise Path", Intent::MovePath(id, -1)),
        intent_entry("Lower Path", Intent::MovePath(id, 1)),
        intent_entry("Raise Path to Top", Intent::MovePath(id, -100_000)),
        intent_entry("Lower Path to Bottom", Intent::MovePath(id, 100_000)),
        Entry::Sub("Select".into(), list_steps(|to| {
            let ids: Vec<_> = model().paths.iter().map(|p| (p.id, p.active)).collect();
            if let Some(id) = to(&ids) {
                dispatch(Intent::SelectPath(Some(id)));
            }
        })),
        Entry::Sub(
            "Lock".into(),
            {
                let lock = move |label: &str, which: u8| {
                    let state = move || model().paths.into_iter().find(|p| p.id == id).map_or(false, |p| [p.locks.strokes, p.locks.position, p.locks.visibility][which as usize]);
                    check_entry(label, state, move || {
                        let v = Some(!state());
                        let pick = |w: u8| if w == which { v } else { None };
                        dispatch(Intent::SetPathLock { path: id, strokes: pick(0), position: pick(1), visibility: pick(2) });
                    })
                };
                vec![lock("Lock strokes", 0), lock("Lock position", 1), lock("Lock visibility", 2)]
            },
        ),
        entry("Copy Path", move || copy_path(Some(id))),
        entry("Export Path…", move || export_paths(Some(id))),
        intent_entry("Duplicate Path", Intent::DuplicatePath(id)),
        intent_entry("Delete Path", Intent::DeletePath(id)),
        tag_entries(gimp_engine::command::TaggedItem::Path(id), move || model().paths.into_iter().find(|p| p.id == id).map_or(0, |p| p.color_tag)),
    ];
    view()
        .drag_value(nsh_core::DragValue::new(DragPath(id)))
        .flex_row()
        .items_center()
        .gap(px(PANEL_GAP))
        .px(px(PANEL_PAD))
        .h(px(LAYER_ROW_H))
        .bg(move || rgb(if item.get().active { SELECTED() } else { PANEL() }))
        .child(when(move || item.get().color_tag != 0, move || view().w(px(4.0)).h(px(36.0)).bg(move || rgb(color_tag(item.get().color_tag)))))
        .child(
            button()
                .accessibility_label("Path visibility").tooltip(hint(|| "Path visibility".into()))
                .text_color(rgb(TEXT()))
                .w(px(HIT))
                .h(px(PANEL_H))
                .flex_row()
                .items_center()
                .justify_center()
                .on_press(move || dispatch(Intent::SetPathVisible(id, !item.get().visible)))
                .child(when(move || item.get().visible, move || icon("eye", 16.0)))
                .child(when(move || !item.get().visible, move || icon("eye-off", 16.0))),
        )
        .child(
            nsh_core::element::input()
                .value(move || item.get().name)
                .placeholder(tr("Path name"))
                .on_submit(move |name: &str| dispatch(Intent::RenamePath(id, name.to_owned())))
                .on_focus(move || {
                    global::<ChooserOpen>().set(ChooserOpen(true));
                    dispatch(Intent::SelectPath(Some(id)));
                })
                .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
                .flex_1()
                .h(px(PANEL_H))
                .px_2()
                .rounded(px(RADIUS))
                .bg(rgb(BTN()))
                .border_1()
                .border_color(rgb(BORDER()))
                .text_color(rgb(TEXT())),
        )
        .child(native_dropdown(
            button().accessibility_label("Path menu").tooltip(hint(|| "Path menu".into())).w(px(HIT)).h(px(PANEL_H)).flex_row().items_center().justify_center().bg(rgb(BTN())).child(icon("chevron", 16.0)),
            entries,
        ))
}

/// The Paths section: shown while the document has paths, or when ticked in the Window menu.
fn paths_section() -> impl IntoElement {
    when(
        || !no_document() && (!model().paths.is_empty() || global::<Chrome>().get().paths),
        || {
            let buttons = || {
                panel::dock_bar()
                    .child(flat_button("plus", "New", || true, || dispatch(Intent::NewPath)))
                    .child(dock_more(vec![
                        entry("Paste", paste_path),
                        entry("Import…", import_paths),
                        entry("Export all…", || export_paths(None)),
                        entry("Merge visible", || dispatch(Intent::MergeVisiblePaths)),
                    ]))
            };
            view()
                .flex_col()
                .child(hairline())
                .child(section_header("Paths", 32))
                .child(when(|| !folded(32), move || view().flex_col().child(each(|| model().paths, |p: &app_core::PathRow| p.id.0, path_row)).child(buttons())))
        },
    )
}

/// The Channels section: shown while the document has custom channels, or when ticked in the Window menu.
fn channels_section() -> impl IntoElement {
    when(
        || !no_document() && (!model().channels.is_empty() || global::<Chrome>().get().channels),
        || {
            view()
                .flex_col()
                .child(hairline())
                .child(section_header("Channels", 4))
                .child(when(|| !folded(4), || {
                    view()
                        .flex_col()
                        .child(when(|| !session().pixel_type().0.is_gray(), component_rows))
                        .child(each(|| model().channels, |c: &app_core::ChannelRow| c.id.0, channel_row))
                        .child(panel::dock_bar().child(flat_button("plus", "New", || true, || dispatch(Intent::NewChannel))))
                }))
        },
    )
}

/// GIMP's channels dock lists the image's components: which are shown and which are painted on.
fn component_rows() -> impl IntoElement {
    let row = |label: &'static str, shown: bool| {
        let mut r = view().flex_row().items_center().gap(px(GAP)).child(view().w(px(56.0)).child(text(move || label).text_color(rgb(MUTED()))));
        for (i, name) in ["Red", "Green", "Blue", "Alpha"].into_iter().enumerate() {
            let on = move || {
                let c = model().components;
                if shown { c.visible[i] } else { c.active[i] }
            };
            r = r.child(toggle_chip(move || name[..1].to_owned(), on, move || {
                let mut c = model().components;
                let v = if shown { &mut c.visible[i] } else { &mut c.active[i] };
                *v = !*v;
                dispatch(Intent::SetComponents(c));
            }));
        }
        r
    };
    view().flex_col().gap(px(GAP)).px(px(PAD)).py(px(GAP)).child(row("Visible", true)).child(row("Edit", false))
}

/// Copy Path puts the path on the clipboard as SVG, as GIMP's paths dock does.
fn copy_path(path: Option<gimp_engine::PathId>) {
    match session().export_paths(path) {
        Ok(svg) => {
            let _ = set_clipboard_text(svg);
        }
        Err(e) => global::<FileStatus>().set(FileStatus(format!("Copy failed: {e}"))),
    }
}

fn paste_path() {
    spawn_detached(async move {
        let text = clipboard_text().await;
        dispatch(Intent::ImportPaths(text.to_string()));
    });
}

fn import_paths() {
    spawn_detached(async move {
        let picked = FileDialog::new().title(tr("Import Paths")).button_label(tr("Import")).filter(FileFilter::new(tr("SVG image"), ["svg"])).open_file().await;
        match picked {
            Ok(Some(path)) => match std::fs::read_to_string(&path) {
                Ok(svg) => dispatch(Intent::ImportPaths(svg)),
                Err(e) => global::<FileStatus>().set(FileStatus(format!("Import failed: {e}"))),
            },
            Ok(None) => {}
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Import failed: {e}"))),
        }
    });
}

fn export_paths(path: Option<gimp_engine::PathId>) {
    spawn_detached(async move {
        let name = format!("{}.svg", model().doc_name);
        let picked = FileDialog::new().title(tr("Export Path")).button_label(tr("Export")).file_name(name).filter(FileFilter::new(tr("SVG image"), ["svg"])).save_file().await;
        let note = match picked {
            Ok(Some(file)) => match session().export_paths(path).map_err(|e| e.to_string()).and_then(|svg| std::fs::write(&file, svg).map_err(|e| e.to_string())) {
                Ok(()) => format!("Exported {}", file.display()),
                Err(e) => format!("Export failed: {e}"),
            },
            Ok(None) => return,
            Err(e) => format!("Export failed: {e}"),
        };
        global::<FileStatus>().set(FileStatus(note));
    });
}

/// The panels under Layers in their default order, by the bit that folds them.
const SIDE_SECTIONS: [u32; 24] = [4, 32, 512, 65536, 32768, 1024, 2048, 4096, 262144, 524288, 8192, 131072, 64, 16384, 1048576, 2097152, 4194304, 8388608, 33554432, 16777216, 128, 256, 16, 8];

/// The order the user dragged them into (`panel-order`); panels it does not name keep their default place at the end.
fn panel_order() -> Vec<u32> {
    let _ = global::<ShortcutGen>().get();
    let mut order: Vec<u32> = prefs::get("panel-order").unwrap_or_default().split(',').filter_map(|b| b.parse().ok()).filter(|b| SIDE_SECTIONS.contains(b)).collect();
    order.dedup();
    let rest: Vec<u32> = SIDE_SECTIONS.into_iter().filter(|b| !order.contains(b)).collect();
    order.extend(rest);
    order
}

/// Moves the panel `from` to where `to` is (dragging a header onto another).
fn move_panel(from: u32, to: u32) {
    let mut order = panel_order();
    let (Some(a), Some(b)) = (order.iter().position(|&x| x == from), order.iter().position(|&x| x == to)) else { return };
    let moved = order.remove(a);
    order.insert(b, moved);
    set_preference("panel-order", &order.iter().map(u32::to_string).collect::<Vec<_>>().join(","));
}

#[derive(Clone, Copy)]
struct DragSection(u32);

fn side_section(bit: u32) -> impl IntoElement {
    match bit {
        4 => view().flex_col().child(channels_section()),
        32 => view().flex_col().child(paths_section()),
        512 => view().flex_col().child(when(|| global::<Chrome>().get().selection_editor, selection_editor_section)),
        65536 => view().flex_col().child(when(|| global::<Chrome>().get().colormap, colormap_section)),
        32768 => view().flex_col().child(when(|| global::<Chrome>().get().brushes, brushes_section)),
        1024 => view().flex_col().child(when(|| global::<Chrome>().get().gradients, gradients_section)),
        2048 => view().flex_col().child(when(|| global::<Chrome>().get().palettes, palettes_section)),
        4096 => view().flex_col().child(when(|| global::<Chrome>().get().patterns, patterns_section)),
        262144 => view().flex_col().child(when(|| global::<Chrome>().get().dynamics, || view().flex_col().child(choice_section("Dynamics", 262144, paint::PAINTBRUSH, "dynamics")).child(saved_dynamics()))),
        524288 => view().flex_col().child(when(|| global::<Chrome>().get().mypaint_brushes, || view().flex_col().child(choice_section("MyPaint Brushes", 524288, mypaint_tool::MYPAINT, "brush")).child(mypaint_buttons()))),
        8192 => view().flex_col().child(when(|| global::<Chrome>().get().fonts, fonts_section)),
        131072 => view().flex_col().child(when(|| global::<Chrome>().get().presets, presets_section)),
        64 => view().flex_col().child(when(|| global::<Chrome>().get().navigation, navigation_section)),
        16384 => view().flex_col().child(when(|| global::<Chrome>().get().images, images_section)),
        1048576 => view().flex_col().child(when(|| global::<Chrome>().get().document_history, document_history_section)),
        2097152 => view().flex_col().child(when(|| global::<Chrome>().get().buffers, buffers_section)),
        4194304 => view().flex_col().child(when(|| global::<Chrome>().get().templates, templates_section)),
        8388608 => view().flex_col().child(when(|| global::<Chrome>().get().error_console, error_console_section)),
        33554432 => view().flex_col().child(when(|| global::<Chrome>().get().dashboard, dashboard_section)),
        16777216 => view().flex_col().child(when(|| global::<Chrome>().get().device_status, device_status_section)),
        128 => view().flex_col().child(when(|| global::<Chrome>().get().pointer, pointer_section)),
        256 => view().flex_col().child(when(|| global::<Chrome>().get().sample_points, sample_points_section)),
        16 => view().flex_col().child(when(|| global::<Chrome>().get().histogram, histogram_section)),
        8 => view().flex_col().child(when(|| global::<Chrome>().get().undo_history, history_section)),
        _ => view(),
    }
}

fn section_header(label: &'static str, bit: u32) -> impl IntoElement {
    // 按鈕本身不能拖,拖放掛在外層。
    view()
        .w_full()
        .drag_value(nsh_core::DragValue::new(DragSection(bit)))
        .can_drop(|v: &nsh_core::DragValue| v.downcast_ref::<DragSection>().is_some())
        .on_drop(move |e: &nsh_core::DragEvent| {
            if let Some(&DragSection(from)) = e.value.downcast_ref::<DragSection>() {
                move_panel(from, bit);
            }
        })
        .child(button()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(PANEL_PAD))
        .h(px(PANEL_H))
        .w_full()
        .bg(rgb(BTN()))
        .border_b_1()
        .border_color(rgb(BORDER()))
        .text_color(rgb(TEXT()))
        .on_press(move || global::<Folded>().set(Folded(global::<Folded>().get().0 ^ bit)))
        .child(text(move || label).font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT())))
        .child(
            view()
                .text_color(rgb(MUTED()))
                .child(when(move || !folded(bit), || icon("chevron", 16.0)))
                .child(when(move || folded(bit), || icon("chevron-right", 16.0))),
        ))
}

fn hairline() -> impl IntoElement {
    view().h(px(1.0)).bg(rgb(BORDER()))
}

/// Exports the flattened image (PNG, JPEG, WebP, BMP, TIFF, GIF, PSD or PSB, by extension) to a file picked in the system dialog.
fn export_image() {
    if workspace().is_empty() {
        return;
    }
    spawn_detached(async move {
        // 上次匯出的格式(GIMP 的匯出對話框也記得)。
        let extension = prefs::get("export-extension").unwrap_or_else(|| "png".into());
        let name = format!("{}.{extension}", model().doc_name);
        let mut dialog = FileDialog::new()
            .title(tr("Export Image"))
            .button_label(tr("Export"))
            .file_name(name);
        for f in app_core::file_formats().into_iter().filter(|f| f.can_write && !f.native) {
            dialog = dialog.filter(FileFilter::new(tr(&f.label), f.extensions.iter().map(String::as_str)));
        }
        let picked = dialog
            .save_file()
            .await;
        let note = match picked {
            Ok(Some(path)) if is_xcf(&path) => return global::<Mismatch>().set(Mismatch(Some(false))),
            Ok(Some(path)) => {
                prefs::set("export-extension", path.extension().and_then(|e| e.to_str()));
                if export_kind(&path).is_some() {
                    global::<ExportChoices>().set(saved_export_choices());
                    global::<ExportAsk>().set(ExportAsk(Some(path)));
                    return;
                }
                export_to(path, vec![]);
                return;
            }
            Ok(None) => return,
            Err(e) => format!("Export failed: {e}"),
        };
        global::<FileStatus>().set(FileStatus(note));
    });
}

fn export_to(path: std::path::PathBuf, options: Vec<(String, gimp_engine::Value)>) {
    let note = match session().export_with(path.clone(), options) {
        Ok(()) => format!("Exported {}", path.display()),
        Err(e) => format!("Export failed: {e}"),
    };
    global::<FileStatus>().set(FileStatus(note));
}

/// The formats that have something to ask before writing.
#[derive(Clone, Copy, PartialEq)]
enum ExportKind {
    Png,
    Jpeg,
    Webp,
    Tiff,
    /// PSD and PSB.
    Psd,
    Gif,
    Bmp,
    Dds,
    Pdf,
    Heif,
}

fn export_kind(path: &std::path::Path) -> Option<ExportKind> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some(ExportKind::Png),
        "jpg" | "jpeg" | "jpe" => Some(ExportKind::Jpeg),
        "webp" => Some(ExportKind::Webp),
        "tif" | "tiff" => Some(ExportKind::Tiff),
        "psd" | "psb" => Some(ExportKind::Psd),
        "gif" => Some(ExportKind::Gif),
        "dds" => Some(ExportKind::Dds),
        "pdf" => Some(ExportKind::Pdf),
        "avif" | "heic" | "heif" => Some(ExportKind::Heif),
        "bmp" => Some(ExportKind::Bmp),
        _ => None,
    }
}

impl ExportKind {
    /// Of the metadata the document has, what this format writes: (Exif, XMP, IPTC).
    fn metadata(self, (exif, xmp, iptc): (bool, bool, bool)) -> (bool, bool, bool) {
        let writes_exif = matches!(self, ExportKind::Png | ExportKind::Jpeg | ExportKind::Webp | ExportKind::Tiff);
        (exif && writes_exif, xmp && writes_exif, iptc && matches!(self, ExportKind::Jpeg | ExportKind::Tiff))
    }
}

/// The file the export options dialog is about to write.
#[derive(Clone, Default, PartialEq)]
struct ExportAsk(Option<std::path::PathBuf>);

/// The options as last used (GIMP's defaults at first).
#[derive(Clone, PartialEq)]
struct ExportChoices {
    quality: f64,
    lossless: bool,
    animation: bool,
    forever: bool,
    delay: f64,
    dispose: &'static str,
    force_delay: bool,
    force_dispose: bool,
    compression: &'static str,
    bigtiff: bool,
    progressive: bool,
    optimize: bool,
    subsampling: &'static str,
    cmyk: bool,
    interlace: bool,
    /// Empty = the format GIMP picks for the image (24 or 32 bits).
    rgb_format: &'static str,
    rle: bool,
    color_space: bool,
    exif: bool,
    xmp: bool,
    iptc: bool,
    comment: bool,
    profile: bool,
    png_level: f64,
    bkgd: bool,
    phys: bool,
    time: bool,
    /// PNG 的 `save-transparent`:保留完全透明像素的顏色。
    keep_transparent: bool,
    optimize_palette: bool,
    png_format: &'static str,
    smoothing: f64,
    use_restart: bool,
    restart: f64,
    save_layers: bool,
    crop_layers: bool,
    tiff_transparent: bool,
    repeats: f64,
    preset: &'static str,
    alpha_quality: f64,
    sharp_yuv: bool,
    minimize: bool,
    keyframe: f64,
    webp_delay: f64,
    dds_compression: &'static str,
    mipmaps: bool,
    layers_as_pages: bool,
    reverse_order: bool,
    ignore_hidden: bool,
    apply_masks: bool,
    fill_background: bool,
    heif_quality: f64,
}

impl Default for ExportChoices {
    fn default() -> Self {
        ExportChoices { quality: 90.0, lossless: false, animation: false, forever: true, delay: 100.0, dispose: "unspecified", force_delay: false, force_dispose: false, compression: "none", bigtiff: false, progressive: true, optimize: true, subsampling: "sub-sampling-1x1", cmyk: false, interlace: false, rgb_format: "", rle: false, color_space: true, exif: true, xmp: true, iptc: true, comment: true, profile: true, png_level: 9.0, bkgd: true, phys: true, time: true, keep_transparent: false, optimize_palette: false, png_format: "auto", smoothing: 0.0, use_restart: false, restart: 16.0, save_layers: true, crop_layers: true, tiff_transparent: true, repeats: 0.0, preset: "default", alpha_quality: 100.0, sharp_yuv: false, minimize: true, keyframe: 50.0, webp_delay: 200.0, dds_compression: "none", mipmaps: false, layers_as_pages: false, reverse_order: false, ignore_hidden: true, apply_masks: true, fill_background: true, heif_quality: 50.0 }
    }
}

/// 匯出對話框記住的項目:名稱與讀寫(跨次啟動,存在偏好設定的 `export` 一行)。
macro_rules! export_fields {
    ($($field:ident: $kind:ident),*) => {
        fn saved_export_choices() -> ExportChoices {
            let mut c = ExportChoices::default();
            for pair in prefs::get("export").unwrap_or_default().split(';') {
                let Some((name, value)) = pair.split_once('=') else { continue };
                $(if name == stringify!($field) { export_fields!(@read $kind, c.$field, value); })*
            }
            // Preferences > Import & Export decides the metadata choices of each new export.
            for (key, choice) in [("export-default-exif", &mut c.exif), ("export-default-xmp", &mut c.xmp), ("export-default-iptc", &mut c.iptc), ("export-default-profile", &mut c.profile)] {
                if let Some(v) = prefs::get(key) {
                    *choice = v == "true";
                }
            }
            c
        }

        fn remember_export_choices(c: &ExportChoices) {
            let line = [$(format!("{}={}", stringify!($field), c.$field)),*].join(";");
            prefs::set("export", Some(&line));
        }
    };
    (@read value, $to:expr, $from:ident) => { if let Ok(v) = $from.parse() { $to = v; } };
    (@read choice, $to:expr, $from:ident) => { if let Some(v) = EXPORT_WORDS.iter().find(|w| **w == $from) { $to = v; } };
}

/// 文字選項可能的值。
const EXPORT_WORDS: [&str; 41] = ["", "unspecified", "combine", "replace", "none", "lzw", "packbits", "adobe_deflate", "jpeg", "ccittfax3", "ccittfax4", "sub-sampling-1x1", "sub-sampling-2x1", "sub-sampling-1x2", "sub-sampling-2x2", "rgb-565", "rgba-5551", "rgb-555", "rgb-888", "rgba-8888", "rgbx-8888", "auto", "rgb8", "gray8", "rgba8", "graya8", "rgb16", "gray16", "rgba16", "graya16", "default", "picture", "photo", "drawing", "icon", "text", "bc1", "bc2", "bc3", "bc4", "bc5"];

export_fields!(quality: value, lossless: value, animation: value, forever: value, delay: value, dispose: choice, force_delay: value, force_dispose: value, compression: choice, bigtiff: value, progressive: value, optimize: value, subsampling: choice, cmyk: value, interlace: value, rgb_format: choice, rle: value, color_space: value, exif: value, xmp: value, iptc: value, comment: value, profile: value, png_level: value, bkgd: value, phys: value, time: value, keep_transparent: value, optimize_palette: value, png_format: choice, smoothing: value, use_restart: value, restart: value, save_layers: value, crop_layers: value, tiff_transparent: value, repeats: value, preset: choice, alpha_quality: value, sharp_yuv: value, minimize: value, keyframe: value, webp_delay: value, dds_compression: choice, mipmaps: value, layers_as_pages: value, reverse_order: value, ignore_hidden: value, apply_masks: value, fill_background: value, heif_quality: value);

impl ExportChoices {
    fn metadata(&self) -> Vec<(String, gimp_engine::Value)> {
        [("include-exif", self.exif), ("include-xmp", self.xmp), ("include-iptc", self.iptc), ("include-comment", self.comment), ("include-color-profile", self.profile)].map(|(k, v)| (k.to_owned(), gimp_engine::Value::Bool(v))).into()
    }

    fn options(&self, kind: ExportKind) -> Vec<(String, gimp_engine::Value)> {
        use gimp_engine::Value as V;
        let list: Vec<(&str, V)> = match kind {
            ExportKind::Png => vec![
                ("interlaced", V::Bool(self.interlace)),
                ("compression", V::Int(self.png_level as i64)),
                ("bkgd", V::Bool(self.bkgd)),
                ("phys", V::Bool(self.phys)),
                ("time", V::Bool(self.time)),
                ("save-transparent", V::Bool(self.keep_transparent)),
                ("optimize-palette", V::Bool(self.optimize_palette)),
                ("format", V::String(self.png_format.into())),
            ],
            // The JPEG writer takes 0–1, WebP 0–100.
            ExportKind::Jpeg => vec![
                ("quality", V::Float(self.quality / 100.0)),
                ("progressive", V::Bool(self.progressive)),
                ("optimize", V::Bool(self.optimize)),
                ("sub-sampling", V::String(self.subsampling.into())),
                ("smoothing", V::Float(self.smoothing / 100.0)),
                ("use-restart", V::Bool(self.use_restart)),
                ("restart", V::Int(self.restart as i64)),
                ("cmyk", V::Bool(self.cmyk)),
            ],
            ExportKind::Webp => vec![
                ("quality", V::Float(self.quality)),
                ("lossless", V::Bool(self.lossless)),
                ("preset", V::String(self.preset.into())),
                ("alpha-quality", V::Float(self.alpha_quality)),
                ("use-sharp-yuv", V::Bool(self.sharp_yuv)),
                ("animation", V::Bool(self.animation)),
                ("animation-loop", V::Bool(self.forever)),
                ("minimize-size", V::Bool(self.minimize)),
                ("keyframe-distance", V::Int(self.keyframe as i64)),
                ("default-delay", V::Int(self.webp_delay as i64)),
                ("force-delay", V::Bool(self.force_delay)),
            ],
            ExportKind::Tiff => vec![("compression", V::String(self.compression.into())), ("bigtiff", V::Bool(self.bigtiff)), ("cmyk", V::Bool(self.cmyk)), ("save-layers", V::Bool(self.save_layers)), ("crop-layers", V::Bool(self.crop_layers)), ("save-transparent-pixels", V::Bool(self.tiff_transparent))],
            ExportKind::Psd => vec![("cmyk", V::Bool(self.cmyk))],
            ExportKind::Heif => vec![("quality", V::Float(self.heif_quality))],
            ExportKind::Pdf => vec![("layers-as-pages", V::Bool(self.layers_as_pages)), ("reverse-order", V::Bool(self.reverse_order)), ("ignore-hidden", V::Bool(self.ignore_hidden)), ("apply-masks", V::Bool(self.apply_masks)), ("fill-background-color", V::Bool(self.fill_background))],
            ExportKind::Dds => vec![("compression-format", V::String(self.dds_compression.into())), ("mipmaps", V::String(if self.mipmaps { "generate" } else { "none" }.into()))],
            ExportKind::Bmp => {
                let mut list = vec![("use-rle", V::Bool(self.rle)), ("write-color-space", V::Bool(self.color_space))];
                if !self.rgb_format.is_empty() {
                    list.push(("rgb-format", V::String(self.rgb_format.into())));
                }
                list
            }
            ExportKind::Gif => vec![
                ("interlace", V::Bool(self.interlace)),
                ("as-animation", V::Bool(self.animation)),
                ("loop", V::Bool(self.forever)),
                ("number-of-repeats", V::Int(self.repeats as i64)),
                ("default-delay", V::Int(self.delay as i64)),
                ("default-dispose", V::String(self.dispose.into())),
                ("force-delay", V::Bool(self.force_delay)),
                ("force-dispose", V::Bool(self.force_dispose)),
            ],
        };
        list.into_iter().map(|(k, v)| (k.to_owned(), v)).chain(self.metadata()).collect()
    }
}

/// A slider bound to one of the export choices.
fn export_value(label: &'static str, range: (f64, f64), get: fn(&ExportChoices) -> f64, set: fn(&mut ExportChoices, f64)) -> impl IntoElement {
    value_field(label, "", move || get(&global::<ExportChoices>().get()), range, range.1, move |v| {
        let mut c = global::<ExportChoices>().get_untracked();
        set(&mut c, v.round());
        global::<ExportChoices>().set(c);
    })
}

/// WebP: the encoder settings and, with several layers, the animation settings.
fn webp_export_options<P: ParentElement>(p: P) -> P {
    let lossy = || !global::<ExportChoices>().get().lossless;
    let animated = || model().layers.len() > 1 && global::<ExportChoices>().get().animation;
    p.child(when(lossy, || {
        let mut row = radio_row();
        for (label, value) in [("Default", "default"), ("Picture", "picture"), ("Photo", "photo"), ("Drawing", "drawing"), ("Icon", "icon"), ("Text", "text")] {
            row = row.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().preset == value, move || {
                global::<ExportChoices>().set(ExportChoices { preset: value, ..global::<ExportChoices>().get_untracked() })
            }));
        }
        view()
            .flex_col()
            .gap(px(GAP))
            .child(row)
            .child(export_value("Alpha quality", (0.0, 100.0), |c| c.alpha_quality, |c, v| c.alpha_quality = v))
            .child(export_switch("Use sharp YUV conversion", |c| c.sharp_yuv, |c| c.sharp_yuv = !c.sharp_yuv))
    }))
    .child(when(|| model().layers.len() > 1, || export_switch("As animation", |c| c.animation, |c| c.animation = !c.animation)))
    .child(when(animated, || {
        view()
            .flex_col()
            .gap(px(GAP))
            .child(export_switch("Loop forever", |c| c.forever, |c| c.forever = !c.forever))
            .child(export_switch("Minimize output size", |c| c.minimize, |c| c.minimize = !c.minimize))
            .child(when(|| !global::<ExportChoices>().get().minimize, || export_value("Keyframe distance", (0.0, 1000.0), |c| c.keyframe, |c, v| c.keyframe = v)))
            .child(export_value("Delay between frames (ms)", (0.0, 10000.0), |c| c.webp_delay, |c, v| c.webp_delay = v))
            .child(export_switch("Use delay for all frames", |c| c.force_delay, |c| c.force_delay = !c.force_delay))
    }))
}

fn export_switch(label: &'static str, get: fn(&ExportChoices) -> bool, flip: fn(&mut ExportChoices)) -> impl IntoElement {
    check_box(move || label.into(), move || get(&global::<ExportChoices>().get()), move || {
        let mut c = global::<ExportChoices>().get_untracked();
        flip(&mut c);
        global::<ExportChoices>().set(c);
    })
}

fn export_panel(kind: ExportKind) -> View {
    let quality = || {
        value_field("Quality", "", || global::<ExportChoices>().get().quality, (0.0, 100.0), 100.0, |quality| {
            global::<ExportChoices>().set(ExportChoices { quality, ..global::<ExportChoices>().get_untracked() })
        })
    };
    let mut p = panel().min_w(px(DIALOG_W)).child(heading(|| "Export Options".into()));
    p = match kind {
        ExportKind::Png => {
            let mut row = radio_row().flex_wrap();
            for (label, value) in [("Automatic", "auto"), ("RGB 8", "rgb8"), ("Gray 8", "gray8"), ("RGBA 8", "rgba8"), ("GrayA 8", "graya8"), ("RGB 16", "rgb16"), ("Gray 16", "gray16"), ("RGBA 16", "rgba16"), ("GrayA 16", "graya16")] {
                row = row.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().png_format == value, move || {
                    global::<ExportChoices>().set(ExportChoices { png_format: value, ..global::<ExportChoices>().get_untracked() })
                }));
            }
            p.child(value_field("Compression level", "", || global::<ExportChoices>().get().png_level, (0.0, 9.0), 9.0, |v| {
                global::<ExportChoices>().set(ExportChoices { png_level: v.round().clamp(0.0, 9.0), ..global::<ExportChoices>().get_untracked() })
            }))
            .child(text(|| "Pixel format".to_owned()).text_color(rgb(MUTED())))
            .child(row)
            .child(export_switch("Interlacing (Adam7)", |c| c.interlace, |c| c.interlace = !c.interlace))
            .child(export_switch("Save background color", |c| c.bkgd, |c| c.bkgd = !c.bkgd))
            .child(export_switch("Save resolution", |c| c.phys, |c| c.phys = !c.phys))
            .child(export_switch("Save creation time", |c| c.time, |c| c.time = !c.time))
            .child(export_switch("Save color values from transparent pixels", |c| c.keep_transparent, |c| c.keep_transparent = !c.keep_transparent))
            .child(export_switch("Optimize palette", |c| c.optimize_palette, |c| c.optimize_palette = !c.optimize_palette))
        }
        ExportKind::Jpeg => {
            let mut row = radio_row();
            for (label, value) in [("4:4:4", "sub-sampling-1x1"), ("4:2:2", "sub-sampling-2x1"), ("4:4:0", "sub-sampling-1x2"), ("4:2:0", "sub-sampling-2x2")] {
                row = row.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().subsampling == value, move || {
                    global::<ExportChoices>().set(ExportChoices { subsampling: value, ..global::<ExportChoices>().get_untracked() })
                }));
            }
            p.child(quality())
                .child(text(|| "Subsampling".to_owned()).text_color(rgb(MUTED())))
                .child(row)
                .child(export_switch("Progressive", |c| c.progressive, |c| c.progressive = !c.progressive))
                .child(export_switch("Optimize", |c| c.optimize, |c| c.optimize = !c.optimize))
                .child(value_field("Smoothing", "%", || global::<ExportChoices>().get().smoothing, (0.0, 100.0), 100.0, |smoothing| {
                    global::<ExportChoices>().set(ExportChoices { smoothing, ..global::<ExportChoices>().get_untracked() })
                }))
                .child(export_switch("Use restart markers", |c| c.use_restart, |c| c.use_restart = !c.use_restart))
                .child(when(|| global::<ExportChoices>().get().use_restart, || value_field("Restart interval (MCU rows)", "", || global::<ExportChoices>().get().restart, (1.0, 64.0), 64.0, |restart| {
                    global::<ExportChoices>().set(ExportChoices { restart: restart.round(), ..global::<ExportChoices>().get_untracked() })
                })))
                .child(export_switch("CMYK", |c| c.cmyk, |c| c.cmyk = !c.cmyk))
        }
        ExportKind::Webp => webp_export_options(p.child(export_switch("Lossless", |c| c.lossless, |c| c.lossless = !c.lossless)).child(quality())),
        ExportKind::Tiff => {
            let mut row = radio_row();
            for (label, value) in [("None", "none"), ("LZW", "lzw"), ("Pack Bits", "packbits"), ("Deflate", "adobe_deflate"), ("JPEG", "jpeg"), ("CCITT Group 3", "ccittfax3"), ("CCITT Group 4", "ccittfax4")] {
                row = row.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().compression == value, move || {
                    global::<ExportChoices>().set(ExportChoices { compression: value, ..global::<ExportChoices>().get_untracked() })
                }));
            }
            p.child(text(|| "Compression".to_owned()).text_color(rgb(MUTED()))).child(row).child(export_switch("BigTIFF", |c| c.bigtiff, |c| c.bigtiff = !c.bigtiff)).child(export_switch("CMYK", |c| c.cmyk, |c| c.cmyk = !c.cmyk))
                .child(when(|| model().layers.len() > 1, || export_switch("Save layers", |c| c.save_layers, |c| c.save_layers = !c.save_layers)))
                .child(when(|| model().layers.len() > 1 && global::<ExportChoices>().get().save_layers, || export_switch("Crop layers", |c| c.crop_layers, |c| c.crop_layers = !c.crop_layers)))
                .child(export_switch("Save color values from transparent pixels", |c| c.tiff_transparent, |c| c.tiff_transparent = !c.tiff_transparent))
        }
        ExportKind::Psd => p.child(export_switch("CMYK", |c| c.cmyk, |c| c.cmyk = !c.cmyk)),
        ExportKind::Heif => p.child(value_field("Quality", "", || global::<ExportChoices>().get().heif_quality, (0.0, 100.0), 100.0, |heif_quality| {
            global::<ExportChoices>().set(ExportChoices { heif_quality, ..global::<ExportChoices>().get_untracked() })
        })),
        ExportKind::Pdf => p
            .child(export_switch("Layers as pages", |c| c.layers_as_pages, |c| c.layers_as_pages = !c.layers_as_pages))
            .child(export_switch("Reverse order", |c| c.reverse_order, |c| c.reverse_order = !c.reverse_order))
            .child(export_switch("Omit hidden layers", |c| c.ignore_hidden, |c| c.ignore_hidden = !c.ignore_hidden))
            .child(export_switch("Apply layer masks", |c| c.apply_masks, |c| c.apply_masks = !c.apply_masks))
            .child(export_switch("Fill transparent areas with white", |c| c.fill_background, |c| c.fill_background = !c.fill_background)),
        ExportKind::Dds => {
            let mut row = radio_row();
            for (label, value) in [("None", "none"), ("BC1 / DXT1", "bc1"), ("BC2 / DXT3", "bc2"), ("BC3 / DXT5", "bc3"), ("BC4 / ATI1", "bc4"), ("BC5 / ATI2", "bc5")] {
                row = row.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().dds_compression == value, move || {
                    global::<ExportChoices>().set(ExportChoices { dds_compression: value, ..global::<ExportChoices>().get_untracked() })
                }));
            }
            p.child(text(|| "Compression".to_owned()).text_color(rgb(MUTED()))).child(row).child(export_switch("Generate mipmaps", |c| c.mipmaps, |c| c.mipmaps = !c.mipmaps))
        }
        ExportKind::Bmp => {
            let mut row = radio_row();
            for (label, value) in [("Automatic", ""), ("RGB 565", "rgb-565"), ("RGBA 5551", "rgba-5551"), ("RGB 555", "rgb-555"), ("RGB 888", "rgb-888"), ("RGBA 8888", "rgba-8888"), ("RGBX 8888", "rgbx-8888")] {
                row = row.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().rgb_format == value, move || {
                    global::<ExportChoices>().set(ExportChoices { rgb_format: value, ..global::<ExportChoices>().get_untracked() })
                }));
            }
            p.child(text(|| "Pixel format".to_owned()).text_color(rgb(MUTED())))
                .child(row)
                .child(export_switch("Run-length encoding", |c| c.rle, |c| c.rle = !c.rle))
                .child(export_switch("Write color space information", |c| c.color_space, |c| c.color_space = !c.color_space))
        }
        ExportKind::Gif => p.child(export_switch("Interlace", |c| c.interlace, |c| c.interlace = !c.interlace)).child(when(
            || model().layers.len() > 1,
            || export_switch("As animation", |c| c.animation, |c| c.animation = !c.animation),
        )).child(when(
            || model().layers.len() > 1 && global::<ExportChoices>().get().animation,
            || {
                let mut dispose = radio_row();
                for (label, value) in [("I don't care", "unspecified"), ("Combine", "combine"), ("Replace", "replace")] {
                    dispose = dispose.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().dispose == value, move || {
                        global::<ExportChoices>().set(ExportChoices { dispose: value, ..global::<ExportChoices>().get_untracked() })
                    }));
                }
                let delay = number_field(FIELD_L, || Some(global::<ExportChoices>().get().delay), Some(0.0), None, |delay| {
                    global::<ExportChoices>().set(ExportChoices { delay, ..global::<ExportChoices>().get_untracked() })
                });
                view()
                    .flex_col()
                    .gap(px(GAP))
                    .child(export_switch("Loop forever", |c| c.forever, |c| c.forever = !c.forever))
                    .child(when(|| !global::<ExportChoices>().get().forever, || value_field("Number of repeats", "", || global::<ExportChoices>().get().repeats, (0.0, 1000.0), 1000.0, |repeats| {
                        global::<ExportChoices>().set(ExportChoices { repeats: repeats.round(), ..global::<ExportChoices>().get_untracked() })
                    })))
                    .child(view().flex_row().items_center().gap(px(GAP)).child(text(|| "Delay (ms)".to_owned()).text_color(rgb(MUTED()))).child(delay))
                    .child(export_switch("Use this delay for all frames", |c| c.force_delay, |c| c.force_delay = !c.force_delay))
                    .child(text(|| "Frame disposal".to_owned()).text_color(rgb(MUTED())))
                    .child(dispose)
                    .child(export_switch("Use this disposal for all frames", |c| c.force_dispose, |c| c.force_dispose = !c.force_dispose))
            },
        )),
    };
    p = p.child(export_switch("Include comment", |c| c.comment, |c| c.comment = !c.comment)).child(export_switch("Include color profile", |c| c.profile, |c| c.profile = !c.profile));
    let (exif, xmp, iptc) = kind.metadata(session().metadata_kinds());
    if exif {
        p = p.child(export_switch("Include Exif", |c| c.exif, |c| c.exif = !c.exif));
    }
    if xmp {
        p = p.child(export_switch("Include XMP", |c| c.xmp, |c| c.xmp = !c.xmp));
    }
    if iptc {
        p = p.child(export_switch("Include IPTC", |c| c.iptc, |c| c.iptc = !c.iptc));
    }
    p.child(
        view()
            .flex_row()
            .justify_end()
            .gap(px(GAP))
            .child(chip(|| "Cancel".into(), || false, || global::<ExportAsk>().set(ExportAsk(None))))
            .child(primary_chip(|| "Export".into(), move || {
                if let Some(path) = global::<ExportAsk>().get_untracked().0 {
                    let choices = global::<ExportChoices>().get_untracked();
                    remember_export_choices(&choices);
                    export_to(path, choices.options(kind));
                }
                global::<ExportAsk>().set(ExportAsk(None));
            })),
    )
}

fn export_dialog() -> impl IntoElement {
    let shown = || global::<ExportAsk>().get().0.is_some();
    let content = view().child(when(shown, || match global::<ExportAsk>().get_untracked().0.as_deref().and_then(export_kind) {
        Some(kind) => export_panel(kind),
        None => view(),
    }));
    placed_overlay(false, shown, "Export Options", || global::<ExportAsk>().set(ExportAsk(None)), content)
}

/// File > Save: writes the XCF the document lives in, or asks where when it has none yet.
fn save_xcf() {
    if workspace().is_empty() {
        return;
    }
    match model().file {
        Some(path) => start_save(path.into()),
        None => save_xcf_as(),
    }
}

/// Saves in a background task; the outcome ("Saved" or the error) shows as the session's message, so an older file note
/// must not cover it.
fn start_save(path: std::path::PathBuf) {
    global::<FileStatus>().set(FileStatus(String::new()));
    session().save(path);
}

fn save_xcf_as() {
    if workspace().is_empty() {
        return;
    }
    spawn_detached(async move {
        let picked = FileDialog::new()
            .title(tr("Save as XCF"))
            .button_label(tr("Save"))
            .file_name(format!("{}.xcf", model().doc_name))
            .filter(FileFilter::new(tr("GIMP image"), ["xcf", "gz", "bz2", "xz", "xcfgz", "xcfbz2", "xcfxz"]))
            .save_file()
            .await;
        match picked {
            Ok(Some(mut path)) => {
                if path.extension().is_none() {
                    path.set_extension("xcf");
                }
                if !is_xcf(&path) {
                    global::<CloseAfterSave>().set(CloseAfterSave(None));
                    return global::<Mismatch>().set(Mismatch(Some(true)));
                }
                start_save(path);
            }
            // 取消選檔:「Save and close」也一起取消。
            Ok(None) => global::<CloseAfterSave>().set(CloseAfterSave(None)),
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Save failed: {e}"))),
        }
    });
}

/// A new tab with a blank document from the File > New fields.
/// Makes the document in the background and adds its tab when it is ready.
fn create_new() {
    let d = global::<NewDraft>().get();
    let size = (d.w.max(1.0) as u32, d.h.max(1.0) as u32);
    let bytes = size.0 as u64 * size.1 as u64 * d.bytes_per_pixel();
    if bytes > NEW_IMAGE_MAX_BYTES {
        global::<FileStatus>().set(FileStatus("The image is too large".into()));
        global::<NewOpen>().set(NewOpen(false));
        return;
    }
    if bytes > (pref_value("max-new-image-size", NEW_IMAGE_CONFIRM_MB) as u64 * (1 << 20)) && !d.confirm {
        edit_new(|_| {});
        global::<NewDraft>().set(NewDraft { confirm: true, ..global::<NewDraft>().get() });
        return;
    }
    // The colours belong to the whole program in GIMP: the new document gets the current ones.
    let (fg, bg) = {
        let s = session();
        let h = s.host();
        (h.foreground(), h.background())
    };
    let color = d.fill.color(fg, bg);
    let pattern = (d.fill == app_core::new_image::Fill::Pattern).then(|| model().pattern.clone());
    let res = gimp_engine::Resolution { x: d.xres, y: d.yres };
    global::<NewOpen>().set(NewOpen(false));
    global::<FileStatus>().set(FileStatus("Creating image".into()));
    spawn_detached(async move {
        let made = blocking(move || {
            let s = Session::new_blank(size, res, d.unit, color, d.format(), d.color_space(), d.profile.map(|(_, bytes)| bytes));
            if let Some((_, bytes)) = d.simulation {
                s.dispatch(Intent::SetSimulation { profile: Some(bytes), intent: d.sim_intent, black_point_compensation: d.sim_bpc });
            }
            s.set_color(false, fg);
            s.set_color(true, bg);
            if let Some(name) = pattern {
                s.dispatch(Intent::SelectPattern(name.clone()));
                if let Err(e) = s.fill_new_with_pattern(&name) {
                    eprintln!("pattern fill failed: {e}");
                }
            }
            if !d.comment.is_empty() {
                if let Err(e) = s.set_new_comment(d.comment) {
                    eprintln!("comment failed: {e}");
                }
            }
            prepare_session(&s);
            s
        })
        .await;
        match made {
            Ok(s) => {
                workspace().add(s);
                global::<FileStatus>().set(FileStatus(String::new()));
            }
            Err(_) => global::<FileStatus>().set(FileStatus("Creating the image failed".into())),
        }
    });
}

/// Edit > Paste as New Image: the clipboard in a new tab.
fn paste_as_new_image() {
    match Session::from_clipboard() {
        Ok(s) => {
            prepare_session(&s);
            workspace().add(s);
        }
        Err(e) => global::<FileStatus>().set(FileStatus(format!("Paste failed: {e}"))),
    }
}

/// Image > Duplicate: a copy of the active document in a new tab.
fn duplicate_image() {
    match session().duplicate() {
        Ok(s) => {
            prepare_session(&s);
            workspace().add(s);
        }
        Err(e) => global::<FileStatus>().set(FileStatus(format!("Duplicate failed: {e}"))),
    }
}

/// Filters > Animation: the result opens in a new tab.
fn animation_filter(op: gimp_engine::command::AnimationOp) {
    match session().animation(op) {
        Ok(s) => {
            prepare_session(&s);
            workspace().add(s);
        }
        Err(e) => global::<FileStatus>().set(FileStatus(format!("Animation filter failed: {e}"))),
    }
}

/// Colors > Components > Decompose / Compose: the images go into new tabs.
fn open_images(label: &str, images: gimp_engine::Result<Vec<Session>>) {
    match images {
        Ok(images) => images.into_iter().for_each(|s| {
            prepare_session(&s);
            workspace().add(s);
        }),
        Err(e) => global::<FileStatus>().set(FileStatus(format!("{label} failed: {e}"))),
    }
}

const COLOR_MODELS: &[&str] = &["RGB", "RGBA", "Alpha", "HSV", "HSL", "CMYK", "LAB", "LCH", "YCbCr ITU R470", "YCbCr ITU R709"];

fn decompose_form() {
    use FieldKind::{Choice, Switch};
    open_form("Decompose", vec![field("Color model", Choice(COLOR_MODELS), 0.0), field("Decompose to layers", Switch, 1.0)], |v| {
        let Some(layer) = active_layer() else { return };
        open_images("Decompose", session().decompose(layer.id, v[0] as u32, v[1] != 0.0));
    });
}

fn compose_form() {
    open_form("Compose", vec![field("Color model", FieldKind::Choice(COLOR_MODELS), 0.0)], |v| {
        open_images("Compose", session().new_images(|doc| gimp_engine::Command::Compose { doc, kind: v[0] as u32 }));
    });
}

fn old_photo_form() {
    use FieldKind::{Number, Switch};
    open_form("Old Photo", vec![field("Defocus", Switch, 1.0), field("Border size", Number(0.0, 300.0), 20.0), field("Sepia", Switch, 1.0), field("Mottle", Switch, 0.0), field("Work on copy", Switch, 1.0)], |v| {
        run_script(Script::OldPhoto { defocus: v[0] != 0.0, border: v[1] as u32, sepia: v[2] != 0.0, mottle: v[3] != 0.0, copy: v[4] != 0.0 });
    });
}

fn sample_colorize_form() {
    use FieldKind::{Choice, Number, Switch};
    let fields = vec![
        field("Sample", Choice(&["Layer below", "Layer above", "Active gradient", "Reversed gradient"]), 0.0),
        field("Hold intensity", Switch, 1.0),
        field("Original intensity", Switch, 1.0),
        field("Use subcolors", Switch, 0.0),
        field("Smooth samples", Switch, 1.0),
        field("Input low", Number(0.0, 254.0), 0.0),
        field("Input high", Number(1.0, 255.0), 255.0),
        field("Gamma", Number(0.1, 10.0), 1.0),
        field("Output low", Number(0.0, 254.0), 0.0),
        field("Output high", Number(1.0, 255.0), 255.0),
    ];
    open_form("Sample Colorize", fields, |v| {
        use gimp_engine::Value::{Bool, Float, Int};
        let options = vec![
            ("hold-inten", Bool(v[1] != 0.0)),
            ("orig-inten", Bool(v[2] != 0.0)),
            ("rnd-subcolors", Bool(v[3] != 0.0)),
            ("guess-missing", Bool(v[4] != 0.0)),
            ("in-low", Int(v[5] as i64)),
            ("in-high", Int(v[6] as i64)),
            ("gamma", Float(v[7])),
            ("out-low", Int(v[8] as i64)),
            ("out-high", Int(v[9] as i64)),
        ];
        if let Err(e) = session().sample_colorize(v[0] as u32, options) {
            global::<FileStatus>().set(FileStatus(format!("Sample Colorize failed: {e}")));
        }
    });
}

fn smooth_palette_form() {
    use FieldKind::Number;
    open_form("Smooth Palette", vec![field("Width", Number(2.0, 16384.0), 256.0), field("Height", Number(2.0, 16384.0), 64.0), field("Search depth", Number(1.0, 1024.0), 50.0)], |v| {
        let Some(layer) = active_layer() else { return };
        open_images("Smooth Palette", session().new_images(|doc| gimp_engine::Command::SmoothPalette { doc, layer: layer.id, width: v[0] as u32, height: v[1] as u32, tries: v[2] as u32 }));
    });
}

/// Colors > Map > Rearrange Colormap: sort the entries (GIMP's dialog sorts on hue, saturation or value, or reverses).
fn rearrange_colormap_form() {
    open_form("Rearrange Colormap", vec![field("Order", FieldKind::Choice(&["Sort on Hue", "Sort on Saturation", "Sort on Value", "Reverse Order"]), 0.0)], |v| {
        let colors = model().colormap;
        let mut order: Vec<usize> = (0..colors.len()).collect();
        if v[0] == 3.0 {
            order.reverse();
        } else {
            let key = |i: usize| {
                let c = colors[i].map(|c| f32::from(c) / 255.0);
                let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
                let d = max - min;
                let hue = if d <= 0.0 { 0.0 } else if max == c[0] { ((c[1] - c[2]) / d).rem_euclid(6.0) } else if max == c[1] { (c[2] - c[0]) / d + 2.0 } else { (c[0] - c[1]) / d + 4.0 };
                [hue, if max > 0.0 { d / max } else { 0.0 }, max][v[0] as usize]
            };
            order.sort_by(|&a, &b| key(a).total_cmp(&key(b)));
        }
        session().run_command("Rearrange Colormap", |doc| gimp_engine::Command::EditColormap { doc, change: gimp_engine::command::ColormapChange::Reorder(order) });
    });
}

/// Colors > Map > Set Colormap: take the colours of the selected palette.
fn set_colormap() {
    let Some(palette) = app_core::resources::palette(&model().palette) else { return };
    let colors = palette.colors.iter().map(|c| c.rgb).collect();
    session().run_command("Set Colormap", |doc| gimp_engine::Command::EditColormap { doc, change: gimp_engine::command::ColormapChange::Replace(colors) });
}

/// Filters > Animation > Playback: the composed frames and where playback is.
#[derive(Clone, Default, PartialEq)]
struct Playback(Option<std::rc::Rc<Film>>);

#[derive(PartialEq)]
struct Film {
    size: (u32, u32),
    frames: Vec<(u32, ImageSrc)>,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct PlayState {
    frame: usize,
    playing: bool,
    /// Index into [`PLAY_SPEEDS`].
    speed: usize,
}

const PLAY_SPEEDS: [(&str, f64); 5] = [("0.25×", 0.25), ("0.5×", 0.5), ("1×", 1.0), ("2×", 2.0), ("4×", 4.0)];

fn play_animation() {
    match session().animation_frames((480, 360)) {
        Ok((size, frames)) => {
            let frames = frames
                .into_iter()
                .map(|(ms, mut pixels)| {
                    over_checks(&mut pixels, size.0, &renderer::checks_of(global::<Checks>().get().0, 0, check_rgb(global::<CheckColors>().get().0)));
                    (ms, ImageSrc::rgba(size.0, size.1, pixels))
                })
                .collect();
            global::<PlayState>().set(PlayState { frame: 0, playing: true, speed: 2 });
            global::<Playback>().set(Playback(Some(std::rc::Rc::new(Film { size, frames }))));
        }
        Err(e) => global::<FileStatus>().set(FileStatus(format!("Playback failed: {e}"))),
    }
}

fn step_frame(by: usize) {
    let Some(film) = global::<Playback>().get_untracked().0 else { return };
    let mut state = global::<PlayState>().get_untracked();
    state.frame = (state.frame + by) % film.frames.len().max(1);
    global::<PlayState>().set(state);
}

fn playback_dialog() -> impl IntoElement {
    let close = || global::<Playback>().set(Playback(None));
    let edit = |f: &dyn Fn(&mut PlayState)| {
        let mut state = global::<PlayState>().get_untracked();
        f(&mut state);
        global::<PlayState>().set(state);
    };
    let content = panel()
        .child(closable_heading(|| "Animation Playback".into(), close))
        .child(when(|| true, move || {
            let waited = Cell::new(0.0);
            set_interval(Duration::from_millis(10), move || {
                let state = global::<PlayState>().get_untracked();
                let Some(film) = global::<Playback>().get_untracked().0 else { return };
                if !state.playing {
                    return;
                }
                waited.set(waited.get() + 10.0 * PLAY_SPEEDS[state.speed].1);
                if waited.get() >= f64::from(film.frames[state.frame].0) {
                    waited.set(0.0);
                    step_frame(1);
                }
            });
            let size = || global::<Playback>().get().0.map_or((1, 1), |f| f.size);
            image(move || {
                let at = global::<PlayState>().get().frame;
                global::<Playback>().get().0.and_then(|f| f.frames.get(at).map(|f| f.1.clone())).unwrap_or_else(|| ImageSrc::rgba(1, 1, vec![0; 4]))
            })
            .w(move || Length::from(px(size().0 as f32)))
            .h(move || Length::from(px(size().1 as f32)))
        }))
        .child(text(|| {
            let at = global::<PlayState>().get().frame;
            global::<Playback>().get().0.map_or_else(String::new, |f| format!("Frame {} of {} ({} ms)", at + 1, f.frames.len(), f.frames.get(at).map_or(0, |f| f.0)))
        })
        .text_color(rgb(MUTED())))
        .child({
            let mut row = radio_row();
            for (i, (name, _)) in PLAY_SPEEDS.iter().enumerate() {
                row = row.child(radio_chip(move || (*name).into(), move || global::<PlayState>().get().speed == i, move || edit(&|s| s.speed = i)));
            }
            row
        })
        .child(button_row()
            .child(chip(|| "Rewind".into(), || false, move || edit(&|s| s.frame = 0)))
            .child(chip(|| "Step".into(), || false, move || {
                edit(&|s| s.playing = false);
                step_frame(1);
            }))
            .child(chip(move || if global::<PlayState>().get().playing { "Pause".into() } else { "Play".into() }, || false, move || edit(&|s| s.playing = !s.playing))));
    overlay(|| global::<Playback>().get().0.is_some(), "Animation Playback", close, content)
}

fn animation_entries() -> Vec<Entry> {
    use gimp_engine::command::AnimationOp as Op;
    [("Optimize (for GIF)", Op::Optimize), ("Optimize (Difference)", Op::OptimizeDifference), ("Unoptimize", Op::Unoptimize), ("Remove Backdrop", Op::RemoveBackdrop), ("Find Backdrop", Op::FindBackdrop)]
        .into_iter()
        .map(|(label, op)| entry(label, move || animation_filter(op)))
        .chain([entry("Playback…", play_animation)])
        .collect()
}

fn screenshot_form() {
    use FieldKind::{Choice, Number};
    open_form("Screenshot", vec![field("Area", Choice(&["Entire screen", "Active window"]), 0.0), field("Delay (seconds)", Number(0.0, 20.0), 4.0)], |v| {
        let shot = if v[0] == 0.0 { app_core::screenshot::Shot::Screen } else { app_core::screenshot::Shot::Window };
        let delay = Duration::from_secs_f64(v[1]);
        spawn_detached(async move {
            nsh_core::element::timer(delay).await;
            match app_core::screenshot::capture(shot).and_then(|c| Session::from_capture(c).map_err(|e| e.to_string())) {
                Ok(s) => {
                    prepare_session(&s);
                    workspace().add(s);
                }
                Err(e) => global::<FileStatus>().set(FileStatus(format!("Screenshot failed: {e}"))),
            }
        });
    });
}

/// Picks files and opens each in a new tab (a document that fails to open leaves the others as they are).
fn open_files() {
    spawn_detached(async move {
        let picked = FileDialog::new()
            .title(tr("Open"))
            .button_label(tr("Open"))
            .filter(images_filter())
            .open_files()
            .await;
        match picked {
            Ok(paths) => open_paths(paths).await,
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Open failed: {e}"))),
        }
    });
}

/// Every readable format in one filter.
fn images_filter() -> FileFilter {
    let all = app_core::file_formats().into_iter().flat_map(|f| f.extensions).collect::<Vec<_>>();
    FileFilter::new(tr("Images"), all.iter().map(String::as_str))
}

/// A file waiting for the answers to its import questions, and the files after it.
#[derive(Clone, PartialEq)]
struct Ask {
    path: std::path::PathBuf,
    info: app_core::ImportInfo,
    /// JPEG: turn the image upright; PNG: apply the offset; TIFF: the pages to open.
    rotate: bool,
    offset: bool,
    pages: Vec<bool>,
    /// TIFF: keep the empty space above and left of the layers.
    empty_space: bool,
    /// SVG: the width to rasterize at (the height follows). Raw data: the image width.
    width: f64,
    /// Raw data: height, header bytes to skip and pixel layout.
    height: f64,
    skip: f64,
    layout: &'static str,
    rest: Vec<std::path::PathBuf>,
}

#[derive(Clone, Default, PartialEq)]
struct ImportAsk(Option<Ask>);

/// The image just opened has its own colour profile: keep it or convert to sRGB; the files still to open.
#[derive(Clone, Default, PartialEq)]
struct ProfileAsk(Option<Vec<std::path::PathBuf>>);

/// Opens each file in a new tab, one after another; the status bar names the one being read. A file with an import
/// question stops the queue until its dialog is answered.
async fn open_paths(paths: Vec<std::path::PathBuf>) {
    let mut paths = paths.into_iter();
    while let Some(path) = paths.next() {
        let from = path.clone();
        let info = blocking(move || app_core::inspect_import(&from)).await.unwrap_or_default();
        if info != app_core::ImportInfo::default() {
            let pages = vec![true; info.pages.len()];
            // GIMP's raw data dialog starts at 350 x 350.
            let width = info.vector.map_or(if info.raw { 350.0 } else { 0.0 }, |v| v.0.into());
            global::<ImportAsk>().set(ImportAsk(Some(Ask { path, info, rotate: true, offset: true, pages, empty_space: true, width, height: 350.0, skip: 0.0, layout: "rgb-8bpc", rest: paths.collect() })));
            return;
        }
        if open_one(path, Vec::new()).await {
            ask_profile(paths.collect());
            return;
        }
    }
}

/// Opens one file; true when its colour profile has to be asked about.
async fn open_one(path: std::path::PathBuf, options: Vec<(String, gimp_engine::Value)>) -> bool {
    global::<FileStatus>().set(FileStatus(format!("Opening {}", path.display())));
    let Some(loaded) = load_cancellable(path.clone(), options).await else {
        global::<FileStatus>().set(FileStatus("Open cancelled".into()));
        return false;
    };
    let (ask, note) = match loaded {
        Ok(s) => {
            let ask = s.has_foreign_profile();
            workspace().add(s);
            refresh_model();
            (ask, format!("Opened {}", path.display()))
        }
        Err(e) => (false, format!("Open failed: {}: {e}", path.display())),
    };
    global::<FileStatus>().set(FileStatus(note));
    ask
}

/// The Open button of the import dialog.
fn answer_import() {
    let Some(ask) = global::<ImportAsk>().get().0 else { return };
    global::<ImportAsk>().set(ImportAsk(None));
    let mut options = Vec::new();
    if ask.info.rotated {
        options.push(("rotate".to_owned(), gimp_engine::Value::Bool(ask.rotate)));
    }
    if ask.info.offset.is_some() {
        options.push(("apply-offset".to_owned(), gimp_engine::Value::Bool(ask.offset)));
    }
    if !ask.pages.is_empty() {
        let pages = ask.pages.iter().enumerate().filter(|p| *p.1).map(|p| p.0.to_string()).collect::<Vec<_>>().join(",");
        options.push(("pages".to_owned(), gimp_engine::Value::String(pages)));
        options.push(("keep-empty-space".to_owned(), gimp_engine::Value::Bool(ask.empty_space)));
    }
    if ask.info.raw {
        for (name, v) in [("width", ask.width), ("height", ask.height), ("offset", ask.skip)] {
            options.push((name.to_owned(), gimp_engine::Value::Int(v as i64)));
        }
        options.push(("pixel-format".to_owned(), gimp_engine::Value::String(ask.layout.into())));
    }
    if ask.info.vector.is_some() {
        options.push(("width".to_owned(), gimp_engine::Value::Float(ask.width)));
    }
    spawn_detached(async move {
        if open_one(ask.path, options).await {
            ask_profile(ask.rest);
        } else {
            open_paths(ask.rest).await;
        }
    });
}

/// A small options dialog for image commands: numbers, switches and one-of-several choices, all held as `f64`.
#[derive(Clone, Default, PartialEq)]
struct FormAsk(Option<Form>);

#[derive(Clone, PartialEq)]
struct Form {
    title: &'static str,
    fields: Vec<Field>,
    run: fn(&[f64]),
}

#[derive(Clone, Copy, PartialEq)]
struct Field {
    label: &'static str,
    kind: FieldKind,
    value: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum FieldKind {
    Number(f64, f64),
    Switch,
    Choice(&'static [&'static str]),
}

fn field(label: &'static str, kind: FieldKind, value: f64) -> Field {
    Field { label, kind, value }
}

fn open_form(title: &'static str, fields: Vec<Field>, run: fn(&[f64])) {
    global::<FormAsk>().set(FormAsk(Some(Form { title, fields, run })));
}

fn form_value(index: usize) -> f64 {
    global::<FormAsk>().get().0.and_then(|f| f.fields.get(index).map(|f| f.value)).unwrap_or(0.0)
}

fn set_form_value(index: usize, value: f64) {
    let mut ask = global::<FormAsk>().get_untracked();
    if let Some(f) = ask.0.as_mut().and_then(|f| f.fields.get_mut(index)) {
        f.value = value;
    }
    global::<FormAsk>().set(ask);
}

fn form_field(index: usize, field: Field) -> View {
    let label = field.label;
    match field.kind {
        FieldKind::Number(min, max) => view().child(size_field(label, image_ppi, move || Some(form_value(index)), min, max, move |v| set_form_value(index, v.clamp(min, max)))),
        FieldKind::Switch => view().child(check_box(move || label.to_owned(), move || form_value(index) != 0.0, move || set_form_value(index, f64::from(form_value(index) == 0.0)))),
        FieldKind::Choice(names) => {
            let mut row = radio_row();
            for (n, name) in names.iter().copied().enumerate() {
                row = row.child(radio_chip(move || name.to_owned(), move || form_value(index) == n as f64, move || set_form_value(index, n as f64)));
            }
            view().flex_col().gap(px(GAP)).child(text(move || label.to_owned()).text_color(rgb(MUTED()))).child(row)
        }
    }
}

fn form_dialog() -> impl IntoElement {
    let close = || global::<FormAsk>().set(FormAsk(None));
    // Rebuilt only when another form opens, so typing in a field keeps its focus.
    let shape = || global::<FormAsk>().get().0.map_or_else(Vec::new, |f| f.fields.iter().enumerate().map(|(i, x)| (i, f.title, Field { value: 0.0, ..*x })).collect());
    let row = |item: ReadSignal<(usize, &'static str, Field)>, _: ReadSignal<usize>| {
        let (index, _, field) = item.get_untracked();
        form_field(index, field)
    };
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| global::<FormAsk>().get().0.map_or_else(String::new, |f| f.title.to_owned())))
        .child(view().flex_col().gap(px(GAP)).child(each(shape, |p: &(usize, &'static str, Field)| (p.0, p.1), row)))
        .child(dialog_buttons(close, || "OK".into(), move || {
            if let Some(form) = global::<FormAsk>().get_untracked().0 {
                close();
                let values: Vec<f64> = form.fields.iter().map(|f| f.value).collect();
                (form.run)(&values);
            }
        }));
    overlay(|| global::<FormAsk>().get().0.is_some(), "Options", close, content)
}

fn wavelet_form() {
    use FieldKind::{Number, Switch};
    open_form("Wavelet Decompose", vec![field("Scales", Number(1.0, 7.0), 5.0), field("Create a layer group", Switch, 1.0), field("Add a layer mask to each scales layer", Switch, 0.0)], |v| {
        let Some(layer) = active_layer() else { return };
        session().run_command("Wavelet Decompose", |doc| gimp_engine::Command::WaveletDecompose { doc, layer: layer.id, scales: v[0] as u32, create_group: v[1] != 0.0, create_masks: v[2] != 0.0 });
    });
}

fn import_dialog() -> impl IntoElement {
    let edit = |f: &dyn Fn(&mut Ask)| {
        let mut ask = global::<ImportAsk>().get();
        if let Some(a) = ask.0.as_mut() {
            f(a);
        }
        global::<ImportAsk>().set(ask);
    };
    let has = |f: fn(&Ask) -> bool| move || global::<ImportAsk>().get().0.is_some_and(|a| f(&a));
    let pages = || global::<ImportAsk>().get().0.map_or_else(Vec::new, |a| a.info.pages.into_iter().enumerate().collect());
    let page = move |item: ReadSignal<(usize, String)>, _: ReadSignal<usize>| {
        check_box(move || item.get().1, move || global::<ImportAsk>().get().0.is_some_and(|a| a.pages.get(item.get().0) == Some(&true)), move || {
            let i = item.get_untracked().0;
            edit(&move |a| a.pages[i] = !a.pages[i]);
        })
    };
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "Import Options".into()))
        .child(raw_text(|| global::<ImportAsk>().get().0.map_or_else(String::new, |a| a.path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()))).text_color(rgb(TEXT())))
        .child(when(has(|a| a.info.rotated), move || check_box(|| "Rotate to upright (EXIF orientation)".into(), has(|a| a.rotate), move || edit(&|a| a.rotate = !a.rotate))))
        .child(when(has(|a| a.info.offset.is_some()), move || {
            check_box(
                || global::<ImportAsk>().get().0.and_then(|a| a.info.offset).map_or_else(String::new, |(x, y)| format!("Apply the PNG offset ({x}, {y})")),
                has(|a| a.offset),
                move || edit(&|a| a.offset = !a.offset),
            )
        }))
        .child(when(has(|a| !a.pages.is_empty()), move || {
            scroll().max_h(px(DIALOG_BODY_MAX)).child(view().flex_col().gap(px(GAP)).child(each(pages, |p: &(usize, String)| p.clone(), page)))
        }))
        .child(when(has(|a| !a.pages.is_empty() && !a.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"))), move || check_box(|| "Keep empty space around imported layers".into(), has(|a| a.empty_space), move || edit(&|a| a.empty_space = !a.empty_space))))
        .child(when(has(|a| a.info.vector.is_some()), move || {
            named_number_field(Some("Width (pixels)".into()), FIELD_L, || global::<ImportAsk>().get().0.map(|a| a.width), Some(1.0), Some(524_288.0), move |v| edit(&move |a| a.width = v.round()))
        }))
        .child(when(has(|a| a.info.raw), move || {
            let layouts = [("gray-8bpc", "Gray 8"), ("gray-16bpc", "Gray 16"), ("graya-8bpc", "Gray A 8"), ("graya-16bpc", "Gray A 16"), ("rgb-8bpc", "RGB 8"), ("rgb-16bpc", "RGB 16"), ("rgba-8bpc", "RGBA 8"), ("rgba-16bpc", "RGBA 16")];
            view()
                .flex_col()
                .gap(px(GAP))
                .child(named_number_field(Some("Width".into()), FIELD_L, || global::<ImportAsk>().get().0.map(|a| a.width), Some(1.0), Some(524_288.0), move |v| edit(&move |a| a.width = v.round())))
                .child(named_number_field(Some("Height".into()), FIELD_L, || global::<ImportAsk>().get().0.map(|a| a.height), Some(1.0), Some(524_288.0), move |v| edit(&move |a| a.height = v.round())))
                .child(named_number_field(Some("Offset".into()), FIELD_L, || global::<ImportAsk>().get().0.map(|a| a.skip), Some(0.0), Some(f64::from(u32::MAX)), move |v| edit(&move |a| a.skip = v.round())))
                .child(view().flex_row().flex_wrap().max_w(px(DIALOG_W)).gap(px(GAP)).children(layouts.map(|(value, label)| {
                    chip(move || label.into(), move || global::<ImportAsk>().get().0.is_some_and(|a| a.layout == value), move || edit(&move |a| a.layout = value))
                })))
        }))
        .child(dialog_buttons(|| global::<ImportAsk>().set(ImportAsk(None)), || "Open".into(), answer_import));
    overlay(|| global::<ImportAsk>().get().0.is_some(), "Import", || global::<ImportAsk>().set(ImportAsk(None)), content)
}

/// An opened image has an embedded profile: do what Preferences > Color Management says, or ask.
fn ask_profile(rest: Vec<std::path::PathBuf>) {
    match pref_index("color-profile-policy", 0) {
        0 => global::<ProfileAsk>().set(ProfileAsk(Some(rest))),
        policy => {
            if policy == 2 {
                convert_to_srgb();
            }
            spawn_detached(open_paths(rest));
        }
    }
}

fn convert_to_srgb() {
    let (intent, black_point_compensation) = conversion_defaults();
    dispatch(Intent::ConvertProfile { profile: None, intent, black_point_compensation });
}

fn conversion_defaults() -> (gimp_engine::RenderingIntent, bool) {
    use gimp_engine::RenderingIntent as Ri;
    let intent = [Ri::Perceptual, Ri::RelativeColorimetric, Ri::Saturation, Ri::AbsoluteColorimetric][pref_index("convert-intent", 1).min(3)];
    (intent, prefs::get("convert-bpc").is_none_or(|v| v == "true"))
}

fn profile_dialog() -> impl IntoElement {
    let done = |convert: bool| {
        let Some(rest) = global::<ProfileAsk>().get().0 else { return };
        global::<ProfileAsk>().set(ProfileAsk(None));
        if convert {
            convert_to_srgb();
        }
        spawn_detached(open_paths(rest));
    };
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "Embedded Color Profile".into()))
        .child(text(|| "The image has an embedded color profile.").text_color(rgb(TEXT())))
        .child(button_row().child(chip(|| "Keep".into(), || false, move || done(false))).child(primary_chip(|| "Convert to sRGB".into(), move || done(true))));
    overlay(|| global::<ProfileAsk>().get().0.is_some(), "Embedded Color Profile", move || done(false), content)
}

/// File > Open Location (`file_open_location`): http, https and ftp are downloaded with the system's curl into the
/// temporary folder and opened from there; anything else is taken as a local path (`file://` stripped).
async fn open_location(url: String) {
    let url = url.trim().to_owned();
    let lower = url.to_ascii_lowercase();
    if !["http://", "https://", "ftp://"].iter().any(|p| lower.starts_with(p)) {
        let path = url.strip_prefix("file://").map_or(url.as_str(), |p| p.trim_start_matches('/'));
        if !path.is_empty() {
            open_paths(vec![path.into()]).await;
        }
        return;
    }
    global::<FileStatus>().set(FileStatus(format!("Downloading {url}")));
    let from = url.clone();
    let downloaded = blocking(move || {
        let tail = from.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("");
        let name: String = tail.chars().filter(|c| c.is_alphanumeric() || "._-".contains(*c)).collect();
        let dir = std::env::temp_dir().join("gimp-rust-downloads");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = dir.join(if name.trim_matches('.').is_empty() { "download".to_owned() } else { name });
        let out = std::process::Command::new("curl")
            .args(["-fsSL", "--proto", "=http,https,ftp", "-o"])
            .arg(&file)
            .arg("--")
            .arg(&from)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
        Ok(file)
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    match downloaded {
        Ok(file) => open_paths(vec![file]).await,
        Err(e) => global::<FileStatus>().set(FileStatus(format!("Open failed: {url}: {e}"))),
    }
}

fn copy_image_location() {
    let s = session();
    let Some(path) = s.overwrite_path().or_else(|| s.revert_path()) else {
        global::<FileStatus>().set(FileStatus("The image has no file yet".into()));
        return;
    };
    spawn_detached(async move {
        let _ = nsh_core::element::set_clipboard_text(path.display().to_string()).await;
    });
}

/// Edit > Customize Toolbox… is showing.
#[derive(Clone, Default, PartialEq)]
struct ToolboxOpen(bool);

/// 工具列的排列:每個工具一列,可上下移動,或併入 / 離開上一組。
fn toolbox_dialog() -> impl IntoElement {
    let close = || global::<ToolboxOpen>().set(ToolboxOpen(false));
    let rows = move || {
        global::<ToolboxRev>().get();
        toolbox().into_iter().enumerate().map(|(i, (id, joined))| (i, id, joined)).collect::<Vec<_>>()
    };
    let change = |f: Box<dyn Fn(&mut Toolbox)>| {
        let mut t = toolbox();
        f(&mut t);
        t[0].1 = false;
        set_toolbox(Some(t));
    };
    let list = view().flex_col().gap(px(SWATCH_GAP)).child(each(
        rows,
        |r: &(usize, &'static str, bool)| *r,
        move |row: ReadSignal<(usize, &'static str, bool)>, _: ReadSignal<usize>| {
            let (i, id, joined) = row.get_untracked();
            let name = session().tools().into_iter().find(|t| t.id.0 == id).map_or_else(|| id.to_owned(), |t| t.label.to_owned());
            let swap = move |other: usize| {
                change(Box::new(move |t| {
                    if other < t.len() {
                        let (a, b) = (t[i].0, t[other].0);
                        (t[i].0, t[other].0) = (b, a);
                    }
                }))
            };
            view()
                .flex_row()
                .items_center()
                .gap(px(GAP))
                .child(view().w(px(220.0)).pl(px(if joined { PAD } else { 0.0 })).child(text(move || name.clone()).text_color(rgb(TEXT()))))
                .child(chip(|| "Up".into(), || false, move || swap(i.wrapping_sub(1))))
                .child(chip(|| "Down".into(), || false, move || swap(i + 1)))
                .child(chip(move || if joined { "Separate".into() } else { "Join above".into() }, || false, move || change(Box::new(move |t| t[i].1 = !t[i].1))))
        },
    ));
    let p = panel()
        .child(closable_heading(|| "Customize Toolbox".into(), close))
        .child(scroll().h(px(420.0)).child(list))
        .child(view().flex_row().justify_end().gap(px(GAP)).child(chip(|| "Reset to defaults".into(), || false, || set_toolbox(None))));
    overlay(|| global::<ToolboxOpen>().get().0, "Customize Toolbox", close, p)
}

/// Layer > Layer Sets… is showing: the sets' names.
#[derive(Clone, Default, PartialEq)]
struct LayerSets(Option<Vec<String>>);

fn layer_sets_dialog() -> impl IntoElement {
    let close = || global::<LayerSets>().set(LayerSets(None));
    let names = || global::<LayerSets>().get().0.unwrap_or_default();
    let list = view().flex_col().gap(px(GAP)).child(each(
        names,
        |n: &String| n.clone(),
        move |name: ReadSignal<String>, _: ReadSignal<usize>| {
            view()
                .flex_row()
                .gap(px(GAP))
                .child(chip(move || name.get(), || false, move || {
                    close();
                    session().select_layer_set(&name.get_untracked());
                    refresh_model();
                }))
                .child(chip(|| "Delete set".into(), || false, move || {
                    session().delete_layer_set(&name.get_untracked());
                    global::<LayerSets>().set(LayerSets(Some(session().layer_set_names())));
                }))
        },
    ));
    let p = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| "Layer Sets".into(), close))
        .child(list);
    overlay(|| global::<LayerSets>().get().0.is_some(), "Layer Sets", close, p)
}

/// File > Open Recent is showing: the list as it was when opened.
#[derive(Clone, Default, PartialEq)]
struct RecentOpen(Option<Vec<std::path::PathBuf>>);

fn recent_dialog() -> impl IntoElement {
    let files = || global::<RecentOpen>().get().0.unwrap_or_default();
    let close = || global::<RecentOpen>().set(RecentOpen(None));
    let mut p = panel().min_w(px(DIALOG_W)).child(closable_heading(|| "Open Recent".into(), close));
    // As many rows as the list can hold; the empty ones are not built.
    for i in 0..10 {
        p = p.child(when(
            move || i < files().len(),
            move || {
                chip(
                    move || files().get(i).map_or_else(String::new, |f| f.display().to_string()),
                    || false,
                    move || {
                        let Some(path) = files().get(i).cloned() else { return };
                        close();
                        spawn_detached(open_paths(vec![path]));
                    },
                )
            },
        ));
    }
    let p = p.child(
        view()
            .flex_row()
            .justify_end()
            .gap(px(GAP))
            .child(chip(|| "Clear history".into(), || false, move || {
                app_core::recent::clear();
                close();
            })),
    );
    overlay(|| global::<RecentOpen>().get().0.is_some(), "Open Recent", close, p)
}

/// What the name being asked for is used for.
#[derive(Clone, Copy, PartialEq)]
enum Naming {
    Cut,
    Copy,
    CopyVisible,
    Template,
    /// Layer > Rename Layer: the active layer's new name (the field starts with the current one).
    Layer,
    /// File > Open Location: the text is a URL.
    Location,
    /// Filters > Generic > GEGL Graph: the text is the pipeline.
    GeglGraph,
    /// Layer > Select by name (the search of GIMP's Layers dock): selects the layers whose names match.
    SelectLayers,
    /// Edit > Paste as > New Brush / New Pattern: the resource's name.
    Brush,
    Pattern,
    /// A filter dialog's Presets > Save.
    FilterPreset,
    /// Layer > Layer Sets: the name under which the selected layers are remembered.
    LayerSet,
    RenamePreset,
}

impl Naming {
    /// The dialog's action button.
    fn verb(self) -> &'static str {
        match self {
            Naming::Cut => "Cut",
            Naming::Copy | Naming::CopyVisible => "Copy",
            Naming::Template | Naming::Brush | Naming::Pattern => "Create",
            Naming::Layer | Naming::RenamePreset => "Rename",
            Naming::Location => "Open",
            Naming::GeglGraph => "Apply",
            Naming::SelectLayers => "Select",
            Naming::FilterPreset | Naming::LayerSet => "Save",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Naming::Cut => "Cut Named",
            Naming::Copy => "Copy Named",
            Naming::CopyVisible => "Copy Visible Named",
            Naming::Template => "Create New Template",
            Naming::Layer => "Rename Layer",
            Naming::Location => "Open Location",
            Naming::GeglGraph => "GEGL Graph",
            Naming::SelectLayers => "Select Layers by Name (text, glob:, regex:)",
            Naming::LayerSet => "Save Layer Set",
            Naming::Brush => "Paste as New Brush",
            Naming::Pattern => "Paste as New Pattern",
            Naming::FilterPreset => "Save Settings",
            Naming::RenamePreset => "Rename Tool Preset",
        }
    }
}

/// The preset the name dialog renames.
#[derive(Clone, Default, PartialEq)]
struct PresetRenaming(String);

/// The name dialog: what for, and the text typed so far.
#[derive(Clone, Default, PartialEq)]
struct NameAsk(Option<Naming>, String);

fn ask_name(what: Naming) -> Entry {
    let label = match what {
        Naming::Template => "Create Template…",
        Naming::Layer => "Rename Layer…",
        Naming::Cut => "Cut Named…",
        Naming::Copy => "Copy Named…",
        Naming::CopyVisible => "Copy Visible Named…",
        Naming::Location => "Open Location…",
        Naming::GeglGraph => "GEGL Graph…",
        Naming::SelectLayers => "Select by name…",
        Naming::Brush => "Paste as New Brush…",
        Naming::Pattern => "Paste as New Pattern…",
        Naming::FilterPreset => "Save Settings…",
        Naming::RenamePreset => "Rename…",
        Naming::LayerSet => "Save selection as set…",
    };
    entry(label, move || open_name(what))
}

fn open_name(what: Naming) {
    let text = match what {
        Naming::Layer => match active_layer() {
            Some(l) => l.name,
            None => return,
        },
        Naming::Brush => "My Brush".into(),
        Naming::RenamePreset => global::<PresetRenaming>().get_untracked().0,
        Naming::Pattern => "My Pattern".into(),
        Naming::FilterPreset => global::<PresetState>().get_untracked().selected.unwrap_or_else(|| "My Settings".into()),
        _ => String::new(),
    };
    global::<NameAsk>().set(NameAsk(Some(what), text));
}

fn name_given() {
    let NameAsk(Some(what), name) = global::<NameAsk>().get_untracked() else { return };
    global::<NameAsk>().set(NameAsk::default());
    match what {
        Naming::Location => spawn_detached(open_location(name)),
        Naming::GeglGraph => dispatch(Intent::GeglGraph(name)),
        Naming::RenamePreset => {
            app_core::tool_presets::rename(&global::<PresetRenaming>().get_untracked().0, &name);
            presets_changed();
        }
        // GIMP's default brush spacing.
        Naming::Brush | Naming::Pattern => spawn_detached(async move {
            take_system_image().await;
            if what == Naming::Brush { session().paste_as_brush(&name, 25) } else { session().paste_as_pattern(&name) }
            refresh_model();
        }),
        Naming::SelectLayers => dispatch(Intent::SelectLayersByName(name)),
        Naming::LayerSet => session().save_layer_set(&name),
        Naming::FilterPreset => {
            let Some(a) = global::<AdjustOpen>().get_untracked().0 else { return };
            if name.trim().is_empty() {
                return;
            }
            let args = a.blended_args().into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
            app_core::filter_presets::save(app_core::filter_presets::FilterPreset { name: name.clone(), proc: a.proc.to_owned(), args });
            filter_presets_changed();
            global::<PresetState>().update(|s| s.selected = Some(name));
        }
        Naming::Layer => {
            if let Some(l) = active_layer() {
                dispatch(Intent::RenameLayer(l.id, name));
            }
        }
        Naming::Cut | Naming::Copy | Naming::CopyVisible => {
            dispatch(Intent::CopyNamed { name, cut: what == Naming::Cut, visible: what == Naming::CopyVisible });
            lists_changed();
        }
        Naming::Template => {
            let m = model();
            use gimp_engine::Precision as P;
            let (format, color_space) = session().pixel_type();
            let name = app_core::templates::add(app_core::templates::UserTemplate {
                name,
                width: m.image_size.0,
                height: m.image_size.1,
                xres: m.resolution.x,
                yres: m.resolution.y,
                unit: m.unit,
                gray: format.model == gimp_engine::ColorModel::Gray,
                depth: match format.precision {
                    P::U16 => 1,
                    P::F16 => 2,
                    P::F32 => 3,
                    P::U32 => 4,
                    P::F64 => 5,
                    _ => 0,
                },
                linear: color_space == gimp_engine::ColorSpace::LINEAR_SRGB,
            });
            templates_changed();
            global::<FileStatus>().set(FileStatus(format!("Template \"{name}\" created")));
        }
    }
}

fn name_dialog() -> impl IntoElement {
    let close = || global::<NameAsk>().set(NameAsk::default());
    let title = || global::<NameAsk>().get().0.map_or("", Naming::title);
    let p = panel()
        .min_w(px(DIALOG_W))
        .child(heading(move || title().to_owned()))
        .child(
            nsh_core::element::input()
                .label("Name")
                .value(|| global::<NameAsk>().get().1)
                .on_change(|t: &str| global::<NameAsk>().update(|a| a.1 = t.to_owned()))
                .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
                .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
                .w_full()
                .h(px(FIELD_H))
                .px_2()
                .rounded(px(RADIUS))
                .bg(rgb(BTN()))
                .border_1()
                .border_color(rgb(BORDER()))
                .text_color(rgb(TEXT())),
        )
        .child(
            dialog_buttons(close, || global::<NameAsk>().get().0.map_or("", Naming::verb).into(), name_given),
        );
    overlay(|| global::<NameAsk>().get().0.is_some(), "Name", close, p)
}

/// Edit > Clear Undo History asks first, as GIMP does: it cannot be undone.
#[derive(Clone, Default, PartialEq)]
struct ClearAsk(bool);

fn clear_history_dialog() -> impl IntoElement {
    let close = || global::<ClearAsk>().set(ClearAsk(false));
    let p = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "Clear Undo History".into()))
        .child(text(|| "Really clear the image's undo history?").text_color(rgb(MUTED())))
        .child(dialog_buttons(close, || "Clear".into(), move || {
            close();
            dispatch(Intent::ClearUndoHistory);
        }));
    overlay(|| global::<ClearAsk>().get().0, "Clear Undo History", close, p)
}

/// Edit > Paste Named: the buffers, `None` while the dialog is closed.
#[derive(Clone, Default, PartialEq)]
struct BuffersOpen(Option<Vec<String>>);

fn buffers_dialog() -> impl IntoElement {
    let names = || global::<BuffersOpen>().get().0.unwrap_or_default();
    let close = || global::<BuffersOpen>().set(BuffersOpen(None));
    let name = move |i: usize| names().get(i).cloned().unwrap_or_default();
    let paste = move |i: usize, floating: bool| {
        close();
        dispatch(Intent::PasteNamed { name: name(i), floating });
    };
    let mut p = panel().min_w(px(DIALOG_W)).child(closable_heading(|| "Paste Named".into(), close));
    // As many rows as a screen holds; the empty ones are not built.
    for i in 0..20 {
        p = p.child(when(
            move || i < names().len(),
            move || {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(GAP))
                    .child(view().flex_1().child(text(move || name(i)).text_color(rgb(TEXT()))))
                    .child(chip(|| "Paste".into(), || false, move || paste(i, true)))
                    .child(chip(|| "As new layer".into(), || false, move || paste(i, false)))
                    .child(chip(|| "Delete".into(), || false, move || {
                        app_core::delete_buffer(&name(i));
                        global::<BuffersOpen>().set(BuffersOpen(Some(app_core::buffer_names())));
                    }))
            },
        ));
    }
    overlay(|| global::<BuffersOpen>().get().0.is_some(), "Paste Named", close, p)
}

/// File > Show in File Manager (Ctrl+Alt+F): opens the image's folder with the file selected.
fn show_in_file_manager() {
    let s = session();
    let Some(path) = s.overwrite_path().or_else(|| s.revert_path()) else {
        global::<FileStatus>().set(FileStatus("The image has no file yet".into()));
        return;
    };
    let shown = if cfg!(windows) {
        use std::process::Command;
        let mut c = Command::new("explorer");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.raw_arg(format!("/select,\"{}\"", path.display()));
        }
        c.spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg("-R").arg(&path).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(&path)).spawn()
    };
    if let Err(e) = shown {
        global::<FileStatus>().set(FileStatus(format!("Show in File Manager failed: {e}")));
    }
}

/// Image > Transform > Arbitrary Rotation: the angle in degrees clockwise, `None` while the dialog is closed.
#[derive(Clone, Default, PartialEq)]
struct TurnAsk(Option<f64>);

fn turn_dialog() -> impl IntoElement {
    let close = || global::<TurnAsk>().set(TurnAsk(None));
    let angle = || global::<TurnAsk>().get().0.unwrap_or(0.0);
    let p = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "Arbitrary Rotation".into()))
        .child(value_field("Angle", "°", angle, (-180.0, 180.0), 180.0, |v| global::<TurnAsk>().set(TurnAsk(Some(v)))))
        .child(
            dialog_buttons(close, || "Rotate".into(), move || {
                let degrees = global::<TurnAsk>().get_untracked().0.unwrap_or(0.0) as f32;
                close();
                dispatch(Intent::RotateImageBy(degrees));
            }),
        );
    overlay(|| global::<TurnAsk>().get().0.is_some(), "Arbitrary Rotation", close, p)
}

/// What the shortcuts dialog's search field holds.
#[derive(Clone, Default, PartialEq)]
struct ShortcutFilter(String);

/// Rows the shortcuts dialog lists at once; the search field narrows the rest.
const SHORTCUT_ROWS: usize = 100;

/// Edit > Keyboard Shortcuts is showing.
#[derive(Clone, Default, PartialEq)]
struct ShortcutsOpen(bool);

/// The action whose new key the dialog is waiting for.
#[derive(Clone, Default, PartialEq)]
struct ShortcutCapture(Option<String>);

/// Bumped when a binding changed, so the dialog shows it.
#[derive(Clone, Default, PartialEq)]
struct ShortcutGen(u32);

/// A menu item as a bindable action: its path in the menus (`File/Save As…`), whether it needs a document, what it does.
struct MenuAction {
    path: String,
    needs_doc: bool,
    run: Rc<dyn Fn()>,
}

/// Every item of the menu bar. The Window menu lists documents and dialogs by name, so it is not bindable.
fn menu_actions() -> Vec<MenuAction> {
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
const MENU_KEYS: &[(&str, &[&str])] = &[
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
    ("Edit/Paste as New Image", &["Ctrl+Shift+KeyV"]),
    ("Edit/Clear", &["Delete"]),
    ("Edit/Fill with foreground color", &["Ctrl+Comma"]),
    ("Edit/Fill with background color", &["Ctrl+Period"]),
    ("Edit/Fill with pattern", &["Ctrl+Semicolon"]),
    ("Select/All", &["Ctrl+KeyA"]),
    ("Select/None", &["Ctrl+Shift+KeyA"]),
    ("Select/Float", &["Ctrl+Shift+KeyL"]),
    ("Select/From Path", &["Shift+KeyV"]),
    ("View/Zoom in", &["Equal", "Shift+Equal", "NumpadAdd"]),
    ("View/Zoom out", &["Minus", "NumpadSubtract"]),
    ("View/Zoom 100%", &["Digit1", "Numpad1"]),
    ("View/Zoom/2:1 (200%)", &["Digit2", "Numpad2"]),
    ("View/Zoom/4:1 (400%)", &["Digit3", "Numpad3"]),
    ("View/Zoom/8:1 (800%)", &["Digit4", "Numpad4"]),
    ("View/Zoom/16:1 (1600%)", &["Digit5", "Numpad5"]),
    ("View/Zoom/1:2 (50%)", &["Shift+Digit2"]),
    ("View/Zoom/1:4 (25%)", &["Shift+Digit3"]),
    ("View/Zoom/1:8 (12.5%)", &["Shift+Digit4"]),
    ("View/Zoom/1:16 (6.25%)", &["Shift+Digit5"]),
    ("View/Center image", &["Shift+KeyJ"]),
    ("View/Fit image", &["Ctrl+Shift+KeyJ"]),
    ("View/Revert zoom", &["Backquote"]),
    ("View/Flip and Rotate/Reset flip and rotate", &["Shift+Digit1"]),
    ("View/Show selection", &["Ctrl+KeyT"]),
    ("View/Show guides", &["Ctrl+Shift+KeyT"]),
    ("View/Show rulers", &["Ctrl+Shift+KeyR"]),
    ("Layer/New layer", &["Ctrl+Shift+KeyN"]),
    ("Layer/Duplicate layer", &["Ctrl+Shift+KeyD"]),
    ("Image/Duplicate", &["Ctrl+KeyD"]),
    ("Image/Merge visible layers", &["Ctrl+KeyM"]),
    ("Image/Image Properties…", &["Alt+Enter"]),
    ("Filters/Repeat Last", &["Ctrl+KeyF"]),
    ("Filters/Re-Show Last", &["Ctrl+Shift+KeyF"]),
    ("Layer/Offset…", &["Ctrl+Shift+KeyO"]),
    ("Layer/Stack/Select top layer", &["Home"]),
    ("Layer/Stack/Select bottom layer", &["End"]),
    ("Layer/Stack/Select previous layer", &["PageUp"]),
    ("Layer/Stack/Select next layer", &["PageDown"]),
];

/// Actions with no menu item: id, label, default keys (`tools-actions.c`, `context-actions.c`, `layers-actions.c`,
/// `dialogs-actions.c`; Ctrl+PageUp/Down switch image tabs as GTK's notebook does, Windows keeps Alt+Tab for itself).
const KEY_ACTIONS: &[(&str, &str, &[&str])] = &[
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
fn default_bindings() -> Vec<Binding> {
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
fn bound_action(combo: &str) -> Option<String> {
    prefs::bindings(default_bindings()).into_iter().find(|b| b.keys.iter().any(|k| k == combo)).map(|b| b.id)
}

fn run_action(id: &str) {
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
    static PREVIOUS_TOOL: RefCell<Option<ToolId>> = const { RefCell::new(None) };
}

/// Ctrl+Tab's list of layers is showing (until Ctrl is released).
#[derive(Clone, Default, PartialEq)]
struct LayerSwitch(bool);

fn layer_switch_popup() -> impl IntoElement {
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
struct DragColor([u8; 3]);
#[derive(Clone)]
struct DragPattern(String);
#[derive(Clone)]
struct DragChannel(gimp_engine::ChannelId);
#[derive(Clone)]
struct DragPath(gimp_engine::PathId);
#[derive(Clone)]
struct DragBuffer(String);

fn rgb_bytes(c: u32) -> [u8; 3] {
    let [_, r, g, b] = c.to_be_bytes();
    [r, g, b]
}

fn canvas_accepts(v: &nsh_core::DragValue) -> bool {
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
fn drop_on_canvas(v: &nsh_core::DragValue) {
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
fn file_path(uri: &str) -> Option<std::path::PathBuf> {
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
fn drop_files(uris: &[String], on_canvas: bool) {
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
    static DRAG_FROM: Cell<Option<((f32, f32), f32)>> = const { Cell::new(None) };
}

/// One step of a view drag: zoom (`gimp_display_shell_scale_drag`, the distance mode), rotate around the middle
/// (`gimp_display_shell_rotate_drag`, 15° steps with Ctrl) or pan.
fn view_drag(e: &MouseEvent, ctrl: bool, shift: bool) {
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
fn size_drag(e: &MouseEvent) {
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
fn image_popup() -> Vec<nsh_core::element::desktop::MenuItem> {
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
fn float_option(name: &str) -> Option<(f64, f64, f64)> {
    model().tool_options.iter().find(|o| o.name == name).and_then(|o| match o.value {
        app_core::OptionValue::Float { value, min, max, .. } => Some((value, min, max)),
        _ => None,
    })
}

/// `tools-size-*`: a step in pixels, or (`None`) back to the option's default. The brush options are kept apart from
/// the other tool options (`Model.brush_size`).
fn step_size(by: Option<f64>) {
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
fn step_opacity(by: f64) {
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
fn run_parametrized(id: &str) -> bool {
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
fn pick_choice(name: &str, by: isize) {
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
fn step_swatch(background: bool, by: isize) {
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
fn select_layer_at(pick: impl Fn(usize, usize) -> usize) {
    let layers = model().layers;
    let Some(i) = layers.iter().position(|l| l.active) else { return };
    dispatch(Intent::SelectLayer(layers[pick(i, layers.len())].id));
}

fn step_image(by: isize) {
    let n = workspace().len() as isize;
    if n > 1 {
        workspace().activate((workspace().active_index() as isize + by).rem_euclid(n) as usize);
        refresh_model();
    }
}

fn show_section(bit: u32, show: fn(&mut Chrome)) {
    set_chrome(show);
    global::<Folded>().update(|f| f.0 &= !bit);
}



/// The physical key; a source that does not say (the headless test engine) gets it from the letter typed.
fn key_code(e: &nsh_core::KeyEvent) -> String {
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
fn capture_shortcut(e: &nsh_core::KeyEvent) -> bool {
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

fn shortcuts_dialog() -> impl IntoElement {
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

/// Edit > Preferences is showing.
#[derive(Clone, Default, PartialEq)]
struct PrefsOpen(bool);

const THEMES: [(&str, theme::ThemeMode); 4] = [("Light", theme::ThemeMode::Light), ("Dark", theme::ThemeMode::Dark), ("Follow system", theme::ThemeMode::System), ("Gray", theme::ThemeMode::Gray)];

/// Preferences > Display > Icon size 的工具圖示邊長。
fn icon_size() -> f32 {
    let _ = global::<ShortcutGen>().get();
    [18.0, ICON, 26.0, 30.0][pref_index("icon-size", 1).min(3)]
}
const CHECK_KINDS: [&str; 7] = ["Light checks", "Mid-tone checks", "Dark checks", "White only", "Gray only", "Black only", "Custom checks"];
const CHECK_SIZES: [&str; 3] = ["Small", "Medium", "Large"];

/// The custom colour being asked for: 1 grid colour, 2 grid background, 3 padding colour; 0 = none.
#[derive(Clone, Default, PartialEq)]
struct ColorAsk(u8);

fn custom_color_dialog() -> impl IntoElement {
    let close = || global::<ColorAsk>().set(ColorAsk(0));
    let value = || match global::<ColorAsk>().get().0 {
        3 => {
            let _ = global::<ShortcutGen>().get();
            prefs::get("padding-color").and_then(|v| u32::from_str_radix(&v, 16).ok()).unwrap_or(0x808080)
        }
        which => {
            let g = grid_draft();
            let [r, g, b] = if which == 2 { g.bgcolor } else { g.color };
            u32::from_be_bytes([0, r, g, b])
        }
    };
    let set = |c: u32| {
        if global::<ColorAsk>().get_untracked().0 == 3 {
            set_preference("padding-color", &format!("{c:06x}"));
            set_padding(4);
        } else {
            let mut g = grid_draft();
            let [_, r, gr, b] = c.to_be_bytes();
            *(if global::<ColorAsk>().get_untracked().0 == 2 { &mut g.bgcolor } else { &mut g.color }) = [r, gr, b];
            global::<GridDraft>().set(GridDraft(Some(g)));
        }
    };
    let p = panel()
        .child(closable_heading(|| match global::<ColorAsk>().get().0 {
            1 => "Grid Color",
            2 => "Grid Background",
            _ => "Padding Color",
        }.into(), close))
        .child(hex_field("Color", value, set));
    overlay(|| global::<ColorAsk>().get().0 != 0, "Custom color", close, p)
}

/// The settings a session starts with (GIMP Preferences > Theme, Display > Transparency).
fn folder_pref(key: &str) -> Option<std::path::PathBuf> {
    prefs::get(key).filter(|v| !v.trim().is_empty()).map(|v| v.trim().into())
}

fn apply_preferences() {
    let number = |key: &str| prefs::get(key).and_then(|v| v.parse::<usize>().ok());
    if let Some((_, mode)) = number("theme").and_then(|i| THEMES.get(i)) {
        set_theme(*mode);
    }
    let Checks(kind, size) = Checks::default();
    global::<Checks>().set(Checks(number("check-type").unwrap_or(kind).min(6), number("check-size").unwrap_or(size).min(2)));
    let custom = CheckColors::default().0;
    let color = |key: &str, fallback: u32| prefs::get(key).and_then(|v| u32::from_str_radix(&v, 16).ok()).unwrap_or(fallback);
    global::<CheckColors>().set(CheckColors([color("check-color1", custom[0]), color("check-color2", custom[1])]));
    // Preferences > Display > Text size;100% 時跟著系統的文字大小。
    let scale = TEXT_SIZES[number("text-size").unwrap_or(1).min(TEXT_SIZES.len() - 1)].1;
    set_font_scale((scale != 1.0).then_some(scale));
}

const TEXT_SIZES: [(&str, f32); 4] = [("90%", 0.9), ("100%", 1.0), ("115%", 1.15), ("125%", 1.25)];

/// Preferences > Folders: the extra resource folders are read once, at start.
fn load_extra_folders() {
    let (palettes, gradients, patterns) = (folder_pref("folder-palettes"), folder_pref("folder-gradients"), folder_pref("folder-patterns"));
    app_core::resources::set_extra_dirs(palettes.as_deref(), gradients.as_deref(), patterns.as_deref());
}

fn folder_preferences() -> impl IntoElement {
    let row = |label: &'static str, key: &'static str| {
        form_row(label, comment_input(label, move || {
            let _ = global::<ShortcutGen>().get();
            prefs::get(key).unwrap_or_default()
        }, move |t| prefs::set(key, (!t.is_empty()).then_some(t))))
    };
    view()
        .flex_col()
        .gap(px(GAP))
        .child(row("Brushes", "folder-brushes"))
        .child(row("Patterns", "folder-patterns"))
        .child(row("Gradients", "folder-gradients"))
        .child(row("Palettes", "folder-palettes"))
        .child(row("Icon theme", "icon-theme-folder"))
        .child(text(|| "Read when the program starts.").text_color(rgb(MUTED())))
}

/// Preferences > Color Management: what happens to an embedded profile, and the conversion defaults.
fn color_preferences() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(text(|| "Opening an image with a color profile").text_color(rgb(MUTED())))
        .child(pref_choice("color-profile-policy", &["Ask what to do", "Keep the embedded profile", "Convert to sRGB"], 0))
        .child(text(|| "Default rendering intent").text_color(rgb(MUTED())))
        .child(pref_choice("convert-intent", &["Perceptual", "Relative colorimetric", "Saturation", "Absolute colorimetric"], 1))
        .child(pref_switch("Black point compensation", "convert-bpc", true))
}

/// 改預設值後,New Layer 與 Merge Layers 的草稿重新取預設(否則沿用上次的選擇)。
fn set_dialog_default(key: &'static str, value: &str) {
    set_preference(key, value);
    global::<NewLayerDraft>().set(NewLayerDraft::default());
    global::<MergeDraft>().set(MergeDraft::default());
    seed_dialog_drafts();
    if key == "default-select-radius" && !no_document() {
        dispatch(Intent::SetSelectRadius(pref_value(key, 5.0) as u32));
    }
}

/// 選單表單型的對話框(索引色、圖層遮罩)把 Dialog Defaults 的值放進它們的草稿。
fn seed_dialog_drafts() {
    set_color_value("indexed", "colors", pref_value("default-indexed-colors", 256.0));
    set_color_value("indexed", "dither", pref_index("default-indexed-dither", 0) as f64);
    global::<InvertMask>().set(InvertMask(prefs::get("default-mask-invert").is_some_and(|v| v == "true")));
}

fn dialog_preferences() -> impl IntoElement {
    let current = |key: &'static str| {
        let _ = global::<ShortcutGen>().get();
        prefs::get(key)
    };
    let choice = move |key: &'static str, labels: &'static [&'static str]| {
        let mut row = radio_row();
        for (i, &label) in labels.iter().enumerate() {
            row = row.child(radio_chip(move || label.into(), move || current(key).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0) == i, move || set_dialog_default(key, &i.to_string())));
        }
        row
    };
    let switch = move |label: &'static str, key: &'static str| {
        let on = move || current(key).is_some_and(|v| v == "true");
        check_box(move || label.into(), on, move || set_dialog_default(key, if on() { "false" } else { "true" }))
    };
    let title = |t: &'static str| text(move || t).text_color(rgb(MUTED()));
    let number = move |label: &'static str, key: &'static str, fallback: f64, min: f64, max: f64| {
        let read = move || Some(current(key).and_then(|v| v.parse().ok()).unwrap_or(fallback));
        form_row(label, named_number_field(Some(label.into()), FIELD_L, read, Some(min), Some(max), move |v: f64| set_dialog_default(key, &v.to_string())))
    };
    view()
        .flex_col()
        .gap(px(GAP))
        .child(title("New layer"))
        .child(form_row("Layer name", comment_input("Default layer name", move || current("default-layer-name").unwrap_or_else(|| "Layer".into()), |t| set_dialog_default("default-layer-name", t))))
        .child(value_field("Opacity", "%", move || current("default-layer-opacity").and_then(|v| v.parse().ok()).unwrap_or(100.0), (0.0, 100.0), 100.0, |v| set_dialog_default("default-layer-opacity", &v.to_string())))
        .child(choice("default-layer-fill", &LAYER_FILLS))
        .child(form_row("Mode", native_select(
            "Default layer mode",
            select_trigger(FILL_W, move || default_layer_mode().1.to_owned()),
            blends().filter(|m| m.0 != gimp_engine::BlendMode::PassThrough).map(|(_, name)| entry(name, move || set_dialog_default("default-layer-mode", name))).collect(),
        )))
        .child(title("Add layer mask"))
        .child(switch("Invert mask", "default-mask-invert"))
        .child(title("Selection"))
        .child(number("Feather / grow / border radius", "default-select-radius", 5.0, 1.0, 500.0))
        .child(title("Convert to indexed"))
        .child(number("Maximum colors", "default-indexed-colors", 256.0, 2.0, 256.0))
        .child(choice("default-indexed-dither", &["None", "Floyd-Steinberg", "Low bleed", "Positioned"]))
        .child(title("Merge visible layers"))
        .child(choice("default-merge-type", &MERGE_TYPES))
        .child(switch("Merge within all groups", "default-merge-any-level"))
        .child(switch("Discard invisible layers", "default-merge-discard"))
}

fn toolbox_preferences() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(pref_switch("Use tool groups", "toolbox-groups", true))
        .child(pref_switch("Show foreground and background color", "toolbox-colors", true))
        .child(pref_switch("Show active image", "toolbox-image", false))
        .child(pref_switch("Show mascot", "toolbox-mascot", false))
}

/// 工具列的吉祥物:本專案自己畫的小水滴(GIMP 放的是 Wilber,不沿用)。
fn mascot() -> impl IntoElement {
    const DROP: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><path d="M24 4C24 4 9 22 9 31a15 13 0 0 0 30 0C39 22 24 4 24 4Z" fill="#4f9be8"/><circle cx="18" cy="29" r="4" fill="#fff"/><circle cx="30" cy="29" r="4" fill="#fff"/><circle cx="19" cy="30" r="2" fill="#1d2127"/><circle cx="29" cy="30" r="2" fill="#1d2127"/><path d="M19 37q5 4 10 0" fill="none" stroke="#1d2127" stroke-width="2" stroke-linecap="round"/></svg>"##;
    when(|| {
        let _ = global::<ShortcutGen>().get();
        prefs::get("toolbox-mascot").is_some_and(|v| v == "true")
    }, || svg(ImageSrc::svg_markup(DROP)).w(px(RAIL_W - GAP)).h(px(RAIL_W - GAP)))
}

/// 指標旁的工具圖示(GIMP 的 tool cursor);慣用手決定放右邊還是左邊。
fn tool_cursor_badge() -> impl IntoElement {
    when(|| {
        let _ = global::<ShortcutGen>().get();
        prefs::get("tool-cursor").is_some_and(|v| v == "true") && global::<Hover>().get().0.is_some()
    }, || {
        let at = || global::<Hover>().get().0.map_or((0.0, 0.0), |[x, y]| turned(x, y));
        let side = move || if pref_index("cursor-hand", 0) == 1 { -GAP - 16.0 } else { 12.0 };
        let name = || model().tool_id.as_ref().map_or("brush", |t| tool_icon(&t.0));
        view()
            .absolute()
            .left(move || px(at().0 + side()))
            .top(move || px(at().1 + 12.0))
            .pointer_events(nsh_core::PointerEvents::None)
            .child(when(move || name() == "brush", || icon("brush", 16.0)))
            .child(when(move || name() != "brush", move || icon(name(), 16.0)))
    })
}

/// 工具列下方的目前影像縮圖(GIMP 工具箱的 active image 區)。
fn toolbox_image() -> impl IntoElement {
    let side = move || {
        let _ = model().overview_serial;
        let (w, h) = session().image_size();
        let scale = (RAIL_W - GAP) / w.max(h).max(1) as f32;
        ((w as f32 * scale).max(1.0), (h as f32 * scale).max(1.0))
    };
    when(|| {
        let _ = global::<ShortcutGen>().get();
        prefs::get("toolbox-image").is_some_and(|v| v == "true")
    }, move || {
        view().w(move || px(side().0)).h(move || px(side().1)).child(image(move || {
            let _ = model().overview_serial;
            overview_src().unwrap_or_else(|| ImageSrc::rgba(1, 1, vec![0; 4]))
        }).w_full().h_full())
    })
}

fn snapping_preferences() -> impl IntoElement {
    view().flex_col().gap(px(GAP)).child(pref_number("Snapping distance (px)", "snap-distance", 8.0, 1.0, 255.0))
}

fn pref_value(key: &str, default: f64) -> f64 {
    prefs::get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn tool_preferences() -> impl IntoElement {
    const METHODS: [&str; 5] = ["none", "linear", "cubic", "nohalo", "lohalo"];
    let mut methods = radio_row();
    for (value, label) in METHODS.into_iter().zip(["None", "Linear", "Cubic", "NoHalo", "LoHalo"]) {
        let current = move || {
            let _ = global::<ShortcutGen>().get();
            prefs::get("default-interpolation").as_deref().unwrap_or("linear") == value
        };
        methods = methods.child(radio_chip(move || label.into(), current, move || set_preference("default-interpolation", value)));
    }
    view()
        .flex_col()
        .gap(px(GAP))
        .child(pref_number("Default threshold", "default-threshold", 15.0, 0.0, 255.0))
        .child(text(|| "Default interpolation").text_color(rgb(MUTED())))
        .child(methods)
        .child(pref_number("Filter history size", "filter-history-size", 10.0, 0.0, 100.0))
        .child(text(|| "Tool defaults are read when a tool is first used.").text_color(rgb(MUTED())))
}

fn display_preferences() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(pref_number("Monitor resolution (ppi)", "monitor-resolution", 96.0, 50.0, 1200.0))
        .child(pref_number("Command search history", "command-history-size", 100.0, 0.0, 1000.0))
        .child(pref_number("Marching ants step (ms)", "ants-step", renderer::ANTS_STEP_MS, 10.0, 10_000.0))
        .child(text(|| "Icon size").text_color(rgb(MUTED())))
        .child(pref_choice("icon-size", &["Small", "Medium", "Large", "Huge"], 1))
        .child(pref_switch("Show the tool icon next to the pointer", "tool-cursor", false))
        .child(text(|| "Cursor handedness").text_color(rgb(MUTED())))
        .child(pref_choice("cursor-hand", &["Right", "Left"], 0))
        .child(text(|| "Text size").text_color(rgb(MUTED())))
        .child(pref_choice("text-size", &["90%", "100%", "115%", "125%"], 1))
        .child(text(|| "Layer preview size").text_color(rgb(MUTED())))
        .child(pref_choice("layer-preview-size", &["Small", "Medium", "Large"], 1))
        .child(text(|| "Resource view").text_color(rgb(MUTED())))
        .child(pref_choice("resource-view", &["Grid", "List"], 0))
        .child(text(|| "Window title").text_color(rgb(MUTED())))
        .child(pref_choice("title-format", &["File name", "Zoom", "Image size"], 0))
        .child(text(|| "Initial zoom").text_color(rgb(MUTED())))
        .child(pref_choice("initial-zoom", &["Fit window", "100%"], 0))
        .child(text(|| "Navigation preview size").text_color(rgb(MUTED())))
        .child(pref_choice("nav-size", &["Small", "Medium", "Large"], 1))
        .child(pref_switch("Resize window on zoom", "resize-on-zoom", false))
        .child(pref_switch("Show brush outline", "brush-outline", true))
}

fn input_preferences() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(text(|| "Space bar").text_color(rgb(MUTED())))
        .child(pref_choice("space-action", &["Pan view", "Switch to Move tool", "No action"], 0))
        .child(text(|| "Middle button drag").text_color(rgb(MUTED())))
        .child(pref_choice("middle-action", &["Pan view", "Zoom view", "Rotate view"], 0))
}

fn pref_index(key: &str, default: usize) -> usize {
    prefs::get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// One of several choices kept in the preferences under `key`.
fn pref_choice(key: &'static str, labels: &'static [&'static str], default: usize) -> impl IntoElement {
    let mut row = radio_row();
    for (i, label) in labels.iter().copied().enumerate() {
        let current = move || {
            let _ = global::<ShortcutGen>().get();
            pref_index(key, default) == i
        };
        row = row.child(radio_chip(move || label.into(), current, move || set_preference(key, &i.to_string())));
    }
    row
}

/// Stores one preference and uses it right away.
fn set_preference(key: &str, value: &str) {
    prefs::set(key, Some(value));
    apply_preferences();
    global::<ShortcutGen>().update(|g| g.0 += 1);
}

fn preferences_dialog() -> impl IntoElement {
    let close = || global::<PrefsOpen>().set(PrefsOpen(false));
    let choice = |key: &'static str, labels: &[&'static str], current: fn() -> usize| {
        let mut row = radio_row();
        for (i, &label) in labels.iter().enumerate() {
            row = row.child(radio_chip(move || label.into(), move || current() == i, move || set_preference(key, &i.to_string())));
        }
        row
    };
    let custom = |key: &'static str, label: &'static str, at: usize| {
        labelled_hex_field(PREF_LABEL_W, label, move || global::<CheckColors>().get().0[at], move |c| set_preference(key, &format!("{c:06x}")))
    };
    let title = |t: &'static str| text(move || t).text_color(rgb(MUTED()));
    // 語言只在啟動時讀一次,改了下次啟動才生效。
    let languages = move || {
        let mut row = radio_row();
        for (value, label) in app_core::i18n::LANGUAGES {
            let current = move || {
                let _ = global::<ShortcutGen>().get();
                prefs::get("language").unwrap_or_default() == value
            };
            row = row.child(radio_chip(move || label.into(), current, move || set_preference("language", value)));
        }
        row
    };
    let general = move || {
        view()
            .flex_col()
            .gap(px(GAP))
            .child(title("Language"))
            .child(languages())
            .child(title("Restart to apply"))
            .child(title("Theme"))
            .child(choice("theme", &THEMES.map(|t| t.0), || {
                let _ = global::<ThemeGen>().get();
                THEMES.iter().position(|t| t.1 == theme::mode()).unwrap_or(0)
            }))
            .child(title("Transparency"))
            .child(choice("check-type", &CHECK_KINDS, || global::<Checks>().get().0))
            .child(title("Check size"))
            .child(choice("check-size", &CHECK_SIZES, || global::<Checks>().get().1))
            .child(when(|| global::<Checks>().get().0 == 6, move || {
                view().flex_col().gap(px(GAP)).child(custom("check-color1", "Checks color 1", 0)).child(custom("check-color2", "Checks color 2", 1))
            }))
    };
    // NSH 的 `tabs` 直向排列:上下鍵切換,螢幕閱讀器聽到的是一份分頁清單。
    let tab = |i: u8, label: &'static str| {
        let on = move || global::<PrefsTab>().get().0 == i;
        nsh_base::tab()
            .selected(on)
            .flex_row()
            .items_center()
            .h(px(FIELD_H))
            .px_2()
            .rounded(px(RADIUS))
            .bg(move || rgb(if on() { BTN_ON() } else { PANEL() }))
            .focus_visible(|s| s.border_1().border_color(rgb(BORDER())))
            .on_press(move |_: &()| global::<PrefsTab>().set(PrefsTab(i)))
            .child(text(move || label).text_color(move || rgb(fg_on(on()))))
    };
    let page = |i: u8| move || global::<PrefsTab>().get().0 == i;
    let p = panel()
        .child(closable_heading(|| "Preferences".into(), close))
        .child(
            view()
                .flex_row()
                .gap(px(GAP))
                .h(px(PREFS_H))
                .child(
                    nsh_base::tabs()
                        .orientation(Axis::Vertical)
                        .accessibility_label("Preferences")
                        .flex_col()
                        .w(px(PREFS_NAV_W))
                        .child(tab(0, "Interface"))
                        .child(tab(1, "New Image"))
                        .child(tab(2, "Image Grid"))
                        .child(tab(3, "Resources"))
                        .child(tab(4, "Import & Export"))
                        .child(tab(5, "Folders"))
                        .child(tab(6, "Color Management"))
                        .child(tab(7, "Toolbox"))
                        .child(tab(8, "Snapping"))
                        .child(tab(9, "Input"))
                        .child(tab(10, "Tool Options"))
                        .child(tab(11, "Display"))
                        .child(tab(12, "Dialog Defaults"))
                        .child(tab(13, "Help"))
                )
                .child(view().w(px(1.0)).bg(rgb(BORDER())))
                .child(scroll().w(px(DIALOG_WIDE)).h_full().child(
                    view()
                        .flex_col()
                        .px(px(GAP))
                        .child(when(page(0), general))
                        .child(when(page(1), new_image_preferences))
                        .child(when(page(2), grid_preferences))
                        .child(when(page(3), resource_preferences))
                        .child(when(page(4), import_preferences))
                        .child(when(page(5), folder_preferences))
                        .child(when(page(6), color_preferences))
                        .child(when(page(7), toolbox_preferences))
                        .child(when(page(8), snapping_preferences))
                        .child(when(page(9), input_preferences))
                        .child(when(page(10), tool_preferences))
                        .child(when(page(11), display_preferences))
                        .child(when(page(12), dialog_preferences))
                        .child(when(page(13), help::preferences))
                )),
        );
    overlay(|| global::<PrefsOpen>().get().0, "Preferences", close, p)
}

/// The tab of the Preferences dialog being shown.
#[derive(Clone, Default, PartialEq)]
struct PrefsTab(u8);

/// A number kept in the preferences under `key`; `fallback` is shown while it is not set.
fn pref_number(label: &'static str, key: &'static str, fallback: f64, min: f64, max: f64) -> impl IntoElement {
    let read = move || {
        let _ = global::<ShortcutGen>().get();
        Some(prefs::get(key).and_then(|v| v.parse().ok()).unwrap_or(fallback))
    };
    view()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .child(view().w(px(PREF_LABEL_W)).child(text(move || label).text_color(rgb(MUTED()))))
        .child(named_number_field(Some(label.into()), FIELD_L, read, Some(min), Some(max), move |v: f64| set_preference(key, &v.to_string())))
}

/// A preference that is on or off.
fn pref_switch(label: &'static str, key: &'static str, default: bool) -> impl IntoElement {
    let get = move || {
        let _ = global::<ShortcutGen>().get();
        prefs::get(key).map_or(default, |v| v == "true")
    };
    check_box(move || label.into(), get, move || set_preference(key, if get() { "false" } else { "true" }))
}

/// What happens to an image opened from another format than XCF.
fn import_preferences() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(pref_switch("Promote imported images to floating point precision", "import-promote-float", false))
        .child(pref_switch("Dither images when promoting to floating point", "import-promote-dither", true))
        .child(pref_switch("Add an alpha channel to imported images", "import-add-alpha", false))
        .child(pref_switch("Merge imported paths", "path-import-merge", false))
        .child(pref_switch("Scale imported paths to fit the image", "path-import-scale", false))
        .child(pref_switch("Export Exif data by default", "export-default-exif", true))
        .child(pref_switch("Export XMP data by default", "export-default-xmp", true))
        .child(pref_switch("Export IPTC data by default", "export-default-iptc", true))
        .child(pref_switch("Export the color profile by default", "export-default-profile", true))
}

/// GIMP's Default New Image: what File > New starts from.
fn new_image_preferences() -> impl IntoElement {
    let choice = |key: &'static str, labels: &[&'static str]| {
        let mut row = radio_row();
        for (i, &label) in labels.iter().enumerate() {
            let current = move || {
                let _ = global::<ShortcutGen>().get();
                prefs::get(key).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0) == i
            };
            row = row.child(radio_chip(move || label.into(), current, move || set_preference(key, &i.to_string())));
        }
        row
    };
    view()
        .flex_col()
        .gap(px(GAP))
        .child(pref_number("Width (px)", "new-width", 1920.0, 1.0, 524_288.0))
        .child(pref_number("Height (px)", "new-height", 1080.0, 1.0, 524_288.0))
        .child(pref_number("Resolution (ppi)", "new-resolution", 300.0, 1.0, 1_048_576.0))
        .child(choice("new-fill", &NEW_FILLS.map(|f| f.0)))
        .child(choice("new-gray", &["RGB color", "Grayscale"]))
}

fn grid_preferences() -> impl IntoElement {
    let mut styles = radio_row();
    for (i, label) in ["Intersections", "Dots", "Dashes", "Double dashes", "Solid"].into_iter().enumerate() {
        let current = move || {
            let _ = global::<ShortcutGen>().get();
            prefs::get("grid-style").and_then(|v| v.parse::<usize>().ok()).unwrap_or(4) == i
        };
        styles = styles.child(radio_chip(move || label.into(), current, move || set_preference("grid-style", &i.to_string())));
    }
    view()
        .flex_col()
        .gap(px(GAP))
        .child(styles)
        .child(pref_number("Spacing X", "grid-xspacing", 10.0, 1.0, 524_288.0))
        .child(pref_number("Spacing Y", "grid-yspacing", 10.0, 1.0, 524_288.0))
        .child(pref_number("Offset X", "grid-xoffset", 0.0, -524_288.0, 524_288.0))
        .child(pref_number("Offset Y", "grid-yoffset", 0.0, -524_288.0, 524_288.0))
        .child(labelled_hex_field(
            PREF_LABEL_W,
            "Grid background color",
            || {
                let _ = global::<ShortcutGen>().get();
                prefs::get("grid-bgcolor").and_then(|v| u32::from_str_radix(&v, 16).ok()).unwrap_or(0xffffff)
            },
            |c| set_preference("grid-bgcolor", &format!("{c:06x}")),
        ))
        .child(labelled_hex_field(
            PREF_LABEL_W,
            "Grid color",
            || {
                let _ = global::<ShortcutGen>().get();
                prefs::get("grid-color").and_then(|v| u32::from_str_radix(&v, 16).ok()).unwrap_or(0)
            },
            |c| set_preference("grid-color", &format!("{c:06x}")),
        ))
}

/// GIMP's System Resources: the undo history's limits. Applies to images opened afterwards.
fn resource_preferences() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(pref_number("Minimum undo levels", "undo-levels", 5.0, 0.0, 1024.0))
        .child(pref_number("Maximum undo memory (MB)", "undo-size", work_state::default_undo_mb() as f64, 0.0, 1_048_576.0))
        .child(pref_number("Confirm new images larger than (MB)", "max-new-image-size", NEW_IMAGE_CONFIRM_MB, 1.0, 1_048_576.0))
        .child(pref_switch("Keep record of used files", "keep-record", true))
        .child(pref_number("Threads (after restart)", "threads", app_core::default_threads() as f64, 1.0, std::thread::available_parallelism().map_or(1, |n| n.get()) as f64))
}

/// File > Open as Layers: the picked files' layers go onto the current image.
fn open_as_layers() {
    spawn_detached(async move {
        let picked = FileDialog::new()
            .title(tr("Open as Layers"))
            .button_label(tr("Open"))
            .filter(images_filter())
            .open_files()
            .await;
        match picked {
            Ok(paths) => paths.into_iter().for_each(|path| dispatch(Intent::OpenAsLayers(path))),
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Open failed: {e}"))),
        }
    });
}

/// File > Open as Link Layer: a layer that remembers its file.
fn open_as_link_layer() {
    spawn_detached(async move {
        let picked = FileDialog::new()
            .title(tr("Open as Link Layer"))
            .button_label(tr("Open"))
            .filter(images_filter())
            .open_files()
            .await;
        match picked {
            Ok(paths) => paths.into_iter().for_each(|path| dispatch(Intent::OpenAsLinkLayer(path))),
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Open failed: {e}"))),
        }
    });
}

/// Window > Tabs Position (GIMP also offers left and right; the tab strip here is horizontal only).
fn tabs_at_bottom() -> bool {
    let _ = global::<ShortcutGen>().get();
    pref_index("tabs-position", 0) == 1
}

/// The tab strip: one tab per document (name, unsaved mark, close button); the active one is on the accent colour.
fn doc_tab() -> impl IntoElement {
    let tab = |item: ReadSignal<(usize, Tab)>, _i: ReadSignal<usize>| {
        let active = move || global::<Tabs>().get().1 == item.get().0;
        let close = button()
            .w(px(24.0))
            .h(px(24.0))
            .flex_row()
            .items_center()
            .justify_center()
            .text_color(rgb(TEXT()))
            .on_press(move || close_tab(item.get_untracked().0))
            .tooltip(hint(|| "Close image".into()))
            .child(icon("close", 16.0));
        // The current tab scrolls into view (a new or switched-to tab may be past the edge of the tab list).
        let me = element_ref();
        effect(move || {
            if active() {
                // After the render: a new tab's element exists only once this update has rendered.
                nsh_core::element::after_render(move || me.reveal(nsh_core::RevealOptions::default()));
            }
        });
        // NSH's `tab`: selected state and keyboard (arrows move between tabs) are the component's; its press selects.
        let name = nsh_base::tab()
            .element_ref(&me)
            .selected(active)
            .flex_row()
            .items_center()
            .gap(px(GAP))
            .px(px(10.0))
            .h(px(TAB_H))
            .on_press(move |_: &()| workspace().activate(item.get_untracked().0))
            .child(raw_text(move || {
                let t = item.get().1;
                let name = if t.name == "Untitled" { tr(&t.name) } else { t.name };
                    if t.dirty { format!("• {name}") } else { name }
            })
            .text_color(move || rgb(if active() { TEXT() } else { MUTED() })))
            .child(close);
        // Dragging a tab onto another moves it there.
        view()
            .drag_value(nsh_core::DragValue::new(TabDrag(item.get_untracked().0)))
            .can_drop(|v: &nsh_core::DragValue| v.downcast_ref::<TabDrag>().is_some())
            .on_drop(move |e: &nsh_core::DragEvent| {
                if let Some(&TabDrag(from)) = e.value.downcast_ref::<TabDrag>() {
                    workspace().move_tab(from, item.get_untracked().0);
                    refresh_model();
                }
            })
            .child(name)
    };
    // One underline that slides to the selected tab (NSH's `tabs` indicator).
    let track = nsh_base::tabs()
        .orientation(Axis::Horizontal)
        .accessibility_label("Documents")
        .flex_row()
        .self_start()
        .gap(px(GAP))
        .indicator_style(|s| s.bottom_0().h(px(UNDERLINE)).bg(rgb(BTN_ON())))
        .child(each(
            || global::<Tabs>().get().0.into_iter().enumerate().collect::<Vec<_>>(),
            |t: &(usize, Tab)| t.0,
            tab,
        ));
    // Many documents scroll sideways instead of running off the window.
    view().flex_row().items_center().h(px(TAB_H)).bg(rgb(BG())).child(scroll().horizontal().flex_1().min_w(px(0.0)).child(view().px(px(PAD)).child(track)))
}

/// The close question, centred over the whole window; it covers the window so nothing underneath takes clicks.
fn gallery_dialog() -> impl IntoElement {
    let close = || global::<GalleryOpen>().set(GalleryOpen(false));
    let panel = panel().child(closable_heading(|| "UI Gallery".into(), close)).child(gallery());
    overlay(|| global::<GalleryOpen>().get().0, "UI Gallery", close, panel)
}

#[derive(Clone, Copy, Default, PartialEq)]
struct AboutOpen(bool);

/// Help > About:名稱、版本與授權。
fn about_dialog() -> impl IntoElement {
    let close = || global::<AboutOpen>().set(AboutOpen(false));
    let p = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| "About gimp-rust".into(), close))
        .child(text(|| concat!("Version ", env!("CARGO_PKG_VERSION"))).text_color(rgb(MUTED())))
        .child(text(|| "An image editor written in Rust, following GIMP.").text_color(rgb(MUTED())))
        .child(text(|| "License: GPL-3.0-or-later").text_color(rgb(MUTED())));
    overlay(|| global::<AboutOpen>().get().0, "About", close, p)
}

fn close_dialog() -> impl IntoElement {
    let open = || global::<CloseOpen>().get().0;
    let panel = view()
        .flex_col()
        .gap(px(GAP))
        .p(px(PAD))
        .bg(rgb(PANEL()))
        .border_1()
        .border_color(rgb(BORDER()))
        .child(heading(|| if matches!(global::<CloseTarget>().get(), CloseTarget::Revert(_)) { "Revert Image" } else { "Close Image" }.into()))
        .child(text(|| if matches!(global::<CloseTarget>().get(), CloseTarget::Revert(_)) { "Revert and discard unsaved changes?".to_owned() } else { "Close and discard unsaved changes?".to_owned() }).text_color(rgb(TEXT())))
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(GAP))
                .child(chip(|| "Keep editing".into(), || false, || global::<CloseOpen>().set(CloseOpen(false))))
                .child(when(|| matches!(global::<CloseTarget>().get(), CloseTarget::Tab(_)), || primary_chip(|| "Save and close".into(), save_and_close)))
                .child(chip(|| if matches!(global::<CloseTarget>().get(), CloseTarget::Revert(_)) { "Revert".into() } else { "Discard and close".into() }, || false, confirm_close)),
        );
    overlay(open, "Close Image", || global::<CloseOpen>().set(CloseOpen(false)), panel)
}

/// A modal dialog (NSH's `dialog`: keyboard focus stays inside, screen readers hear `label`, Escape reports `close`)
/// centring `panel` over the whole window, so nothing underneath takes clicks.
fn overlay(open: impl Fn() -> bool + 'static, label: &'static str, close: impl Fn() + Clone + 'static, panel: impl IntoElement + Clone + 'static) -> impl IntoElement {
    placed_overlay(false, open, label, close, panel)
}

/// `overlay` for a dialog that previews on the canvas: at the top right, so the middle of the image stays visible.
fn preview_overlay(open: impl Fn() -> bool + 'static, label: &'static str, close: impl Fn() + Clone + 'static, panel: impl IntoElement + Clone + 'static) -> impl IntoElement {
    placed_overlay(true, open, label, close, panel)
}

fn placed_overlay(aside: bool, open: impl Fn() -> bool + 'static, label: &'static str, close: impl Fn() + Clone + 'static, panel: impl IntoElement + Clone + 'static) -> impl IntoElement {
    // 有焦點的輸入欄位隨對話框卸載時不會收到 `on_blur`,停用快捷鍵的旗標要在這裡收掉。
    let open = Rc::new(open);
    let (shown, was) = (open.clone(), Cell::new(false));
    effect(move || {
        let now = shown();
        if was.replace(now) && !now {
            global::<ChooserOpen>().set(ChooserOpen(false));
        }
    });
    when(move || open(), move || {
        let close = close.clone();
        let frame = view().absolute().top_0().left_0().right_0().bottom_0().flex_col();
        let frame = if aside { frame.items_end().justify_start().p(px(PAD)) } else { frame.items_center().justify_center() };
        nsh_base::dialog()
            .label(label)
            .animation(nsh_core::ModalAnimation::None)
            .on_cancel(move || close())
            .child(frame.child(help::with_help_button(panel.clone())))
    })
}

fn panel() -> View {
    view().flex_col().gap(px(GAP)).p(px(PAD)).bg(rgb(PANEL())).border_1().border_color(rgb(BORDER()))
}

/// 對話框的標題列(NSH 的 `dialog` 沒有看得見的標題,`label` 只給螢幕閱讀器):每個面板的第一個子元件。
fn heading(title: impl Fn() -> String + 'static) -> View {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(text(title).text_size(px(TITLE_SIZE)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT())))
        .child(hairline())
}

/// [`heading`] 右端帶關閉鈕的版本。
fn closable_heading(title: impl Fn() -> String + 'static, close: impl Fn() + 'static) -> View {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(GAP))
                .child(view().flex_1().child(text(title).text_size(px(TITLE_SIZE)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT()))))
                .child(
                    button()
                        .accessibility_label("Close")
                        .w(px(FIELD_H))
                        .h(px(FIELD_H))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS))
                        .text_color(rgb(TEXT()))
                        .hover(|s| s.bg(rgb(HOVER())))
                        .focus_visible(|s| s.bg(rgb(HOVER())))
                        .on_press(close)
                        .child(icon("close", 16.0)),
                )
                // 開了說明鈕時,右上角留給它(`help::with_help_button` 疊在面板上)。
                .child(when(help::buttons_shown, || view().w(px(FIELD_H)))),
        )
        .child(hairline())
}

fn unit_chips(get: impl Fn() -> gimp_engine::Unit + Clone + 'static, set: impl Fn(gimp_engine::Unit) + Clone + 'static) -> impl IntoElement {
    let mut row = radio_row();
    for u in gimp_engine::Unit::ALL {
        let (g, s) = (get.clone(), set.clone());
        row = row.child(radio_chip(move || u.abbreviation().into(), move || g() == u, move || s(u)));
    }
    row
}

fn layout_draft() -> (f64, f64, f64, f64, gimp_engine::Unit) {
    let (m, d) = (model(), global::<LayoutDraft>().get());
    (
        d.w.unwrap_or(m.image_size.0 as f64),
        d.h.unwrap_or(m.image_size.1 as f64),
        d.xres.unwrap_or(m.resolution.x),
        d.yres.unwrap_or(m.resolution.y),
        d.unit.unwrap_or(m.unit),
    )
}

fn edit_layout(f: impl FnOnce(&mut LayoutDraft)) {
    let mut d = global::<LayoutDraft>().get();
    f(&mut d);
    global::<LayoutDraft>().set(d);
}

/// Edit > Settings. The Layout tab holds what an XCF file stores about the page: size, resolution and unit.
/// A labelled `#rrggbb` input: applied as soon as the text is a whole colour.
fn hex_field(label: &'static str, value: impl Fn() -> u32 + 'static, set: impl Fn(u32) + 'static) -> impl IntoElement {
    labelled_hex_field(110.0, label, value, set)
}

fn labelled_hex_field(label_w: f32, label: &'static str, value: impl Fn() -> u32 + 'static, set: impl Fn(u32) + 'static) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .child(view().w(px(label_w)).child(text(move || label).text_color(rgb(MUTED()))))
        .child(
            nsh_core::element::input()
                .label(label)
                .value(move || format!("#{:06x}", value()))
                .on_change(move |t: &str| {
                    let h = t.trim().trim_start_matches('#');
                    if h.len() == 6 {
                        if let Ok(c) = u32::from_str_radix(h, 16) {
                            set(c);
                        }
                    }
                })
                .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
                .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
                .flex_1()
                .h(px(FIELD_H))
                .px_2()
                .rounded(px(RADIUS))
                .bg(rgb(BTN()))
                .border_1()
                .border_color(rgb(BORDER()))
                .text_color(rgb(TEXT())),
        )
}

/// The unit of the Print Size fields: the image's, or millimetres when it counts in pixels.
fn print_unit() -> gimp_engine::Unit {
    match model().unit {
        gimp_engine::Unit::Pixel => gimp_engine::Unit::Millimeter,
        unit => unit,
    }
}

/// One side of the printed image (0 width, 1 height) in `print_unit`.
fn print_side(axis: usize) -> f64 {
    let (w, h) = model().image_size;
    let (_, _, xres, yres, _) = layout_draft();
    print_unit().from_pixels([w, h][axis] as f64, [xres, yres][axis])
}

/// GIMP's Print Size (`print-size-dialog.c`): the pixels stay, only the resolution changes. The two resolutions keep
/// their ratio when a size is typed; a typed resolution sets both while they are equal (the linked chain).
fn print_size_dialog() -> impl IntoElement {
    let close = || {
        global::<LayoutDraft>().set(LayoutDraft::default());
        global::<PrintSizeOpen>().set(PrintSizeOpen(false));
    };
    let apply = move || {
        let (_, _, xres, yres, _) = layout_draft();
        let m = model();
        if (xres, yres) != (m.resolution.x, m.resolution.y) {
            dispatch(Intent::SetResolution(gimp_engine::Resolution { x: xres, y: yres }, m.unit));
        }
        close();
    };
    let (low, high) = (gimp_engine::model::MIN_RESOLUTION, gimp_engine::model::MAX_RESOLUTION);
    let set_size = move |axis: usize, v: f64| {
        if v > 0.0 {
            let factor = print_side(axis) / v;
            let (_, _, xres, yres, _) = layout_draft();
            edit_layout(|d| (d.xres, d.yres) = (Some((xres * factor).clamp(low, high)), Some((yres * factor).clamp(low, high))));
        }
    };
    let set_resolution = move |axis: usize, v: f64| {
        let (_, _, xres, yres, _) = layout_draft();
        let linked = xres == yres;
        edit_layout(|d| {
            if axis == 0 || linked {
                d.xres = Some(v);
            }
            if axis == 1 || linked {
                d.yres = Some(v);
            }
        });
    };
    let row = |label: &'static str, field: View| view().flex_row().items_center().justify_between().gap(px(GAP)).child(text(move || label).text_color(rgb(MUTED()))).child(field);
    let side = move |axis: usize| view().child(size_field(if axis == 0 { "Width" } else { "Height" }, || print_unit().from_pixels(image_ppi(), image_ppi()), move || Some((print_side(axis) * 1000.0).round() / 1000.0), 0.001, f64::MAX, move |v| set_size(axis, v)));
    let resolution = move |axis: usize| {
        view().child(number_field(FIELD_L, move || Some(if axis == 0 { layout_draft().2 } else { layout_draft().3 }), Some(low), Some(high), move |v| set_resolution(axis, v)))
    };
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "Print Size".into()))
        .child(row("Width", side(0)))
        .child(row("Height", side(1)))
        .child(text(|| format!("Unit: {}", print_unit().abbreviation())).text_color(rgb(MUTED())))
        .child(row("X resolution (ppi)", resolution(0)))
        .child(row("Y resolution (ppi)", resolution(1)))
        .child(
            dialog_buttons(close, || "Apply".into(), apply),
        );
    overlay(|| global::<PrintSizeOpen>().get().0, "Print Size", close, content)
}

/// Image > Metadata: `View` lists every entry, `Edit` holds the values being typed.
#[derive(Clone, Default, PartialEq)]
enum MetadataDialog {
    #[default]
    Closed,
    View(Vec<String>),
    Edit([String; 5]),
}

fn view_metadata() {
    let lines = session().metadata().0.into_iter().map(|(group, name, value)| format!("{group} · {name}: {value}")).collect();
    global::<MetadataDialog>().set(MetadataDialog::View(lines));
}

fn edit_metadata() {
    global::<MetadataDialog>().set(MetadataDialog::Edit(session().metadata().1));
}

fn metadata_dialog() -> impl IntoElement {
    let close = || global::<MetadataDialog>().set(MetadataDialog::Closed);
    let editing = || matches!(global::<MetadataDialog>().get(), MetadataDialog::Edit(_));
    let lines = || match global::<MetadataDialog>().get() {
        MetadataDialog::View(lines) => lines.into_iter().enumerate().collect(),
        _ => Vec::new(),
    };
    let line = |item: ReadSignal<(usize, String)>, _: ReadSignal<usize>| text(move || item.get().1).text_color(rgb(TEXT()));
    let fields = move || {
        let mut column = view().flex_col().gap(px(GAP));
        for (i, (_, label)) in app_core::METADATA_FIELDS.iter().enumerate() {
            column = column.child(form_row(label, comment_input(label, move || match global::<MetadataDialog>().get() {
                MetadataDialog::Edit(values) => values[i].clone(),
                _ => String::new(),
            }, move |t| {
                if let MetadataDialog::Edit(mut values) = global::<MetadataDialog>().get_untracked() {
                    values[i] = t.to_owned();
                    global::<MetadataDialog>().set(MetadataDialog::Edit(values));
                }
            })));
        }
        column
    };
    let content = panel()
        .min_w(px(DIALOG_WIDE))
        .child(closable_heading(move || if editing() { "Edit Metadata" } else { "View Metadata" }.to_owned(), close))
        .child(when(editing, fields))
        .child(when(move || !editing(), move || scroll().max_h(px(DIALOG_BODY_MAX)).child(view().flex_col().gap(px(GAP)).child(each(lines, |p: &(usize, String)| p.clone(), line)))))
        .child(button_row()
            .child(when(editing, move || chip(|| "Cancel".into(), || false, close)))
            .child(when(editing, move || primary_chip(|| "OK".into(), move || {
                if let MetadataDialog::Edit(values) = global::<MetadataDialog>().get_untracked() {
                    close();
                    session().run_command("Edit Metadata", |doc| gimp_engine::Command::SetMetadata { doc, values: values.to_vec() });
                }
            }))));
    overlay(|| global::<MetadataDialog>().get() != MetadataDialog::Closed, "Metadata", close, content)
}

/// Image > Image Properties is showing.
#[derive(Clone, Default, PartialEq)]
struct PropertiesOpen(bool);

/// What the comment field of Image Properties holds until the dialog closes.
#[derive(Clone, Default, PartialEq)]
struct CommentDraft(Option<String>);

/// GIMP's Image Properties, the values this program has.
fn image_properties() -> Vec<(&'static str, String)> {
    let m = model();
    let (w, h) = m.image_size;
    let mm = |px: u32, ppi: f64| px as f64 / ppi * 25.4;
    let precision = m.precision.and_then(|p| PRECISIONS.iter().find(|q| q.0 == p)).map_or("", |q| q.1);
    let (bits, kind) = precision.split_once(' ').unwrap_or((precision, ""));
    let size = m.file.as_ref().and_then(|f| std::fs::metadata(f).ok()).map(|f| format!("{:.1} KiB", f.len() as f64 / 1024.0));
    let profile = match m.profile_name.as_str() {
        "" if m.gray => "Built-in grayscale".to_owned(),
        "" => "Built-in sRGB".to_owned(),
        name => name.to_owned(),
    };
    vec![
        ("Size in pixels", format!("{w} × {h} pixels")),
        ("Print size", format!("{:.2} × {:.2} mm", mm(w, m.resolution.x), mm(h, m.resolution.y))),
        ("Resolution", format!("{:.0} × {:.0} ppi", m.resolution.x, m.resolution.y)),
        ("File", m.file.clone().unwrap_or_else(|| "(not saved)".into())),
        ("Layers", m.layers.len().to_string()),
        ("Channels", m.channels.len().to_string()),
        ("Paths", m.paths.len().to_string()),
        ("Color space", if m.indexed { "Indexed color" } else if m.gray { "Grayscale" } else { "RGB color" }.to_owned()),
        ("Precision", format!("{bits} {} {kind}", if m.linear { "linear" } else { "non-linear" })),
        ("Color profile", profile),
        ("File size", size.unwrap_or_else(|| "(not saved)".into())),
        ("Undo steps", m.history_current.to_string()),
        ("Redo steps", (m.history.len() - m.history_current).to_string()),
    ]
}

/// What the New Layer dialog holds (`None` size = the image's).
#[derive(Clone, PartialEq)]
struct NewLayerDraft {
    name: String,
    mode: gimp_engine::BlendMode,
    opacity: f64,
    /// Index into `LAYER_FILLS`.
    fill: usize,
    size: (Option<f64>, Option<f64>),
    offset: (f64, f64),
}

impl Default for NewLayerDraft {
    fn default() -> Self {
        // GIMP's defaults: Normal, 100 %, transparency, the image's size.
        // Preferences > Dialog Defaults 可改。
        let name = prefs::get("default-layer-name").unwrap_or_else(|| "Layer".into());
        Self { name, mode: default_layer_mode().0, opacity: pref_value("default-layer-opacity", 100.0), fill: pref_index("default-layer-fill", 0).min(3), size: (None, None), offset: (0.0, 0.0) }
    }
}

/// Preferences > Dialog Defaults 的圖層模式(用模式名稱記)。
fn default_layer_mode() -> (gimp_engine::BlendMode, &'static str) {
    let saved = prefs::get("default-layer-mode");
    blends().find(|m| saved.as_deref() == Some(m.1)).unwrap_or((gimp_engine::BlendMode::Normal, "Normal"))
}

const LAYER_FILLS: [&str; 4] = ["Transparency", "Foreground color", "Background color", "White"];

#[derive(Clone, Default, PartialEq)]
struct NewLayerOpen(bool);

fn new_layer_dialog() -> impl IntoElement {
    let draft = || global::<NewLayerDraft>().get();
    let edit = |f: &dyn Fn(&mut NewLayerDraft)| {
        let mut d = global::<NewLayerDraft>().get_untracked();
        f(&mut d);
        global::<NewLayerDraft>().set(d);
    };
    let close = || global::<NewLayerOpen>().set(NewLayerOpen(false));
    let mode_entries = blends().filter(|m| m.0 != gimp_engine::BlendMode::PassThrough).map(|(mode, name)| entry(name, move || edit(&|d| d.mode = mode))).collect();
    let mode_name = move || blends().find(|m| m.0 == draft().mode).map_or("Normal", |m| m.1).to_owned();
    let side = |label: &'static str, height: bool| {
        let current = move || {
            let (w, h) = model().image_size;
            let d = draft();
            Some(if height { d.size.1.unwrap_or(h as f64) } else { d.size.0.unwrap_or(w as f64) })
        };
        size_field(label, image_ppi, current, 1.0, 262_144.0, move |v| edit(&|d| if height { d.size.1 = Some(v) } else { d.size.0 = Some(v) }))
    };
    let offset = |label: &'static str, y: bool| {
        size_field(label, image_ppi, move || Some(if y { draft().offset.1 } else { draft().offset.0 }), -262_144.0, 262_144.0, move |v| edit(&|d| if y { d.offset.1 = v } else { d.offset.0 = v }))
    };
    let mut fills = radio_row();
    for (i, label) in LAYER_FILLS.into_iter().enumerate() {
        fills = fills.child(radio_chip(move || label.into(), move || draft().fill == i, move || edit(&|d| d.fill = i)));
    }
    let ok = move || {
        let d = draft();
        let m = model();
        let (w, h) = m.image_size;
        let rgb = |c: [u8; 3]| gimp_engine::Rgba { r: c[0] as f32 / 255.0, g: c[1] as f32 / 255.0, b: c[2] as f32 / 255.0, a: 1.0 };
        let fill = [None, Some(rgb(m.foreground)), Some(rgb(m.background)), Some(rgb([255; 3]))][d.fill.min(3)];
        close();
        dispatch(Intent::NewLayer {
            name: d.name,
            width: d.size.0.map_or(w, |v| v.round() as u32),
            height: d.size.1.map_or(h, |v| v.round() as u32),
            offset_x: d.offset.0 as i32,
            offset_y: d.offset.1 as i32,
            opacity: (d.opacity / 100.0) as f32,
            blend: d.mode,
            fill,
        });
    };
    let p = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "New Layer".into()))
        .child(form_row("Layer name", comment_input("Layer name", move || draft().name, move |t| edit(&|d| d.name = t.to_owned()))))
        .child(form_row("Mode", native_select("Layer mode", select_trigger(FILL_W, mode_name), mode_entries)))
        .child(value_field("Opacity", "%", move || draft().opacity, (0.0, 100.0), 100.0, move |v| edit(&|d| d.opacity = v)))
        .child(view().flex_row().gap(px(GAP)).child(side("Width", false)).child(side("Height", true)))
        .child(view().flex_row().gap(px(GAP)).child(offset("Offset X", false)).child(offset("Offset Y", true)))
        .child(fills)
        .child(dialog_buttons(close, || "Create layer".into(), ok));
    overlay(|| global::<NewLayerOpen>().get().0, "New Layer", close, p)
}

/// Image > Merge Visible Layers… (GIMP's defaults: expanded as necessary, within the active group, hidden layers kept).
#[derive(Clone, PartialEq)]
struct MergeDraft {
    open: bool,
    merge: usize,
    discard_invisible: bool,
    any_level: bool,
}

impl Default for MergeDraft {
    fn default() -> Self {
        let on = |key: &str| prefs::get(key).is_some_and(|v| v == "true");
        Self { open: false, merge: pref_index("default-merge-type", 0).min(2), discard_invisible: on("default-merge-discard"), any_level: on("default-merge-any-level") }
    }
}

const MERGE_TYPES: [&str; 3] = ["Expanded as necessary", "Clipped to image", "Clipped to bottom layer"];

fn merge_dialog() -> impl IntoElement {
    use gimp_engine::command::MergeType;
    let draft = || global::<MergeDraft>().get();
    let edit = |f: &dyn Fn(&mut MergeDraft)| {
        let mut d = global::<MergeDraft>().get_untracked();
        f(&mut d);
        global::<MergeDraft>().set(d);
    };
    let close = move || edit(&|d| d.open = false);
    let mut kinds = radio_row().flex_col();
    for (i, label) in MERGE_TYPES.into_iter().enumerate() {
        kinds = kinds.child(radio_chip(move || label.into(), move || draft().merge == i, move || edit(&|d| d.merge = i)));
    }
    let ok = move || {
        let d = draft();
        close();
        let merge = [MergeType::ExpandAsNecessary, MergeType::ClipToImage, MergeType::ClipToBottomLayer][d.merge.min(2)];
        dispatch(Intent::MergeVisibleWith { merge, discard_invisible: d.discard_invisible, active_group_only: !d.any_level });
    };
    let p = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "Merge Layers".into()))
        .child(kinds)
        .child(toggle_chip(|| "Merge within active group only".into(), move || !draft().any_level, move || edit(&|d| d.any_level = !d.any_level)))
        .child(toggle_chip(|| "Discard invisible layers".into(), move || draft().discard_invisible, move || edit(&|d| d.discard_invisible = !d.discard_invisible)))
        .child(dialog_buttons(close, || "Merge".into(), ok));
    overlay(move || draft().open, "Merge Layers", close, p)
}

fn properties_dialog() -> impl IntoElement {
    // 註解在關閉時套用一次,一次編輯只留一個復原步驟。
    let close = || {
        if let CommentDraft(Some(comment)) = global::<CommentDraft>().get_untracked() {
            if comment != model().comment {
                dispatch(Intent::SetImageComment(comment));
            }
            global::<CommentDraft>().set(CommentDraft(None));
        }
        global::<PropertiesOpen>().set(PropertiesOpen(false))
    };
    let mut p = panel().min_w(px(DIALOG_W)).child(closable_heading(|| "Image Properties".into(), close));
    for i in 0..image_properties().len() {
        p = p.child(
            view()
                .flex_row()
                .justify_between()
                .gap(px(PAD))
                .child(text(move || image_properties()[i].0).text_color(rgb(MUTED())))
                .child(text(move || image_properties()[i].1.clone()).text_color(rgb(TEXT()))),
        );
    }
    let p = p.child(form_row("Comment", comment_input("Image comment", || global::<CommentDraft>().get().0.unwrap_or_else(|| model().comment), |t| global::<CommentDraft>().set(CommentDraft(Some(t.to_owned()))))));
    overlay(|| global::<PropertiesOpen>().get().0, "Image Properties", close, p)
}

fn settings_dialog() -> impl IntoElement {
    let apply = || {
        let (w, h, xres, yres, unit) = layout_draft();
        let m = model();
        let size = (w.max(1.0) as u32, h.max(1.0) as u32);
        if size != m.image_size {
            dispatch(Intent::ResizeCanvas { width: size.0, height: size.1, offset_x: 0, offset_y: 0 });
        }
        if (xres, yres) != (m.resolution.x, m.resolution.y) || unit != m.unit {
            dispatch(Intent::SetResolution(gimp_engine::Resolution { x: xres, y: yres }, unit));
        }
        global::<LayoutDraft>().set(LayoutDraft::default());
    };
    let size_text = || {
        let (w, h, xres, yres, unit) = layout_draft();
        let d = unit.digits();
        format!("{:.d$} × {:.d$} {}", unit.from_pixels(w, xres), unit.from_pixels(h, yres), unit.abbreviation())
    };
    let ppi = (gimp_engine::model::MIN_RESOLUTION, gimp_engine::model::MAX_RESOLUTION);
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| "Settings".into(), || global::<SettingsOpen>().set(SettingsOpen(false))))
        .child(
            view()
                .flex_row()
                .gap(px(GAP))
                .child(chip(|| "Layout".into(), || true, || {}))
                .child(view()),
        )
        .child(value_field("Width", "px", || layout_draft().0, (1.0, 262_144.0), 8000.0, |v| edit_layout(|d| d.w = Some(v.round()))))
        .child(value_field("Height", "px", || layout_draft().1, (1.0, 262_144.0), 8000.0, |v| edit_layout(|d| d.h = Some(v.round()))))
        .child(text(size_text).text_color(rgb(TEXT())))
        .child(value_field("Resolution X", "ppi", || layout_draft().2, ppi, 1200.0, |v| edit_layout(|d| d.xres = Some(v))))
        .child(value_field("Resolution Y", "ppi", || layout_draft().3, ppi, 1200.0, |v| edit_layout(|d| d.yres = Some(v))))
        .child(unit_chips(|| layout_draft().4, |u| edit_layout(|d| d.unit = Some(u))))
        .child(when(|| global::<Checks>().get().0 == 6, || {
            view()
                .flex_col()
                .gap(px(GAP))
                .child(hex_field("Checks color 1", || global::<CheckColors>().get().0[0], |c| global::<CheckColors>().set(CheckColors([c, global::<CheckColors>().get_untracked().0[1]]))))
                .child(hex_field("Checks color 2", || global::<CheckColors>().get().0[1], |c| global::<CheckColors>().set(CheckColors([global::<CheckColors>().get_untracked().0[0], c]))))
        }))
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(GAP))
                .child(primary_chip(|| "Apply".into(), apply)),
        );
    overlay(|| global::<SettingsOpen>().get().0, "Settings", || global::<SettingsOpen>().set(SettingsOpen(false)), content)
}

/// View > Display color management: rendering intents and black point compensation of the display transform.
/// The curve graph's side in pixels.
const CURVE_SIZE: u32 = 256;
/// Half the side of a control point's square.
const CURVE_HANDLE: f32 = 4.0;

/// The graph as a picture: the channel's histogram behind (`GimpCurveView` is a `GimpHistogramView`; linear or logarithmic),
/// the quarter grid, then the selected channel's curve.
fn curve_picture() -> Painter {
    let side = CURVE_SIZE as f32;
    let editor = global::<CurvesDraft>().get().0;
    let _ = model().histogram_serial;
    let histogram = session().histogram();
    use app_core::HistogramChannel as H;
    let channel = [H::Value, H::Red, H::Green, H::Blue, H::Alpha][editor.channel().min(4)];
    let max = histogram.as_ref().map_or(0.0, |h| h.maximum(channel));
    let mut p = curve_grid(side, side);
    if let Some(h) = histogram.as_ref().filter(|_| max > 0.0) {
        p = p.fill_color(rgb(BTN()));
        for x in 0..CURVE_SIZE as usize {
            let v = h.value(channel, x * h.len() / CURVE_SIZE as usize);
            // `gimphistogramview.c`:對數刻度畫 log(value) 對 log(max)。
            let t = if editor.log_scale { if v > 1.0 { v.ln() / max.ln().max(f64::MIN_POSITIVE) } else { 0.0 } } else { v / max };
            let tall = (t.min(1.0) as f32 * (side - 1.0)).floor() + 1.0;
            if t > 0.0 {
                p = p.fill_rect(px(x as f32), px(side - tall), px(1.0), px(tall));
            }
        }
    }
    let tint = match editor.channel() {
        1 => CH_RED(),
        2 => CH_GREEN(),
        3 => CH_BLUE(),
        _ => TEXT(),
    };
    curve_line(p, &editor.samples(), side, side, tint)
}

thread_local! {
    /// 曲線圖上還沒套用的最後一次拖曳。
    static LATEST_MOVE: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

/// 拖曳事件來得比套用快時只留最新的一個,由畫面的 tick 套用;逐一套用的話,放開後曲線還在慢慢追。
fn latest_move(f: impl FnOnce() + 'static) {
    LATEST_MOVE.set(Some(Box::new(f)));
}

fn flush_move() {
    let latest = LATEST_MOVE.take();
    if let Some(f) = latest {
        f();
    }
}

/// 曲線圖的格線(4×4)。直接畫在 `canvas` 上:每次重畫都換 `image` 的話,圖要重新載入才看得到。
fn curve_grid(w: f32, h: f32) -> Painter {
    let mut p = Painter::new().fill_color(rgb(BG())).fill_rect(px(0.0), px(0.0), px(w), px(h)).fill_color(rgb(BORDER()));
    for i in 0..=4 {
        let at = |side: f32| (i as f32 * side / 4.0).floor().min(side - 1.0);
        p = p.fill_rect(px(at(w)), px(0.0), px(1.0), px(h)).fill_rect(px(0.0), px(at(h)), px(w), px(1.0));
    }
    p
}

/// 取樣好的曲線,畫滿 `w` × `h`。
fn curve_line(p: Painter, samples: &[f64], w: f32, h: f32, color: u32) -> Painter {
    let mut p = p.stroke_color(rgb(color)).line_width(px(1.5)).begin_path();
    let last = (samples.len() - 1).max(1) as f32;
    for (i, v) in samples.iter().enumerate() {
        let (x, y) = (px(i as f32 / last * (w - 1.0) + 0.5), px((1.0 - v.clamp(0.0, 1.0) as f32) * (h - 1.0) + 0.5));
        p = if i == 0 { p.move_to(x, y) } else { p.line_to(x, y) };
    }
    p.stroke()
}

/// 回應曲線圖的寬度:填滿對話框(扣掉內距與邊框)。高度仍是 [`CURVE_SIZE`]。
const RESPONSE_W: u32 = (DIALOG_WIDE - 2.0 * PAD - 2.0) as u32;

/// The dialog for one response curve of the brush dynamics: the same points as Curves, applied as they move.
fn response_curve_dialog() -> impl IntoElement {
    // 面板要有焦點才收得到方向鍵與 Delete;在圖上按下時把焦點拿過來。
    let keys = nsh_core::element::element_ref();
    use app_core::curve_editor::{CurveEditor, CurveKey};
    let editor = || global::<ResponseCurve>().get().0.map_or_else(CurveEditor::default, |c| c.2);
    let edit = move |f: &dyn Fn(&mut CurveEditor)| {
        let Some((name, label, mut curve)) = global::<ResponseCurve>().get().0 else { return };
        let before = curve.serial;
        f(&mut curve);
        if curve.serial != before {
            set_option(&name, gimp_engine::Value::String(curve.to_text()));
        }
        global::<ResponseCurve>().set(ResponseCurve(Some((name, label, curve))));
    };
    let close = || global::<ResponseCurve>().set(ResponseCurve(None));
    let to_unit = |e: &nsh_core::TouchEvent| {
        let p = e.points.iter().find(|p| p.changed).or(e.points.first())?;
        let s = CURVE_SIZE as f64;
        Some((p.location.x.0 as f64 / RESPONSE_W as f64, 1.0 - p.location.y.0 as f64 / s))
    };
    let picture = move || {
        let (w, h) = (RESPONSE_W as f32, CURVE_SIZE as f32);
        curve_line(curve_grid(w, h), &editor().samples(), w, h, TEXT())
    };
    let handles = each(
        move || editor().points().iter().enumerate().map(|(i, p)| (i, *p)).collect::<Vec<_>>(),
        |h: &(usize, (f64, f64))| h.0,
        move |item: ReadSignal<(usize, (f64, f64))>, _| {
            view()
                .absolute()
                .w(px(CURVE_HANDLE * 2.0))
                .h(px(CURVE_HANDLE * 2.0))
                .left(move || px(item.get().1.0 as f32 * RESPONSE_W as f32 - CURVE_HANDLE))
                .top(move || px((1.0 - item.get().1.1) as f32 * CURVE_SIZE as f32 - CURVE_HANDLE))
                .border_1()
                .border_color(rgb(TEXT()))
                .bg(move || rgb(if editor().selected() == Some(item.get().0) { TEXT() } else { BG() }))
                .pointer_events(nsh_core::PointerEvents::None)
        },
    );
    let graph = view()
        .relative()
        .w(px(RESPONSE_W as f32))
        .h(px(CURVE_SIZE as f32))
        .test_id("response-curve-graph")
        .child(canvas(picture).w_full().h_full())
        .child(handles)
        .on_touch(move |e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            let Some((x, y)) = to_unit(e) else { return };
            match e.phase {
                TouchPhase::Start => {
                    keys.focus();
                    edit(&|c| c.press(x, y, RESPONSE_W as f64, e.modifiers.ctrl));
                }
                TouchPhase::Move => {
                    let ctrl = e.modifiers.ctrl;
                    latest_move(move || edit(&|c| c.drag(x, y, ctrl)));
                }
                _ => {
                    flush_move();
                    edit(&|c| c.release());
                }
            }
        });
    let content = panel()
        .min_w(px(DIALOG_WIDE))
        // 沒有焦點的面板收不到按鍵:方向鍵與 Delete 要靠這裡。
        .focusable(true)
        .element_ref(&keys)
        .on_key_down(move |e: &nsh_core::KeyEvent| {
            let key = match key_code(e).as_str() {
                "ArrowLeft" => CurveKey::Left,
                "ArrowRight" => CurveKey::Right,
                "ArrowUp" => CurveKey::Up,
                "ArrowDown" => CurveKey::Down,
                "Delete" => CurveKey::Delete,
                _ => return,
            };
            edit(&|c| {
                c.key(key, e.modifiers.shift);
            });
        })
        .child(closable_heading(|| global::<ResponseCurve>().get().0.map_or_else(String::new, |c| format!("Response Curve: {}", c.1)), close))
        .child(graph)
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(GAP))
                .child(chip(|| "Corner".into(), move || editor().selected_is_corner(), move || edit(&|c| c.toggle_corner())))
                .child(chip(|| "Reset".into(), || false, move || edit(&|c| c.reset_channel()))),
        );
    preview_overlay(|| global::<ResponseCurve>().get().0.is_some(), "Response curve", close, content)
}

/// The histogram strip of [`DialogSpec::histogram`]: the layer's bins (the channel the dialog picks, Value without one) in
/// linear scale as `gimphistogramview.c` draws them by default, and the marker parameters as vertical lines.
fn adjust_histogram(a: &DialogSpec, markers: &'static [&'static str]) -> Painter {
    use app_core::HistogramChannel as H;
    const W: usize = 256;
    const HT: usize = 64;
    let _ = model().histogram_serial;
    let channel = if a.ranges.is_empty() {
        a.extras.iter().find(|e| e.key == "channel").map_or(0.0, |e| color_value(a.filter, e.key, e.default)) as usize
    } else {
        // Levels' channels: Value, Red, Green, Blue, Alpha.
        a.range()
    };
    let channel = [H::Value, H::Red, H::Green, H::Blue, H::Alpha, H::Luminance, H::Rgb][channel.min(6)];
    let histogram = session().histogram();
    let max = histogram.as_ref().map_or(0.0, |h| h.maximum(channel));
    let lines: Vec<usize> = markers
        .iter()
        .filter_map(|k| a.params.iter().chain(&a.ranged).find(|p| p.0 == *k))
        .map(|&(k, _, d, _)| {
            let key = if a.ranges.is_empty() || a.params.iter().any(|p| p.0 == k) { k } else { range_key(a.range(), k) };
            color_value(a.filter, key, d).round().clamp(0.0, 255.0) as usize
        })
        .collect();
    let mut lines = lines;
    if a.levels_tools {
        let value = |name: &'static str, default: f64| color_value(a.filter, range_key(a.range(), name), default);
        lines.push(app_core::levels_pick::gamma_position(value("low-input", 0.0), value("high-input", 255.0), value("gamma", 1.0)).round().clamp(0.0, 255.0) as usize);
    }
    // 外框 1 px,畫布是 254 × 62。
    let mut p = Painter::new()
        .scale(254.0 / W as f32, 62.0 / HT as f32)
        .fill_color(rgb(BG()))
        .fill_rect(px(0.0), px(0.0), px(W as f32), px(HT as f32))
        .fill_color(rgb(BTN()));
    if let Some(h) = histogram.as_ref().filter(|_| max > 0.0) {
        for x in 0..W {
            let t = h.value(channel, x * h.len() / W) / max;
            if t > 0.0 {
                let tall = (t.min(1.0) as f32 * (HT - 1) as f32).floor() + 1.0;
                p = p.fill_rect(px(x as f32), px(HT as f32 - tall), px(1.0), px(tall));
            }
        }
    }
    p = p.fill_color(rgb(TEXT()));
    for x in lines.into_iter().filter(|&x| x < W) {
        p = p.fill_rect(px(x as f32), px(0.0), px(1.0), px(HT as f32));
    }
    p
}

/// Levels' Auto (`levels_stretch_callback`, `gimp_levels_config_stretch`): the Value channel back to its defaults, and each of red,
/// green and blue stretched to the histogram's range (gamma 1, output 0–255).
fn levels_auto(a: &DialogSpec) {
    use app_core::HistogramChannel as H;
    let Some(h) = session().histogram() else { return };
    let mut d = global::<ColorDraft>().get();
    let mut put = |ch: usize, name: &'static str, v: f64| {
        d.0.insert(color_key(a.filter, range_key(ch, name)), v);
    };
    for (name, v) in [("low-input", 0.0), ("high-input", 255.0), ("gamma", 1.0), ("low-output", 0.0), ("high-output", 255.0)] {
        put(0, name, v);
    }
    for (ch, hc) in [(1, H::Red), (2, H::Green), (3, H::Blue)] {
        let (low, high) = h.stretch_range(hc);
        for (name, v) in [("low-input", low * 255.0), ("high-input", high * 255.0), ("gamma", 1.0), ("low-output", 0.0), ("high-output", 255.0)] {
            put(ch, name, v);
        }
    }
    global::<ColorDraft>().set(d);
    a.preview();
}

/// A click while a Levels picker waits (`gimp_levels_tool_color_picked`): on the Value channel the pick goes to red, green and
/// blue (Value's own setting of that kind back to its default first); on another channel only to that channel.
fn levels_picked(a: &DialogSpec, kind: app_core::levels_pick::Pick, color: gimp_engine::Rgba) {
    use app_core::levels_pick::{adjust, Input, Pick};
    let c = [color.r as f64, color.g as f64, color.b as f64, color.a as f64];
    let mut d = global::<ColorDraft>().get();
    let channel = a.range();
    let get = |d: &ColorDraft, ch: usize, name: &'static str, default: f64| d.0.get(color_key(a.filter, range_key(ch, name))).copied().unwrap_or(default);
    let mut put = |d: &mut ColorDraft, ch: usize, name: &'static str, v: f64| {
        d.0.insert(color_key(a.filter, range_key(ch, name)), v);
    };
    let channels: Vec<usize> = if channel == 0 {
        match kind {
            Pick::Black => put(&mut d, 0, "low-input", 0.0),
            Pick::Gray => put(&mut d, 0, "gamma", 1.0),
            Pick::White => put(&mut d, 0, "high-input", 255.0),
        }
        vec![1, 2, 3]
    } else {
        vec![channel]
    };
    for ch in channels {
        let input = Input { low: get(&d, ch, "low-input", 0.0) / 255.0, high: get(&d, ch, "high-input", 255.0) / 255.0, gamma: get(&d, ch, "gamma", 1.0) };
        let out = adjust(input, kind, ch, c);
        put(&mut d, ch, "low-input", out.low * 255.0);
        put(&mut d, ch, "high-input", out.high * 255.0);
        put(&mut d, ch, "gamma", out.gamma);
    }
    global::<ColorDraft>().set(d);
    a.preview();
}

/// The panel of one filter's dialog.
fn adjust_panel(a: Rc<DialogSpec>) -> View {
    let close = |a: &DialogSpec| {
        session().preview_procedure(a.label, a.proc, None);
        global::<AdjustOpen>().set(AdjustOpen(None));
    };
    let mut p = panel().min_w(px(DIALOG_W)).child(heading({ let l = a.label; move || l.to_owned() }));
    // Everything between the title and the buttons; a filter with many options scrolls.
    let mut body = view().flex_col().gap(px(GAP));
    body = body.child(preset_row(a.clone()));
    let cells: Vec<(&'static str, f64)> = a.extras.iter().filter(|e| matches!(e.widget, ExtraWidget::Cell)).map(|e| (e.key, e.default)).collect();
    if cells.len() == 25 {
        // The keys run column by column (the letter is the column), as GIMP lays the matrix out.
        for y in 0..5 {
            let mut row = view().flex_row().gap(px(GAP));
            for x in 0..5 {
                let ((key, default), shown, set) = (cells[x * 5 + y], a.clone(), a.clone());
                row = row.child(number_field(FIELD_S, move || Some(color_value(shown.filter, key, default)), None, None, move |v| set.set(key, v)));
            }
            body = body.child(row);
        }
        let mut row = view().flex_row().flex_wrap().gap(px(GAP));
        // `convolution_matrix_rotate_flip`:(逆時針轉幾次 90°、是否再左右翻)。
        for (label, rotate, flip) in [("Rotate left", 1, false), ("Rotate right", 3, false), ("Flip horizontally", 0, true), ("Flip vertically", 2, true)] {
            let (s, cells) = (a.clone(), cells.clone());
            row = row.child(chip(move || label.into(), || false, move || {
                // m[x][y];鍵是一欄一欄排的。
                let mut m: [[f64; 5]; 5] = std::array::from_fn(|x| std::array::from_fn(|y| color_value(s.filter, cells[x * 5 + y].0, cells[x * 5 + y].1)));
                for _ in 0..rotate {
                    m = std::array::from_fn(|x| std::array::from_fn(|y| m[4 - y][x]));
                }
                if flip {
                    m.reverse();
                }
                for x in 0..5 {
                    for y in 0..5 {
                        set_color_value(s.filter, cells[x * 5 + y].0, m[x][y]);
                    }
                }
                s.preview();
            }));
        }
        body = body.child(row);
    }
    // 9-65:Newsprint 的鎖定(開啟時各色版取第一個色版的值,之後一起改)。
    if a.proc == "gimp:newsprint" {
        let mut row = view().flex_row().flex_wrap().gap(px(GAP));
        for (label, group) in [("Lock patterns", "pattern"), ("Lock periods", "period"), ("Lock angles", "angle")] {
            let s = a.clone();
            let lock = color_key(a.filter, newsprint_lock(group));
            row = row.child(chip(move || label.into(), move || global::<ColorDraft>().get().0.get(lock).is_some_and(|v| *v != 0.0), move || {
                let on = color_value(s.filter, newsprint_lock(group), 0.0) == 0.0;
                set_color_value(s.filter, newsprint_lock(group), f64::from(u8::from(on)));
                if on {
                    if let Some((key, default)) = s.keys().into_iter().find(|k| k.0 == group) {
                        s.set(key, color_value(s.filter, key, default));
                    }
                }
            }));
        }
        body = body.child(row);
    }
    // GIMP's Brightness-Contrast tool takes a drag on the image; the dialog gets out of the way meanwhile.
    if ["gimp:brightness-contrast", "gimp:vignette", "gimp:motion-blur-linear"].contains(&a.proc) {
        body = body.child(view().flex_row().child(chip(|| "Drag on image".into(), || false, || global::<AdjustDrag>().set(AdjustDrag(true)))));
    }
    if a.proc == "gimp:brightness-contrast" {
        let from = a.clone();
        body = body.child(view().flex_row().child(chip(|| "Edit as Levels".into(), || false, move || brightness_contrast_as_levels(&from))));
    }
    if a.levels_tools {
        let from = a.clone();
        body = body.child(view().flex_row().child(chip(|| "Edit as Curves".into(), || false, move || levels_as_curves(&from))));
    }
    if a.proc == "gegl:color-rotate" {
        let mut row = view().flex_row().flex_wrap().gap(px(GAP));
        for (label, from, to, clockwise) in [("Invert source range", "src-from", "src-to", "src-clockwise"), ("Invert destination range", "dest-from", "dest-to", "dest-clockwise")] {
            let s = a.clone();
            row = row.child(chip(move || label.into(), || false, move || {
                // `invert_segment_clicked`:兩端對調、方向反過來。
                let get = |k: &'static str| s.value(k, s.keys().into_iter().find(|p| p.0 == k).map_or(0.0, |p| p.1));
                let (alpha, beta, cw) = (get(from), get(to), get(clockwise));
                set_color_value(s.filter, from, beta);
                set_color_value(s.filter, to, alpha);
                s.set(clockwise, if cw != 0.0 { 0.0 } else { 1.0 });
            }));
        }
        body = body.child(row);
    }
    if !a.ranged.is_empty() {
        let s = a.clone();
        body = body.child(view().flex_row().child(chip(|| "Reset range".into(), || false, move || {
            let r = s.range();
            for &(name, _, default, _) in &s.ranged {
                set_color_value(s.filter, range_key(r, name), default);
            }
            s.preview();
        })));
    }
    if a.levels_tools {
        use app_core::levels_pick::Pick;
        let auto = a.clone();
        let mut row = view().flex_row().gap(px(GAP)).child(chip(|| "Auto".into(), || false, move || levels_auto(&auto)));
        for (label, kind) in [("Black", Pick::Black), ("Gray", Pick::Gray), ("White", Pick::White)] {
            row = row.child(chip(move || label.into(), || false, move || global::<AdjustPick>().set(AdjustPick(Some(PickTarget::Levels(kind))))));
        }
        body = body.child(row);
    }
    if !a.ranges.is_empty() {
        let (mut row, filter, n) = (radio_row(), a.filter, a.ranges.len());
        for (i, label) in a.ranges.iter().enumerate() {
            let s = a.clone();
            row = row.child(radio_chip(move || (*label).into(), move || (color_value(filter, "range", 0.0) as usize).min(n - 1) == i, move || s.set("range", i as f64)));
        }
        body = body.child(row);
    }
    // 每個欄位記下宣告位置;通用對話框收齊後依位置排。
    let position = |key: &str| a.declared.iter().position(|d| *d == key).unwrap_or(usize::MAX);
    let mut fields: Vec<(usize, View)> = Vec::new();
    for e in &a.extras {
        let (key, default, s) = (e.key, e.default, a.clone());
        let mut field = view().flex_col().gap(px(GAP));
        match &e.widget {
            ExtraWidget::Choice(title, choices) => {
                let (mut row, filter) = (radio_row(), s.filter);
                for (label, v) in choices.clone() {
                    let s = s.clone();
                    row = row.child(radio_chip(move || label.clone(), move || color_value(filter, key, default) == v, { let s = s.clone(); move || s.set(key, v) }));
                }
                field = field.child(text({ let t = title.clone(); move || t.clone() }).text_color(rgb(MUTED()))).child(row);
                if is_color_key(key) {
                    let s = s.clone();
                    field = field.child(view().flex_row().child(chip(
                        || "Pick".into(),
                        move || color_value(s.filter, key, default) >= app_core::PICKED_COLOR as f64,
                        move || global::<AdjustPick>().set(AdjustPick(Some(PickTarget::Color(key)))),
                    )));
                }
            }
            ExtraWidget::Layer(title, optional) => {
                let optional = *optional;
                field = field.child(text({ let t = title.clone(); move || t.clone() }).text_color(rgb(MUTED())));
                let mut row = radio_row();
                for (label, v) in input_layers(optional) {
                    let (shown, set) = (s.clone(), s.clone());
                    row = row.child(radio_chip(move || label.clone(), move || shown.value(key, default) == v, move || set.set(key, v)));
                }
                field = field.child(row);
            }
            ExtraWidget::Toggle(label) => {
                let (l, s2) = (label.clone(), s.clone());
                field = field.child(check_box(move || l.clone(), move || color_value(s.filter, key, default) != 0.0, move || s2.set(key, if color_value(s2.filter, key, default) != 0.0 { 0.0 } else { 1.0 })));
            }
            ExtraWidget::Cell => {}
        }
        fields.push((position(key), field));
    }
    if a.declared.is_empty() {
        for (_, field) in fields.drain(..) {
            body = body.child(field);
        }
    }
    if let Some(markers) = a.histogram {
        let s = a.clone();
        let mut graph = view().w(px(256.0)).h(px(64.0)).border_1().border_color(rgb(BORDER()));
        // Threshold: dragging across the histogram selects the range (`gimp_threshold_tool_histogram_range`).
        if a.filter == "threshold" {
            let (drag, from) = (a.clone(), signal(0.0));
            graph = graph.on_touch(move |e: &nsh_core::TouchEvent| {
                use nsh_core::TouchPhase;
                let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
                // The picture is the 256 px box inside its 1 px border, one column per bin.
                let bin = ((p.location.x.0 - 1.0) / 254.0 * 255.0).round().clamp(0.0, 255.0) as f64;
                match e.phase {
                    TouchPhase::Start => from.set(bin),
                    TouchPhase::Move | TouchPhase::End => {}
                    _ => return,
                }
                let start = from.get_untracked();
                let to = drag.clone();
                let apply = move || {
                    to.set("low", start.min(bin));
                    to.set("high", start.max(bin));
                };
                match e.phase {
                    TouchPhase::Move => latest_move(apply),
                    _ => {
                        flush_move();
                        apply();
                    }
                }
            });
        }
        // Levels: the handles under the histogram (low input, gamma, high input) are dragged on it.
        if a.levels_tools {
            let (drag, held) = (a.clone(), signal(0));
            graph = graph.on_touch(move |e: &nsh_core::TouchEvent| {
                use nsh_core::TouchPhase;
                let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
                let x = ((p.location.x.0 - 1.0) / 254.0 * 255.0).clamp(0.0, 255.0) as f64;
                let start = match e.phase {
                    TouchPhase::Start => true,
                    TouchPhase::Move => false,
                    _ => {
                        flush_move();
                        return;
                    }
                };
                let key = |name: &'static str| range_key(drag.range(), name);
                let value = |name: &'static str, default: f64| color_value(drag.filter, key(name), default);
                let (low, high, gamma) = (value("low-input", 0.0), value("high-input", 255.0), value("gamma", 1.0));
                if start {
                    let at = [low, app_core::levels_pick::gamma_position(low, high, gamma), high];
                    let nearest = (0..3).min_by(|&i, &j| (at[i] - x).abs().total_cmp(&(at[j] - x).abs()));
                    held.set(nearest.unwrap_or(1));
                }
                let (to, grabbed) = (drag.clone(), held.get_untracked());
                let apply = move || {
                    let key = |name: &'static str| range_key(to.range(), name);
                    match grabbed {
                        0 => to.set(key("low-input"), x.round().min(high)),
                        2 => to.set(key("high-input"), x.round().max(low)),
                        _ => {
                            if let Some(g) = app_core::levels_pick::gamma_at(low, high, x) {
                                to.set(key("gamma"), (g * 100.0).round() / 100.0);
                            }
                        }
                    }
                };
                if start {
                    apply();
                } else {
                    latest_move(apply);
                }
            });
        }
        body = body.child(graph.child(canvas(move || adjust_histogram(&s, markers)).w_full().h_full()));
        // `gimp_threshold_tool_auto_clicked`: Otsu's threshold up to the top.
        if a.filter == "threshold" {
            let auto = a.clone();
            body = body.child(view().flex_row().child(chip(|| "Auto".into(), || false, move || {
                let Some(low) = session().auto_threshold(color_value("threshold", "channel", 0.0) as usize) else { return };
                auto.set("low", low as f64);
                auto.set("high", 255.0);
            })));
        }
    }
    // Pickers for a centre (`center-x`/`center-y` and the like) and for Color to Alpha.
    let has = |k: &str| a.params.iter().any(|p| p.0 == k);
    let pick_chip = |label: &'static str, target: PickTarget| chip(move || label.into(), || false, move || global::<AdjustPick>().set(AdjustPick(Some(target))));
    for (x, y, relative) in [("center-x", "center-y", true), ("pos-x", "pos-y", true), ("pole-x", "pole-y", false)] {
        if has(x) && has(y) {
            body = body.child(view().flex_row().child(pick_chip("Pick center", PickTarget::Point(x, y, relative))));
        }
    }
    if a.proc == "gimp:color-to-alpha" {
        body = body.child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(GAP))
                .child(pick_chip("Pick color", PickTarget::Color("")))
                .child(pick_chip("Pick transparent", PickTarget::Threshold("transparency-threshold")))
                .child(pick_chip("Pick opaque", PickTarget::Threshold("opacity-threshold"))),
        );
    }
    let sliders: Vec<(ColorParam, bool)> = a.params.iter().map(|&q| (q, false)).chain(a.ranged.iter().map(|&q| (q, true))).collect();
    for ((key, label, default, range), is_ranged) in sliders {
        let (s, filter) = (a.clone(), a.filter);
        let k = move || if is_ranged { range_key(s.range(), key) } else { key };
        let (get, set) = (k.clone(), k.clone());
        let s2 = a.clone();
        let mut field = view().flex_col().gap(px(GAP)).child(value_field_step(label, "", move || color_value(filter, get(), default), range, range.1, slider_step(range), move |v| s2.set(set(), v)));
        if key == "seed" {
            let s = a.clone();
            field = field.child(view().flex_row().child(chip(|| "New seed".into(), || false, move || s.set(key, new_seed(range)))));
        }
        fields.push((position(key), field));
    }
    fields.sort_by_key(|f| f.0);
    for (_, field) in fields {
        body = body.child(field);
    }
    // GIMP's Split view and Blending Options; a filter being edited in the stack has its own in the Layers panel.
    if global::<EffectEdit>().get_untracked().0.is_none() {
        body = body.child(split_view(a.clone()));
        if session().effect_capable(a.proc) {
            body = body.child(blending_options(a.clone()));
        }
    }
    let long = a.params.len() + a.extras.len() >= 10;
    p = if long { p.child(scroll().max_h(px(DIALOG_BODY_MAX)).child(body)) } else { p.child(body) };
    let merge = a.clone();
    p = p.child(merge_toggle(move || merge.preview()));
    let (reset, cancel, apply) = (a.clone(), a.clone(), a.clone());
    p.child(
        view()
            .flex_row()
            .justify_end()
            .gap(px(GAP))
            .child(chip(|| "Reset".into(), || false, move || reset.reset()))
            .child(chip(|| "Cancel".into(), || false, move || close(&cancel)))
            .child(primary_chip(|| "Apply".into(), move || {
                // Editing a filter already in the stack is not an application of its own.
                if global::<EffectEdit>().get().0.is_none() {
                    remember_filter(LastFilter { label: apply.label, proc: apply.proc, dialog: Some(apply.clone()), args: apply.blended_args() });
                }
                // Split view only belongs to the preview.
                preview_values(apply.label, apply.proc, apply.blended_args());
                session().commit_procedure_preview();
                global::<AdjustOpen>().set(AdjustOpen(None));
            })),
    )
}

fn is_color_key(key: &str) -> bool {
    matches!(key, "color" | "color1" | "color2" | "fg-color" | "bg-color" | "joints-color" | "light-color" | "line-color" | "background-color" | "fade-color")
}

/// The filter dialog's default mode, "Replace": not one of `BlendMode::LIST`, and not sent to the engine.
fn replace_mode() -> f64 {
    -1.0
}

/// GIMP's "New seed" button.
fn new_seed(range: (f64, f64)) -> f64 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as u64 ^ d.as_secs());
    let span = (range.1 - range.0).max(0.0) as u64 + 1;
    // 乘上黃金比例常數打散低位。
    range.0 + (nanos.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32).rem_euclid(span) as f64
}

/// A click while a picker of the filter dialog waits; `at` is in image coordinates.
fn adjust_picked(a: &DialogSpec, target: PickTarget, at: (f32, f32)) {
    let color = session().layer_color_at((at.0.floor() as i32, at.1.floor() as i32));
    let channels = |c: gimp_engine::Rgba| [c.r as f64 * 255.0, c.g as f64 * 255.0, c.b as f64 * 255.0].map(f64::round);
    match (target, color) {
        (PickTarget::Levels(kind), Some(c)) => levels_picked(a, kind, c),
        (PickTarget::Color(""), Some(c)) => {
            for (key, v) in ["red", "green", "blue"].into_iter().zip(channels(c)) {
                set_color_value(a.filter, key, v);
            }
            a.preview();
        }
        (PickTarget::Color(key), Some(c)) => a.set(key, app_core::picked_color(c)),
        (PickTarget::Threshold(key), Some(c)) => {
            let max = ["red", "green", "blue"]
                .into_iter()
                .zip(channels(c))
                .fold(0.0f64, |m, (k, v)| m.max((v - color_value(a.filter, k, 255.0)).abs() / 255.0));
            a.set(key, max);
        }
        (PickTarget::Point(x, y, relative), _) => {
            let Some(l) = active_layer() else { return };
            let (mut px, mut py) = ((at.0 - l.offset.x as f32) as f64, (at.1 - l.offset.y as f32) as f64);
            if relative {
                (px, py) = (px / l.size.w.max(1) as f64, py / l.size.h.max(1) as f64);
            } else {
                (px, py) = (px.floor(), py.floor());
            }
            set_color_value(a.filter, x, px);
            a.set(y, py);
        }
        _ => {}
    }
}

/// GIMP's Presets row: saved settings of this filter, save, delete, import and export.
fn preset_row(a: Rc<DialogSpec>) -> impl IntoElement {
    let proc = a.proc;
    let names = move || {
        global::<PresetState>().get();
        app_core::filter_presets::list(proc).into_iter().map(|p| p.name).collect::<Vec<_>>()
    };
    let apply = a.clone();
    let list = each(names, |n: &String| n.clone(), move |item: ReadSignal<String>, _| {
        let (spec, name) = (apply.clone(), item);
        radio_chip(
            move || name.get(),
            move || global::<PresetState>().get().selected.as_deref() == Some(name.get().as_str()),
            move || {
                let chosen = name.get_untracked();
                let Some(preset) = app_core::filter_presets::list(spec.proc).into_iter().find(|p| p.name == chosen) else { return };
                let keys: Vec<_> = spec.keys().into_iter().map(|(k, _)| k).chain(["filter-opacity", "filter-mode"]).collect();
                for (k, v) in &preset.args {
                    if let Some(key) = keys.iter().find(|key| **key == k) {
                        set_color_value(spec.filter, key, *v);
                    }
                }
                global::<PresetState>().update(|s| s.selected = Some(chosen));
                spec.preview();
            },
        )
    });
    let buttons = view()
        .flex_row()
        .flex_wrap()
        .gap(px(GAP))
        .child(chip(|| "Save…".into(), || false, || open_name(Naming::FilterPreset)))
        .child(chip(|| "Delete".into(), || false, move || {
            if let Some(name) = global::<PresetState>().get_untracked().selected {
                app_core::filter_presets::remove(proc, &name);
                filter_presets_changed();
            }
        }))
        .child(chip(|| "Import…".into(), || false, move || preset_file(proc, false)))
        .child(chip(|| "Export…".into(), || false, move || preset_file(proc, true)));
    view().flex_col().gap(px(GAP)).child(text(|| "Presets").text_color(rgb(MUTED()))).child(radio_row().child(list)).child(buttons)
}

fn filter_presets_changed() {
    global::<PresetState>().update(|s| {
        s.serial += 1;
        s.selected = None;
    });
}

fn preset_file(proc: &'static str, export: bool) {
    spawn_detached(async move {
        let dialog = FileDialog::new().filter(FileFilter::new(tr("Filter settings"), ["settings"]));
        let picked = if export {
            dialog.title(tr("Export Settings")).button_label(tr("Export")).file_name("filter.settings").save_file().await
        } else {
            dialog.title(tr("Import Settings")).button_label(tr("Import")).open_file().await
        };
        let note = match picked {
            Ok(Some(path)) if export => app_core::filter_presets::export(proc, &path).map(|()| format!("Exported {}", path.display())),
            Ok(Some(path)) => app_core::filter_presets::import(proc, &path).map(|n| format!("Imported {n} settings")),
            Ok(None) => return,
            Err(e) => Err(format!("Choosing the file failed: {e}")),
        };
        global::<FileStatus>().set(FileStatus(note.unwrap_or_else(|e| e)));
        filter_presets_changed();
    });
}

/// GIMP's Split view: the result only on one side of the layer while previewing.
fn split_view(a: Rc<DialogSpec>) -> impl IntoElement {
    let filter = a.filter;
    let on = move || color_value(filter, "split", 0.0) != 0.0;
    let toggle = a.clone();
    let inner = a.clone();
    view().flex_col().gap(px(GAP))
        .child(check_box(|| "Split view".into(), on, move || toggle.set("split", if color_value(filter, "split", 0.0) != 0.0 { 0.0 } else { 1.0 })))
        .child(when(on, move || {
            let mut row = radio_row();
            for (side, label) in [(1.0, "Left"), (2.0, "Right"), (3.0, "Top"), (4.0, "Bottom")] {
                let s = inner.clone();
                row = row.child(radio_chip(move || label.into(), move || color_value(filter, "split-side", 1.0) == side, move || s.set("split-side", side)));
            }
            let s = inner.clone();
            view().flex_col().gap(px(GAP)).child(row).child(value_field_step("Position", "%", move || color_value(filter, "split-at", 50.0), (0.0, 100.0), 100.0, 1.0, move |v| s.set("split-at", v)))
        }))
}

/// 「Clip to layer」的預設:會畫到圖層外的樣式預設不裁切(GIMP 的下方陰影也是),其他濾鏡裁切。
fn clip_default(proc: &str) -> f64 {
    if matches!(proc, "gimp:drop-shadow" | "gimp:bevel-emboss" | "gimp:satin" | "gimp:pattern-stroke") { 0.0 } else { 1.0 }
}

/// GIMP's Blending Options: opacity and mode of the filter's result.
fn blending_options(a: Rc<DialogSpec>) -> impl IntoElement {
    let (filter, proc) = (a.filter, a.proc);
    let (opacity, modes, clip) = (a.clone(), a.clone(), a.clone());
    let mut entries = vec![entry("Replace", { let s = modes.clone(); move || s.set("filter-mode", replace_mode()) })];
    entries.extend(gimp_engine::BlendMode::LIST.into_iter().enumerate().map(|(i, (_, name))| {
        let s = modes.clone();
        entry(name, move || s.set("filter-mode", i as f64))
    }));
    let mode_name = move || {
        let i = color_value(filter, "filter-mode", replace_mode());
        if i < 0.0 { "Replace".to_owned() } else { gimp_engine::BlendMode::LIST.get(i as usize).map_or(String::new(), |&(_, n)| n.to_owned()) }
    };
    view()
        .flex_col()
        .gap(px(GAP))
        .child(text(|| "Blending options").text_color(rgb(MUTED())))
        .child(native_select("Filter mode", select_trigger(FILL_W, mode_name), entries))
        .child(value_field_step("Filter opacity", "%", move || color_value(filter, "filter-opacity", 100.0), (0.0, 100.0), 100.0, 1.0, move |v| opacity.set("filter-opacity", v)))
        .child(check_box(|| "Clip filter to layer".into(), move || color_value(filter, "filter-clip", clip_default(proc)) != 0.0, move || {
            clip.set("filter-clip", if color_value(filter, "filter-clip", clip_default(proc)) != 0.0 { 0.0 } else { 1.0 });
        }))
}

/// The dialog of the filters with options: sliders, choices and switches, and every change shows on the canvas at once (inside a
/// transaction that Cancel rolls back and Apply commits as one undo step), as the Curves dialog does.
fn adjust_dialog() -> impl IntoElement {
    let close = || {
        if let Some(a) = global::<AdjustOpen>().get_untracked().0 {
            session().preview_procedure(a.label, a.proc, None);
        }
        global::<AdjustOpen>().set(AdjustOpen(None));
    };
    let shown = || global::<AdjustOpen>().get().0.is_some() && global::<AdjustPick>().get().0.is_none() && !global::<AdjustDrag>().get().0;
    let content = view().child(when(shown, || adjust_panel(global::<AdjustOpen>().get_untracked().0.expect("open"))));
    preview_overlay(shown, "Adjust colors", close, content)
}

/// A menu entry that opens `spec`'s dialog with its preview showing.
fn adjust_entry(spec: DialogSpec) -> Entry {
    let spec = Rc::new(spec);
    DIALOGS.with(|d| {
        d.borrow_mut().entry(spec.proc).or_insert_with(|| spec.clone());
    });
    entry(&format!("{}…", spec.label), move || {
        global::<EffectEdit>().set(EffectEdit(None));
        // GIMP 的 `seed` 屬性預設是亂數;還沒有值時抽一個,之後沿用。
        for &(key, _, _, range) in spec.params.iter().filter(|p| p.0 == "seed") {
            if color_value(spec.filter, key, -1.0) < 0.0 {
                set_color_value(spec.filter, key, new_seed(range));
            }
        }
        spec.preview();
        global::<AdjustOpen>().set(AdjustOpen(Some(spec.clone())));
    })
}

/// Colors > Curves…: one graph per channel (press adds or grabs a point, drag moves it, dragging it past a neighbour
/// removes it; Ctrl keeps it on the curve; arrow keys and Delete act on the selected point).
fn curves_dialog() -> impl IntoElement {
    // 面板要有焦點才收得到方向鍵與 Delete;在圖上按下時把焦點拿過來。
    let keys = nsh_core::element::element_ref();
    use app_core::curve_editor::{CurveKey, CHANNELS};
    let edit = |f: &dyn Fn(&mut app_core::curve_editor::CurveEditor)| {
        let mut d = global::<CurvesDraft>().get();
        let before = d.0.serial;
        f(&mut d.0);
        // A changed curve shows on the canvas at once (inside a transaction; Cancel rolls it back).
        if d.0.serial != before {
            preview_values("Curves", "gimp:curves", d.0.args());
        }
        global::<CurvesDraft>().set(d);
    };
    let close = || {
        session().preview_procedure("Curves", "gimp:curves", None);
        global::<CurvesOpen>().set(CurvesOpen(false));
    };
    let to_unit = |e: &nsh_core::TouchEvent| {
        let p = e.points.iter().find(|p| p.changed).or(e.points.first())?;
        let s = CURVE_SIZE as f64;
        Some((p.location.x.0 as f64 / s, 1.0 - p.location.y.0 as f64 / s))
    };
    let readout = || {
        let (x, y) = global::<CurvesCursor>().get().0.or_else(|| {
            let e = global::<CurvesDraft>().get().0;
            e.selected().and_then(|i| e.points().get(i).copied())
        })?;
        Some(format!("x: {}  y: {}", (x.clamp(0.0, 1.0) * 255.0).round(), (y.clamp(0.0, 1.0) * 255.0).round()))
    };
    let mut channels = radio_row();
    for (i, (_, label)) in CHANNELS.iter().enumerate() {
        channels = channels.child(radio_chip(move || (*label).into(), move || global::<CurvesDraft>().get().0.channel() == i, move || edit(&|e| e.set_channel(i))));
    }
    let handles = each(
        || {
            let e = global::<CurvesDraft>().get().0;
            // 自由繪製的取樣不畫控制點。
            if e.is_freehand() { Vec::new() } else { e.points().iter().enumerate().map(|(i, p)| (i, *p)).collect::<Vec<_>>() }
        },
        |h: &(usize, (f64, f64))| h.0,
        |item: ReadSignal<(usize, (f64, f64))>, _| {
            let selected = move || global::<CurvesDraft>().get().0.selected() == Some(item.get().0);
            view()
                .absolute()
                .w(px(CURVE_HANDLE * 2.0))
                .h(px(CURVE_HANDLE * 2.0))
                .left(move || px(item.get().1.0 as f32 * CURVE_SIZE as f32 - CURVE_HANDLE))
                .top(move || px((1.0 - item.get().1.1) as f32 * CURVE_SIZE as f32 - CURVE_HANDLE))
                .border_1()
                .border_color(rgb(TEXT()))
                .bg(move || rgb(if selected() { TEXT() } else { BG() }))
                .pointer_events(nsh_core::PointerEvents::None)
        },
    );
    let graph = view()
        .relative()
        .w(px(CURVE_SIZE as f32))
        .h(px(CURVE_SIZE as f32))
        .test_id("curve-graph")
        .child(canvas(curve_picture).w_full().h_full())
        // Where the colour picked from the image falls (`gimp_curve_view_set_xpos`).
        .child(when(
            || global::<CurvesDraft>().get().0.picked().is_some(),
            || view()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(1.0))
                .left(move || px(global::<CurvesDraft>().get().0.picked().unwrap_or(0.0) as f32 * (CURVE_SIZE - 1) as f32))
                .bg(rgb(TEXT())),
        ))
        .child(handles)
        .on_touch(move |e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            let Some((x, y)) = to_unit(e) else { return };
            let pressed = matches!(e.phase, TouchPhase::Start | TouchPhase::Move);
            global::<CurvesCursor>().set(CurvesCursor(pressed.then_some((x, y))));
            match e.phase {
                TouchPhase::Start => {
                    keys.focus();
                    edit(&|d| d.press(x, y, CURVE_SIZE as f64, e.modifiers.ctrl));
                }
                TouchPhase::Move => {
                    let ctrl = e.modifiers.ctrl;
                    latest_move(move || edit(&|d| d.drag(x, y, ctrl)));
                }
                _ => {
                    flush_move();
                    edit(&|d| d.release());
                }
            }
        });
    let content = panel()
        .min_w(px(DIALOG_WIDE))
        .focusable(true)
        .element_ref(&keys)
        .on_key_down(move |e: &nsh_core::KeyEvent| {
            let key = match key_code(e).as_str() {
                "ArrowLeft" => CurveKey::Left,
                "ArrowRight" => CurveKey::Right,
                "ArrowUp" => CurveKey::Up,
                "ArrowDown" => CurveKey::Down,
                "Delete" => CurveKey::Delete,
                _ => return,
            };
            edit(&|d| {
                d.key(key, e.modifiers.shift);
            });
        })
        .child(heading(|| "Curves".into()))
        .child(channels)
        .child(graph)
        .child(text(move || readout().unwrap_or_default()).text_color(rgb(MUTED())))
        .child({
            let mut row = view().flex_row().items_center().gap(px(GAP));
            for (label, output) in [("Input", false), ("Output", true)] {
                let point = || {
                    let e = global::<CurvesDraft>().get().0;
                    e.selected().filter(|_| !e.is_freehand()).and_then(|i| e.points().get(i).copied())
                };
                row = row.child(named_number_field(Some(label.into()), FIELD_S, move || point().map(|p| ((if output { p.1 } else { p.0 }) * 255.0).round()), Some(0.0), Some(255.0), move |v| {
                    let Some(p) = point() else { return };
                    let mut d = global::<CurvesDraft>().get();
                    let v = v / 255.0;
                    d.0.set_selected(if output { p.0 } else { v }, if output { v } else { p.1 });
                    preview_values("Curves", "gimp:curves", d.0.args());
                    global::<CurvesDraft>().set(d);
                }));
            }
            row.child(chip(|| "Freehand".into(), || global::<CurvesDraft>().get().0.is_freehand(), move || edit(&|d| d.set_freehand(!d.is_freehand()))))
        })
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(GAP))
                .child(chip(|| "Pick".into(), || false, || global::<CurvesPick>().set(CurvesPick(true))))
                .child(chip(|| "Corner".into(), move || global::<CurvesDraft>().get().0.selected_is_corner(), move || edit(&|d| d.toggle_corner())))
                .child(chip(|| "Log".into(), move || global::<CurvesDraft>().get().0.log_scale, move || edit(&|d| d.toggle_log_scale())))
                .child(chip(|| "Reset Channel".into(), || false, move || edit(&|d| d.reset_channel())))
                .child(merge_toggle(|| preview_values("Curves", "gimp:curves", global::<CurvesDraft>().get().0.args())))
                .child(chip(|| "Cancel".into(), || false, close))
                .child(primary_chip(
                    || "Apply".into(),
                    || {
                        preview_values("Curves", "gimp:curves", global::<CurvesDraft>().get().0.args());
                        session().commit_procedure_preview();
                        global::<CurvesOpen>().set(CurvesOpen(false));
                    },
                )),
        );
    preview_overlay(|| global::<CurvesOpen>().get().0 && !global::<CurvesPick>().get().0, "Curves", close, content)
}


fn display_dialog() -> impl IntoElement {
    use gimp_engine::RenderingIntent as I;
    const INTENTS: [(&str, I); 4] = [("Perceptual", I::Perceptual), ("Relative colorimetric", I::RelativeColorimetric), ("Saturation", I::Saturation), ("Absolute colorimetric", I::AbsoluteColorimetric)];
    // One row of the four intents; `get` reads the current one, `set` changes it.
    let intents = |get: fn() -> I, set: fn(I)| {
        let mut row = radio_row();
        for (label, value) in INTENTS {
            row = row.child(radio_chip(move || label.into(), move || get() == value, move || set(value)));
        }
        row
    };
    // The soft-proofing settings are the active image's own.
    let simulate = |change: fn(&mut gimp_engine::Simulation)| {
        let mut sim = model().simulation;
        change(&mut sim);
        dispatch(Intent::SetSimulation { profile: sim.profile.map(|p| (*p).clone()), intent: sim.intent, black_point_compensation: sim.black_point_compensation });
    };
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| "Display Intents".into(), || global::<DisplayOpen>().set(DisplayOpen(false))))
        .child(intents(|| display_pref(|d| d.intent), |v| set_display(|d| d.intent = v)))
        .child(check_box(|| "Black point compensation".into(), || display_pref(|d| d.bpc), || set_display(|d| d.bpc = !d.bpc)))
        .child(text(|| "Out of gamut color (R, G, B)").text_color(rgb(MUTED())))
        .child({
            let mut row = view().flex_row().gap(px(GAP));
            for i in 0..3 {
                row = row.child(number_field(FIELD_S, move || Some(display_pref(|d| d.alarm[i]) as f64), Some(0.0), Some(255.0), move |v| set_display(|d| d.alarm[i] = v.round() as u8)));
            }
            row
        })
        .child(text(|| "Soft-proofing (this image)").text_color(rgb(MUTED())))
        .child(intents(|| model().simulation.intent, move |v| {
            let mut sim = model().simulation;
            sim.intent = v;
            dispatch(Intent::SetSimulation { profile: sim.profile.map(|p| (*p).clone()), intent: sim.intent, black_point_compensation: sim.black_point_compensation });
        }))
        .child(check_box(|| "Black point compensation".into(), || model().simulation.black_point_compensation, move || simulate(|s| s.black_point_compensation = !s.black_point_compensation)));
    overlay(|| global::<DisplayOpen>().get().0, "Display Intents", || global::<DisplayOpen>().set(DisplayOpen(false)), content)
}

fn intent_name(i: gimp_engine::RenderingIntent) -> &'static str {
    match i {
        gimp_engine::RenderingIntent::Perceptual => "Perceptual",
        gimp_engine::RenderingIntent::RelativeColorimetric => "Relative colorimetric",
        gimp_engine::RenderingIntent::Saturation => "Saturation",
        gimp_engine::RenderingIntent::AbsoluteColorimetric => "Absolute colorimetric",
    }
}

/// File > New: the rendering intent of the soft-proofing profile.
fn sim_intent_dropdown() -> impl IntoElement {
    use gimp_engine::RenderingIntent as I;
    let entries = [I::Perceptual, I::RelativeColorimetric, I::Saturation, I::AbsoluteColorimetric]
        .into_iter()
        .map(|intent| entry(intent_name(intent), move || edit_new(|d| d.sim_intent = intent)))
        .collect();
    native_select("Rendering intent", select_trigger(FILL_W, || intent_name(draft().sim_intent).to_owned()), entries)
}

fn convert_dialog() -> impl IntoElement {
    let edit = |f: fn(&mut ConvertDraft)| {
        let mut d = global::<ConvertDraft>().get();
        f(&mut d);
        global::<ConvertDraft>().set(d);
    };
    let target = chip(
        || global::<ConvertDraft>().get().profile.map_or("Built-in sRGB".to_owned(), |(name, _)| name),
        || true,
        || {
            pick_profile("Convert to color profile", |name, bytes| {
                let mut d = global::<ConvertDraft>().get();
                d.profile = Some((name, bytes));
                global::<ConvertDraft>().set(d);
            })
        },
    );
    let intent = |label: &'static str, value: gimp_engine::RenderingIntent| {
        radio_chip(move || label.into(), move || global::<ConvertDraft>().get().intent == value, move || {
            let mut d = global::<ConvertDraft>().get();
            d.intent = value;
            global::<ConvertDraft>().set(d);
        })
    };
    use gimp_engine::RenderingIntent as I;
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "Convert Color Profile".into()))
        .child(target)
        .child(
            view()
                .flex_row()
                .gap(px(GAP))
                .child(radio_row()
                    .child(intent("Perceptual", I::Perceptual))
                    .child(intent("Relative colorimetric", I::RelativeColorimetric))
                    .child(intent("Saturation", I::Saturation))
                    .child(intent("Absolute colorimetric", I::AbsoluteColorimetric))),
        )
        .child(check_box(|| "Black point compensation".into(), || global::<ConvertDraft>().get().bpc, move || edit(|d| d.bpc = !d.bpc)))
        .child(
            dialog_buttons(|| global::<ConvertOpen>().set(ConvertOpen(false)), || "Convert".into(), || {
                let d = global::<ConvertDraft>().get();
                global::<ConvertOpen>().set(ConvertOpen(false));
                dispatch(Intent::ConvertProfile { profile: d.profile.map(|(_, b)| b), intent: d.intent, black_point_compensation: d.bpc });
            }),
        );
    overlay(|| global::<ConvertOpen>().get().0, "Convert Color Profile", || global::<ConvertOpen>().set(ConvertOpen(false)), content)
}

/// Layer > Offset…: the dialog is showing, with the edge behaviour picked (wrap, background, transparent).
#[derive(Clone, Default, PartialEq)]
struct OffsetOpen(Option<u8>);

fn offset_dialog() -> impl IntoElement {
    let field = |label: &'static str, y: bool| {
        size_field(label, image_ppi, move || { let d = global::<OffsetDraft>().get(); Some(if y { d.y } else { d.x }) }, -262_144.0, 262_144.0, move |v| {
            let mut d = global::<OffsetDraft>().get();
            if y { d.y = v.round() } else { d.x = v.round() }
            global::<OffsetDraft>().set(d);
        })
    };
    let edge = |label: &'static str, i: u8| radio_chip(move || label.into(), move || global::<OffsetOpen>().get().0 == Some(i), move || global::<OffsetOpen>().set(OffsetOpen(Some(i))));
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "Offset Layer".into()))
        .child(field("Offset X", false))
        .child(field("Offset Y", true))
        .child(radio_row().child(edge("Wrap around", 0)).child(edge("Fill with background", 1)).child(edge("Make transparent", 2)))
        .child(view().flex_row().child(chip(|| "Drag on image".into(), || false, || {
            global::<OffsetDrag>().set(OffsetDrag(true));
            preview_offset();
        })))
        .child(dialog_buttons(close_offset, || "Offset".into(), || {
            let (d, i) = (global::<OffsetDraft>().get(), global::<OffsetOpen>().get().0.unwrap_or(0));
            let edge = [app_core::OffsetEdge::Wrap, app_core::OffsetEdge::Background, app_core::OffsetEdge::Transparent][i as usize];
            close_offset();
            dispatch(Intent::OffsetLayer { x: d.x as i32, y: d.y as i32, edge });
        }));
    preview_overlay(|| global::<OffsetOpen>().get().0.is_some() && !global::<OffsetDrag>().get().0, "Offset Layer", close_offset, content)
}

/// Layer > Mask > Mask from path…: the dialog is showing, with the feather radius in its field.
#[derive(Clone, Default, PartialEq)]
struct PathMaskDraft(Option<f64>);

fn path_mask_dialog() -> impl IntoElement {
    let close = || global::<PathMaskDraft>().set(PathMaskDraft(None));
    // 已經連著路徑的沿用那一條,否則用路徑工具目前編輯的路徑。
    let path = || active_layer().and_then(|l| l.vector_mask.map(|v| v.0)).or_else(|| model().paths.iter().find(|p| p.active).map(|p| p.id));
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "Mask from Path".into()))
        .child(value_field("Feather", "px", || global::<PathMaskDraft>().get().0.unwrap_or(0.0), (0.0, 500.0), 100.0, |v| global::<PathMaskDraft>().set(PathMaskDraft(Some(v)))))
        .child(when(move || path().is_none(), || text(|| "The image has no active path".to_owned()).text_color(rgb(MUTED()))))
        .child(dialog_buttons(close, || "Apply".into(), move || {
            let feather = global::<PathMaskDraft>().get().0.unwrap_or(0.0) as f32;
            if let Some(path) = path() {
                close();
                dispatch(Intent::MaskFromPath { path, feather });
            }
        }));
    overlay(|| global::<PathMaskDraft>().get().0.is_some(), "Mask from Path", close, content)
}

/// File > New.
fn draft() -> NewDraft {
    global::<NewDraft>().get()
}

fn new_dialog() -> impl IntoElement {
    let shown = |px_: f64, res: f64, unit: gimp_engine::Unit| {
        let k = 10f64.powi(unit.digits() as i32);
        (unit.from_pixels(px_, res) * k).round() / k
    };
    let per_inch = move |y: bool| move || { let d = draft(); let res = if y { d.yres } else { d.xres }; d.unit.from_pixels(res, res) };
    let width = size_field("Width", per_inch(false), move || { let d = draft(); Some(shown(d.w, d.xres, d.unit)) }, 0.0, 524_288.0, move |v| {
        edit_new(|d| d.w = d.unit.to_pixels(v, d.xres).round().clamp(1.0, 524_288.0));
    });
    let height = size_field("Height", per_inch(true), move || { let d = draft(); Some(shown(d.h, d.yres, d.unit)) }, 0.0, 524_288.0, move |v| {
        edit_new(|d| d.h = d.unit.to_pixels(v, d.yres).round().clamp(1.0, 524_288.0));
    });
    let units = gimp_engine::Unit::ALL
        .into_iter()
        .map(|u| entry(u.abbreviation(), move || edit_new(|d| d.unit = u)))
        .collect();
    let unit = native_select("Unit", select_trigger(FIELD_S, || draft().unit.abbreviation().to_owned()), units);
    // Landscape / portrait swap the size and the resolutions (nothing to do for a square).
    let orientation = |name: &'static str, landscape: bool| {
        radio_chip(
            move || name.into(),
            move || { let d = draft(); if landscape { d.w > d.h } else { d.h > d.w } },
            move || {
                let d = draft();
                if (d.w > d.h) != landscape && d.w != d.h {
                    edit_new(|d| {
                        std::mem::swap(&mut d.w, &mut d.h);
                        std::mem::swap(&mut d.xres, &mut d.yres);
                    });
                }
            },
        )
    };
    let size_rows = view()
        .flex_col()
        .gap(px(GAP))
        .child(form_row("Width", view().flex_row().items_center().gap(px(GAP)).child(width).child(unit)))
        .child(form_row("Height", view().flex_row().items_center().gap(px(GAP)).child(height).child(radio_row().child(orientation("Landscape", true)).child(orientation("Portrait", false)))));
    let summary = text(|| {
        let d = draft();
        let (w, h) = (d.w as u64, d.h as u64);
        let r = |v: f64| (v * 1000.0).round() / 1000.0;
        let ppi = if d.xres == d.yres { format!("{} ppi", r(d.xres)) } else { format!("{} × {} ppi", r(d.xres), r(d.yres)) };
        format!("{w} × {h} pixels · {ppi} · {}", memory_text(w * h * d.bytes_per_pixel()))
    })
    .text_color(rgb(MUTED()));
    let fills = app_core::new_image::Fill::ALL
        .into_iter()
        .map(|f| entry(f.label(), move || edit_new(|d| d.fill = f)))
        .collect();
    let fill = native_select("Fill with", select_trigger(FILL_W, || draft().fill.label().to_owned()), fills);
    let advanced = view()
        .flex_col()
        .gap(px(GAP))
        .child(
            button()
                .flex_row()
                .items_center()
                .gap(px(GAP))
                .on_press(|| edit_new(|d| d.advanced = !d.advanced))
                .child(view().text_color(rgb(MUTED())).child(when(|| !draft().advanced, || icon("chevron-right", 16.0))).child(when(|| draft().advanced, || icon("chevron", 16.0))))
                .child(text(|| "Advanced Options").text_color(rgb(TEXT()))),
        )
        .child(when(
            || draft().advanced,
            move || {
                // The fields count pixels per `res_unit`; the draft keeps ppi.
                let per_unit = |d: &NewDraft| d.res_unit.inches().unwrap_or(1.0);
                let res = move |x: bool| {
                    number_field(
                        FIELD_L,
                        move || {
                            let d = draft();
                            Some(((if x { d.xres } else { d.yres }) * per_unit(&d) * 1000.0).round() / 1000.0)
                        },
                        Some(0.0),
                        None,
                        move |v| {
                            edit_new(|d| {
                                let ppi = (v / per_unit(d)).clamp(gimp_engine::model::MIN_RESOLUTION, gimp_engine::model::MAX_RESOLUTION);
                                if x { d.xres = ppi } else { d.yres = ppi }
                                if d.linked {
                                    (d.xres, d.yres) = (ppi, ppi);
                                }
                            })
                        },
                    )
                };
                let res_units = gimp_engine::Unit::ALL
                    .into_iter()
                    .filter(|u| *u != gimp_engine::Unit::Pixel)
                    .map(|u| entry(&res_unit_name(u), move || edit_new(|d| d.res_unit = u)))
                    .collect();
                let res_unit = native_select("Resolution unit", select_trigger(96.0, || res_unit_name(draft().res_unit)), res_units);
                let spaces = [("RGB color", false), ("Grayscale", true)].map(|(name, gray)| entry(name, move || edit_new(|d| (d.gray, d.profile) = (gray, None)))).into();
                let space = native_select("Color space", select_trigger(FILL_W, || if draft().gray { "Grayscale" } else { "RGB color" }.to_owned()), spaces);
                let depths = [Depth::U8, Depth::U16, Depth::U32, Depth::F16, Depth::F32, Depth::F64].map(|depth| entry(depth.name(), move || edit_new(|d| {
                    d.depth = depth;
                    // GIMP: floating point images default to linear light (the gamma can still be changed).
                    d.linear = d.linear || matches!(depth, Depth::F16 | Depth::F32 | Depth::F64);
                }))).into();
                let depth = native_select("Precision", select_trigger(FILL_W, || draft().depth.name().to_owned()), depths);
                let gammas = [("Perceptual (sRGB)", false), ("Linear light", true)].map(|(name, linear)| entry(name, move || edit_new(|d| d.linear = linear))).into();
                let gamma = native_select("Blending gamma", select_trigger(FILL_W, || if draft().linear { "Linear light" } else { "Perceptual (sRGB)" }.to_owned()), gammas);
                let profiles = vec![
                    entry("Built-in", || edit_new(|d| d.profile = None)),
                    entry("Choose a file…", || {
                        let gray = draft().gray;
                        pick_profile("Color profile", move |name, bytes| match Session::check_profile(&bytes, gray) {
                            Ok(()) => edit_new(|d| d.profile = Some((name, bytes))),
                            Err(e) => global::<FileStatus>().set(FileStatus(format!("Color profile: {e}"))),
                        })
                    }),
                ];
                let profile = native_select("Profile", select_trigger(FILL_W, || draft().profile.map_or_else(|| if draft().gray { "Built-in grayscale" } else { "Built-in sRGB" }.to_owned(), |(name, _)| name)), profiles);
                let simulations = vec![
                    entry("None", || edit_new(|d| d.simulation = None)),
                    entry("Choose a file…", || {
                        pick_profile("Soft-proof profile", move |name, bytes| match Session::check_simulation_profile(&bytes) {
                            Ok(()) => edit_new(|d| d.simulation = Some((name, bytes))),
                            Err(e) => global::<FileStatus>().set(FileStatus(format!("Soft-proof profile: {e}"))),
                        })
                    }),
                ];
                let simulation = native_select("Simulation profile", select_trigger(FILL_W, || draft().simulation.map_or_else(|| "None".to_owned(), |(name, _)| name)), simulations);
                view()
                    .flex_col()
                    .gap(px(GAP))
                    .child(form_row("Color space", space))
                    .child(form_row("Precision", depth))
                    .child(form_row("Gamma", gamma))
                    .child(form_row("Color profile", profile))
                    .child(form_row("Soft-proof profile", simulation))
                    .child(when(|| draft().simulation.is_some(), move || {
                        view()
                            .flex_col()
                            .gap(px(GAP))
                            .child(form_row("Rendering intent", sim_intent_dropdown()))
                            .child(form_row("", check_box(|| "Black point compensation".into(), || draft().sim_bpc, || edit_new(|d| d.sim_bpc = !d.sim_bpc))))
                    }))
                    .child(form_row("Comment", comment_input("Comment", || draft().comment, |t| edit_new(|d| d.comment = t.to_owned()))))
                    .child(form_row("X resolution", view().flex_row().items_center().gap(px(GAP)).child(res(true)).child(res_unit)))
                    .child(form_row(
                        "Y resolution",
                        view().flex_row().items_center().gap(px(GAP)).child(res(false)).child(check_box(
                            || "Link".into(),
                            || draft().linked,
                            || edit_new(|d| {
                                d.linked = !d.linked;
                                if d.linked {
                                    d.yres = d.xres;
                                }
                            }),
                        )),
                    ))
            },
        ));
    let content = panel()
        .min_w(px(DIALOG_WIDE))
        .child(heading(|| if global::<TemplateEdit>().get().0.is_some() { "Edit Template" } else { "Create a New Image" }.into()))
        .child(when(
            || global::<TemplateEdit>().get().0.is_some(),
            || form_row("Name", comment_input("Template name", || global::<TemplateEdit>().get().0.map_or_else(String::new, |e| e.1), |name| {
                let old = global::<TemplateEdit>().get().0.map(|e| e.0);
                global::<TemplateEdit>().set(TemplateEdit(old.map(|old| (old, name.to_owned()))));
            })),
        ))
        .child(form_row("Template", template_picker()))
        .child(size_rows)
        .child(summary)
        .child(form_row("Fill", fill))
        .child(advanced)
        .child(when(|| draft().confirm, || text(|| format!("The image needs about {}.", memory_text({ let d = draft(); d.w as u64 * d.h as u64 * d.bytes_per_pixel() }))).text_color(rgb(MUTED()))))
        .child(
            dialog_buttons(close_new, || if global::<TemplateEdit>().get().0.is_some() { "Save Template".into() } else if draft().confirm { "Create anyway".into() } else { "Create".into() }, || {
                if global::<TemplateEdit>().get().0.is_some() { save_template() } else { create_new() }
            }),
        );
    overlay(|| global::<NewOpen>().get().0, "Create a New Image", close_new, content)
}

fn close_new() {
    global::<NewOpen>().set(NewOpen(false));
    global::<TemplateEdit>().set(TemplateEdit(None));
}

fn open_new_image() {
    global::<NewDraft>().set(NewDraft::default());
    global::<NewOpen>().set(NewOpen(true));
}

/// Templates 面板的 Edit:用 New Image 對話框的欄位編輯範本。
fn edit_template(t: &app_core::templates::UserTemplate) {
    global::<NewDraft>().set(NewDraft::default());
    apply_user_template(t);
    global::<TemplateEdit>().set(TemplateEdit(Some((t.name.clone(), t.name.clone()))));
    global::<NewOpen>().set(NewOpen(true));
}

fn save_template() {
    let d = global::<NewDraft>().get();
    let Some((old, name)) = global::<TemplateEdit>().get().0 else { return };
    app_core::templates::replace(&old, app_core::templates::UserTemplate {
        name,
        width: d.w.max(1.0) as u32,
        height: d.h.max(1.0) as u32,
        xres: d.xres,
        yres: d.yres,
        unit: d.unit,
        gray: d.gray,
        depth: [Depth::U8, Depth::U16, Depth::F16, Depth::F32, Depth::U32, Depth::F64].iter().position(|x| *x == d.depth).unwrap_or(0) as u8,
        linear: d.linear,
    });
    templates_changed();
    close_new();
}

const FILL_W: f32 = 240.0;

/// What the resolution fields count: "ppi", or "px/mm" and the like.
fn res_unit_name(u: gimp_engine::Unit) -> String {
    if u == gimp_engine::Unit::Inch { "ppi".into() } else { format!("px/{}", u.abbreviation()) }
}

/// A form line: the label in a fixed column, then the field.
/// The image comment, one line (GIMP's is a multi-line box).
/// Help > Search and Run a Command: what has been typed, `None` while the dialog is closed.
#[derive(Clone, Default, PartialEq)]
struct CommandSearch(Option<String>);

fn open_command_search() {
    global::<CommandSearch>().set(CommandSearch(Some(String::new())));
}

/// 搜尋框執行過的指令,最新在前;筆數上限是偏好 `command-history-size`(GIMP `action-history-size`,預設 100)。
fn command_history() -> Vec<String> {
    let max = pref_value("command-history-size", 100.0) as usize;
    prefs::get("command-history").map_or_else(Vec::new, |v| v.split('\t').filter(|p| !p.is_empty()).take(max).map(str::to_owned).collect())
}

fn remember_command(path: &str) {
    let mut history = command_history();
    history.retain(|p| p != path);
    history.insert(0, path.to_owned());
    history.truncate(pref_value("command-history-size", 100.0) as usize);
    prefs::set("command-history", Some(&history.join("\t")));
}

/// The menu items whose path has every typed word (GIMP lists matches as you type).
fn matching_commands() -> Vec<String> {
    let typed = global::<CommandSearch>().get().0.unwrap_or_default().to_lowercase();
    if typed.trim().is_empty() {
        // 還沒打字時列出最近用過的指令(最新在前)。
        return command_history().into_iter().take(12).collect();
    }
    menu_actions()
        .into_iter()
        .map(|a| a.path)
        .filter(|p| {
            // 英文路徑與畫面上的譯名都能找。
            let names = format!("{p} {}", translated_path(p)).to_lowercase();
            typed.split_whitespace().all(|w| names.contains(w))
        })
        .take(12)
        .collect()
}

/// 選單路徑(`File/New…`)逐段翻成介面語言。
fn translated_path(path: &str) -> String {
    path.split('/').map(tr).collect::<Vec<_>>().join(" \u{203a} ")
}

fn command_search_dialog() -> impl IntoElement {
    let close = || global::<CommandSearch>().set(CommandSearch(None));
    let row = |item: ReadSignal<String>, _index: ReadSignal<usize>| {
        chip(
            move || translated_path(&item.get()),
            || false,
            move || {
                let path = item.get_untracked();
                global::<CommandSearch>().set(CommandSearch(None));
                remember_command(&path);
                run_action(&format!("menu:{path}"));
            },
        )
    };
    let p = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| "Search and Run a Command".into(), close))
        .child(view().flex_row().child(comment_input("Command", || global::<CommandSearch>().get().0.unwrap_or_default(), |t| global::<CommandSearch>().set(CommandSearch(Some(t.to_owned()))))))
        .child(view().flex_col().gap(px(GAP)).child(each(matching_commands, |p: &String| p.clone(), row)));
    overlay(|| global::<CommandSearch>().get().0.is_some(), "Search and Run a Command", close, p)
}

fn comment_input(label: &'static str, value: impl Fn() -> String + 'static, set: impl Fn(&str) + 'static) -> impl IntoElement {
    nsh_core::element::input()
        .test_id(label)
        .label(label)
        .value(value)
        .on_change(set)
        .flex_1()
        .h(px(FIELD_H))
        .px_2()
        .bg(rgb(BTN()))
        .border_1()
        .border_color(rgb(BORDER()))
        .text_color(rgb(TEXT()))
}

fn form_row(label: &'static str, field: impl IntoElement + 'static) -> impl IntoElement {
    view().flex_row().items_center().gap(px(GAP)).child(view().w(px(84.0)).child(text(move || label).text_color(rgb(MUTED())))).child(field)
}

/// The draft after `f`; any edit takes the confirmation question back (and a changed size leaves the template).
fn edit_new(f: impl FnOnce(&mut NewDraft)) {
    let mut d = global::<NewDraft>().get();
    let before = (d.w, d.h, d.xres, d.yres, d.unit);
    f(&mut d);
    if (d.w, d.h, d.xres, d.yres, d.unit) != before {
        d.template = None;
    }
    d.confirm = false;
    global::<NewDraft>().set(d);
}

/// "7.9 MiB".
fn memory_text(bytes: u64) -> String {
    let (mut v, mut unit) = (bytes as f64, "B");
    for next in ["KiB", "MiB", "GiB"] {
        if v < 1024.0 {
            break;
        }
        (v, unit) = (v / 1024.0, next);
    }
    if unit == "B" { format!("{bytes} B") } else { format!("{v:.1} {unit}") }
}

/// A field-looking button face for a menu (same height, border and colours as the input fields).
fn select_trigger(width: f32, label: impl Fn() -> String + 'static) -> View {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(GAP))
        .w(px(width))
        .h(px(FIELD_H))
        .px_2()
        .bg(rgb(BTN()))
        .border_1()
        .border_color(rgb(BORDER()))
        .text_color(rgb(TEXT()))
        .child(text(move || label()).text_color(rgb(TEXT())))
        .child(icon("chevron", 16.0))
}

/// The template menu in two levels: the categories on the left, the templates of the pressed category on the right.
fn template_picker() -> impl IntoElement {
    use app_core::new_image::{CATEGORIES, TEMPLATES};
    let (open, category) = (signal(false), signal(0usize));
    let mut categories = view().flex_col().min_w(px(170.0));
    for (i, name) in CATEGORIES.iter().enumerate() {
        categories = categories.child(
            button()
                .flex_row()
                .px(px(MENU_ITEM_PX))
                .py(px(6.0))
                .bg(move || rgb(if category.get() == i { BTN() } else { PANEL() }))
                .on_press(move || category.set(i))
                .child(text(move || *name).text_color(rgb(TEXT()))),
        );
    }
    let mut templates = view().flex_col().min_w(px(280.0));
    for (i, t) in TEMPLATES.iter().enumerate() {
        let in_category = CATEGORIES.iter().position(|c| *c == t.category).unwrap_or(0);
        templates = templates.child(when(
            move || category.get() == in_category,
            move || {
                button()
                    .flex_row()
                    .px(px(MENU_ITEM_PX))
                    .py(px(6.0))
                    .on_press(move || {
                        apply_template(i);
                        open.set(false);
                    })
                    .child(text(move || t.name).text_color(rgb(TEXT())))
            },
        ));
    }
    // The user's own templates (File > Create Template), a category after the built-in ones. The list is read again whenever
    // one is added or deleted.
    let mine = CATEGORIES.len();
    let user = || {
        global::<TemplatesSerial>().get();
        app_core::templates::list()
    };
    categories = categories.child(when(
        move || !user().is_empty(),
        move || {
            button()
                .flex_row()
                .px(px(MENU_ITEM_PX))
                .py(px(6.0))
                .bg(move || rgb(if category.get() == mine { BTN() } else { PANEL() }))
                .on_press(move || category.set(mine))
                .child(text(|| "User").text_color(rgb(TEXT())))
        },
    ));
    templates = templates.child(when(
        move || category.get() == mine,
        move || {
            view().flex_col().child(each(
                user,
                |t: &app_core::templates::UserTemplate| t.name.clone(),
                move |item: ReadSignal<app_core::templates::UserTemplate>, _: ReadSignal<usize>| {
                    let pick = button()
                        .flex_1()
                        .flex_row()
                        .px(px(MENU_ITEM_PX))
                        .py(px(6.0))
                        .on_press(move || {
                            apply_user_template(&item.get_untracked());
                            open.set(false);
                        })
                        .child(text(move || item.get().name).text_color(rgb(TEXT())));
                    let delete = button()
                        .flex_row()
                        .items_center()
                        .px(px(GAP))
                        .tooltip(hint(|| "Delete template".into()))
                        .on_press(move || {
                            app_core::templates::remove(&item.get_untracked().name);
                            templates_changed();
                        })
                        .child(icon("close", 16.0));
                    view().flex_row().items_center().child(pick).child(delete)
                },
            ))
        },
    ));
    let trigger = select_trigger(300.0, || global::<NewDraft>().get().template.map_or("Custom", |i| TEMPLATES[i].name).to_owned());
    popup("New from template", open, trigger, view().flex_row().gap(px(GAP)).child(categories).child(templates))
}

/// Bumped when the user's templates change.
#[derive(Clone, Default, PartialEq)]
struct TemplatesSerial(u64);

/// Puts a built-in template into the New Image fields.
fn apply_template(i: usize) {
    let t = app_core::new_image::TEMPLATES[i];
    let mut d = global::<NewDraft>().get();
    (d.w, d.h, d.unit, d.xres, d.yres, d.linked) = (t.size.0 as f64, t.size.1 as f64, t.unit, t.ppi, t.ppi, true);
    d.template = Some(i);
    d.confirm = false;
    global::<NewDraft>().set(d);
}

/// Puts a template of File > Create Template into the New Image fields.
fn apply_user_template(t: &app_core::templates::UserTemplate) {
    let mut d = global::<NewDraft>().get();
    (d.w, d.h, d.unit, d.xres, d.yres, d.linked) = (t.width as f64, t.height as f64, t.unit, t.xres, t.yres, t.xres == t.yres);
    (d.gray, d.linear) = (t.gray, t.linear);
    d.depth = [Depth::U8, Depth::U16, Depth::F16, Depth::F32, Depth::U32, Depth::F64][t.depth.min(5) as usize];
    d.template = None;
    d.confirm = false;
    global::<NewDraft>().set(d);
}

/// GIMP's Templates dock: the user's templates, then the built-in ones; pressing one opens New Image filled in from it.
fn templates_section() -> impl IntoElement {
    let user = || {
        global::<TemplatesSerial>().get();
        app_core::templates::list()
    };
    let open_new = || {
        global::<NewDraft>().set(NewDraft::default());
        global::<NewOpen>().set(NewOpen(true));
    };
    view().flex_col().child(hairline()).child(section_header("Templates", 4194304)).child(when(
        || !folded(4194304),
        move || {
            let mut list = panel::dock_body().gap(px(PANEL_TIGHT)).child(each(
                user,
                |t: &app_core::templates::UserTemplate| t.name.clone(),
                move |item: ReadSignal<app_core::templates::UserTemplate>, _: ReadSignal<usize>| {
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(PANEL_TIGHT))
                        .child(panel::list_row(move || item.get().name, || false, move || {
                            open_new();
                            apply_user_template(&item.get_untracked());
                        }))
                        .child(flat_button("duplicate", "Duplicate", || true, move || {
                            app_core::templates::duplicate(&item.get_untracked().name);
                            templates_changed();
                        }))
                        .child(flat_button("pencil", "Edit", || true, move || edit_template(&item.get_untracked())))
                        .child(flat_button("trash", "Delete", || true, move || {
                            app_core::templates::remove(&item.get_untracked().name);
                            templates_changed();
                        }))
                },
            ));
            for (i, t) in app_core::new_image::TEMPLATES.iter().enumerate() {
                list = list.child(view().flex_row().child(panel::list_row(move || t.name.to_owned(), || false, move || {
                    open_new();
                    apply_template(i);
                })));
            }
            list
        },
    ))
}

/// What the status bar has said this run, oldest first (GIMP's Error Console).
#[derive(Clone, Default, PartialEq)]
struct MessageLog(Vec<(bool, String)>);

/// Error Console > Errors only.
#[derive(Clone, Copy, Default, PartialEq)]
struct ErrorsOnly(bool);

fn message_text() -> String {
    let errors_only = global::<ErrorsOnly>().get().0;
    global::<MessageLog>().get().0.iter().filter(|m| m.0 || !errors_only).map(|m| app_core::i18n::tr(&m.1)).collect::<Vec<_>>().join("\n")
}

fn save_messages() {
    let text = message_text();
    spawn_detached(async move {
        let picked = FileDialog::new().title(tr("Save Error Log")).button_label(tr("Save")).file_name("gimp-rust-messages.txt").filter(FileFilter::new(tr("Text"), ["txt", "log"])).save_file().await;
        let result = match picked {
            Ok(Some(path)) => std::fs::write(path, text).map_err(|e| e.to_string()),
            Ok(None) => Ok(()),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = result {
            global::<FileStatus>().set(FileStatus(format!("Save failed: {e}")));
        }
    });
}

const MESSAGE_LOG_MAX: usize = 200;

/// Records every new status message. The progress notes ("Opening …") are messages too, as in GIMP's console.
fn collect_messages() {
    let record = |error: bool, message: String| {
        let mut log = global::<MessageLog>().get_untracked().0;
        if !message.is_empty() && log.last().map(|m| &m.1) != Some(&message) {
            log.push((error, message));
            log.drain(..log.len().saturating_sub(MESSAGE_LOG_MAX));
            global::<MessageLog>().set(MessageLog(log));
        }
    };
    // 應用層的訊息都是失敗原因;狀態列文字只有寫著失敗的算錯誤。
    effect(move || {
        let status = global::<FileStatus>().get().0;
        record(status.contains("failed") || status.contains("Cannot"), status)
    });
    effect(move || record(true, model().message.unwrap_or_default()));
}

fn error_console_section() -> impl IntoElement {
    view().flex_col().child(hairline()).child(section_header("Error Console", 8388608)).child(when(
        || !folded(8388608),
        || {
            view()
                .flex_col()
                .child(panel::dock_body().child(text(message_text).text_color(rgb(TEXT()))))
                .child(
                    panel::dock_bar()
                        .child(panel::panel_chip(|| "Errors only".into(), || global::<ErrorsOnly>().get().0, || global::<ErrorsOnly>().set(ErrorsOnly(!global::<ErrorsOnly>().get_untracked().0))))
                        .child(panel::panel_chip(|| "Save…".into(), || false, save_messages))
                        .child(panel::panel_chip(|| "Clear".into(), || false, || global::<MessageLog>().set(MessageLog::default()))),
                )
        },
    ))
}

/// The device of the last pointer input on the canvas.
#[derive(Clone, PartialEq)]
struct LastDevice(&'static str);

impl Default for LastDevice {
    fn default() -> Self {
        LastDevice("Mouse")
    }
}

/// A label and its value, one row of the diagnostic panels.
fn stat_row(label: &'static str, value: impl Fn() -> String + 'static) -> impl IntoElement {
    view()
        .flex_row()
        .justify_between()
        .gap(px(GAP))
        .child(text(move || label.to_owned()).text_color(rgb(MUTED())))
        .child(text(value).text_color(rgb(TEXT())))
}

/// GIMP's Device Status: the tool and what it paints with. There is one shared context, so only the last device used
/// is listed.
fn device_status_section() -> impl IntoElement {
    let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    view().flex_col().child(hairline()).child(section_header("Device Status", 16777216)).child(when(
        || !folded(16777216),
        move || {
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .p(px(PANEL_PAD))
                .child(stat_row("Device", || global::<LastDevice>().get().0.to_owned()))
                .child(stat_row("Tool", || {
                    let id = model().tool_id;
                    session().tools().into_iter().find(|t| Some(&t.id) == id.as_ref()).map(|t| t.label.to_string()).unwrap_or_default()
                }))
                .child(stat_row("Foreground", move || hex(model().foreground)))
                .child(stat_row("Background", move || hex(model().background)))
                .child(stat_row("Brush", || model().brush_name))
                .child(stat_row("Pattern", || model().pattern))
                .child(stat_row("Gradient", || model().gradient))
        },
    ))
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Usage {
    stats: sysstat::Stats,
    /// Share of all processors since the previous reading, in percent.
    cpu: f32,
}

/// GIMP's Dashboard, the groups this program has: memory, CPU, the tile caches and the undo history. No swap.
fn dashboard_section() -> impl IntoElement {
    let size = |b: u64| format!("{:.0} MB", b as f64 / 1_048_576.0);
    view().flex_col().child(hairline()).child(section_header("Dashboard", 33554432)).child(when(
        || !folded(33554432),
        move || {
            let processors = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
            let previous = std::cell::Cell::new(None::<(Instant, u64)>);
            let sample = move || {
                let Some(stats) = sysstat::read() else { return };
                let now = Instant::now();
                let cpu = previous.replace(Some((now, stats.cpu_time))).map_or(0.0, |(t, busy)| {
                    let elapsed = now.duration_since(t).as_secs_f32().max(1e-3);
                    (stats.cpu_time.saturating_sub(busy) as f32 / 1e7 / elapsed / processors * 100.0).min(100.0)
                });
                global::<Usage>().set(Usage { stats, cpu });
            };
            sample();
            set_interval(Duration::from_secs(1), sample);
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .p(px(PANEL_PAD))
                .child(stat_row("Memory used", move || size(global::<Usage>().get().stats.used)))
                .child(stat_row("Memory available", move || size(global::<Usage>().get().stats.available)))
                .child(stat_row("Memory size", move || size(global::<Usage>().get().stats.total)))
                .child(stat_row("CPU usage", || format!("{:.0} %", global::<Usage>().get().cpu)))
                .child(stat_row("Display cache", move || cache_row(0, size)))
                .child(stat_row("Compositing cache", move || cache_row(1, size)))
                .child(stat_row("Storage tiles", move || cache_row(2, size)))
                .child(stat_row("Undo steps", || model().history.len().to_string()))
        },
    ))
}

/// Dashboard 的一列快取數字;跟著每秒的取樣更新。
fn cache_row(which: usize, size: impl Fn(u64) -> String) -> String {
    let _ = global::<Usage>().get();
    let Some((display, prefix, tiles)) = (!no_document()).then(|| session().cache_usage()).flatten() else { return "0".into() };
    match which {
        0 => size(display as u64),
        1 => size(prefix as u64),
        _ => tiles.to_string(),
    }
}

fn templates_changed() {
    let n = global::<TemplatesSerial>().get_untracked().0;
    global::<TemplatesSerial>().set(TemplatesSerial(n + 1));
}

/// One Colors filter: parameter key, label, default and range (the same defaults and ranges as the engine procedure).
type ColorParam = (&'static str, &'static str, f64, (f64, f64));

/// Stroke Path's line style from the draft (`GimpStrokeOptions` defaults: butt cap, miter join, limit 10, solid).
fn stroke_style() -> gimp_engine::StrokeStyle {
    use gimp_engine::{StrokeCap, StrokeJoin};
    let cap = match color_value("stroke", "cap", 0.0) as u32 {
        1 => StrokeCap::Round,
        2 => StrokeCap::Square,
        _ => StrokeCap::Butt,
    };
    let join = match color_value("stroke", "join", 0.0) as u32 {
        1 => StrokeJoin::Round,
        2 => StrokeJoin::Bevel,
        _ => StrokeJoin::Miter,
    };
    let dash = color_value("stroke", "dash", 0.0) as usize;
    let pattern = (color_value("stroke", "paint", 0.0) == 2.0).then(|| app_core::resources::pattern(&model().pattern)).flatten();
    gimp_engine::StrokeStyle {
        pattern,
        cap,
        join,
        miter_limit: color_value("stroke", "miter", 10.0) as f32,
        dashes: app_core::DASH_PRESETS.get(dash).map(|d| d.1.to_vec()).unwrap_or_default(),
        dash_offset: color_value("stroke", "dash-offset", 0.0) as f32,
    }
}

/// Select > To Path's advanced options from the draft (the plug-in's defaults when untouched).
fn trace_options() -> gimp_engine::TraceOptions {
    let d = gimp_engine::TraceOptions::default();
    let f = |k: &'static str, v: f32| color_value("trace", k, v as f64) as f32;
    let u = |k: &'static str, v: u32| color_value("trace", k, v as f64) as u32;
    gimp_engine::TraceOptions {
        align_threshold: f("align", d.align_threshold),
        corner_always_threshold: f("corner-always", d.corner_always_threshold),
        corner_surround: u("corner-surround", d.corner_surround),
        corner_threshold: f("corner", d.corner_threshold),
        error_threshold: f("error", d.error_threshold),
        filter_alternative_surround: u("filter-alt", d.filter_alternative_surround),
        filter_epsilon: f("filter-epsilon", d.filter_epsilon),
        filter_iteration_count: u("filter-iterations", d.filter_iteration_count),
        filter_percent: f("filter-percent", d.filter_percent),
        filter_surround: u("filter-surround", d.filter_surround),
        keep_knees: color_value("trace", "keep-knees", 0.0) == 1.0,
        line_reversion_threshold: f("line-reversion", d.line_reversion_threshold),
        line_threshold: f("line", d.line_threshold),
        tangent_surround: u("tangent-surround", d.tangent_surround),
    }
}

fn trace_entries() -> Vec<Entry> {
    let d = gimp_engine::TraceOptions::default();
    let field = |label: &'static str, key: &'static str, default: f32, range: (f64, f64)| {
        Entry::Field(label, Rc::new(move || color_value("trace", key, default as f64)), Rc::new(move |v| set_color_value("trace", key, v)), range)
    };
    vec![
        field("Align threshold", "align", d.align_threshold, (0.0, 2.0)),
        field("Corner always threshold", "corner-always", d.corner_always_threshold, (0.0, 180.0)),
        field("Corner surround", "corner-surround", d.corner_surround as f32, (1.0, 8.0)),
        field("Corner threshold", "corner", d.corner_threshold, (0.0, 180.0)),
        field("Error threshold", "error", d.error_threshold, (0.2, 1.0)),
        field("Filter alternative surround", "filter-alt", d.filter_alternative_surround as f32, (1.0, 10.0)),
        field("Filter epsilon", "filter-epsilon", d.filter_epsilon, (0.0, 1000.0)),
        field("Filter iteration count", "filter-iterations", d.filter_iteration_count as f32, (0.0, 100.0)),
        field("Filter percent", "filter-percent", d.filter_percent, (0.0, 1.0)),
        field("Filter surround", "filter-surround", d.filter_surround as f32, (1.0, 10.0)),
        check_entry("Keep knees", || color_value("trace", "keep-knees", 0.0) == 1.0, || set_color_value("trace", "keep-knees", 1.0 - color_value("trace", "keep-knees", 0.0))),
        field("Line reversion threshold", "line-reversion", d.line_reversion_threshold, (0.0, 1.0)),
        field("Line threshold", "line", d.line_threshold, (0.0, 2.0)),
        field("Tangent surround", "tangent-surround", d.tangent_surround as f32, (1.0, 10.0)),
    ]
}

/// Select > Distort: the script's fields (`distress-selection.scm`) and the button that runs it.
fn distort_entries() -> Vec<Entry> {
    let field = |label: &'static str, key: &'static str, default: f64, range: (f64, f64)| {
        Entry::Field(label, Rc::new(move || color_value("distort", key, default)), Rc::new(move |v| set_color_value("distort", key, v)), range)
    };
    let toggle = |label: &'static str, key: &'static str| check_entry(label, move || color_value("distort", key, 1.0) != 0.0, move || set_color_value("distort", key, 1.0 - color_value("distort", key, 1.0)));
    vec![
        field("Threshold", "threshold", 0.5, (0.0, 1.0)),
        field("Spread", "spread", 8.0, (0.0, 512.0)),
        field("Granularity (1 is low)", "granularity", 4.0, (1.0, 25.0)),
        field("Smooth", "smooth", 2.0, (1.0, 150.0)),
        toggle("Smooth horizontally", "smooth-h"),
        toggle("Smooth vertically", "smooth-v"),
        Entry::Sep,
        entry("Distort", || {
            dispatch(Intent::DistortSelection {
                threshold: color_value("distort", "threshold", 0.5) as f32,
                spread: color_value("distort", "spread", 8.0) as u32,
                granularity: color_value("distort", "granularity", 4.0) as u32,
                smooth: color_value("distort", "smooth", 2.0) as f32,
                smooth_h: color_value("distort", "smooth-h", 1.0) != 0.0,
                smooth_v: color_value("distort", "smooth-v", 1.0) != 0.0,
            })
        }),
    ]
}

fn set_color_value(filter: &'static str, key: &'static str, v: f64) {
    let mut d = global::<ColorDraft>().get();
    d.0.insert(color_key(filter, key), v);
    global::<ColorDraft>().set(d);
}

/// One check entry per choice of a draft value.
fn stroke_choices(key: &'static str, labels: &[&str]) -> Vec<Entry> {
    labels
        .iter()
        .enumerate()
        .map(|(i, l)| check_entry(l, move || color_value("stroke", key, 0.0) as usize == i, move || set_color_value("stroke", key, i as f64)))
        .collect()
}

/// Stroke Selection with the current stroke settings.
fn stroke_selection() {
    if color_value("stroke", "paint", 0.0) == 1.0 {
        dispatch(Intent::StrokeWithPaint(gimp_engine::StrokeSource::Selection));
    } else {
        dispatch(Intent::StrokeSelection { width: color_value("stroke", "width", 6.0) as u32, style: stroke_style() });
    }
}

/// Select > Fill Selection Outline; the choice is kept for "with last values".
fn fill_outline(source: f64) {
    set_color_value("fill-outline", "source", source);
    dispatch(match source as u32 {
        1 => Intent::FillSelectionOutlineBackground,
        2 => Intent::FillWithPattern,
        _ => Intent::FillSelectionOutline,
    });
}

/// The Edit > Stroke Selection / Stroke Path submenus: line width, cap, join, miter limit, dash pattern and offset, then `run`.
fn stroke_entries(run: fn()) -> Vec<Entry> {
    let field = |label: &'static str, key: &'static str, default: f64, range: (f64, f64)| {
        Entry::Field(label, Rc::new(move || color_value("stroke", key, default)), Rc::new(move |v| set_color_value("stroke", key, v)), range)
    };
    let mut v = vec![Entry::Sub("Stroke with".into(), stroke_choices("paint", &["Line", "Paint tool", "Pattern"])), Entry::Sep];
    v.push(field("Line width", "width", 6.0, (1.0, 1000.0)));
    v.push(Entry::Sub("Cap style".into(), stroke_choices("cap", &["Butt", "Round", "Square"])));
    v.push(Entry::Sub("Join style".into(), stroke_choices("join", &["Miter", "Round", "Bevel"])));
    v.push(field("Miter limit", "miter", 10.0, (0.0, 100.0)));
    let names: Vec<&str> = app_core::DASH_PRESETS.iter().map(|d| d.0).collect();
    v.push(Entry::Sub("Dash pattern".into(), stroke_choices("dash", &names)));
    v.push(field("Dash offset", "dash-offset", 0.0, (0.0, 2000.0)));
    v.push(Entry::Sep);
    v.push(entry("Stroke", run));
    v
}

fn color_value(filter: &'static str, key: &'static str, default: f64) -> f64 {
    global::<ColorDraft>().get().0.get(&*format!("{filter}.{key}")).copied().unwrap_or(default)
}

/// Draft keys must be `&'static str`; the few `filter.key` strings are leaked once and reused.
fn color_key(filter: &'static str, key: &'static str) -> &'static str {
    thread_local!(static KEYS: RefCell<std::collections::BTreeMap<String, &'static str>> = RefCell::default());
    KEYS.with(|k| *k.borrow_mut().entry(format!("{filter}.{key}")).or_insert_with(|| Box::leak(format!("{filter}.{key}").into_boxed_str())))
}

/// A menu entry that opens the dialog of the filter `name`: one slider per parameter plus the extras (choices and switches;
/// each sends its key with the value from the draft, `default` when untouched).
fn color_filter(label: &'static str, filter: &'static str, name: &'static str, params: &[ColorParam], extras: Vec<Extra>) -> Entry {
    let histogram: Option<&'static [&'static str]> = match filter {
        "threshold" => Some(&["low", "high"]),
        _ => None,
    };
    adjust_entry(DialogSpec { label, filter, proc: name, params: params.to_vec(), ranged: vec![], ranges: &[], extras, histogram, levels_tools: false, declared: vec![] })
}

/// `text` as a `&'static str`; each string is leaked once.
fn intern(text: &str) -> &'static str {
    thread_local!(static ALL: RefCell<std::collections::BTreeSet<&'static str>> = RefCell::default());
    ALL.with(|all| {
        let mut all = all.borrow_mut();
        if let Some(found) = all.get(text) {
            return *found;
        }
        let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
        all.insert(leaked);
        leaked
    })
}

/// The dialog of a filter built from what the engine says about it (`ProcedureInfo`): a slider per number, a switch per
/// boolean. `choices` names the values of a number parameter that stands for a list.
fn generic_filter(name: &str, choices: &[(&str, &[&str])]) -> Entry {
    use gimp_engine::{extension::ParamType, Engine, Value};
    let Some(info) = session().engine().procedures().into_iter().find(|p| p.name == name) else {
        return Entry::Sub(name.to_owned(), vec![]);
    };
    let (label, name) = (intern(&info.label), intern(&info.name));
    let (mut params, mut extras) = (vec![], vec![]);
    for p in &info.params {
        let key = intern(&p.name);
        let default = match p.default {
            Some(Value::Float(v)) => v,
            Some(Value::Int(v)) => v as f64,
            Some(Value::Bool(v)) => v as i64 as f64,
            _ => 0.0,
        };
        if let Some((_, names)) = choices.iter().find(|(n, _)| *n == p.name) {
            let widget = ExtraWidget::Choice(p.label.clone(), names.iter().enumerate().map(|(i, n)| ((*n).to_owned(), i as f64)).collect());
            extras.push(Extra { key, default, widget });
        } else if p.ty == ParamType::Layer {
            // The second input of a filter: any layer of the image, the active one unless chosen. A filter whose second
            // input is optional says so with the default "layer 0" (None).
            extras.push(Extra { key, default: 0.0, widget: ExtraWidget::Layer(p.label.clone(), p.default.is_some()) });
        } else if p.ty == ParamType::Color {
            // The same four choices as the other colour options (`Session::menu_color`); the default is black or white.
            // GEGL's "color-primary" / "color-secondary" roles start as the foreground and background colours.
            let default = match (p.name.as_str(), &p.default) {
                (_, Some(Value::Color(c))) if c.a == 0.0 => 4.0,
                ("color1" | "fg-color", _) => 2.0,
                ("color2" | "bg-color", _) => 3.0,
                (_, Some(Value::Color(c))) if c.r > 0.5 => 1.0,
                _ => 0.0,
            };
            let mut choices = vec![("Black", 0.0), ("White", 1.0), ("Foreground", 2.0), ("Background", 3.0)];
            if default == 4.0 {
                choices.push(("Transparent", 4.0));
            }
            let widget = ExtraWidget::Choice(p.label.clone(), choices.into_iter().map(|(n, v)| (n.to_owned(), v)).collect());
            extras.push(Extra { key, default, widget });
        } else if p.name.len() == 2 && info.name == "gimp:convolution-matrix" {
            extras.push(Extra { key, default, widget: ExtraWidget::Cell });
        } else if p.ty == ParamType::Bool {
            extras.push(Extra { key, default, widget: ExtraWidget::Toggle(p.label.clone()) });
        } else if let Some(range) = p.range {
            params.push((key, intern(&p.label), default, range));
        }
    }
    let declared = info.params.iter().map(|p| intern(&p.name)).collect();
    adjust_entry(DialogSpec { label, filter: name, proc: name, params, ranged: vec![], ranges: &[], extras, histogram: None, levels_tools: false, declared })
}

/// A radio-like group of choices stored in the draft as a number (e.g. Threshold's channel).
fn color_choice(_filter: &'static str, key: &'static str, title: &str, default: f64, choices: &[(&str, f64)]) -> Extra {
    Extra { key, default, widget: ExtraWidget::Choice(title.to_owned(), choices.iter().map(|&(l, v)| (l.to_owned(), v)).collect()) }
}

/// An on/off option stored in the draft as 0 / 1.
fn color_toggle(_filter: &'static str, key: &'static str, label: &str, default: bool) -> Extra {
    Extra { key, default: default as i64 as f64, widget: ExtraWidget::Toggle(label.to_owned()) }
}

/// 圖樣描邊:圖樣清單在開選單時讀取,濾鏡參數存名稱(`Session` 由序號換算)。
fn pattern_stroke_entry(colors: &[(&str, f64)]) -> Entry {
    let names: Vec<String> = app_core::resources::patterns().iter().map(|p| p.name.clone()).collect();
    let patterns: Vec<(&str, f64)> = names.iter().enumerate().map(|(i, n)| (n.as_str(), i as f64)).collect();
    color_filter("Pattern Stroke", "patternstroke", "gimp:pattern-stroke", &[
        ("width", "Width", 6.0, (1.0, 200.0)),
        ("scale", "Scale", 100.0, (10.0, 1000.0)),
        ("opacity", "Opacity", 1.0, (0.0, 1.0)),
    ], vec![
        color_choice("patternstroke", "position", "Position", 0.0, &[("Outside", 0.0), ("Inside", 1.0), ("Center", 2.0)]),
        color_choice("patternstroke", "pattern", "Pattern", 0.0, &patterns),
        color_choice("patternstroke", "color", "Color", 0.0, colors),
    ])
}

/// Colors > Hue-Saturation like GIMP's dialog: pick the range (Master or one of the six colours), then the three sliders
/// act on that range (the engine's `hue` / `hue-N`, `saturation` / `saturation-N`, `lightness` / `lightness-N`; N = 1–6),
/// plus the overlap. Switching the range shows that range's values; the other ranges keep theirs until Apply.
fn hue_saturation_entry() -> Entry {
    adjust_entry(DialogSpec {
        label: "Hue-Saturation",
        filter: "hs",
        proc: "gimp:hue-saturation",
        params: vec![("overlap", "Overlap", 0.0, (0.0, 100.0))],
        ranged: [("hue", "Hue", 180.0), ("saturation", "Saturation", 100.0), ("lightness", "Lightness", 100.0)].map(|(n, l, lim)| (n, l, 0.0, (-lim, lim))).to_vec(),
        ranges: &["Master", "Red", "Yellow", "Green", "Cyan", "Blue", "Magenta"],
        extras: vec![],
        histogram: None,
        levels_tools: false,
        declared: vec![],
    })
}

/// One check entry per choice of a draft value of `filter` (the number of the chosen one).
fn stroke_choices_for(filter: &'static str, key: &'static str, labels: &[&str]) -> Vec<Entry> {
    labels.iter().enumerate().map(|(i, l)| check_entry(l, move || color_value(filter, key, 0.0) as usize == i, move || set_color_value(filter, key, i as f64))).collect()
}

/// GIMP's precisions, in its menu order.
const PRECISIONS: [(gimp_engine::Precision, &str); 6] = [
    (gimp_engine::Precision::U8, "8-bit integer"),
    (gimp_engine::Precision::U16, "16-bit integer"),
    (gimp_engine::Precision::U32, "32-bit integer"),
    (gimp_engine::Precision::F16, "16-bit floating point"),
    (gimp_engine::Precision::F32, "32-bit floating point"),
    (gimp_engine::Precision::F64, "64-bit floating point"),
];

fn precision_entries() -> Vec<Entry> {
    PRECISIONS
        .iter()
        .map(|&(precision, label)| {
            check_entry(label, move || model().precision == Some(precision), move || dispatch(Intent::ConvertPrecision { precision, linear: model().linear }))
        })
        .collect()
}

/// Image > Encoding. "Perceptual" is the same curve as non-linear for the built-in sRGB, so it is not listed.
fn encoding_entries() -> Vec<Entry> {
    [("Linear light", true), ("Non-linear", false)]
        .into_iter()
        .map(|(label, linear)| {
            check_entry(label, move || model().linear == linear, move || {
                if let Some(precision) = model().precision {
                    dispatch(Intent::ConvertPrecision { precision, linear });
                }
            })
        })
        .collect()
}

fn save_color_profile() {
    let name = format!("{}.icc", model().doc_name);
    spawn_detached(async move {
        let picked = FileDialog::new().title(tr("Save Color Profile")).button_label(tr("Save")).file_name(name).filter(FileFilter::new(tr("ICC color profile"), ["icc", "icm"])).save_file().await;
        match picked {
            Ok(Some(path)) => dispatch(Intent::SaveColorProfile(path)),
            Ok(None) => {}
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Saving the profile failed: {e}"))),
        }
    });
}

/// Runs a script and opens the images it made in new tabs.
fn run_script(script: Script) {
    for s in session().run_script(script) {
        prepare_session(&s);
        workspace().add(s);
    }
}

/// An on/off option of a small menu dialog whose default is on.
fn menu_switch(owner: &'static str, key: &'static str, label: &str, default: bool) -> Entry {
    let on = move || color_value(owner, key, default as i64 as f64) > 0.0;
    check_entry(label, on, move || set_color_value(owner, key, if on() { 0.0 } else { 1.0 }))
}

/// Image > Align Visible Layers.
fn align_visible_entry() -> Entry {
    use app_core::scripts::{AlignBase, AlignOptions, AlignStyle};
    let choice = |title: &str, key: &'static str, labels: &[&str]| Entry::Sub(title.into(), stroke_choices_for("align", key, labels));
    Entry::Sub("Align visible layers".into(), vec![
        choice("Horizontal style", "h", &["None", "Collect", "Fill (left to right)", "Fill (right to left)", "Snap to grid"]),
        choice("Horizontal base", "h-base", &["Left edge", "Center", "Right edge"]),
        choice("Vertical style", "v", &["None", "Collect", "Fill (top to bottom)", "Fill (bottom to top)", "Snap to grid"]),
        choice("Vertical base", "v-base", &["Top edge", "Center", "Bottom edge"]),
        menu_number("align", "grid", "Grid size", 10.0, (1.0, 200.0)),
        menu_switch("align", "ignore-bottom", "Ignore the bottom layer", true),
        menu_switch("align", "use-bottom", "Use the bottom layer as the base", false),
        entry("Align", || {
            let v = |key, default| color_value("align", key, default);
            let style = |i: f64| [AlignStyle::None, AlignStyle::Collect, AlignStyle::Forward, AlignStyle::Backward, AlignStyle::Grid][(i as usize).min(4)];
            let base = |i: f64| [AlignBase::Start, AlignBase::Center, AlignBase::End][(i as usize).min(2)];
            run_script(Script::AlignVisibleLayers(AlignOptions {
                horizontal: style(v("h", 0.0)),
                horizontal_base: base(v("h-base", 0.0)),
                vertical: style(v("v", 0.0)),
                vertical_base: base(v("v-base", 0.0)),
                grid: v("grid", 10.0) as i32,
                ignore_bottom: v("ignore-bottom", 1.0) > 0.0,
                use_bottom: v("use-bottom", 0.0) > 0.0,
            }))
        }),
    ])
}

/// The colour a decor script uses: its own default, or the foreground / background colour.
fn decor_color(owner: &'static str, own: gimp_engine::Rgba) -> gimp_engine::Rgba {
    let rgb = |c: [u8; 3]| gimp_engine::Rgba { r: c[0] as f32 / 255.0, g: c[1] as f32 / 255.0, b: c[2] as f32 / 255.0, a: 1.0 };
    match color_value(owner, "color", 0.0) as i64 {
        1 => rgb(model().foreground),
        2 => rgb(model().background),
        _ => own,
    }
}

/// Filters > Light and Shadow > Perspective(`script-fu-perspective-shadow`,預設值照腳本的註冊)。
fn perspective_shadow_entry() -> Entry {
    Entry::Sub("Perspective".into(), vec![
        menu_number("perspective-shadow", "angle", "Angle", 45.0, (0.0, 180.0)),
        menu_number("perspective-shadow", "distance", "Relative distance of horizon", 5.0, (0.1, 24.1)),
        menu_number("perspective-shadow", "length", "Relative length of shadow", 1.0, (0.1, 24.0)),
        menu_number("perspective-shadow", "blur", "Blur radius", 3.0, (0.0, 1024.0)),
        menu_number("perspective-shadow", "opacity", "Opacity", 80.0, (0.0, 100.0)),
        Entry::Sub("Color".into(), stroke_choices_for("perspective-shadow", "color", &["Black", "Foreground", "Background"])),
        menu_switch("perspective-shadow", "resize", "Allow resizing", false),
        entry("Add", || {
            let v = |key, default| color_value("perspective-shadow", key, default);
            let black = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
            run_script(Script::PerspectiveShadow { angle: v("angle", 45.0), distance: v("distance", 5.0), length: v("length", 1.0), blur: v("blur", 3.0) as u32, color: decor_color("perspective-shadow", black), opacity: v("opacity", 80.0) as f32 / 100.0, interpolation: gimp_engine::Interpolation::Linear, allow_resize: v("resize", 0.0) > 0.0 })
        }),
    ])
}

/// Filters > Decor.
fn decor_entries() -> Vec<Entry> {
    let color = |owner: &'static str, own: &str| Entry::Sub("Color".into(), stroke_choices_for(owner, "color", &[own, "Foreground", "Background"]));
    vec![
        Entry::Sub("Add Border".into(), vec![
            menu_number("add-border", "x", "Border X size", 12.0, (1.0, 250.0)),
            menu_number("add-border", "y", "Border Y size", 12.0, (1.0, 250.0)),
            color("add-border", "Blue"),
            menu_number("add-border", "delta", "Delta value on color", 25.0, (1.0, 255.0)),
            menu_switch("add-border", "resize", "Allow resizing", true),
            entry("Add", || {
                let v = |key, default| color_value("add-border", key, default);
                let own = gimp_engine::Rgba { r: 38.0 / 255.0, g: 31.0 / 255.0, b: 207.0 / 255.0, a: 1.0 };
                run_script(Script::AddBorder { x: v("x", 12.0) as u32, y: v("y", 12.0) as u32, color: decor_color("add-border", own), delta: v("delta", 25.0) as i32, allow_resize: v("resize", 1.0) > 0.0 })
            }),
        ]),
        Entry::Sub("Add Bevel".into(), vec![
            menu_number("bevel", "thickness", "Thickness", 5.0, (0.0, 30.0)),
            menu_switch("bevel", "copy", "Work on copy", true),
            menu_switch("bevel", "keep", "Keep bump layer", false),
            entry("Add", || {
                let v = |key, default| color_value("bevel", key, default);
                run_script(Script::AddBevel { thickness: v("thickness", 5.0) as u32, copy: v("copy", 1.0) > 0.0, keep_bump: v("keep", 0.0) > 0.0 })
            }),
        ]),
        Entry::Sub("Round Corners".into(), vec![
            menu_number("corners", "radius", "Edge radius", 15.0, (0.0, 4096.0)),
            menu_switch("corners", "shadow", "Add drop-shadow", true),
            menu_number("corners", "x", "Shadow X offset", 8.0, (-4096.0, 4096.0)),
            menu_number("corners", "y", "Shadow Y offset", 8.0, (-4096.0, 4096.0)),
            menu_number("corners", "blur", "Blur radius", 15.0, (0.0, 1024.0)),
            menu_switch("corners", "background", "Add background", true),
            menu_switch("corners", "copy", "Work on copy", true),
            entry("Round", || {
                let v = |key, default| color_value("corners", key, default);
                run_script(Script::RoundCorners { radius: v("radius", 15.0) as u32, shadow: v("shadow", 1.0) > 0.0, shadow_x: v("x", 8.0) as i32, shadow_y: v("y", 8.0) as i32, blur: v("blur", 15.0) as u32, background: v("background", 1.0) > 0.0, copy: v("copy", 1.0) > 0.0 })
            }),
        ]),
        entry("Old Photo…", old_photo_form),
        Entry::Sub("Fuzzy Border".into(), vec![
            color("fuzzy", "White"),
            menu_number("fuzzy", "size", "Border size", 16.0, (1.0, 300.0)),
            menu_switch("fuzzy", "blur", "Blur border", true),
            menu_number("fuzzy", "granularity", "Granularity (1 is Low)", 4.0, (1.0, 16.0)),
            menu_switch("fuzzy", "shadow", "Add shadow", false),
            menu_number("fuzzy", "weight", "Shadow weight (%)", 100.0, (0.0, 100.0)),
            menu_switch("fuzzy", "copy", "Work on copy", true),
            menu_switch("fuzzy", "flatten", "Flatten image", true),
            entry("Add", || {
                let v = |key, default| color_value("fuzzy", key, default);
                let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
                run_script(Script::FuzzyBorder { color: decor_color("fuzzy", white), size: v("size", 16.0) as u32, blur: v("blur", 1.0) > 0.0, granularity: v("granularity", 4.0), shadow: v("shadow", 0.0) > 0.0, weight: v("weight", 100.0), copy: v("copy", 1.0) > 0.0, flatten: v("flatten", 1.0) > 0.0 })
            }),
        ]),
    ]
}

/// A plug-in with too many parameters for one dialog: a submenu per parameter prefix in `groups`, the rest below, and a
/// "Draw" entry that runs it. `choices` names the values of a numbered parameter (by the part after the prefix).
fn grouped_filter(owner: &'static str, proc: &'static str, title: &'static str, groups: &[(&str, &str)], choices: fn(&str) -> &'static [&'static str]) -> Entry {
    use gimp_engine::{extension::ParamType, Engine, Value};
    let params = move || session().engine().procedures().into_iter().find(|p| p.name == proc).map(|p| p.params).unwrap_or_default();
    let item = |p: &gimp_engine::extension::ParamSpec| {
        let (key, label) = (intern(&p.name), intern(p.label.as_str()));
        let default = match p.default {
            Some(Value::Float(v)) => v,
            Some(Value::Int(v)) => v as f64,
            Some(Value::Bool(v)) => v as i64 as f64,
            _ => -1.0,
        };
        let names = choices(p.name.rsplit_once('-').map_or(p.name.as_str(), |(_, k)| k));
        let names: &[&str] = if p.ty == ParamType::Color { &["Black", "White", "Foreground", "Background"] } else { names };
        if !names.is_empty() {
            let list = names.iter().enumerate().map(|(i, l)| check_entry(l, move || color_value(owner, key, default) == i as f64, move || set_color_value(owner, key, i as f64))).collect();
            Entry::Sub(label.into(), list)
        } else if p.ty == ParamType::Bool {
            menu_switch(owner, key, label, default > 0.0)
        } else {
            menu_number(owner, key, label, default, p.range.unwrap_or((0.0, 1.0)))
        }
    };
    let all = params();
    let grouped = |name: &str| groups.iter().any(|(prefix, _)| name.starts_with(prefix));
    let mut list: Vec<Entry> = groups.iter().map(|&(prefix, label)| Entry::Sub(label.into(), all.iter().filter(|p| p.name.starts_with(prefix)).map(item).collect())).collect();
    list.extend(all.iter().filter(|p| !grouped(&p.name)).map(item));
    list.push(entry("Draw", move || {
        // Only what was changed here is sent; everything else keeps the plug-in's default.
        let drafts = global::<ColorDraft>().get().0;
        let args = params().iter().filter_map(|p| Some((intern(&p.name), *drafts.get(&*format!("{owner}.{}", p.name))?))).collect();
        dispatch(Intent::ApplyProcedure { label: title, name: proc, args });
    }));
    Entry::Sub(title.into(), list)
}

/// Filters > Render > Pattern > CML Explorer (`cml-explorer.c`).
fn cml_entry() -> Entry {
    grouped_filter("cml", "gimp:cml-explorer", "CML Explorer", &[("hue-", "Hue"), ("sat-", "Saturation"), ("val-", "Value")], |key| match key {
        "function" => &["Keep image's values", "Keep the first value", "Fill with parameter k", "k{x(1-x)}^p", "k{x(1-x)}^p stepped", "kx^p", "kx^p stepped", "k(1-x^p)", "k(1-x^p) stepped", "Delta function", "Delta function stepped", "sin^p-based function", "sin^p, stepped"],
        "composition" => &["None", "Max (x, -)", "Max (x+d, -)", "Max (x-d, -)", "Min (x, -)", "Min (x+d, -)", "Min (x-d, -)", "Max (x+d, -), (x < 0.5)", "Max (x+d, -), (0.5 < x)", "Max (x-d, -), (x < 0.5)", "Max (x-d, -), (0.5 < x)", "Min (x+d, -), (x < 0.5)", "Min (x+d, -), (0.5 < x)", "Min (x-d, -), (x < 0.5)", "Min (x-d, -), (0.5 < x)"],
        "arrange" => &["Standard", "Use average value", "Use reverse value", "With random power (0,10)", "With random power (0,1)", "With gradient power (0,1)", "Multiply random value (0,1)", "Multiply random value (0,2)", "Multiply gradient (0,1)", "With p and random (0,1)"],
        // "initial-value"
        "value" => &["All black", "All gray", "All white", "The first row of the image", "Continuous gradient", "Continuous gradient, without gap", "Random, channel independent", "Random shared", "Random from seed", "Random from seed (shared)"],
        _ => &[],
    })
}

/// Filters > Render > Fractals > IFS Fractal (`ifs-compose`).
fn ifs_entry() -> Entry {
    grouped_filter("ifs", "gimp:ifs-compose", "IFS Fractal", &[("e1-", "Element 1"), ("e2-", "Element 2"), ("e3-", "Element 3"), ("e4-", "Element 4")], |_| &[])
}

/// Filters > Render > Sphere Designer (`sphere-designer.c`).
fn sphere_designer_entry() -> Entry {
    grouped_filter("sphere", "gimp:sphere-designer", "Sphere Designer", &[("t1-", "Texture 1"), ("t2-", "Texture 2"), ("t3-", "Texture 3"), ("light1-", "Light 1"), ("light2-", "Light 2")], |key| match key {
        "type" => &["None", "Solid", "Checker", "Marble", "Lizard", "Noise", "Wood", "Spiral", "Spots", "Phong"],
        "role" => &["Texture", "Bumpmap"],
        _ => &[],
    })
}

/// Filters > Render > Spyrogimp (`spyro-plus.py`).
fn spyrogimp_entry() -> Entry {
    let choice = |title: &str, key: &'static str, labels: &[&str]| Entry::Sub(title.into(), stroke_choices_for("spyro", key, labels));
    let number = |key: &'static str, label: &'static str, default: f64, range: (f64, f64)| menu_number("spyro", key, label, default, range);
    Entry::Sub("Spyrogimp".into(), vec![
        choice("Curve type", "curve", &["Spyrograph", "Epitrochoid", "Sine", "Lissajous"]),
        choice("Fixed gear", "shape", &["Circle", "Polygon-Star", "Sine", "Bumps"]),
        number("outer", "Fixed gear teeth", 96.0, (1.0, 1000.0)),
        number("inner", "Moving gear teeth", 36.0, (1.0, 1000.0)),
        number("hole", "Hole radius (%)", 100.0, (0.0, 100.0)),
        number("sides", "Sides", 5.0, (3.0, 60.0)),
        number("morph", "Morph", 0.5, (0.0, 1.0)),
        number("rotation", "Pattern rotation", 0.0, (-360.0, 360.0)),
        number("shape-rotation", "Shape rotation", 0.0, (-360.0, 360.0)),
        number("margin", "Margin (px)", 0.0, (0.0, 10000.0)),
        number("width", "Line width", 1.0, (1.0, 100.0)),
        menu_toggle("spyro", "equal", "Equal width and height"),
        entry("Draw", || {
            let v = |key, default: f64| color_value("spyro", key, default);
            run_script(Script::Spyrograph(Spyro {
                curve: v("curve", 0.0) as u32,
                shape: v("shape", 0.0) as u32,
                outer_teeth: v("outer", 96.0) as u32,
                inner_teeth: v("inner", 36.0) as u32,
                hole_percent: v("hole", 100.0) as f32,
                sides: v("sides", 5.0) as u32,
                morph: v("morph", 0.5) as f32,
                pattern_rotation: v("rotation", 0.0) as f32,
                shape_rotation: v("shape-rotation", 0.0) as f32,
                equal_w_h: v("equal", 0.0) > 0.0,
                margin: v("margin", 0.0) as f32,
                width: v("width", 1.0) as f32,
            }));
        }),
    ])
}

/// Filters > Distorts > Curve Bend (`curve-bend.c`).
fn curve_bend_entry() -> Entry {
    let height = |key: &'static str, label: &'static str| menu_number("curvebend", key, label, 0.5, (0.0, 1.0));
    Entry::Sub("Curve bend".into(), vec![
        height("upper-left", "Upper curve, left"),
        height("upper-middle", "Upper curve, middle"),
        height("upper-right", "Upper curve, right"),
        height("lower-left", "Lower curve, left"),
        height("lower-middle", "Lower curve, middle"),
        height("lower-right", "Lower curve, right"),
        menu_number("curvebend", "rotation", "Rotate", 0.0, (0.0, 360.0)),
        menu_switch("curvebend", "smoothing", "Smoothing", true),
        menu_switch("curvebend", "antialias", "Antialiasing", true),
        menu_toggle("curvebend", "copy", "Work on copy"),
        entry("Bend", || {
            let v = |key, default: f64| color_value("curvebend", key, default);
            run_script(Script::CurveBend {
                upper: [v("upper-left", 0.5), v("upper-middle", 0.5), v("upper-right", 0.5)],
                lower: [v("lower-left", 0.5), v("lower-middle", 0.5), v("lower-right", 0.5)],
                rotation: v("rotation", 0.0),
                smoothing: v("smoothing", 1.0) > 0.0,
                antialias: v("antialias", 1.0) > 0.0,
                copy: v("copy", 0.0) > 0.0,
            });
        }),
    ])
}

/// Filters > Distorts > Page Curl (`pagecurl.c`).
fn page_curl_entry() -> Entry {
    let choice = |title: &str, key: &'static str, labels: &[&str]| Entry::Sub(title.into(), stroke_choices_for("pagecurl", key, labels));
    Entry::Sub("Page curl".into(), vec![
        choice("Location", "edge", &["Lower right", "Lower left", "Upper left", "Upper right"]),
        choice("Orientation", "orientation", &["Vertical", "Horizontal"]),
        choice("Colors", "colors", &["Foreground / background", "Current gradient", "Current gradient (reversed)"]),
        menu_switch("pagecurl", "shade", "Shade under curl", true),
        menu_number("pagecurl", "opacity", "Opacity", 0.0, (0.0, 1.0)),
        entry("Curl", || {
            let v = |key, default: f64| color_value("pagecurl", key, default);
            run_script(Script::PageCurl { edge: v("edge", 0.0) as u32, horizontal: v("orientation", 0.0) > 0.0, shade: v("shade", 1.0) > 0.0, opacity: v("opacity", 0.0), colors: v("colors", 0.0) as u32 });
        }),
    ])
}

/// Filters > Map > Tile; a size of 0 means the current image size.
fn tile_entry() -> Entry {
    Entry::Sub("Tile".into(), vec![
        menu_number("tile", "width", "New width", 0.0, (0.0, 262_144.0)),
        menu_number("tile", "height", "New height", 0.0, (0.0, 262_144.0)),
        menu_switch("tile", "new-image", "Create new image", true),
        entry("Tile image", || {
            let (w, h) = session().image_size();
            let v = |key, default: f64| color_value("tile", key, default);
            let size = |typed: f64, current: u32| if typed >= 1.0 { typed as u32 } else { current };
            run_script(Script::Tile { width: size(v("width", 0.0), w), height: size(v("height", 0.0), h), new_image: v("new-image", 1.0) > 0.0 })
        }),
    ])
}

/// A number of a small menu dialog, kept like the filter drafts.
fn menu_number(owner: &'static str, key: &'static str, label: &'static str, default: f64, range: (f64, f64)) -> Entry {
    Entry::Field(label, Rc::new(move || color_value(owner, key, default)), Rc::new(move |v| set_color_value(owner, key, v)), range)
}

/// An on/off option of a small menu dialog.
fn menu_toggle(owner: &'static str, key: &'static str, label: &str) -> Entry {
    let on = move || color_value(owner, key, 0.0) > 0.0;
    check_entry(label, on, move || set_color_value(owner, key, if on() { 0.0 } else { 1.0 }))
}

/// Colors > Info > Border Average.
fn border_average_entry() -> Entry {
    Entry::Sub("Border Average".into(), vec![
        menu_number("border", "thickness", "Border size", 3.0, (0.0, 4096.0)),
        menu_number("border", "exponent", "Bucket size (bits)", 4.0, (0.0, 8.0)),
        entry("Set foreground color", || {
            dispatch(Intent::BorderAverage { thickness: color_value("border", "thickness", 3.0) as u32, exponent: color_value("border", "exponent", 4.0) as u32 })
        }),
    ])
}

/// Filters > Render > Difference Clouds.
fn difference_clouds_entry() -> Entry {
    Entry::Sub("Difference Clouds".into(), vec![
        menu_number("clouds", "seed", "Random seed", 0.0, (0.0, 1024.0)),
        menu_number("clouds", "detail", "Levels", 1.0, (0.0, 15.0)),
        menu_toggle("clouds", "tileable", "Tileable"),
        menu_toggle("clouds", "turbulent", "Turbulent"),
        menu_number("clouds", "x-size", "X size", 4.0, (0.1, 16.0)),
        menu_number("clouds", "y-size", "Y size", 4.0, (0.1, 16.0)),
        entry("Render", || {
            let v = |key, default| color_value("clouds", key, default);
            dispatch(Intent::DifferenceClouds { seed: v("seed", 0.0).round(), detail: v("detail", 1.0).round(), tileable: v("tileable", 0.0) > 0.0, turbulent: v("turbulent", 0.0) > 0.0, x_size: v("x-size", 4.0), y_size: v("y-size", 4.0) })
        }),
    ])
}

/// Image > Mode: the options of the indexed conversion (GIMP's dialog) and the two conversions.
fn mode_entries() -> Vec<Entry> {
    use gimp_engine::command::{IndexedDither, IndexedPalette};
    let on = |key: &'static str, default: f64| color_value("indexed", key, default) > 0.0;
    let toggle = move |label: &str, key: &'static str, default: f64| {
        check_entry(label, move || on(key, default), move || set_color_value("indexed", key, if on(key, default) { 0.0 } else { 1.0 }))
    };
    vec![
        intent_entry("RGB", Intent::ConvertToRgb),
        intent_entry("Grayscale", Intent::ConvertToGrayscale),
        Entry::Sep,
        Entry::Sub("Palette".into(), stroke_choices_for("indexed", "palette", &["Generate optimum palette", "Web-optimized", "Black and white (1-bit)", "Current palette"])),
        Entry::Field("Maximum colors", Rc::new(|| color_value("indexed", "colors", 256.0)), Rc::new(|v| set_color_value("indexed", "colors", v)), (2.0, 256.0)),
        Entry::Sub("Color dithering".into(), stroke_choices_for("indexed", "dither", &["None", "Floyd-Steinberg (normal)", "Floyd-Steinberg (reduced color bleeding)", "Positioned"])),
        toggle("Dither transparency", "alpha", 0.0),
        toggle("Dither text layers", "text", 0.0),
        toggle("Remove unused and duplicate colors", "unused", 1.0),
        entry("Convert to Indexed", move || {
            let palette = match color_value("indexed", "palette", 0.0) as i64 {
                1 => IndexedPalette::Web,
                2 => IndexedPalette::Mono,
                3 => IndexedPalette::Custom(app_core::resources::palette(&model().palette).map_or_else(Vec::new, |p| p.colors.iter().map(|c| c.rgb).collect())),
                _ => IndexedPalette::Generate { colors: color_value("indexed", "colors", 256.0).round() as u32 },
            };
            let dither = [IndexedDither::None, IndexedDither::FloydSteinberg, IndexedDither::FloydSteinbergLowBleed, IndexedDither::Positioned]
                [(color_value("indexed", "dither", 0.0) as usize).min(3)];
            dispatch(Intent::ConvertToIndexed { palette, dither, dither_alpha: on("alpha", 0.0), dither_text: on("text", 0.0), remove_unused: on("unused", 1.0) });
        }),
    ]
}

/// A filter without options: applies right away.
fn color_action(label: &'static str, name: &'static str) -> Entry {
    entry(label, move || {
        remember_filter(LastFilter { label, proc: name, dialog: None, args: vec![] });
        dispatch(Intent::ApplyProcedure { label, name, args: vec![] })
    })
}

/// The last filter applied from the menus, for Filters > Repeat Last / Re-Show Last (GIMP keeps a list of them; only the
/// latest is kept here).
#[derive(Clone)]
struct LastFilter {
    label: &'static str,
    proc: &'static str,
    /// The dialog it was applied from; `None` = a filter without options.
    dialog: Option<Rc<DialogSpec>>,
    args: Vec<(&'static str, f64)>,
}

thread_local! {
    /// Newest first, at most 10 (GIMP's `filter-history-size`).
    static FILTER_HISTORY: RefCell<Vec<LastFilter>> = const { RefCell::new(Vec::new()) };
}

fn remember_filter(f: LastFilter) {
    FILTER_HISTORY.with_borrow_mut(|h| {
        h.retain(|o| (o.proc, o.label) != (f.proc, f.label));
        h.insert(0, f);
        h.truncate(pref_value("filter-history-size", 10.0) as usize);
    });
}

fn last_filter() -> Option<LastFilter> {
    FILTER_HISTORY.with_borrow(|h| h.first().cloned())
}

fn repeat_last_filter() {
    let Some(f) = last_filter() else {
        return global::<FileStatus>().set(FileStatus("No filter has been applied yet".into()));
    };
    if f.dialog.is_none() {
        return dispatch(Intent::ApplyProcedure { label: f.label, name: f.proc, args: f.args });
    }
    global::<EffectEdit>().set(EffectEdit(None));
    preview_values(f.label, f.proc, f.args);
    session().commit_procedure_preview();
}

/// Opens the last filter's dialog with the values it was applied with; a filter without options is simply applied again.
fn reshow_last_filter() {
    match last_filter() {
        Some(f) if f.dialog.is_some() => reshow_filter(f),
        _ => repeat_last_filter(),
    }
}

/// Opens `f`'s dialog with its values; a filter without options is simply applied.
fn reshow_filter(f: LastFilter) {
    let args = f.args;
    let Some(spec) = f.dialog else {
        remember_filter(LastFilter { label: f.label, proc: f.proc, dialog: None, args: args.clone() });
        return dispatch(Intent::ApplyProcedure { label: f.label, name: f.proc, args });
    };
    for (key, v) in args {
        set_color_value(spec.filter, key, v);
    }
    global::<EffectEdit>().set(EffectEdit(None));
    spec.preview();
    global::<AdjustOpen>().set(AdjustOpen(Some(spec)));
}

/// Filters > Reset all Filters: every filter dialog starts from its defaults again.
fn reset_all_filters() {
    let specs: Vec<Rc<DialogSpec>> = DIALOGS.with(|d| d.borrow().values().cloned().collect());
    let mut d = global::<ColorDraft>().get();
    for spec in specs {
        for (k, v) in spec.keys() {
            d.0.insert(color_key(spec.filter, k), v);
        }
    }
    global::<ColorDraft>().set(d);
    FILTER_HISTORY.with_borrow_mut(Vec::clear);
}

/// Filters > Recently Used: the list as it was when opened.
#[derive(Clone, Default, PartialEq)]
struct RecentFilters(Vec<&'static str>);

fn recent_filters_dialog() -> impl IntoElement {
    let labels = || global::<RecentFilters>().get().0;
    let close = || global::<RecentFilters>().set(RecentFilters::default());
    let mut p = panel().min_w(px(DIALOG_W)).child(closable_heading(|| "Recently Used".into(), close));
    for i in 0..10 {
        p = p.child(when(
            move || i < labels().len(),
            move || {
                chip(move || labels().get(i).map_or_else(String::new, |l| (*l).to_owned()), || false, move || {
                    close();
                    if let Some(f) = FILTER_HISTORY.with_borrow(|h| h.get(i).cloned()) {
                        reshow_filter(f);
                    }
                })
            },
        ));
    }
    overlay(move || !labels().is_empty(), "Recently Used", close, p)
}

/// The Colors menu: GIMP's Colors filters that need no curve editor or histogram dialog (see `colorprocs.rs` for what is not ported).
/// Colors > Info > Histogram: GIMP raises the histogram dock; here it shows the panel, unfolded.
fn show_histogram() {
    set_chrome(|c| c.histogram = true);
    global::<Folded>().update(|f| f.0 &= !16);
}

fn colors_entries() -> Vec<Entry> {
    let desaturate = [("Lightness (HSL)", 0.0), ("Luma", 1.0), ("Average (HSI Intensity)", 2.0), ("Luminance", 3.0), ("Value (HSV)", 4.0)];
    let component = [
        ("Red", 0.0),
        ("Green", 1.0),
        ("Blue", 2.0),
        ("Alpha", 3.0),
        ("HSV Hue", 4.0),
        ("HSV Saturation", 5.0),
        ("HSV Value", 6.0),
        ("HSL Hue", 7.0),
        ("HSL Saturation", 8.0),
        ("HSL Lightness", 9.0),
        ("Luma Y'", 10.0),
        ("Chroma Cb", 11.0),
        ("Chroma Cr", 12.0),
    ];
    let balance: Vec<ColorParam> = [("shadows", "Shadows"), ("midtones", "Midtones"), ("highlights", "Highlights")]
        .iter()
        .flat_map(|&(r, l)| {
            [("cyan-red", "Cyan-Red"), ("magenta-green", "Magenta-Green"), ("yellow-blue", "Yellow-Blue")]
                .map(|(c, cl)| (leak_str(format!("{c}-{r}")), color_label(l, cl), 0.0, (-100.0, 100.0)))
        })
        .collect();
    let mixer: Vec<ColorParam> = [("r", "Red"), ("g", "Green"), ("b", "Blue")]
        .iter()
        .flat_map(|&(o, ol)| {
            [("r", "Red"), ("g", "Green"), ("b", "Blue")]
                .map(|(i, il)| (leak_str(format!("{o}{i}-gain")), color_label(&format!("{ol} channel"), il), if i == o { 1.0 } else { 0.0 }, (-2.0, 2.0)))
        })
        .collect();
    let dither_method = [
        ("None", 0.0),
        ("Floyd-Steinberg", 1.0),
        ("Bayer", 2.0),
        ("Arithmetic Add", 3.0),
        ("Arithmetic Add (covariant)", 4.0),
        ("Arithmetic XOR", 5.0),
        ("Arithmetic XOR (covariant)", 6.0),
        ("Random", 7.0),
        ("Random (covariant)", 8.0),
        ("Blue Noise", 9.0),
        ("Blue Noise (covariant)", 10.0),
    ];
    let exchange: Vec<ColorParam> = [("from", "From", 255.0), ("to", "To", 0.0)]
        .iter()
        .flat_map(|&(k, l, d)| [("red", "red"), ("green", "green"), ("blue", "blue")].map(|(c, cl)| (leak_str(format!("{k}-{c}")), color_label(l, cl), d, (0.0, 255.0))))
        .collect();
    vec![
        color_filter("Color Balance", "cb", "gimp:color-balance", &balance, vec![color_toggle("cb", "preserve-luminosity", "Preserve luminosity", true)]),
        color_filter("Color Temperature", "ct", "gimp:color-temperature", &[
            ("original-temperature", "Original temperature", 6500.0, (1000.0, 12000.0)),
            ("intended-temperature", "Intended temperature", 6500.0, (1000.0, 12000.0)),
        ], vec![]),
        color_filter("Hue-Chroma", "hc", "gegl:hue-chroma", &[
            ("hue", "Hue", 0.0, (-180.0, 180.0)),
            ("chroma", "Chroma", 0.0, (-100.0, 100.0)),
            ("lightness", "Lightness", 0.0, (-100.0, 100.0)),
        ], vec![]),
        hue_saturation_entry(),
        color_filter("Saturation", "sat", "gegl:saturation", &[("scale", "Scale", 1.0, (0.0, 10.0))], vec![color_choice("sat", "colorspace", "Interpolation color space", 0.0, &[("Native", 0.0), ("CIE Lab", 1.0), ("CIE LCH(ab)", 2.0)])]),
        color_filter("Exposure", "exposure", "gimp:exposure", &[("black-level", "Black level", 0.0, (-0.1, 0.1)), ("exposure", "Exposure", 0.0, (-10.0, 10.0))], vec![]),
        color_filter("Shadows-Highlights", "shadows", "gimp:shadows-highlights", &[
            ("shadows", "Shadows", 0.0, (-100.0, 100.0)),
            ("highlights", "Highlights", 0.0, (-100.0, 100.0)),
            ("whitepoint", "White point adjustment", 0.0, (-10.0, 10.0)),
            ("radius", "Radius", 100.0, (0.1, 1500.0)),
            ("compress", "Compress", 50.0, (0.0, 100.0)),
            ("shadows-ccorrect", "Shadows color adjustment", 100.0, (0.0, 100.0)),
            ("highlights-ccorrect", "Highlights color adjustment", 50.0, (0.0, 100.0)),
        ], vec![]),
        color_filter(
            "Brightness-Contrast",
            "bc",
            "gimp:brightness-contrast",
            &[("brightness", "Brightness", 0.0, (-127.0, 127.0)), ("contrast", "Contrast", 0.0, (-127.0, 127.0))],
            vec![],
        ),
        entry("Curves…", || {
            // The curves kept from last time show at once.
            global::<EffectEdit>().set(EffectEdit(None));
            preview_values("Curves", "gimp:curves", global::<CurvesDraft>().get().0.args());
            global::<CurvesOpen>().set(CurvesOpen(true));
        }),
        adjust_entry(DialogSpec {
            label: "Levels",
            filter: "levels",
            proc: "gimp:levels",
            params: vec![],
            ranged: vec![
                ("low-input", "Low input", 0.0, (0.0, 255.0)),
                ("high-input", "High input", 255.0, (0.0, 255.0)),
                ("gamma", "Gamma", 1.0, (0.1, 10.0)),
                ("low-output", "Low output", 0.0, (0.0, 255.0)),
                ("high-output", "High output", 255.0, (0.0, 255.0)),
            ],
            ranges: &["Value", "Red", "Green", "Blue", "Alpha"],
            extras: vec![],
            histogram: Some(&["low-input", "high-input"]),
            levels_tools: true,
            declared: vec![],
        }),
        Entry::Sep,
        intent_entry("Invert", Intent::Invert),
        color_action("Linear Invert", "gimp:linear-invert"),
        color_action("Value Invert", "gimp:value-invert"),
        Entry::Sep,
        Entry::Sub(
            "Auto".to_owned(),
            vec![
                color_action("Equalize", "gimp:equalize"),
                color_filter("Stretch Contrast", "stretch", "gimp:stretch-contrast", &[], vec![
                    color_toggle("stretch", "keep-colors", "Keep colors", true),
                    color_toggle("stretch", "perceptual", "Non-linear components", false),
                ]),
                color_action("Stretch Contrast HSV", "gegl:stretch-contrast-hsv"),
                color_action("Color Enhance", "gegl:color-enhance"),
                color_action("White Balance", "gimp:white-balance"),
            ],
        ),
        generic_filter("gimp:hot", &[("mode", &["NTSC", "PAL"]), ("action", &["Reduce luminance", "Reduce saturation", "Blacken"])]),
        Entry::Sub(
            "Map".to_owned(),
            vec![entry("Rearrange Colormap…", rearrange_colormap_form), entry("Set Colormap", set_colormap), entry("Sample Colorize…", sample_colorize_form), color_action("Gradient Map", "gimp:gradient-map"), color_action("Palette Map", "gimp:palette-map"), color_filter("Color Exchange", "exchange", "gegl:color-exchange", &exchange.iter().copied().chain([
                ("red-threshold", "Red threshold", 0.0, (0.0, 1.0)),
                ("green-threshold", "Green threshold", 0.0, (0.0, 1.0)),
                ("blue-threshold", "Blue threshold", 0.0, (0.0, 1.0)),
            ]).collect::<Vec<_>>(), vec![]),
            color_filter("Rotate Colors", "rotate", "gegl:color-rotate", &[
                ("src-from", "Source from", 0.0, (0.0, 360.0)),
                ("src-to", "Source to", 90.0, (0.0, 360.0)),
                ("dest-from", "Destination from", 0.0, (0.0, 360.0)),
                ("dest-to", "Destination to", 90.0, (0.0, 360.0)),
                ("threshold", "Gray threshold", 0.0, (0.0, 1.0)),
                ("hue", "Hue", 0.0, (0.0, 360.0)),
                ("saturation", "Saturation", 0.0, (0.0, 1.0)),
            ], vec![
                color_toggle("rotate", "src-clockwise", "Source clockwise", false),
                color_toggle("rotate", "dest-clockwise", "Destination clockwise", false),
                color_choice("rotate", "gray-mode", "Gray mode", 1.0, &[("Treat as this", 0.0), ("Change to this", 1.0)]),
            ]),
            color_filter("Alien Map", "alien", "gegl:alien-map", &[
                ("cpn-1-frequency", "Component 1 frequency", 1.0, (0.0, 20.0)),
                ("cpn-2-frequency", "Component 2 frequency", 1.0, (0.0, 20.0)),
                ("cpn-3-frequency", "Component 3 frequency", 1.0, (0.0, 20.0)),
                ("cpn-1-phaseshift", "Component 1 phase shift", 0.0, (0.0, 360.0)),
                ("cpn-2-phaseshift", "Component 2 phase shift", 0.0, (0.0, 360.0)),
                ("cpn-3-phaseshift", "Component 3 phase shift", 0.0, (0.0, 360.0)),
            ], vec![
                color_choice("alien", "color-model", "Color model", 0.0, &[("RGB", 0.0), ("HSL", 1.0)]),
                color_toggle("alien", "cpn-1-keep", "Keep component 1", false),
                color_toggle("alien", "cpn-2-keep", "Keep component 2", false),
                color_toggle("alien", "cpn-3-keep", "Keep component 3", false),
            ])],
        ),
        Entry::Sub("Info".to_owned(), vec![entry("Histogram", show_histogram), entry("Export Histogram…", export_histogram), border_average_entry(), entry("Smooth Palette…", smooth_palette_form)]),
        Entry::Sub(
            "Components".to_owned(),
            vec![
                entry("Decompose…", decompose_form),
                entry("Compose…", compose_form),
                entry("Recompose", || {
                    if let Err(e) = session().recompose() {
                        global::<FileStatus>().set(FileStatus(format!("Recompose failed: {e}")));
                    }
                }),
                color_filter("Channel Mixer", "cm", "gimp:channel-mixer", &mixer, vec![color_toggle("cm", "preserve-luminosity", "Preserve luminosity", false)]),
                color_filter("Extract Component", "extract", "gimp:extract-component", &[], vec![
                    color_choice("extract", "component", "Component", 0.0, &component),
                    color_toggle("extract", "invert", "Invert component", false),
                    color_toggle("extract", "linear", "Linear output", false),
                ]),
                color_filter("Mono Mixer", "mono", "gimp:mono-mixer", &[
                    ("red", "Red channel multiplier", 0.333, (-5.0, 5.0)),
                    ("green", "Green channel multiplier", 0.333, (-5.0, 5.0)),
                    ("blue", "Blue channel multiplier", 0.333, (-5.0, 5.0)),
                ], vec![color_toggle("mono", "preserve-luminosity", "Preserve luminosity", false)]),
            ],
        ),
        Entry::Sub(
            "Tone Mapping".to_owned(),
            vec![
                color_filter("Fattal 2002", "fattal02", "gegl:fattal02", &[
                    ("alpha", "Alpha", 1.0, (0.0, 2.0)),
                    ("beta", "Beta", 0.9, (0.1, 2.0)),
                    ("saturation", "Saturation", 0.8, (0.0, 1.0)),
                    ("noise", "Noise", 0.0, (0.0, 1.0)),
                ], vec![]),
                color_filter("Mantiuk 2006", "mantiuk06", "gegl:mantiuk06", &[
                    ("contrast", "Contrast", 0.1, (0.0, 1.0)),
                    ("saturation", "Saturation", 0.8, (0.0, 2.0)),
                    ("detail", "Detail", 1.0, (1.0, 99.0)),
                ], vec![]),
                color_filter("Reinhard 2005", "reinhard", "gegl:reinhard05", &[
                    ("brightness", "Brightness", 0.0, (-100.0, 100.0)),
                    ("chromatic", "Chromatic adaptation", 0.0, (0.0, 1.0)),
                    ("light", "Light adaptation", 1.0, (0.0, 1.0)),
                ], vec![]),
                color_filter("Stress", "stress", "gegl:stress", &[
                    ("radius", "Radius", 300.0, (2.0, 1000.0)),
                    ("samples", "Samples", 5.0, (2.0, 100.0)),
                    ("iterations", "Iterations", 5.0, (1.0, 100.0)),
                ], vec![color_toggle("stress", "enhance-shadows", "Enhance shadows", false)]),
            ],
        ),
        color_filter("Sepia", "sepia", "gegl:sepia", &[("scale", "Effect strength", 1.0, (0.0, 1.0))], vec![color_toggle("sepia", "srgb", "sRGB", true)]),
        Entry::Sub(
            "Desaturate".to_owned(),
            desaturate
                .iter()
                .map(|&(label, mode)| {
                    entry(label, move || dispatch(Intent::ApplyProcedure { label: "Desaturate", name: "gimp:desaturate", args: vec![("mode", mode)] }))
                })
                .chain([color_filter("Color to Grayscale", "c2g", "gegl:c2g", &[
                    ("radius", "Radius", 300.0, (2.0, 1000.0)),
                    ("samples", "Samples", 4.0, (1.0, 100.0)),
                    ("iterations", "Iterations", 10.0, (1.0, 100.0)),
                ], vec![color_toggle("c2g", "enhance-shadows", "Enhance shadows", false)])])
                .collect(),
        ),
        Entry::Sep,
        color_filter(
            "Threshold",
            "threshold",
            "gimp:threshold",
            &[("low", "Low threshold", 127.0, (0.0, 255.0)), ("high", "High threshold", 255.0, (0.0, 255.0))],
            vec![color_choice("threshold", "channel", "Channel", 0.0, &[("Value", 0.0), ("Red", 1.0), ("Green", 2.0), ("Blue", 3.0), ("Alpha", 4.0), ("Luminance", 5.0), ("RGB", 6.0)])],
        ),
        color_filter("Colorize", "colorize", "gimp:colorize", &[
            ("hue", "Hue", 180.0, (0.0, 360.0)),
            ("saturation", "Saturation", 50.0, (0.0, 100.0)),
            ("lightness", "Lightness", 0.0, (-100.0, 100.0)),
        ], vec![]),
        color_filter("Posterize", "posterize", "gimp:posterize", &[("levels", "Posterize levels", 3.0, (2.0, 256.0))], vec![]),
        color_filter("Color to Alpha", "c2a", "gimp:color-to-alpha", &[
            ("red", "Red", 255.0, (0.0, 255.0)),
            ("green", "Green", 255.0, (0.0, 255.0)),
            ("blue", "Blue", 255.0, (0.0, 255.0)),
            ("transparency-threshold", "Transparency threshold", 0.0, (0.0, 1.0)),
            ("opacity-threshold", "Opacity threshold", 1.0, (0.0, 1.0)),
        ], vec![]),
        color_filter("Dither", "dither", "gegl:dither", &[
            ("red-levels", "Red levels", 6.0, (2.0, 256.0)),
            ("green-levels", "Green levels", 6.0, (2.0, 256.0)),
            ("blue-levels", "Blue levels", 6.0, (2.0, 256.0)),
            ("alpha-levels", "Alpha levels", 256.0, (2.0, 256.0)),
            ("seed", "Random seed", 0.0, (0.0, 999_999.0)),
        ], vec![color_choice("dither", "method", "Dithering method", 1.0, &dither_method)]),
        color_filter("Clip RGB", "clip", "gegl:rgb-clip", &[("low-limit", "Low limit", 0.0, (-1.0, 1.0)), ("high-limit", "High limit", 1.0, (0.0, 2.0))], vec![
            color_toggle("clip", "clip-low", "Clip low pixel values", true),
            color_toggle("clip", "clip-high", "Clip high pixel values", true),
        ]),
    ]
}

/// The Filters menu (GIMP's Filters submenus, only the filters that are ported; see `nbhd.rs` for what is not).
/// `gaussian` are the entries of the existing Gaussian Blur (radius field + apply).
fn filters_entries() -> Vec<Entry> {
    let neighborhood = [("Square", 0.0), ("Circle", 1.0), ("Diamond", 2.0)];
    let emboss = [("Emboss", 0.0), ("Bumpmap (preserve original colors)", 1.0)];
    let algorithm = [("Sobel", 0.0), ("Prewitt compass", 1.0), ("Gradient", 2.0), ("Roberts", 3.0), ("Differential", 4.0), ("Laplace", 5.0)];
    let border = [("None", 0.0), ("Clamp", 1.0), ("Loop", 2.0), ("Black", 3.0), ("White", 4.0)];
    let wave = [("Sine", 0.0), ("Triangle", 1.0), ("Sawtooth", 2.0)];
    let sampler = [("Nearest", 0.0), ("Linear", 1.0), ("Cubic", 2.0)];
    let spherize = [("Radial", 0.0), ("Horizontal", 1.0), ("Vertical", 2.0)];
    let vignette = [("Circle", 0.0), ("Square", 1.0), ("Diamond", 2.0), ("Horizontal", 3.0), ("Vertical", 4.0)];
    let long_style = [("Finite", 0.0), ("Infinite", 1.0), ("Fading", 2.0), ("Fading (fixed length)", 3.0)];
    let composition = [("Shadow plus image", 0.0), ("Shadow only", 1.0), ("Shadow minus image", 2.0)];
    let colors = [("Black", 0.0), ("White", 1.0), ("Foreground color", 2.0), ("Background color", 3.0)];
    let seed = ("seed", "Random seed", 0.0, (0.0, 999_999.0));
    vec![
        Entry::Sub(
            "Blur".to_owned(),
            vec![
                generic_filter("gimp:pixelize", &[("norm", &["Diamond", "Round", "Square"])]),
                color_filter("Median Blur", "median", "gimp:median-blur", &[
                    ("radius", "Radius", 3.0, (-400.0, 400.0)),
                    ("percentile", "Percentile", 50.0, (0.0, 100.0)),
                    ("alpha-percentile", "Alpha percentile", 50.0, (0.0, 100.0)),
                ], vec![color_choice("median", "neighborhood", "Neighborhood", 1.0, &neighborhood)]),
                color_filter("Linear Motion Blur", "motion", "gimp:motion-blur-linear", &[("length", "Length", 10.0, (0.0, 1000.0)), ("angle", "Angle", 0.0, (-180.0, 180.0))], vec![]),
                generic_filter("gimp:gaussian-blur-fir", &[("filter", &["Auto", "FIR", "IIR"]), ("abyss-policy", &["None", "Clamp", "Black", "White"])]),
                color_filter("Mean Curvature Blur", "curvature", "gimp:mean-curvature-blur", &[("iterations", "Iterations", 20.0, (0.0, 500.0))], vec![]),
                color_filter("Circular Motion Blur", "circular", "gimp:motion-blur-circular", &[
                    ("center-x", "Center X", 0.5, (0.0, 1.0)),
                    ("center-y", "Center Y", 0.5, (0.0, 1.0)),
                    ("angle", "Angle", 5.0, (0.0, 360.0)),
                ], vec![]),
                color_filter("Zoom Motion Blur", "zoom", "gimp:motion-blur-zoom", &[
                    ("center-x", "Center X", 0.5, (-10.0, 10.0)),
                    ("center-y", "Center Y", 0.5, (-10.0, 10.0)),
                    ("factor", "Blurring factor", 0.1, (-10.0, 1.0)),
                ], vec![]),
                generic_filter("gimp:gaussian-blur-selective", &[]),
                generic_filter("gimp:variable-blur", &[]),
                generic_filter("gimp:lens-blur", &[]),
                generic_filter("gimp:focus-blur", &[("blur-type", &["Gaussian", "Lens"]), ("shape", &["Circle", "Square", "Diamond", "Horizontal", "Vertical"])]),
                generic_filter("gimp:tile-blur", &[]),
            ],
        ),
        Entry::Sub(
            "Enhance".to_owned(),
            vec![
                generic_filter("gegl:red-eye-removal", &[]),
                generic_filter("gimp:despeckle", &[("type", &["Median", "Adaptive", "Recursive median", "Recursive adaptive"])]),
                generic_filter("gimp:retinex", &[("scales-mode", &["Uniform", "Low", "High"])]),
                entry("Wavelet Decompose…", wavelet_form),
                generic_filter("gimp:destripe", &[]),
                generic_filter("gimp:nl-filter", &[("filter", &["Alpha trimmed mean", "Optimal estimation", "Edge enhancement"])]),
                color_action("Antialias", "gimp:antialias"),
                generic_filter("gimp:deinterlace", &[("keep", &["Even fields", "Odd fields"]), ("orientation", &["Horizontal", "Vertical"])]),
                generic_filter("gimp:snn-mean", &[]),
                color_filter("Unsharp Mask", "unsharp", "gimp:unsharp-mask", &[("std-dev", "Radius", 3.0, (0.0, 1500.0)), ("scale", "Amount", 0.5, (0.0, 300.0)), ("threshold", "Threshold", 0.0, (0.0, 1.0))], vec![]),
                color_filter("High Pass", "highpass", "gimp:high-pass", &[("std-dev", "Standard deviation", 4.0, (0.0, 200.0)), ("contrast", "Contrast", 1.0, (0.0, 5.0))], vec![]),
                color_filter("Noise Reduction", "denoise", "gimp:noise-reduction", &[("iterations", "Strength", 4.0, (0.0, 32.0))], vec![]),
            ],
        ),
        Entry::Sub(
            "Distorts".to_owned(),
            vec![
                generic_filter("gimp:kaleidoscope", &[]),
                generic_filter("gimp:lens-distortion", &[]),
                curve_bend_entry(),
                page_curl_entry(),
                generic_filter("gimp:apply-lens", &[]),
                generic_filter("gimp:engrave", &[]),
                generic_filter("gimp:newsprint", &[("color-model", &["White on Black", "Black on White", "RGB", "CMYK"]), ("pattern", &["Line", "Circle", "Diamond", "PSSquare", "Cross"]), ("pattern2", &["Line", "Circle", "Diamond", "PSSquare", "Cross"]), ("pattern3", &["Line", "Circle", "Diamond", "PSSquare", "Cross"]), ("pattern4", &["Line", "Circle", "Diamond", "PSSquare", "Cross"])]),
                generic_filter("gimp:value-propagate", &[("mode", &["More white", "More black", "Middle to peaks", "Color to peaks", "Only color", "More opaque", "More transparent"])]),
                generic_filter("gimp:mosaic", &[("tile-type", &["Squares", "Hexagons", "Octagons", "Triangles"])]),
                generic_filter("gimp:blinds", &[("orientation", &["Horizontal", "Vertical"])]),
                generic_filter("gimp:wind", &[("style", &["Wind", "Blast"]), ("direction", &["Left", "Right", "Top", "Bottom"]), ("edge", &["Both", "Leading", "Trailing"])]),
                generic_filter("gimp:shift", &[("direction", &["Horizontal", "Vertical"])]),
                generic_filter("gegl:video-degradation", &[("pattern", &["Staggered", "Large staggered", "Striped", "Wide striped", "Long staggered", "3x3", "Large 3x3", "Hex", "Dots"])]),
                color_filter("Emboss", "emboss", "gimp:emboss", &[
                    ("azimuth", "Azimuth", 30.0, (0.0, 360.0)),
                    ("elevation", "Elevation", 45.0, (0.0, 180.0)),
                    ("depth", "Depth", 20.0, (1.0, 100.0)),
                ], vec![color_choice("emboss", "type", "Emboss type", 0.0, &emboss)]),
                color_filter("Ripple", "ripple", "gimp:ripple", &[
                    ("amplitude", "Amplitude", 25.0, (0.0, 1000.0)),
                    ("period", "Period", 200.0, (0.0, 1000.0)),
                    ("phi", "Phase shift", 0.0, (-1.0, 1.0)),
                    ("angle", "Angle", 0.0, (-180.0, 180.0)),
                ], vec![
                    color_choice("ripple", "wave-type", "Wave type", 0.0, &wave),
                    color_choice("ripple", "sampler-type", "Resampling method", 2.0, &sampler),
                    color_toggle("ripple", "tileable", "Tileable", false),
                ]),
                color_filter("Waves", "waves", "gimp:waves", &[
                    ("x", "Center X", 0.5, (-10.0, 10.0)),
                    ("y", "Center Y", 0.5, (-10.0, 10.0)),
                    ("amplitude", "Amplitude", 25.0, (0.0, 1000.0)),
                    ("period", "Period", 100.0, (0.1, 1000.0)),
                    ("phi", "Phase shift", 0.0, (-1.0, 1.0)),
                    ("aspect", "Aspect ratio", 1.0, (0.1, 10.0)),
                ], vec![
                    color_choice("waves", "sampler-type", "Resampling method", 2.0, &sampler),
                    color_toggle("waves", "clamp", "Clamp deformation", false),
                ]),
                color_filter("Whirl and Pinch", "whirl", "gimp:whirl-pinch", &[
                    ("whirl", "Whirl", 90.0, (-720.0, 720.0)),
                    ("pinch", "Pinch", 0.0, (-1.0, 1.0)),
                    ("radius", "Radius", 1.0, (0.0, 2.0)),
                ], vec![]),
                color_filter("Spherize", "spherize", "gimp:spherize", &[
                    ("angle-of-view", "Angle of view", 0.0, (0.0, 180.0)),
                    ("curvature", "Curvature", 1.0, (0.0, 1.0)),
                    ("amount", "Amount", 1.0, (-1.0, 1.0)),
                ], vec![
                    color_choice("spherize", "mode", "Mode", 0.0, &spherize),
                    color_choice("spherize", "sampler-type", "Resampling method", 1.0, &sampler),
                ]),
                color_filter("Polar Coordinates", "polar", "gimp:polar-coordinates", &[
                    ("depth", "Circle depth in percent", 100.0, (0.0, 100.0)),
                    ("angle", "Offset angle", 0.0, (0.0, 360.0)),
                ], vec![
                    color_toggle("polar", "bw", "Map backwards", false),
                    color_toggle("polar", "top", "Map from top", true),
                    color_toggle("polar", "polar", "To polar", true),
                ]),
            ],
        ),
        Entry::Sub(
            "Light and Shadow".to_owned(),
            vec![
                generic_filter("gimp:bloom", &[]),
                generic_filter("gimp:supernova", &[]),
                generic_filter("gimp:lens-flare", &[]),
                generic_filter("gimp:gradient-flare", &[("gflare", &["Default", "Bright Star", "Classic", "Distant Sun", "GFlare 101", "GFlare 102", "Hidden Planet"])]),
                generic_filter("gimp:sparkle", &[("color-type", &["Natural color", "Foreground color", "Background color"])]),
                color_filter("Vignette", "vignette", "gimp:vignette", &[
                    ("radius", "Radius", 1.2, (0.0, 3.0)),
                    ("softness", "Softness", 0.8, (0.0, 1.0)),
                    ("gamma", "Gamma", 2.0, (0.0, 20.0)),
                    ("proportion", "Proportion", 1.0, (0.0, 1.0)),
                    ("squeeze", "Squeeze", 0.0, (-1.0, 1.0)),
                    ("x", "Center X", 0.5, (-10.0, 10.0)),
                    ("y", "Center Y", 0.5, (-10.0, 10.0)),
                    ("rotation", "Rotation", 0.0, (0.0, 360.0)),
                ], vec![color_choice("vignette", "shape", "Shape", 0.0, &vignette), color_choice("vignette", "color", "Color", 0.0, &colors)]),
                color_filter("Drop Shadow", "dropshadow", "gimp:drop-shadow", &[
                    ("x", "X", 20.0, (-400.0, 400.0)),
                    ("y", "Y", 20.0, (-400.0, 400.0)),
                    ("radius", "Blur radius", 10.0, (0.0, 200.0)),
                    ("grow-radius", "Grow radius", 0.0, (-100.0, 100.0)),
                    ("opacity", "Opacity", 0.5, (0.0, 1.0)),
                ], vec![color_choice("dropshadow", "grow-shape", "Grow shape", 1.0, &neighborhood), color_choice("dropshadow", "color", "Color", 0.0, &colors)]),
                perspective_shadow_entry(),
                color_filter("Bevel and Emboss", "bevel", "gimp:bevel-emboss", &[
                    ("size", "Size", 10.0, (1.0, 200.0)),
                    ("depth", "Depth", 100.0, (1.0, 1000.0)),
                    ("soften", "Soften", 1.0, (0.0, 20.0)),
                    ("angle", "Angle", 135.0, (-360.0, 360.0)),
                    ("altitude", "Altitude", 30.0, (1.0, 89.0)),
                    ("highlight-opacity", "Light opacity", 0.75, (0.0, 1.0)),
                    ("shadow-opacity", "Shadow opacity", 0.75, (0.0, 1.0)),
                ], vec![
                    color_choice("bevel", "style", "Style", 0.0, &[("Inner bevel", 0.0), ("Outer bevel", 1.0), ("Emboss", 2.0), ("Pillow emboss", 3.0)]),
                    color_choice("bevel", "highlight-color", "Highlight color", 1.0, &colors),
                    color_choice("bevel", "shadow-color", "Shadow color", 0.0, &colors),
                ]),
                color_filter("Satin", "satin", "gimp:satin", &[
                    ("opacity", "Opacity", 0.8, (0.0, 1.0)),
                    ("angle", "Angle", 19.0, (-360.0, 360.0)),
                    ("distance", "Distance", 11.0, (0.0, 250.0)),
                    ("size", "Size", 14.0, (0.0, 250.0)),
                ], vec![color_toggle("satin", "invert", "Invert", false), color_choice("satin", "color", "Color", 1.0, &colors)]),
                pattern_stroke_entry(&colors),
                color_filter("Long Shadow", "longshadow", "gimp:long-shadow", &[
                    ("angle", "Angle", 45.0, (-180.0, 180.0)),
                    ("length", "Length", 100.0, (0.0, 4000.0)),
                    ("midpoint", "Midpoint", 100.0, (0.0, 4000.0)),
                    ("midpoint-rel", "Midpoint (relative)", 0.5, (0.0, 1.0)),
                ], vec![
                    color_choice("longshadow", "style", "Style", 0.0, &long_style),
                    color_choice("longshadow", "color", "Color", 0.0, &colors),
                    color_choice("longshadow", "composition", "Composition", 0.0, &composition),
                ]),
            ],
        ),
        Entry::Sub(
            "Noise".to_owned(),
            vec![
                generic_filter("gegl:noise-slur", &[]),
                color_filter("Hurl", "hurl", "gimp:noise-hurl", &[("pct-random", "Randomization (%)", 50.0, (0.0, 100.0)), ("repeat", "Repeat", 1.0, (1.0, 100.0)), seed], vec![]),
                color_filter("Pick", "pick", "gimp:noise-pick", &[("pct-random", "Randomization (%)", 50.0, (0.0, 100.0)), ("repeat", "Repeat", 1.0, (1.0, 100.0)), seed], vec![]),
                color_filter("Spread", "spread", "gimp:noise-spread", &[("amount-x", "Horizontal", 5.0, (0.0, 512.0)), ("amount-y", "Vertical", 5.0, (0.0, 512.0)), seed], vec![]),
                color_filter("HSV Noise", "hsvnoise", "gimp:noise-hsv", &[
                    ("holdness", "Dulling", 2.0, (1.0, 8.0)),
                    ("hue-distance", "Hue", 3.0, (0.0, 180.0)),
                    ("saturation-distance", "Saturation", 0.04, (0.0, 1.0)),
                    ("value-distance", "Value", 0.04, (0.0, 1.0)),
                    seed,
                ], vec![]),
                color_filter("CIE lch Noise", "lchnoise", "gimp:noise-cie-lch", &[
                    ("holdness", "Dulling", 2.0, (1.0, 8.0)),
                    ("lightness-distance", "Lightness", 40.0, (0.0, 100.0)),
                    ("chroma-distance", "Chroma", 40.0, (0.0, 100.0)),
                    ("hue-distance", "Hue", 3.0, (0.0, 180.0)),
                    seed,
                ], vec![]),
                color_filter("RGB Noise", "noise", "gimp:noise-rgb", &[
                ("red", "Red", 0.2, (0.0, 1.0)),
                ("green", "Green", 0.2, (0.0, 1.0)),
                ("blue", "Blue", 0.2, (0.0, 1.0)),
                ("alpha", "Alpha", 0.0, (0.0, 1.0)),
                ("seed", "Random seed", 0.0, (0.0, 999_999.0)),
            ], vec![
                color_toggle("noise", "correlated", "Correlated noise", false),
                color_toggle("noise", "independent", "Independent RGB", true),
                color_toggle("noise", "linear", "Linear RGB", true),
                color_toggle("noise", "gaussian", "Gaussian distribution", true),
            ]),
            ],
        ),
        Entry::Sub("Render".to_owned(), vec![
            generic_filter("gimp:checkerboard", &[]),
            generic_filter("gimp:jigsaw", &[("style", &["Square", "Curved"])]),
            generic_filter("gimp:bayer-matrix", &[("rotation", &["0°", "90°", "180°", "270°"])]),
            generic_filter("gimp:sinus", &[("blend-mode", &["Linear", "Bilinear", "Sinusoidal"])]),
            generic_filter("gimp:maze", &[("algorithm-type", &["Depth first", "Prim's algorithm"])]),
            generic_filter("gimp:qbist", &[]),
            spyrogimp_entry(),
            entry("Gfig…", editors::open_gfig),
            cml_entry(),
            generic_filter("gimp:fractal-explorer", &[("fractal-type", &["Mandelbrot", "Julia", "Barnsley 1", "Barnsley 2", "Barnsley 3", "Spider", "Man'o'war", "Lambda", "Sierpinski"]), ("color-mode", &["As specified below", "Active gradient"]), ("red-mode", &["Sine", "Cosine", "None"]), ("green-mode", &["Sine", "Cosine", "None"]), ("blue-mode", &["Sine", "Cosine", "None"])]),
            sphere_designer_entry(),
            ifs_entry(),
            generic_filter("gimp:flame", &[]),
            generic_filter("gimp:noise-solid", &[]),
            generic_filter("gimp:plasma", &[]),
            generic_filter("gimp:perlin-noise", &[]),
            generic_filter("gimp:cell-noise", &[]),
            generic_filter("gimp:simplex-noise", &[]),
            generic_filter("gimp:diffraction-patterns", &[]),
            generic_filter("gimp:linear-sinusoid", &[]),
            generic_filter("gimp:spiral", &[("type", &["Linear", "Logarithmic"]), ("direction", &["Clockwise", "Counter-clockwise"])]),
            generic_filter("gegl:grid", &[]),
            difference_clouds_entry(),
        ]),
        Entry::Sub("Combine".to_owned(), vec![generic_filter("gimp:depth-merge", &[])]),
        Entry::Sub("Artistic".to_owned(), vec![generic_filter("gimp:gimpressionist", &[("brush", &["Default", "Paintbrush", "Chalk", "Crayon", "Splat", "Sponge"]), ("orient-type", &["Value", "Radius", "Random", "Radial", "Flowing", "Hue", "Adaptive"]), ("size-type", &["Value", "Radius", "Random", "Radial", "Flowing", "Hue", "Adaptive"]), ("placement", &["Random", "Evenly distributed"]), ("color-type", &["Average", "Center"]), ("background", &["Solid color", "Keep original", "From paper", "Transparent"]), ("paper", &["Default", "Canvas", "Burlap", "Marble", "Bricks"])]), generic_filter("gimp:van-gogh-lic", &[("effect-channel", &["Hue", "Saturation", "Brightness"]), ("effect-operator", &["Derivative", "Gradient"]), ("effect-convolve", &["With white noise", "With source image"])]), generic_filter("gimp:oilify", &[]), generic_filter("gimp:cartoon", &[]), generic_filter("gimp:cubism", &[]), generic_filter("gimp:softglow", &[]), generic_filter("gimp:photocopy", &[]), generic_filter("gimp:apply-canvas", &[("direction", &["Top-right", "Top-left", "Bottom-left", "Bottom-right"])]), generic_filter("gimp:tile-glass", &[]), generic_filter("gimp:slic", &[]), generic_filter("gimp:waterpixels", &[("fill", &["Average", "Random"])])]),
        Entry::Sub("Map".to_owned(), vec![
            generic_filter("gimp:map-object", &[("map-type", &["Plane", "Sphere", "Box", "Cylinder"]), ("light-type", &["Point light", "Directional light", "No light"])]),
            generic_filter("gimp:bump-map", &[("type", &["Linear", "Spherical", "Sinusoidal"])]),
            generic_filter("gimp:lighting-effects", &[("light-type", &["None", "Directional", "Point"]), ("bumpmap-type", &["Linear", "Logarithmic", "Sinusoidal", "Spherical"])]),
            generic_filter("gimp:displace", &[("displace-mode", &["Cartesian", "Polar"]), ("sampler-type", &["Nearest", "Linear", "Cubic", "NoHalo", "LoHalo"]), ("abyss-policy", &["None", "Clamp", "Loop", "Black", "White"])]),
            color_action("Tile Seamless", "gimp:tile-seamless"),
            generic_filter("gimp:fractal-trace", &[("fractal", &["Mandelbrot", "Julia"]), ("abyss-policy", &["None", "Clamp", "Loop", "Black", "White"])]),
            generic_filter("gimp:illusion", &[("illusion-type", &["Type 1", "Type 2"])]),
            generic_filter("gimp:little-planet", &[("sampler-type", &["Nearest", "Linear", "Cubic", "NoHalo", "LoHalo"])]),
            generic_filter("gimp:panorama-projection", &[("sampler-type", &["Nearest", "Linear", "Cubic", "NoHalo", "LoHalo"])]),
            generic_filter("gimp:recursive-transform", &[("sampler-type", &["Nearest", "Linear", "Cubic", "NoHalo", "LoHalo"])]),
            generic_filter("gimp:tile-paper", &[("fractional-type", &["Background", "Ignore", "Force"]), ("background-type", &["Transparent", "Inverted image", "Image", "Color"])]),
            tile_entry(),
            generic_filter("gimp:small-tiles", &[("tiles", &["All tiles", "Alternate tiles"])]),
        ]),
        Entry::Sub("Animation".to_owned(), animation_entries()),
        Entry::Sub("Web".to_owned(), vec![generic_filter("gimp:semi-flatten", &[]), entry("Image Map…", editors::open_image_map)]),
        Entry::Sub("Decor".to_owned(), decor_entries()),
        Entry::Sub(
            "Edge-Detect".to_owned(),
            vec![
                color_filter("Edge", "edge", "gimp:edge", &[("amount", "Amount", 2.0, (1.0, 10.0))], vec![
                    color_choice("edge", "algorithm", "Algorithm", 0.0, &algorithm),
                    color_choice("edge", "border-behavior", "Border behavior", 1.0, &border),
                ]),
                color_action("Laplace", "gimp:edge-laplace"),
                generic_filter("gimp:edge-neon", &[]),
                generic_filter("gimp:difference-of-gaussians", &[]),
                generic_filter("gimp:image-gradient", &[("output-mode", &["Magnitude", "Direction"])]),
                color_filter("Sobel", "sobel", "gimp:edge-sobel", &[], vec![
                    color_toggle("sobel", "horizontal", "Horizontal", true),
                    color_toggle("sobel", "vertical", "Vertical", true),
                    color_toggle("sobel", "keep-sign", "Keep sign", true),
                ]),
            ],
        ),
        Entry::Sub("Generic".to_owned(), vec![
            generic_filter("gimp:convolution-matrix", &[("border", &["None", "Clamp", "Loop", "Black", "White"])]),
            generic_filter("gimp:distance-map", &[("metric", &["Euclidean", "Manhattan", "Chebyshev"]), ("edge-handling", &["Above threshold", "Below threshold"])]),
            generic_filter("gimp:normal-map", &[("x-component", &["Red", "Green", "Blue"]), ("y-component", &["Red", "Green", "Blue"])]),
            Entry::Sep,
            color_action("Dilate", "gimp:dilate"),
            color_action("Erode", "gimp:erode"),
            Entry::Sep,
            ask_name(Naming::GeglGraph),
        ]),
    ]
    .into_iter()
    .chain(plugin_entries())
    .collect()
}

/// Filters > Plug-ins: what was found in the plug-in folder; no submenu when there is none.
fn plugin_entries() -> Option<Entry> {
    use gimp_engine::Engine;
    let names: Vec<String> = session().engine().procedures().into_iter().filter(|p| p.name.starts_with("plugin:")).map(|p| p.name).collect();
    (!names.is_empty()).then(|| Entry::Sub("Plug-ins".to_owned(), names.iter().map(|n| generic_filter(n, &[])).collect()))
}

/// Menu labels and argument names must be `&'static str`: keep one leaked copy per distinct text.
fn leak_str(text: String) -> &'static str {
    thread_local!(static TEXTS: RefCell<std::collections::BTreeMap<String, &'static str>> = RefCell::default());
    TEXTS.with(|t| *t.borrow_mut().entry(text.clone()).or_insert_with(|| Box::leak(text.into_boxed_str())))
}

fn color_label(group: &str, item: &str) -> &'static str {
    leak_str(format!("{group} {item}"))
}

/// The File > Print… layout dialog is open.
#[cfg(all(windows, target_pointer_width = "64"))]
#[derive(Clone, Default, PartialEq)]
struct PrintAsk(bool);

/// The layout as last used (GIMP's Image Settings tab).
#[cfg(all(windows, target_pointer_width = "64"))]
#[derive(Clone, Default, PartialEq)]
struct PrintChoices(print::PrintLayout);

/// File > Print…: the layout first, then the system's printer dialog.
fn print_image() {
    #[cfg(all(windows, target_pointer_width = "64"))]
    {
        global::<PrintChoices>().set(PrintChoices(saved_print_layout()));
        global::<PrintAsk>().set(PrintAsk(true));
    }
}

/// The layout kept in the preferences (GIMP saves its Image Settings tab).
#[cfg(all(windows, target_pointer_width = "64"))]
fn saved_print_layout() -> print::PrintLayout {
    let saved = prefs::get("print-layout").unwrap_or_default();
    let v: Vec<f64> = saved.split(',').filter_map(|n| n.parse().ok()).collect();
    match v[..] {
        [xres, yres, center, left, top, full, marks] => print::PrintLayout { xres, yres, center: center as u8, left, top, full_page: full != 0.0, crop_marks: marks != 0.0 },
        _ => Default::default(),
    }
}

/// File > Contact Sheet:選一個資料夾,把裡面的影像排成 `index<N>.jpg` 寫回去(白字黑底,同 GIMP 的預設)。
fn contact_sheet(size: usize) {
    spawn_detached(async move {
        let dir = match FileDialog::new().title(tr("Images Directory")).button_label(tr("Create")).open_folder().await {
            Ok(Some(dir)) => dir,
            Ok(None) => return,
            Err(e) => return global::<FileStatus>().set(FileStatus(e)),
        };
        global::<FileStatus>().set(FileStatus("Creating contact sheets…".into()));
        let made = blocking(move || {
            let grey = |v: f32| gimp_engine::Rgba { r: v, g: v, b: v, a: 1.0 };
            app_core::contact_sheet::contact_sheet(&dir, size, grey(1.0), grey(0.0))
        })
        .await;
        let note = match made {
            Ok(Ok((written, count))) => {
                let plural = |n: usize| if n == 1 { "" } else { "s" };
                format!("Created {} contact sheet{} from {count} image{}", written.len(), plural(written.len()), plural(count))
            }
            Ok(Err(e)) => format!("Contact sheet failed: {e}"),
            Err(_) => "Contact sheet failed".into(),
        };
        global::<FileStatus>().set(FileStatus(note));
    });
}

/// File > Page Setup…. System dialogs are modal, so they run on their own threads.
fn page_setup() {
    #[cfg(all(windows, target_pointer_width = "64"))]
    std::thread::spawn(print::page_setup);
}

#[cfg(all(windows, target_pointer_width = "64"))]
fn run_print() {
    global::<PrintAsk>().set(PrintAsk(false));
    let layout = global::<PrintChoices>().get_untracked().0;
    let print::PrintLayout { xres, yres, center, left, top, full_page, crop_marks } = layout;
    prefs::set("print-layout", Some(&format!("{xres},{yres},{center},{left},{top},{},{}", u8::from(full_page), u8::from(crop_marks))));
    match session().print_image() {
        Ok(image) => {
            std::thread::spawn(move || {
                if let Err(e) = print::print_with_dialog(&image, "gimp-rust", &layout) {
                    eprintln!("cannot print: {e}");
                }
            });
        }
        Err(e) => eprintln!("cannot print: {e}"),
    }
}

#[cfg(all(windows, target_pointer_width = "64"))]
fn print_panel() -> View {
    fn edit(f: impl FnOnce(&mut print::PrintLayout)) {
        let mut c = global::<PrintChoices>().get_untracked();
        f(&mut c.0);
        global::<PrintChoices>().set(c);
    }
    let layout = || global::<PrintChoices>().get().0;
    let row = |label: &'static str, field: View| view().flex_row().items_center().justify_between().gap(px(GAP)).child(text(move || label.to_owned()).text_color(rgb(MUTED()))).child(field);
    let number = |value: fn(&print::PrintLayout) -> f64, set: fn(&mut print::PrintLayout, f64)| {
        view().child(number_field(FIELD_L, move || Some(value(&global::<PrintChoices>().get().0)), Some(0.0), None, move |v| edit(|l| set(l, v))))
    };
    let mut center = radio_row();
    for (label, value) in [("None", 0u8), ("Horizontally", 1), ("Vertically", 2), ("Both", 3)] {
        center = center.child(radio_chip(move || label.into(), move || layout().center == value, move || edit(|l| l.center = value)));
    }
    let flag = |label: &'static str, get: fn(&print::PrintLayout) -> bool, flip: fn(&mut print::PrintLayout)| check_box(move || label.into(), move || get(&global::<PrintChoices>().get().0), move || edit(flip));
    panel()
        .min_w(px(DIALOG_W))
        .child(heading(|| "Print".into()))
        // 0 keeps the image's own resolution, which is what the field then shows.
        .child(row("X resolution (ppi)", number(|l| if l.xres > 0.0 { l.xres } else { model().resolution.x }, |l, v| l.xres = v)))
        .child(row("Y resolution (ppi)", number(|l| if l.yres > 0.0 { l.yres } else { model().resolution.y }, |l, v| l.yres = v)))
        .child(text(|| "Center".to_owned()).text_color(rgb(MUTED())))
        .child(center)
        .child(row("Left (pt)", number(|l| l.left, |l, v| l.left = v)))
        .child(row("Top (pt)", number(|l| l.top, |l, v| l.top = v)))
        .child(flag("Ignore page margins", |l| l.full_page, |l| l.full_page = !l.full_page))
        .child(flag("Draw crop marks", |l| l.crop_marks, |l| l.crop_marks = !l.crop_marks))
        .child(print_preview())
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(GAP))
                .child(chip(|| "Cancel".into(), || false, || global::<PrintAsk>().set(PrintAsk(false))))
                .child(primary_chip(|| "Print".into(), run_print)),
        )
}

/// The page with the image where it will print; what falls outside the page is cut off.
#[cfg(all(windows, target_pointer_width = "64"))]
fn print_preview() -> impl IntoElement {
    const SIDE: f64 = 200.0;
    // The page and the image's rectangle, in screen points of the preview.
    let boxes = || {
        let layout = global::<PrintChoices>().get().0;
        let page = print::page_points(layout.full_page);
        let (w, h) = session().image_size();
        let r = model().resolution;
        let [x, y, iw, ih] = print::preview(page, (w, h, r.x, r.y), &layout);
        let k = SIDE / page.0.max(page.1).max(1.0);
        [page.0 * k, page.1 * k, x * k, y * k, iw * k, ih * k].map(|v| v as f32)
    };
    view().flex_row().justify_center().child(
        view()
            .relative()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(BORDER()))
            .bg(rgb(0xffffff))
            .w(move || Length::from(px(boxes()[0])))
            .h(move || Length::from(px(boxes()[1])))
            .child(
                view()
                    .absolute()
                    .bg(rgb(MUTED()))
                    .left(move || Length::from(px(boxes()[2])))
                    .top(move || Length::from(px(boxes()[3])))
                    .w(move || Length::from(px(boxes()[4])))
                    .h(move || Length::from(px(boxes()[5]))),
            ),
    )
}

fn print_dialog() -> impl IntoElement {
    #[cfg(all(windows, target_pointer_width = "64"))]
    {
        let shown = || global::<PrintAsk>().get().0;
        let content = view().child(when(shown, print_panel));
        placed_overlay(false, shown, "Print", || global::<PrintAsk>().set(PrintAsk(false)), content)
    }
    #[cfg(not(all(windows, target_pointer_width = "64")))]
    view()
}

/// The menu bar. Entries call the same intents the rest of the UI does.
/// The menu bar's menus. The bindable actions are read from the same list (`default_bindings`).
fn menus() -> Vec<(&'static str, Vec<Entry>)> {
    let radius = Entry::Field(
        "Radius",
        Rc::new(|| model().select_radius as f64),
        Rc::new(|v| dispatch(Intent::SetSelectRadius(v as u32))),
        (1.0, 500.0),
    );
    let view_action = |label: &str, action: ViewAction| entry(label, move || apply_view_action(action));
    let canvas = |get: fn(&CanvasDraft) -> f64, set: fn(&mut CanvasDraft, f64)| -> (Rc<dyn Fn() -> f64>, Rc<dyn Fn(f64)>) {
        (
            Rc::new(move || get(&global::<CanvasDraft>().get())),
            Rc::new(move |v| {
                let mut d = global::<CanvasDraft>().get();
                set(&mut d, v);
                global::<CanvasDraft>().set(d);
            }),
        )
    };
    let size_of = canvas_size;
    let (get_w, set_w) = canvas(|d| {
        d.unit.show(canvas_size(d).0 as f64, session().image_size().0)
    }, |d, v| {
        let v = d.unit.pixels(v, session().image_size().0);
        d.w = Some(v);
        if d.keep {
            let (w, h) = session().image_size();
            d.h = Some((v * h as f64 / w.max(1) as f64).round().max(1.0));
        }
    });
    let (get_h, set_h) = canvas(|d| {
        d.unit.show(canvas_size(d).1 as f64, session().image_size().1)
    }, |d, v| {
        let v = d.unit.pixels(v, session().image_size().1);
        d.h = Some(v);
        if d.keep {
            let (w, h) = session().image_size();
            d.w = Some((v * w as f64 / h.max(1) as f64).round().max(1.0));
        }
    });
    let (get_ox, set_ox) = canvas(|d| d.ox, |d, v| d.ox = v.round());
    let (get_oy, set_oy) = canvas(|d| d.oy, |d, v| d.oy = v.round());
    let guide_field = |label: &'static str, percent: bool| {
        Entry::Field(
            label,
            Rc::new(move || {
                let d = global::<GuideDraft>().get();
                if percent { d.percent } else { d.position }
            }),
            Rc::new(move |v| {
                let mut d = global::<GuideDraft>().get();
                if percent { d.percent = v } else { d.position = v.round() }
                global::<GuideDraft>().set(d);
            }),
            if percent { (0.0, 100.0) } else { (0.0, 262_144.0) },
        )
    };
    let guide_entry = |label: &str, orientation: gimp_engine::Orientation, percent: bool| {
        entry(label, move || {
            let d = global::<GuideDraft>().get();
            dispatch(if percent {
                Intent::AddGuidePercent { orientation, percent: d.percent }
            } else {
                Intent::AddGuide { orientation, position: d.position as i32 }
            });
        })
    };
    let grid_field = |label: &'static str, set: fn(&mut gimp_engine::Grid, f64), get: fn(&gimp_engine::Grid) -> f64, range: (f64, f64)| {
        // The fields are in the image's unit; the grid itself is in pixels. X follows the horizontal resolution.
        let ppi = move || {
            let m = model();
            if label.ends_with('X') { m.resolution.x } else { m.resolution.y }
        };
        Entry::Field(
            label,
            Rc::new(move || model().unit.from_pixels(get(&grid_draft()), ppi())),
            Rc::new(move |v| {
                let mut g = grid_draft();
                set(&mut g, model().unit.to_pixels(v, ppi()));
                global::<GridDraft>().set(GridDraft(Some(g)));
            }),
            range,
        )
    };
    let grid_colors = |background: bool| {
        [("Black", 0), ("White", 1), ("Foreground color", 2), ("Background color", 3)].map(|(label, which)| {
            entry(label, move || {
                let m = model();
                let mut g = grid_draft();
                let chosen = match which {
                    1 => [255; 3],
                    2 => m.foreground,
                    3 => m.background,
                    _ => [0; 3],
                };
                *(if background { &mut g.bgcolor } else { &mut g.color }) = chosen;
                global::<GridDraft>().set(GridDraft(Some(g)));
            })
        }).into_iter().chain([entry("Custom…", move || global::<ColorAsk>().set(ColorAsk(if background { 2 } else { 1 })))]).collect()
    };
    let grid_style = |label: &str, style: gimp_engine::GridStyle| {
        entry(label, move || {
            let mut g = grid_draft();
            g.style = style;
            global::<GridDraft>().set(GridDraft(Some(g)));
        })
    };
    let image_menu = vec![
        Entry::Sub(
            "Transform".into(),
            [
                vec![
                    intent_entry("Flip horizontally", Intent::FlipImage { horizontal: true }),
                    intent_entry("Flip vertically", Intent::FlipImage { horizontal: false }),
                    Entry::Sep,
                ],
                rotations(Intent::RotateImage),
                vec![entry("Arbitrary rotation…", || global::<TurnAsk>().set(TurnAsk(Some(0.0))))],
            ]
            .concat(),
        ),
        entry("Duplicate", duplicate_image),
        Entry::Sub("Scale image".into(), image_scale_entries()),
        intent_entry("Crop to selection", Intent::CropToSelection),
        intent_entry("Fit canvas to layers", Intent::FitCanvasToLayers),
        intent_entry("Fit canvas to selection", Intent::FitCanvasToSelection),
        entry("Merge visible layers…", || global::<MergeDraft>().set(MergeDraft { open: true, ..global::<MergeDraft>().get_untracked() })),
        intent_entry("Flatten image", Intent::FlattenImage),
        intent_entry("Crop to content", Intent::CropImageToContent),
        entry("Zealous crop", || run_script(Script::ZealousCrop)),
        align_visible_entry(),
        Entry::Sub("Mode".into(), mode_entries()),
        Entry::Sub("Precision".into(), precision_entries()),
        Entry::Sub("Encoding".into(), encoding_entries()),
        entry("Print Size…", || {
            global::<LayoutDraft>().set(LayoutDraft::default());
            global::<PrintSizeOpen>().set(PrintSizeOpen(true));
        }),
        entry("Image Properties…", || global::<PropertiesOpen>().set(PropertiesOpen(true))),
        entry("View Metadata…", view_metadata),
        entry("Edit Metadata…", edit_metadata),
        Entry::Sep,
        Entry::Field("Canvas width", get_w, set_w, (0.001, 262_144.0)),
        Entry::Field("Canvas height", get_h, set_h, (0.001, 262_144.0)),
        Entry::Sub("Canvas unit".into(), size_unit_entries(|| global::<CanvasDraft>().get().unit, |unit| {
            let mut d = global::<CanvasDraft>().get();
            d.unit = unit;
            global::<CanvasDraft>().set(d);
        })),
        check_entry("Keep canvas aspect ratio", || global::<CanvasDraft>().get().keep, || {
            let mut d = global::<CanvasDraft>().get();
            d.keep = !d.keep;
            global::<CanvasDraft>().set(d);
        }),
        Entry::Field("Offset X", get_ox, set_ox, (-262_144.0, 262_144.0)),
        Entry::Field("Offset Y", get_oy, set_oy, (-262_144.0, 262_144.0)),
        entry("Center offset", move || {
            let (iw, ih) = session().image_size();
            let mut d = global::<CanvasDraft>().get();
            let (w, h) = size_of(&d);
            (d.ox, d.oy) = (((w - iw as i64) / 2) as f64, ((h - ih as i64) / 2) as f64);
            global::<CanvasDraft>().set(d);
        }),
        Entry::Sub("Resize layers".into(), stroke_choices_for("canvas", "layers", &["None", "All layers", "Image-sized layers", "All visible layers"])),
        Entry::Sub("Fill resized layers with".into(), stroke_choices_for("canvas", "fill", &["Transparency", "Foreground color", "Background color", "White"])),
        check_entry("Resize text layers", || color_value("canvas", "text", 0.0) > 0.0, || set_color_value("canvas", "text", if color_value("canvas", "text", 0.0) > 0.0 { 0.0 } else { 1.0 })),
        entry("Resize canvas", move || {
            let d = global::<CanvasDraft>().get();
            let (w, h) = size_of(&d);
            let (width, height, offset_x, offset_y) = (w.max(1) as u32, h.max(1) as u32, d.ox as i32, d.oy as i32);
            let layers = match color_value("canvas", "layers", 0.0) as i64 {
                1 => Some(app_core::CanvasLayers::All),
                2 => Some(app_core::CanvasLayers::ImageSized),
                3 => Some(app_core::CanvasLayers::Visible),
                _ => None,
            };
            let m = model();
            let rgb = |c: [u8; 3]| gimp_engine::Rgba { r: c[0] as f32 / 255.0, g: c[1] as f32 / 255.0, b: c[2] as f32 / 255.0, a: 1.0 };
            let fill = match color_value("canvas", "fill", 0.0) as i64 {
                1 => Some(rgb(m.foreground)),
                2 => Some(rgb(m.background)),
                3 => Some(rgb([255; 3])),
                _ => None,
            };
            dispatch(match layers {
                Some(layers) => Intent::ResizeCanvasAndLayers { width, height, offset_x, offset_y, layers, fill, resize_text: color_value("canvas", "text", 0.0) > 0.0 },
                None => Intent::ResizeCanvas { width, height, offset_x, offset_y },
            });
            global::<CanvasDraft>().set(CanvasDraft::reopened());
        }),
        Entry::Sep,
        guide_field("Guide position", false),
        guide_entry("New horizontal guide", gimp_engine::Orientation::Horizontal, false),
        guide_entry("New vertical guide", gimp_engine::Orientation::Vertical, false),
        guide_field("Guide position (%)", true),
        guide_entry("New horizontal guide (%)", gimp_engine::Orientation::Horizontal, true),
        guide_entry("New vertical guide (%)", gimp_engine::Orientation::Vertical, true),
        intent_entry("Guides from selection", Intent::GuidesFromSelection),
        intent_entry("Remove all guides", Intent::RemoveAllGuides),
        Entry::Sub("New guides from rule".into(), ["Center lines", "Rule of thirds", "Rule of fifths", "Golden sections"].into_iter().enumerate().map(|(i, name)| entry(name, move || run_script(Script::GuidesFromRule(i as u32)))).collect()),
        entry("Slice using guides", || run_script(Script::SliceUsingGuides)),
        Entry::Sep,
        grid_field("Grid spacing X", |g, v| g.xspacing = v, |g| g.xspacing, (0.0, gimp_engine::model::MAX_GRID)),
        grid_field("Grid spacing Y", |g, v| g.yspacing = v, |g| g.yspacing, (0.0, gimp_engine::model::MAX_GRID)),
        grid_field("Grid offset X", |g, v| g.xoffset = v.round(), |g| g.xoffset, (-gimp_engine::model::MAX_GRID, gimp_engine::model::MAX_GRID)),
        grid_field("Grid offset Y", |g, v| g.yoffset = v.round(), |g| g.yoffset, (-gimp_engine::model::MAX_GRID, gimp_engine::model::MAX_GRID)),
        grid_style("Grid style: intersections", gimp_engine::GridStyle::Intersections),
        grid_style("Grid style: dots", gimp_engine::GridStyle::Dots),
        grid_style("Grid style: dashes", gimp_engine::GridStyle::OnOffDash),
        grid_style("Grid style: double dashes", gimp_engine::GridStyle::DoubleDash),
        grid_style("Grid style: solid", gimp_engine::GridStyle::Solid),
        Entry::Sub("Grid color".into(), grid_colors(false)),
        Entry::Sub("Grid background color".into(), grid_colors(true)),
        entry("Apply grid", || {
            dispatch(Intent::SetGrid(grid_draft()));
            global::<GridDraft>().set(GridDraft(None));
        }),
        Entry::Sep,
        entry("Assign color profile…", || pick_profile("Assign color profile", |_, p| dispatch(Intent::AssignProfile(Some(p))))),
        entry("Convert color profile…", || {
            global::<ConvertDraft>().set(ConvertDraft::reopened());
            global::<ConvertOpen>().set(ConvertOpen(true));
        }),
        entry("Discard color profile", || dispatch(Intent::AssignProfile(None))),
        check_entry("Use sRGB Profile", || model().profile_name.is_empty(), || dispatch(Intent::UseSrgbProfile(!model().profile_name.is_empty()))),
        entry("Save color profile to file…", save_color_profile),
    ];
    vec![
        ("File", vec![
                entry("New…", open_new_image),
                entry("Open…", open_files),
                ask_name(Naming::Location),
                entry("Screenshot…", screenshot_form),
                Entry::Sub("Contact Sheet".into(), app_core::contact_sheet::SHEETS.iter().enumerate().map(|(i, &label)| entry(label, move || contact_sheet(i))).collect()),
                entry("Open Recent…", || global::<RecentOpen>().set(RecentOpen(Some(app_core::recent::files())))),
            ]
            .into_iter()
            .chain(needs_doc(vec![entry("Open as layers…", open_as_layers), entry("Open as link layer…", open_as_link_layer), Entry::Sep, entry("Save", save_xcf), entry("Save As…", save_xcf_as), entry("Save a Copy…", save_copy), check_entry("Better XCF Compression", || prefs::get("xcf-compression").as_deref() != Some("rle"), || prefs::set("xcf-compression", (prefs::get("xcf-compression").as_deref() != Some("rle")).then_some("rle"))), entry("Export As…", export_image), entry("Overwrite", overwrite_source), entry("Revert", ask_revert), Entry::Sep, entry("Page Setup…", page_setup), entry("Print…", print_image), Entry::Sep, ask_name(Naming::Template), entry("Copy Image Location", copy_image_location), entry("Show in File Manager", show_in_file_manager), Entry::Sep, entry("Close view", || close_tab(global::<Tabs>().get().1)), entry("Close all", close_all_tabs)]))
            .chain([Entry::Sep, entry("Quit", request_close)])
            .collect()),
        ("Edit", needs_doc(vec![
                intent_entry("Undo", Intent::Undo),
                intent_entry("Redo", Intent::Redo),
                intent_entry("Strong Undo", Intent::StrongUndo),
                intent_entry("Strong Redo", Intent::StrongRedo),
                entry("Clear Undo History…", || {
                    if !no_document() {
                        global::<ClearAsk>().set(ClearAsk(true));
                    }
                }),
                Entry::Sep,
                intent_entry("Cut", Intent::Cut),
                intent_entry("Copy", Intent::Copy),
                intent_entry("Copy Visible", Intent::CopyVisible),
                intent_entry("Paste", Intent::Paste { floating: true, in_place: false }),
                intent_entry("Paste In Place", Intent::Paste { floating: true, in_place: true }),
                intent_entry("Paste Into Selection", Intent::PasteInto),
                intent_entry("Paste Into Selection In Place", Intent::PasteIntoInPlace),
                Entry::Sub(
                    "Buffer".into(),
                    vec![
                        ask_name(Naming::Cut),
                        ask_name(Naming::Copy),
                        ask_name(Naming::CopyVisible),
                        entry("Paste Named…", || global::<BuffersOpen>().set(BuffersOpen(Some(app_core::buffer_names())))),
                    ],
                ),
                intent_entry("Paste as New Layer", Intent::Paste { floating: false, in_place: false }),
                entry("Paste as New Image", paste_as_new_image),
                ask_name(Naming::Brush),
                ask_name(Naming::Pattern),
                Entry::Sep,
                intent_entry("Clear", Intent::Clear),
                intent_entry("Fill with foreground color", Intent::FillWithColor { foreground: true }),
                intent_entry("Fill with background color", Intent::FillWithColor { foreground: false }),
                intent_entry("Fill with pattern", Intent::FillWithPattern),
                Entry::Sub("Stroke Selection".into(), stroke_entries(stroke_selection)),
                entry("Fill Path", || {
                    if let Some(p) = model().paths.iter().find(|p| p.active) {
                        dispatch(Intent::FillPath(p.id));
                    }
                }),
                Entry::Sub(
                    "Stroke Path".into(),
                    stroke_entries(|| {
                        if let Some(p) = model().paths.iter().find(|p| p.active) {
                            if color_value("stroke", "paint", 0.0) == 1.0 {
                                dispatch(Intent::StrokeWithPaint(gimp_engine::StrokeSource::Path(p.id)));
                            } else {
                                dispatch(Intent::StrokePath(p.id, color_value("stroke", "width", 6.0) as u32, stroke_style()));
                            }
                        }
                    }),
                ),
                Entry::Sep,
            ])
            .into_iter()
            // 這三項和影像無關,沒開影像也能用。
            .chain([
                entry("Keyboard Shortcuts…", || global::<ShortcutsOpen>().set(ShortcutsOpen(true))),
                entry("Preferences…", || global::<PrefsOpen>().set(PrefsOpen(true))),
                entry("Customize Toolbox…", || global::<ToolboxOpen>().set(ToolboxOpen(true))),
            ])
            .chain(needs_doc(vec![
                entry("Settings…", || {
                    global::<LayoutDraft>().set(LayoutDraft::default());
                    global::<SettingsOpen>().set(SettingsOpen(true));
                }),
            ]))
            .collect()),
        ("Select", needs_doc(vec![
                intent_entry("All", Intent::SelectAll),
                intent_entry("None", Intent::SelectNone),
                intent_entry("Invert", Intent::SelectInvert),
                Entry::Sep,
                radius,
                intent_entry("Feather", Intent::FeatherSelection),
                intent_entry("Grow", Intent::GrowSelection),
                intent_entry("Shrink", Intent::ShrinkSelection),
                Entry::Sub(
                    "Border".into(),
                    {
                        use gimp_engine::command::BorderStyle;
                        let style = |label: &str, v: BorderStyle| check_entry(label, move || model().border_style == v, move || dispatch(Intent::SetBorderStyle(v)));
                        vec![
                            style("Hard", BorderStyle::Hard),
                            style("Smooth", BorderStyle::Smooth),
                            style("Feathered", BorderStyle::Feathered),
                            Entry::Sep,
                            check_entry("Edge lock", || model().border_edge_lock, || dispatch(Intent::SetBorderEdgeLock(!model().border_edge_lock))),
                            Entry::Sep,
                            intent_entry("Border selection", Intent::BorderSelection),
                        ]
                    },
                ),
                intent_entry("Sharpen", Intent::SharpenSelection),
                intent_entry("Remove holes", Intent::RemoveHoles),
                Entry::Sub(
                    "Fill selection outline".into(),
                    vec![
                        entry("Foreground color", || fill_outline(0.0)),
                        entry("Background color", || fill_outline(1.0)),
                        entry("Pattern", || fill_outline(2.0)),
                    ],
                ),
                entry("Fill selection outline with last values", || fill_outline(color_value("fill-outline", "source", 0.0))),
                entry("Stroke selection with last values", stroke_selection),
                Entry::Sub("Rounded Rectangle".into(), vec![
                    menu_number("round", "radius", "Radius (%)", 50.0, (0.0, 100.0)),
                    menu_toggle("round", "concave", "Concave"),
                    entry("Round selection", || run_script(Script::RoundedSelection { radius: color_value("round", "radius", 50.0) as f32, concave: color_value("round", "concave", 0.0) > 0.0 })),
                ]),
                Entry::Sub("Distort".into(), distort_entries()),
                Entry::Sep,
                intent_entry("Float", Intent::FloatSelection),
                intent_entry("Copy and Float", Intent::CopyFloatSelection),
                intent_entry("Anchor floating selection", Intent::AnchorFloating),
                intent_entry("Cancel floating selection", Intent::CancelFloating),
                intent_entry("Floating selection to layer", Intent::FloatingToLayer),
                Entry::Sep,
                intent_entry("Save to Channel", Intent::SaveToChannel),
                entry("To Path", || dispatch(Intent::SelectionToPath(trace_options()))),
                Entry::Sub("To Path Options".into(), trace_entries()),
                entry("From Path", || {
                    if let Some(p) = model().paths.iter().find(|p| p.active) {
                        dispatch(Intent::PathToSelection(p.id, app_core::SelectionOp::Replace));
                    }
                }),
                Entry::Sep,
                check_entry("Toggle Quick Mask", || model().quick_mask, || dispatch(Intent::ToggleQuickMask)),
                Entry::Sub(
                    "Quick Mask Marks".into(),
                    vec![
                        check_entry("Masked areas", || !model().quick_mask_inverted, || dispatch(Intent::SetQuickMaskInverted(false))),
                        check_entry("Selected areas", || model().quick_mask_inverted, || dispatch(Intent::SetQuickMaskInverted(true))),
                        Entry::Sep,
                        entry("Color from foreground", || {
                            let [r, g, b] = model().foreground.map(|v| v as f32 / 255.0);
                            dispatch(Intent::SetQuickMaskColor(gimp_engine::Rgba { r, g, b, a: quick_mask_color().a }));
                        }),
                        Entry::Field("Opacity %", Rc::new(|| (quick_mask_color().a * 100.0).round() as f64), Rc::new(|v| dispatch(Intent::SetQuickMaskColor(gimp_engine::Rgba { a: v as f32 / 100.0, ..quick_mask_color() }))), (0.0, 100.0)),
                    ],
                ),
            ])),
        ("View", view_menu_entries().into_iter().chain(needs_doc(vec![
                view_action("Zoom in", ViewAction::Step { out: false }),
                view_action("Zoom out", ViewAction::Step { out: true }),
                view_action("Fit image", ViewAction::FitImage),
                view_action("Fill window", ViewAction::FillWindow),
                entry("Revert zoom", revert_zoom),
                view_action("Center image", ViewAction::Center),
                view_action("Zoom 100%", ViewAction::ActualSize),
                Entry::Sub(
                    "Zoom".into(),
                    [(16.0, "16:1 (1600%)"), (8.0, "8:1 (800%)"), (4.0, "4:1 (400%)"), (2.0, "2:1 (200%)"), (0.5, "1:2 (50%)"), (0.25, "1:4 (25%)"), (0.125, "1:8 (12.5%)"), (0.0625, "1:16 (6.25%)")]
                        .map(|(zoom, label)| view_action(label, ViewAction::ZoomTo(zoom)))
                        .into_iter()
                        // GIMP 的「Othe_r...」:直接輸入百分比(1:256 到 256:1)。
                        .chain([Entry::Sep, Entry::Field("Zoom %", Rc::new(|| (effective_vp().zoom / view_unit() * 100.0) as f64), Rc::new(|v| apply_view_action(ViewAction::ZoomTo(v as f32 / 100.0))), (0.390625, 25600.0))])
                        .collect(),
                ),
                entry("Zoom to selection", || {
                    // `view_zoom_selection`: the selection's bounds (the whole image without one) fill the view.
                    let (iw, ih) = session().image_size();
                    let r = model().selection_bounds.unwrap_or(gimp_engine::Rect::new(0, 0, iw, ih));
                    apply_view_action(ViewAction::ZoomToRect { from: (r.x as f32, r.y as f32), to: ((r.x + r.w as i32) as f32, (r.y + r.h as i32) as f32), out: false });
                }),
                Entry::Sep,
                check_entry("Show selection", || model().show_selection, || dispatch(Intent::ShowSelection(!model().show_selection))),
                check_entry("Show rulers", || global::<Chrome>().get().rulers, || global::<Chrome>().set(Chrome { rulers: !global::<Chrome>().get().rulers, ..global::<Chrome>().get() })),
                check_entry("Show menubar", || global::<Chrome>().get().menubar, || set_chrome(|c| c.menubar = !c.menubar)),
                check_entry("Show scrollbars", || global::<Chrome>().get().scrollbars, || set_chrome(|c| c.scrollbars = !c.scrollbars)),
                check_entry("Show statusbar", || global::<Chrome>().get().statusbar, || global::<Chrome>().set(Chrome { statusbar: !global::<Chrome>().get().statusbar, ..global::<Chrome>().get() })),
                Entry::Sep,
                check_entry("Show guides", || !model().hide_guides, || dispatch(Intent::ShowGuides(model().hide_guides))),
                check_entry("Show all", || model().show_all, || dispatch(Intent::ShowAll(!model().show_all))),
                check_entry("Show grid", || model().show_grid, || dispatch(Intent::ShowGrid(!model().show_grid))),
                check_entry("Snap to grid", || model().snap_to_grid, || dispatch(Intent::SnapToGrid(!model().snap_to_grid))),
                check_entry("Snap to canvas edges", || model().snap_to_canvas, || dispatch(Intent::SnapToCanvas(!model().snap_to_canvas))),
                check_entry("Snap to active path", || model().snap_to_path, || dispatch(Intent::SnapToPath(!model().snap_to_path))),
                check_entry("Snap to bounding boxes", || model().snap_to_bbox, || dispatch(Intent::SnapToBbox(!model().snap_to_bbox))),
                check_entry("Snap to equidistance", || model().snap_to_equidistance, || dispatch(Intent::SnapToEquidistance(!model().snap_to_equidistance))),
                check_entry("Snap to guides", || model().snap_to_guides, || dispatch(Intent::SnapToGuides(!model().snap_to_guides))),
                Entry::Sub("Theme".into(), vec![
                    check_entry("Light", || theme::mode() == theme::ThemeMode::Light, || set_theme(theme::ThemeMode::Light)),
                    check_entry("Dark", || theme::mode() == theme::ThemeMode::Dark, || set_theme(theme::ThemeMode::Dark)),
                    check_entry("Follow system", || theme::mode() == theme::ThemeMode::System, || set_theme(theme::ThemeMode::System)),
                    check_entry("Gray", || theme::mode() == theme::ThemeMode::Gray, || set_theme(theme::ThemeMode::Gray)),
                ]),
                Entry::Sub("Transparency".into(), {
                    let kinds = ["Light checks", "Mid-tone checks", "Dark checks", "White only", "Gray only", "Black only", "Custom checks…"];
                    let sizes = ["Small", "Medium", "Large"];
                    kinds
                        .iter()
                        .enumerate()
                        .map(|(i, k)| check_entry(k, move || global::<Checks>().get().0 == i, move || {
                            global::<Checks>().set(Checks(i, global::<Checks>().get().1));
                            // The custom colours are edited in Settings.
                            if i == 6 {
                                global::<SettingsOpen>().set(SettingsOpen(true));
                            }
                        }))
                        .chain([Entry::Sep])
                        .chain(sizes.iter().enumerate().map(|(i, s)| check_entry(s, move || global::<Checks>().get().1 == i, move || global::<Checks>().set(Checks(global::<Checks>().get().0, i)))))
                        .collect()
                }),
            ])
            .into_iter()
            .chain([
                Entry::Sep,
                entry("Monitor profile…", || pick_profile("Monitor profile", |_, p| set_display(|d| (d.monitor, d.system_monitor) = (Some(p), false)))),
                check_entry("Use the system monitor profile", || display_pref(|d| d.system_monitor), || set_display(|d| d.system_monitor = !d.system_monitor)),
                check_entry("Monitor profile: built-in sRGB", || display_pref(|d| d.monitor.is_none() && !d.system_monitor), || set_display(|d| (d.monitor, d.system_monitor) = (None, false))),
                entry("Soft-proof profile…", || {
                    pick_profile("Soft-proof profile", |_, p| match Session::check_simulation_profile(&p) {
                        Ok(()) => {
                            let sim = model().simulation;
                            dispatch(Intent::SetSimulation { profile: Some(p), intent: sim.intent, black_point_compensation: sim.black_point_compensation });
                            set_display(|d| d.soft_proof = true);
                        }
                        Err(e) => global::<FileStatus>().set(FileStatus(format!("Soft-proof profile: {e}"))),
                    })
                }),
                check_entry("Color-manage this view", || !display_pref(|d| d.unmanaged), || set_display(|d| d.unmanaged = !d.unmanaged)),
                check_entry("Soft-proofing", || display_pref(|d| d.soft_proof), || set_display(|d| d.soft_proof = !d.soft_proof)),
                check_entry("Mark out of gamut colors", || display_pref(|d| d.gamut_check), || set_display(|d| d.gamut_check = !d.gamut_check)),
                check_entry("Clip warning", || display_pref(|d| d.clip_warning), || set_display(|d| d.clip_warning = !d.clip_warning)),
                entry("Display intents…", || global::<DisplayOpen>().set(DisplayOpen(true))),
            ]))
            .collect()),
        ("Image", needs_doc(image_menu)),
        ("Layer", layer_menu_entries()),
        ("Colors", needs_doc(colors_entries())),
        ("Filters", needs_doc([entry("Repeat Last", repeat_last_filter), entry("Re-Show Last", reshow_last_filter), entry("Recently Used…", || global::<RecentFilters>().set(RecentFilters(FILTER_HISTORY.with_borrow(|h| h.iter().map(|f| f.label).collect())))), entry("Reset all Filters", reset_all_filters), Entry::Sep].into_iter().chain(filters_entries()).collect())),
        ("Window", window_entries().into_iter().chain([Entry::Sub("Tabs position".into(), ["Top", "Bottom"].into_iter().enumerate().map(|(i, name)| check_entry(name, move || tabs_at_bottom() == (i == 1), move || set_preference("tabs-position", &i.to_string()))).collect())]).collect()),
        ("Help", vec![
            entry("Search and run a command…", open_command_search),
            entry("About", || global::<AboutOpen>().set(AboutOpen(true))),
        ].into_iter().chain(help::entries()).collect()),
    ]
}

fn menu_bar() -> impl IntoElement {
    let title = |label: &'static str| {
        view().focusable(true).flex_row().items_center().px(px(MENU_ITEM_PX)).h(px(MENU_H)).hover(|s| s.bg(rgb(HOVER()))).child(text(move || label).text_color(rgb(TEXT())))
    };
    let mut bar = view()
        .flex_row()
        .items_center()
        .px(px(PAD))
        .h(px(MENU_H))
        .bg(rgb(PANEL()));
    for (name, entries) in menus() {
        bar = bar.child(native_dropdown(title(name), entries));
    }
    bar
}

/// The bar under the window: the running task or last message, the cursor position in the image, and the zoom.
fn status_bar() -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .px(px(PAD))
        .h(px(STATUS_H))
        .bg(rgb(PANEL()))
        .text_color(rgb(TEXT()))
        .child(
            text(move || match model().task {
                Some(t) if t.fraction < 0.0 => t.label,
                Some(t) => format!("{} {:.0}%", t.label, t.fraction * 100.0),
                None => match global::<FileStatus>().get().0 {
                    note if !note.is_empty() => note,
                    _ => OPEN_ERROR.get().cloned().or_else(|| model().message).or_else(|| model().tool_status.map(str::to_owned)).unwrap_or_default(),
                },
            })
            .text_color(rgb(MUTED()))
            .flex_1(),
        )
        .child(when(
            || global::<Loading>().get().count > 0 && model().task.is_none(),
            || {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(GAP))
                    .child(
                        nsh_base::progress()
                            .accessibility_label("Opening")
                            .indeterminate(|| true)
                            .w(px(120.0))
                            .track_style(|s| s.h(px(4.0)).bg(rgb(BTN())))
                            .indicator_style(|s| s.h(px(4.0)).bg(rgb(BTN_ON()))),
                    )
                    .child(chip(|| "Cancel".into(), || false, || {
                        let l = global::<Loading>().get_untracked();
                        global::<Loading>().set(Loading { cancelled: l.cancelled + 1, ..l });
                    }))
            },
        ))
        .child(when(
            move || model().task.is_some(),
            || {
                nsh_base::progress()
                    .accessibility_label("Background task")
                    .value(|| model().task.map_or(0.0, |t| t.fraction.max(0.0) * 100.0))
                    .indeterminate(|| model().task.is_some_and(|t| t.fraction < 0.0))
                    .w(px(120.0))
                    .track_style(|s| s.h(px(4.0)).bg(rgb(BTN())))
                    .indicator_style(|s| s.h(px(4.0)).bg(rgb(BTN_ON())))
            },
        ))
        .child(when(move || model().task.is_some(), || chip(|| "Cancel".into(), || false, || dispatch(Intent::CancelTask))))
        .child(view().w(px(120.0)).child(text(|| match global::<Hover>().get().0 {
            Some([x, y]) if !no_document() => {
                let (ix, iy) = effective_vp().screen_to_image(x, y);
                format!("{}, {} px", ix.floor() as i32, iy.floor() as i32)
            }
            _ => String::new(),
        })
        .text_color(rgb(TEXT()))))
        // GIMP 狀態列的軟打樣按鈕;打樣描述檔與色域警告仍在 View 選單。
        .child(when(|| !no_document(), || chip(|| "Soft-proof".into(), || display_pref(|d| d.soft_proof), || set_display(|d| d.soft_proof = !d.soft_proof))))
        .child(view().w(px(56.0)).child(text(|| if no_document() { String::new() } else { format!("{:.0}%", global::<ZoomPct>().get().0 / view_unit()) }).text_color(rgb(TEXT()))))
}

#[native_module("canvas/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

/// Rebuilds the window's content when the theme changes (the colours of the parts are read as they are built).
#[derive(Clone, Default, PartialEq)]
struct ThemeGen(u32);

fn apply_color_scheme() {
    set_color_scheme(if is_light() { nsh_core::platform::Appearance::Light } else { nsh_core::platform::Appearance::Dark });
}

fn set_theme(m: theme::ThemeMode) {
    if theme::mode() != m {
        theme::set_mode(m);
        apply_color_scheme();
        global::<ThemeGen>().set(ThemeGen(global::<ThemeGen>().get_untracked().0 + 1));
    }
}

#[component]
pub fn App() -> impl IntoElement {
    startup_mark("App entered");
    let system = nsh_core::element::locale_settings().languages.iter().next().map(|l| l.as_str().to_owned());
    app_core::i18n::init(prefs::get("language").as_deref(), system.as_deref().unwrap_or("en"));
    collect_messages();
    // NSH's own parts (menus, pop-ups) follow the app's theme (light by default, `CANVAS_THEME=dark`, see `theme::is_light`).
    apply_color_scheme();
    load_extra_folders();
    apply_preferences();
    seed_dialog_drafts();
    help::show_welcome_at_startup();
    open_later_launches();
    // Scroll bars that stay visible (the platform's indicator fades out, so the tool panel's options below the fold went unnoticed).
    {
        let mut look = nsh_base::ScrollbarLook::default();
        look.class = Some("w-2".into());
        look.thumb_class = Some("rounded-full bg-neutral-400/70".into());
        let mut bars = nsh_base::ScrollbarTheme::default();
        bars.mode = nsh_base::ScrollbarMode::Always;
        bars.vertical = Some(look);
        nsh_base::set_scrollbar_theme(Some(bars));
    }
    // Following the system: look at it every few seconds (a registry read, a few ms).
    set_interval(Duration::from_secs(3), || {
        if theme::refresh_system() {
            apply_color_scheme();
            global::<ThemeGen>().set(ThemeGen(global::<ThemeGen>().get_untracked().0 + 1));
        }
    });
    let initial = std::mem::take(&mut *INITIAL_OPEN.lock().unwrap());
    if !initial.is_empty() {
        spawn_detached(open_paths(initial));
    }
    restore_layout();
    let scenario_mode = std::env::var_os("CANVAS_SCENARIO").is_some();
    let scenario: Rc<RefCell<Option<Scenario>>> = Rc::new(RefCell::new(scenario_mode.then(|| Scenario::new(&session()))));
    let start: Rc<Cell<Option<Instant>>> = Rc::default();

    // UI tick: drain engine events, publish the model, drive the scripted scenario.
    {
        let (scenario, start) = (scenario.clone(), start.clone());
        set_interval(Duration::from_millis(8), move || {
            flush_move();
            refresh_model();
            let Some(t0) = start.get() else { return };
            let mut guard = scenario.borrow_mut();
            let Some(sc) = guard.as_mut() else { return };
            let t = t0.elapsed().as_secs_f32();
            if t > sc.duration {
                let report = session().report("NSH front-end (GPU view on render thread, TileWorker)");
                println!("{report}");
                let _ = std::fs::write("bench-nsh-app.txt", &report);
                std::process::exit(0);
            }
            sc.run_due(t, &session());
            let size = global::<ViewSize>().get();
            store_vp(sc.viewport(t, &session(), (size.0, size.1)));
            refresh_model();
        });
    }
    let on_ready = start.clone();

    app_window()
        .id("main")
        .attributes({
            let mut a = nsh_core::desktop::WindowAttributes::default();
            a.close_on_press = Some(false);
            a
        })
        .on_close_press(|_| request_close())
        .content(move || {
        keep_window();
        let on_ready = on_ready.clone();
        each(|| vec![global::<ThemeGen>().get().0], |g: &u32| *g, move |_g, _i| {
        let on_ready = on_ready.clone();

        let labels: Rc<HashMap<String, String>> = Rc::new(session().tools().into_iter().map(|t| (t.id.0.clone(), t.label.clone())).collect());

        // NSH's `toolbar`: one stop of Tab, the arrow keys move between the tools.
        let rail = { let labels = labels.clone(); move || {
        let rail = nsh_base::toolbar().axis(Axis::Vertical).accessibility_label("Tools");
        // 高度不夠放一欄時排成兩欄,由左到右再換列。
        let rail = if two_columns() { rail.flex_row().flex_wrap().content_start().px(px(GAP)) } else { rail.flex_col().items_center() };
        let mut rail = rail.gap(px(GAP)).py(px(PAD)).w(px(rail_width())).bg(rgb(PANEL()));
        // GIMP 的 Wilber 區在工具箱最上方。
        rail = rail.child(mascot());
        for g in 0..tool_groups().len() {
            rail = rail.child(rail_button(g, &labels));
        }

        rail = rail.child(button().size(px(HIT)).items_center().justify_center()
            .bg(|| rgb(if global::<Hand>().get().0 { BTN_ON() } else { PANEL() }))
            .child(icon_fg("hand", icon_size(), || global::<Hand>().get().0))
            .tooltip(hint(|| "Pan".into()))
            .on_press(|| {
                global::<Drag>().set(Drag(None));
                let hand = !global::<Hand>().get().0;
                if hand {
                    // Drop what the previous tool holds (stroke, rubber band, pending transform).
                    session().tool_key(&app_core::tool::KeyEvent { key: app_core::tool::Key::Escape, mods: Default::default(), pressed: true });
                    refresh_model();
                }
                global::<Hand>().set(Hand(hand));
            }));
        if prefs::get("toolbox-colors").is_none_or(|v| v == "true") {
            rail = rail.child(toolbox_colors());
        }
        rail = rail.child(toolbox_image());
        rail
        } };

        let side = view()
            .flex_col()
            .size_full()
            .bg(rgb(PANEL()))
            .child(when(|| global::<Chrome>().get().tool_options, {
                let labels = labels.clone();
                move || tool_panel(labels.clone())
            }))
            .child(when(|| global::<Chrome>().get().tool_options && global::<Chrome>().get().layers && !folded(2), split_handle))
            .child(when(|| global::<Chrome>().get().layers, || {
                view()
                    .flex_1()
                    .flex_col()
                    .min_h(|| px(match () {
                        // 收合時至少留住標頭,下方面板再多也不會把它擠掉。
                        _ if folded(2) => PANEL_H,
                        _ => LAYERS_MIN,
                    }))
                    .child(section_header("Layers", 2))
                    .child(view().flex_1().flex_col().min_h(px(0.0)).child(when(|| !folded(2), layers_panel)))
            }))
            // 下方的面板合在一個捲動區:只佔需要的高度,放不下時在裡面捲動。
            .child(scroll().flex_shrink_1().min_h(px(0.0)).child(
                each(|| vec![panel_order()], |o: &Vec<u32>| o.clone(), |order, _| {
                    order.get_untracked().into_iter().fold(view().flex_col(), |column, bit| column.child(side_section(bit)))
                }),
            ));

        let canvas = view()
            .flex_1()
            .bg(rgb(BG()))
            .focusable(true)
            .label("Canvas")
            .on_key_down(|e: &nsh_core::KeyEvent| handle_key(e, true))
            .can_drop(canvas_accepts)
            .on_drop(|e: &nsh_core::DragEvent| drop_on_canvas(&e.value))
            .on_file_drop(|e: &nsh_core::element::FileDropEvent| drop_files(&e.uris, true))
            .on_key_up(|e: &nsh_core::KeyEvent| handle_key_up(e))
            .child(
                gpu_view()
                    .renderer(CanvasRenderer::new)
                    .flex_1()
                    .prop("vp", move || match global::<Vp>().get().0 {
                        Some([z, x, y]) => serde_json::json!([z, x, y]),
                        None => JsonValue::Null,
                    })
                    .prop("serial", move || serde_json::json!(model().serial))
                    // 換文件(分頁新增、切換、關閉)與顯示設定(螢幕與軟校樣的色彩管理)都不改變 `Model`,
                    // 但畫面要重畫:否則畫布停在舊內容,直到下一次互動。
                    .prop("view", || {
                        let (turn, show) = (global::<Turn>().get().0, global::<ViewShow>().get());
                        let layer = active_layer().filter(|_| show.layer_boundary).map(|l| (l.offset.x, l.offset.y, l.size.w, l.size.h));
                        let flag = |b: bool| if b { 1.0 } else { 0.0 };
                        let mut v = vec![Some(turn.angle), Some(flag(turn.flip_h)), Some(flag(turn.flip_v)), Some(flag(show.canvas_boundary))];
                        v.extend(match layer {
                            Some((x, y, w, h)) => [Some(x as f32), Some(y as f32), Some(w as f32), Some(h as f32)],
                            None => [None; 4],
                        });
                        v.extend(show.padding.map_or([None; 3], |c| c.map(Some)));
                        v.push(Some(flag(show.mute && app_core::paintable::guard(&model()).is_some())));
                        // 換圖層、鎖定或遮罩編輯改變加暗的範圍:值要跟著變,畫布才重畫。
                        let target = app_core::paintable::target(&model(), session().image_size());
                        v.extend(target.map_or([None; 4], |t| t.map(|c| Some(c as f32))));
                        serde_json::json!(v)
                    })
                    .prop("filter", || {
                        let v = global::<ViewShow>().get();
                        serde_json::json!([v.filters, v.gamma, v.contrast, v.exposure])
                    })
                    .prop("checks", || {
                        let (c, k) = (global::<Checks>().get(), check_rgb(global::<CheckColors>().get().0));
                        serde_json::json!([c.0, c.1, k[0][0], k[0][1], k[0][2], k[1][0], k[1][1], k[1][2]])
                    })
                    .prop("redraw", move || serde_json::json!([global::<Tabs>().get().1, global::<Tabs>().get().0.len(), global::<DisplayRev>().get().0]))
                    .prop("scenario", move || JsonValue::Bool(scenario_mode))
                    .prop("brush_cursor", || {
                        let m = model();
                        let _ = global::<ShortcutGen>().get();
                        if m.has_brush && !global::<Hand>().get().0 && prefs::get("brush-outline").is_none_or(|v| v != "false") {
                            if let Some([x, y]) = global::<Hover>().get().0 {
                                let zoom = if m.brush_lock_to_view { 1.0 } else { effective_vp().zoom };
                                return serde_json::json!([x, y, m.brush_size * zoom * 0.5]);
                            }
                        }
                        JsonValue::Null
                    })
                    .prop("rubber", move || match global::<Rubber>().get().0 {
                        Some(r) => serde_json::json!(r),
                        None => JsonValue::Null,
                    })
                    .prop("grid", move || {
                        let m = model();
                        if !m.show_grid {
                            return JsonValue::Null;
                        }
                        let (g, style) = (m.grid, m.grid.style);
                        let k = match style {
                            gimp_engine::GridStyle::Intersections => 0.0,
                            gimp_engine::GridStyle::Dots => 1.0,
                            gimp_engine::GridStyle::Solid => 2.0,
                            gimp_engine::GridStyle::OnOffDash => 3.0,
                            gimp_engine::GridStyle::DoubleDash => 4.0,
                        };
                        let rgb = |[r, g, b]: [u8; 3]| u32::from_be_bytes([0, r, g, b]);
                        serde_json::json!([k, g.xspacing, g.yspacing, g.xoffset, g.yoffset, rgb(g.color), rgb(g.bgcolor)])
                    })
                    .prop("guides", move || {
                        let g = global::<Guides>().get();
                        serde_json::json!([g.lines, g.handles, g.shade, g.fills, g.caret, g.ant_shift, g.mesh])
                    })
                    .on_layout(|bounds: &Bounds<Points>| global::<ViewSize>().set(ViewSize(bounds.size.width.0, bounds.size.height.0)))
                    .on_native_event(move |e: &NativeEvent| match &*e.name {
                        "hud" => {
                            if let Some(t) = e.data.get("text").and_then(JsonValue::as_str) {
                                global::<Hud>().set(Hud(t.to_owned()));
                            }
                            if let Some(z) = e.data.get("zoom").and_then(JsonValue::as_f64) {
                                global::<ZoomPct>().set(ZoomPct(z as f32));
                            }
                        }
                        "ready" => {
                            if on_ready.get().is_none() {
                                on_ready.set(Some(Instant::now()));
                                startup_mark("first canvas ready event");
                            }
                        }
                        _ => {}
                    })
                    .on_wheel(|e: &WheelEvent| {
                        // NSH counts scrolling right and down as positive; a mouse notch is 3 lines or 48 points.
                        let (delta, precise) = match e.delta {
                            WheelDelta::Points(p) => ((p.x.0, p.y.0), true),
                            WheelDelta::Lines(l) => ((l.x, l.y), false),
                        };
                        let mut v = effective_vp();
                        let size = global::<ViewSize>().get_untracked();
                        match wheel_action(delta, precise, e.modifiers.ctrl, e.modifiers.shift, e.modifiers.alt, (size.0, size.1)) {
                            WheelAction::Size(by) => return step_size(Some(by)),
                            WheelAction::Opacity(by) => return step_opacity(by),
                            WheelAction::Zoom(factor) => {
                                let (x, y) = unturned(e.position.x.0, e.position.y.0);
                                v.zoom_at(x, y, factor);
                            }
                            WheelAction::Pan(x, y) => {
                                // Screen directions, also when the view is rotated or flipped.
                                let (from, to) = (unturned(0.0, 0.0), unturned(x, y));
                                v.pan_by(to.0 - from.0, to.1 - from.1);
                            }
                        }
                        store_user_vp(v);
                    })
                    .on_mouse_move(|e: &MouseEvent| {
                        global::<Hover>().set(Hover(Some(unturned(e.position.x.0, e.position.y.0).into())));
                        global::<SourcePick>().set(SourcePick(e.modifiers.ctrl));
                        // In pan mode the touch events own the drag; the mouse only pans with the right button.
                        if global::<Hand>().get().0 && e.pressed_button != Some(MouseButton::Right) { return; }
                        let drag = global::<Drag>();
                        let space = global::<Panning>().get_untracked().0;
                        if e.pressed_button.is_none() && !space {
                            DRAG_FROM.set(None);
                        }
                        // With the button down the touch events pan.
                        if space && e.pressed_button == Some(MouseButton::Left) { return; }
                        match e.pressed_button {
                            None if space => view_drag(e, e.modifiers.ctrl, e.modifiers.shift),
                            // Alt + right drag sizes the brush (`GIMP_MODIFIER_ACTION_BRUSH_PIXEL_SIZE`).
                            Some(MouseButton::Right) if e.modifiers.alt => size_drag(e),
                            Some(MouseButton::Right) => view_drag(e, false, false),
                            Some(MouseButton::Middle) if !e.modifiers.alt => {
                                let action = pref_index("middle-action", 0);
                                view_drag(e, e.modifiers.ctrl || action == 1, e.modifiers.shift || action == 2);
                            }
                            // Every tool takes its input from the touch events (`tool_touch`); the mouse only pans and hovers.
                            button => {
                                drag.set(Drag(None));
                                if button.is_none() {
                                    tool_hover(e);
                                }
                            }
                        }
                    })
                    .on_mouse_leave(|_: &MouseEvent| global::<Hover>().set(Hover(None)))
                    // A right click (no drag) drops the Text tool's pending frame, like Escape.
                    .on_mouse_up(|e: &MouseEvent| {
                        if matches!(e.button, Some(MouseButton::Right | MouseButton::Middle)) {
                            DRAG_FROM.set(None);
                            global::<Drag>().set(Drag(None));
                        }
                        if e.button == Some(MouseButton::Middle) && e.modifiers.alt && !no_document() {
                            let (x, y) = unturned(e.position.x.0, e.position.y.0);
                            let (x, y) = effective_vp().screen_to_image(x, y);
                            session().pick_layer_at((x.floor() as i32, y.floor() as i32));
                            refresh_model();
                        }
                    })
                    // A right click (pressed and released within the press slop, so a shaky click still counts):
                    // cancels the pending text frame, else opens the image menu.
                    .on_aux_click(|e: &nsh_core::AuxClickEvent| {
                        if e.button != nsh_core::AuxClickButton::Right {
                            return;
                        }
                        if session().text_pending() {
                            session().tool_key(&app_core::tool::KeyEvent { key: app_core::tool::Key::Escape, mods: Default::default(), pressed: true });
                            refresh_model();
                        } else {
                            nsh_core::element::desktop::popup_menu(image_popup());
                        }
                    })
                    // The I-beam over the text box (the active text layer's, or the pending frame).
                    .cursor(|| {
                        use nsh_core::Cursor;
                        if global::<AdjustPick>().get().0.is_some() {
                            return Cursor::Crosshair;
                        }
                        if unpaintable_under_pointer() {
                            return Cursor::NotAllowed;
                        }
                        if global::<Hover>().get().0.is_some() && model().tool_id.as_ref().is_some_and(|t| t.0 == iscissors::ISCISSORS) && session().tool_cursor() == app_core::tool::CursorHint::Move {
                            return Cursor::Move;
                        }
                        // On a handle of the box: the arrows of that side, a hand on the centre (moves the box).
                        if let (Some([x, y]), Some(l)) = (global::<Hover>().get().0, active_layer().filter(|l| l.text.is_some() && !session().text_pending())) {
                            if model().tool_id.as_ref().is_some_and(|t| t.0 == text_tool::TEXT) {
                                let vp = effective_vp();
                                let rect = (l.offset.x as f32, l.offset.y as f32, (l.offset.x + l.size.w as i32) as f32, (l.offset.y + l.size.h as i32) as f32);
                                use text_tool::BoxHandle::*;
                                match text_tool::handle_at(rect, vp.screen_to_image(x, y), text_tool::handle_size(1.0 / vp.zoom.max(1e-4))) {
                                    Some(NW | SE) => return Cursor::NwseResize,
                                    Some(NE | SW) => return Cursor::NeswResize,
                                    Some(N | S) => return Cursor::NsResize,
                                    Some(W | E) => return Cursor::EwResize,
                                    Some(Center) => return Cursor::Grab,
                                    None => {}
                                }
                            }
                        }
                        match (global::<Hover>().get().0, text_box_on_screen()) {
                            (Some([x, y]), Some((l, t, w, h, _))) if x >= l && y >= t && x < l + w && y < t + h => Cursor::Text,
                            _ => Cursor::Auto,
                        }
                    })
                    .test_id("image-canvas")
                    .on_touch(|e: &nsh_core::TouchEvent| tool_touch(e)),
            )
            .child(when(trace_on, || {
                text(move || global::<Hud>().get().0).text_color(rgb(ON_ACCENT())).absolute().top_2().left_2()
            }))
            .child(text_field())
            .child(tool_cursor_badge())
            .child(text_quick_bar())
            .child(pending_bar())
            .child(preedit_view());

        let document = view()
            .flex_1()
            .flex_col()
            .child(when(
                || global::<Chrome>().get().rulers,
                || {
                    // The corner holds the Quick Mask toggle (GIMP puts it at the bottom left; Shift+Q does the same).
                    let toggle = button()
                        .accessibility_label("Quick Mask").tooltip(hint(|| "Quick Mask".into()))
                        .w(px(RULER))
                        .h(px(RULER))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .bg(move || rgb(if model().quick_mask { BTN_ON() } else { PANEL() }))
                        .on_press(|| dispatch(Intent::ToggleQuickMask))
                        .child(icon_fg("quickmask", 14.0, || model().quick_mask));
                    view().flex_row().child(toggle).child(ruler(gimp_engine::Orientation::Horizontal))
                },
            ))
            .child(
                view()
                    .flex_1()
                    .flex_row()
                    .child(when(|| global::<Chrome>().get().rulers, || ruler(gimp_engine::Orientation::Vertical)))
                    .child(canvas)
                    .child(when(|| global::<Chrome>().get().scrollbars, || scrollbar(false))),
            )
            .child(when(|| global::<Chrome>().get().scrollbars, || scrollbar(true)));

        view()
            .flex_1()
            .flex_col()
            .focusable(true)
            .on_key_down(|e: &nsh_core::KeyEvent| handle_key(e, false))
            .on_file_drop(|e: &nsh_core::element::FileDropEvent| drop_files(&e.uris, false))
            .on_key_up(|e: &nsh_core::KeyEvent| handle_key_up(e))
            .bg(rgb(BG()))
            .child(when(|| global::<Chrome>().get().menubar, || view().flex_col().child(menu_bar()).child(hairline())))
            .child(
                view()
                    .flex_1()
                    .flex_row()
                    .child(when(|| docks_shown() && global::<Chrome>().get().toolbox, { move || { let rail = rail.clone(); view().flex_row()
                        .on_layout(|bounds: &Bounds<Points>| {
                            let h = RailHeight(bounds.size.height.0);
                            if global::<RailHeight>().get_untracked() != h {
                                global::<RailHeight>().set(h);
                            }
                        })
                        .child(scroll().w(|| px(rail_width())).h_full().bg(rgb(PANEL())).child(view().child(each(|| vec![(global::<ToolboxRev>().get().0, two_columns())], |r| *r, move |_: ReadSignal<(u64, bool)>, _: ReadSignal<usize>| rail())))).child(view().w(px(1.0)).bg(rgb(BORDER()))) } }))
                    // The right-hand column is NSH's `resizable`: its handle is the hairline and is dragged to widen it.
                    .child(
                        nsh_base::h_resizable()
                            .handle_accessibility_label("Side column width")
                            .flex_1()
                            .handle_style(|s| s.bg(rgb(BORDER())))
                            .child(nsh_base::resizable_panel().child(
                                view()
                                    .size_full()
                                    .flex_col()
                                    .child(when(|| !tabs_at_bottom(), doc_tab))
                                    // The rulers and the canvas belong to a document's tab: without one there is no such block.
                                    .child(when(|| !no_document(), move || document.clone()))
                                    .child(when(no_document, empty_state))
                                    .child(when(tabs_at_bottom, doc_tab)),
                            ))
                            .child(when(
                                || docks_shown() && { let c = global::<Chrome>().get(); c.tool_options || c.layers || c.histogram || c.undo_history || c.navigation || c.images || c.pointer || c.sample_points || c.selection_editor || c.colormap || c.brushes || c.channels || c.paths || c.gradients || c.palettes || c.patterns || c.fonts || c.presets || c.dynamics || c.mypaint_brushes || c.document_history || c.buffers || c.templates || c.error_console || c.dashboard || c.device_status },
                                move || {
                                    nsh_base::resizable_panel()
                                        .size(px(global::<SideWidth>().get_untracked().0))
                                        .size_range(px(SIDE_MIN_W)..px(SIDE_MAX_W))
                                        .on_resize(|w: &Points| {
                                            SIDE_WIDTH_SEEN.store(w.0.to_bits(), std::sync::atomic::Ordering::Relaxed);
                                            global::<SideWidth>().set(SideWidth(w.0))
                                        })
                                        .child(side.clone())
                                },
                            )),
                    ),
            )
            .child(when(|| global::<Chrome>().get().statusbar, || view().flex_col().child(hairline()).child(status_bar())))
            .child(close_dialog())
            .child(about_dialog())
            .child(help::dialogs())
            .child(gallery_dialog())
            .child(settings_dialog())
            .child(properties_dialog())
            .child(new_layer_dialog())
            .child(merge_dialog())
            .child(print_size_dialog())
            .child(editors::dialogs())
            .child(preferences_dialog())
            .child(custom_color_dialog())
            .child(command_search_dialog())
            .child(recent_dialog())
            .child(recent_filters_dialog())
            .child(layer_sets_dialog())
            .child(toolbox_dialog())
            .child(clear_history_dialog())
            .child(turn_dialog())
            .child(layer_switch_popup())
            .child(offset_dialog())
            .child(path_mask_dialog())
            .child(import_dialog())
            .child(mismatch_dialog())
            .child(form_dialog())
            .child(metadata_dialog())
            .child(playback_dialog())
        .child(palette_import_dialog())
            .child(profile_dialog())
            .child(buffers_dialog())
            .child(shortcuts_dialog())
            .child(convert_dialog())
            .child(display_dialog())
            .child(curves_dialog())
            .child(response_curve_dialog())
            .child(adjust_dialog())
            // 在濾鏡對話框之後,Presets > Save… 的命名框才蓋得住它。
            .child(name_dialog())
            .child(export_dialog())
            .child(print_dialog())
            .child(new_dialog())
        })
    })
}
