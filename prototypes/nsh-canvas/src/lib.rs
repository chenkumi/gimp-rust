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

mod drafts;
mod chrome;
mod toolbox;
mod tabs;
mod view;
mod sync;
mod input;
mod color;
mod tool_panel;
mod widgets;
mod brush_ui;
mod canvas_bars;
mod layers;
mod docks;
mod export;
mod files;
mod dialogs;
mod shortcuts;
mod preferences;
mod image_dialogs;
mod adjust;
mod new_image;
mod consoles;
mod filter_entries;
mod filter_menus;
mod menus;
mod options;
mod kit;
use kit::size_field;
pub use drafts::*;
use chrome::*;
use toolbox::*;
use tabs::*;
use view::*;
pub use sync::*;
pub use shortcuts::migrate_shortcuts;
use input::*;
use color::*;
use tool_panel::*;
use widgets::*;
use brush_ui::*;
use canvas_bars::*;
use layers::*;
use docks::*;
use export::*;
use files::*;
use dialogs::*;
use shortcuts::*;
use preferences::*;
use image_dialogs::*;
use adjust::*;
use new_image::*;
use consoles::*;
use filter_entries::*;
use filter_menus::*;
use menus::*;
use options::*;
// 兩個 glob(NSH 的 prelude 與子模組)都有 `overlay`,指定用自家的那個。
use image_dialogs::overlay;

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
use nsh_base::{ColorChannel, ColorPickerEvent, ColorSpace, button, color_area, color_field, color_picker as color_picker_widget, color_slider};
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

/// The value of `--new`: `WxH@PPI:unit:bg`, `bg` is `white` or `transparent`.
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
    kit::apply_tokens();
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
    // The Dashboard's log, one row a second while recording.
    set_interval(Duration::from_secs(1), consoles::record_sample);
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
                        if m.has_brush && !global::<Hand>().get().0 && prefs::get("brush-outline").is_none_or(|v| v != "false")
                            && let Some([x, y]) = global::<Hover>().get().0 {
                                let zoom = if m.brush_lock_to_view { 1.0 } else { effective_vp().zoom };
                                return serde_json::json!([x, y, m.brush_size * zoom * 0.5]);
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
                        "ready" if on_ready.get().is_none() => {
                                on_ready.set(Some(Instant::now()));
                                startup_mark("first canvas ready event");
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
                            drop(nsh_core::element::desktop::popup_menu(image_popup()));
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
                        if let (Some([x, y]), Some(l)) = (global::<Hover>().get().0, active_layer().filter(|l| l.text.is_some() && !session().text_pending()))
                            && model().tool_id.as_ref().is_some_and(|t| t.0 == text_tool::TEXT) {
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
                        nsh_ui::resizable_panel_group()
                            .handle_accessibility_label("Side column width")
                            .app_class(Some("flex-1".into()))
                            .child(nsh_ui::resizable_panel().child(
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
                                    nsh_ui::resizable_panel()
                                        .preferred_size(Some(px(global::<SideWidth>().get_untracked().0)))
                                        .min_size(px(SIDE_MIN_W))
                                        .max_size(Some(px(SIDE_MAX_W)))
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
            // 在顏色、命名等對話框之前,它們才蓋得住它。
            .child(options_dialog())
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
