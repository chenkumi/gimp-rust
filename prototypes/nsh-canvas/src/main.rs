//! 直接以本機原生後端執行(`cargo run`)。

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

fn main() -> impl std::process::Termination {
    nsh_canvas::start_timing();
    env_logger::init();
    // The user's palettes (GIMP keeps them in its configuration folder).
    if let Some(base) = std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CONFIG_HOME")) {
        let dir = std::path::PathBuf::from(base).join("gimp-rust");
        nsh_canvas::set_user_brush_dir(dir.join("brushes"));
        app_core::resources::set_user_palette_dir(dir.join("palettes"));
        app_core::resources::set_user_gradient_dir(dir.join("gradients"));
        app_core::resources::set_user_pattern_dir(dir.join("patterns"));
        app_core::recent::set_recent_file(dir.join("recent"));
        app_core::color_history::set_file(dir.join("color-history"));
        app_core::prefs::set_prefs_file(dir.join("preferences"));
        app_core::templates::set_templates_file(dir.join("templates"));
        app_core::tool_presets::set_presets_file(dir.join("tool-presets"));
        app_core::filter_presets::set_file(dir.join("filter-presets"));
        app_core::dynamics_files::set_dir(dir.join("dynamics"));
        app_core::mypaint_brushes::set_user_dir(dir.join("mypaint-brushes"));
        if let Err(e) = app_core::load_plugins(&dir.join("plug-ins")) {
            eprintln!("cannot load plug-ins: {e}");
        }
    }
    app_core::apply_thread_preference();
    nsh_canvas::migrate_shortcuts();
    nsh_canvas::session();
    nsh_canvas::startup_mark("workspace ready");
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<nsh_canvas::App>()),
        platform::AppOptions {
            title: "NSH canvas prototype".to_owned(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            app_id: "dev.gimp-rust.nsh-canvas".to_owned(),
            size: (1280, 800),
            // 第二次啟動把檔案交給執行中的程式。基準與腳本情境要各自獨立執行。
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            single_instance: !std::env::args().any(|a| a == "--new-instance") && std::env::var_os("CANVAS_BENCH").is_none() && std::env::var_os("CANVAS_SCENARIO").is_none(),
            ..Default::default()
        },
    )
}
