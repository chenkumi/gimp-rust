//! 偏好設定。

use super::*;

/// Edit > Preferences is showing.
#[derive(Clone, Default, PartialEq)]
pub(super) struct PrefsOpen(pub(super) bool);

pub(super) const THEMES: [(&str, theme::ThemeMode); 4] = [("Light", theme::ThemeMode::Light), ("Dark", theme::ThemeMode::Dark), ("Follow system", theme::ThemeMode::System), ("Gray", theme::ThemeMode::Gray)];

/// Preferences > Display > Icon size 的工具圖示邊長。
pub(super) fn icon_size() -> f32 {
    let _ = global::<ShortcutGen>().get();
    [18.0, ICON, 26.0, 30.0][pref_index("icon-size", 1).min(3)]
}
pub(super) const CHECK_KINDS: [&str; 7] = ["Light checks", "Mid-tone checks", "Dark checks", "White only", "Gray only", "Black only", "Custom checks"];
pub(super) const CHECK_SIZES: [&str; 3] = ["Small", "Medium", "Large"];

/// The custom colour being asked for: 1 grid colour, 2 grid background, 3 padding colour; 0 = none.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ColorAsk(pub(super) u8);

pub(super) fn custom_color_dialog() -> impl IntoElement {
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
pub(super) fn folder_pref(key: &str) -> Option<std::path::PathBuf> {
    prefs::get(key).filter(|v| !v.trim().is_empty()).map(|v| v.trim().into())
}

pub(super) fn apply_preferences() {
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

pub(super) const TEXT_SIZES: [(&str, f32); 4] = [("90%", 0.9), ("100%", 1.0), ("115%", 1.15), ("125%", 1.25)];

/// Preferences > Folders: the extra resource folders are read once, at start.
pub(super) fn load_extra_folders() {
    let (palettes, gradients, patterns) = (folder_pref("folder-palettes"), folder_pref("folder-gradients"), folder_pref("folder-patterns"));
    app_core::resources::set_extra_dirs(palettes.as_deref(), gradients.as_deref(), patterns.as_deref());
}

pub(super) fn folder_preferences() -> impl IntoElement {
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

/// 外掛清單畫面的狀態:重讀資料夾的次數,與上次操作的錯誤。
#[derive(Clone, Default, PartialEq)]
pub(super) struct PluginList {
    pub(super) reads: u32,
    pub(super) error: String,
}

fn plugins_changed(result: gimp_engine::Result<()>) {
    let error = result.err().map(|e| e.to_string()).unwrap_or_default();
    global::<PluginList>().update(|l| {
        l.reads += 1;
        l.error = error;
    });
}

fn install_plugin() {
    spawn_detached(async move {
        let picked = FileDialog::new()
            .title(tr("Install plug-in"))
            .button_label(tr("Install"))
            .filter(FileFilter::new(tr("Plug-in package"), ["zip"]))
            .open_files()
            .await;
        match picked {
            Ok(paths) => {
                for path in paths {
                    plugins_changed(app_core::plugins::install(&path).map(|_| ()));
                }
            }
            Err(e) => global::<PluginList>().update(|l| l.error = e.to_string()),
        }
    });
}

/// 一個裝好的套件:名稱與版本、作者與授權、替換型的啟用勾選,以及移除。
fn plugin_row(package: app_core::plugins::PluginPackage) -> impl IntoElement {
    let app_core::plugins::PluginPackage { id, version, author, license, label, replaces, .. } = package;
    let heading = format!("{label} {version}");
    let by = format!("{author} · {license}");
    let removed = id.clone();
    view()
        .flex_col()
        .gap(px(GAP))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(GAP))
                .child(view().flex_1().flex_col().child(text(move || heading.clone())).child(text(move || by.clone()).text_color(rgb(MUTED()))))
                .child(chip(|| "Remove".into(), || false, move || plugins_changed(app_core::plugins::remove(&removed)))),
        )
        .children(replaces.map(|name| {
            let (key, own) = (name.clone(), id.clone());
            let on = move || {
                let _ = global::<ShortcutGen>().get();
                app_core::plugins::chosen(&key).as_deref() == Some(&own)
            };
            let checked = on.clone();
            check_box(|| "Use instead of the built-in filter".into(), checked, move || {
                app_core::plugins::choose(&name, (!on()).then_some(id.as_str()));
                global::<ShortcutGen>().update(|g| g.0 += 1);
            })
        }))
}

pub(super) fn plugin_preferences() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(view().flex_row().child(chip(|| "Install…".into(), || false, install_plugin)))
        .child(each(
            || {
                let _ = global::<PluginList>().get();
                app_core::plugins::installed()
            },
            |p: &app_core::plugins::PluginPackage| (p.id.clone(), p.version.clone()),
            |p: ReadSignal<app_core::plugins::PluginPackage>, _: ReadSignal<usize>| plugin_row(p.get()),
        ))
        .child(text(|| global::<PluginList>().get().error).text_color(rgb(MUTED())))
        .child(text(|| "Restart to apply").text_color(rgb(MUTED())))
}

/// Preferences > Color Management: what happens to an embedded profile, and the conversion defaults.
pub(super) fn color_preferences() -> impl IntoElement {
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
pub(super) fn set_dialog_default(key: &'static str, value: &str) {
    set_preference(key, value);
    global::<NewLayerDraft>().set(NewLayerDraft::default());
    global::<MergeDraft>().set(MergeDraft::default());
    seed_dialog_drafts();
    if key == "default-select-radius" && !no_document() {
        dispatch(Intent::SetSelectRadius(pref_value(key, 5.0) as u32));
    }
}

/// 選單表單型的對話框(索引色、圖層遮罩)把 Dialog Defaults 的值放進它們的草稿。
pub(super) fn seed_dialog_drafts() {
    set_color_value("indexed", "colors", pref_value("default-indexed-colors", 256.0));
    set_color_value("indexed", "dither", pref_index("default-indexed-dither", 0) as f64);
    global::<InvertMask>().set(InvertMask(prefs::get("default-mask-invert").is_some_and(|v| v == "true")));
}

pub(super) fn dialog_preferences() -> impl IntoElement {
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

pub(super) fn toolbox_preferences() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(pref_switch("Use tool groups", "toolbox-groups", true))
        .child(pref_switch("Show foreground and background color", "toolbox-colors", true))
        .child(pref_switch("Show active image", "toolbox-image", false))
        .child(pref_switch("Show mascot", "toolbox-mascot", false))
}

/// 工具列的吉祥物:本專案自己畫的小水滴(GIMP 放的是 Wilber,不沿用)。
pub(super) fn mascot() -> impl IntoElement {
    const DROP: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><path d="M24 4C24 4 9 22 9 31a15 13 0 0 0 30 0C39 22 24 4 24 4Z" fill="#4f9be8"/><circle cx="18" cy="29" r="4" fill="#fff"/><circle cx="30" cy="29" r="4" fill="#fff"/><circle cx="19" cy="30" r="2" fill="#1d2127"/><circle cx="29" cy="30" r="2" fill="#1d2127"/><path d="M19 37q5 4 10 0" fill="none" stroke="#1d2127" stroke-width="2" stroke-linecap="round"/></svg>"##;
    when(|| {
        let _ = global::<ShortcutGen>().get();
        prefs::get("toolbox-mascot").is_some_and(|v| v == "true")
    }, || svg(ImageSrc::svg_markup(DROP)).w(px(RAIL_W - GAP)).h(px(RAIL_W - GAP)))
}

/// 指標旁的工具圖示(GIMP 的 tool cursor);慣用手決定放右邊還是左邊。
pub(super) fn tool_cursor_badge() -> impl IntoElement {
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
pub(super) fn toolbox_image() -> impl IntoElement {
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

pub(super) fn snapping_preferences() -> impl IntoElement {
    view().flex_col().gap(px(GAP)).child(pref_number("Snapping distance (px)", "snap-distance", 8.0, 1.0, 255.0))
}

pub(super) fn pref_value(key: &str, default: f64) -> f64 {
    prefs::get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
}

pub(super) fn tool_preferences() -> impl IntoElement {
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

pub(super) fn display_preferences() -> impl IntoElement {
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

pub(super) fn input_preferences() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(text(|| "Space bar").text_color(rgb(MUTED())))
        .child(pref_choice("space-action", &["Pan view", "Switch to Move tool", "No action"], 0))
        .child(text(|| "Middle button drag").text_color(rgb(MUTED())))
        .child(pref_choice("middle-action", &["Pan view", "Zoom view", "Rotate view"], 0))
}

pub(super) fn pref_index(key: &str, default: usize) -> usize {
    prefs::get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// One of several choices kept in the preferences under `key`.
pub(super) fn pref_choice(key: &'static str, labels: &'static [&'static str], default: usize) -> impl IntoElement {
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
pub(super) fn set_preference(key: &str, value: &str) {
    prefs::set(key, Some(value));
    apply_preferences();
    global::<ShortcutGen>().update(|g| g.0 += 1);
}

pub(super) fn preferences_dialog() -> impl IntoElement {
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
                .child(scroll().w(px(PREFS_NAV_W)).h_full().child(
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
                            .child(tab(14, "Plug-ins")),
                ))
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
                        .child(when(page(14), plugin_preferences))
                )),
        );
    overlay(|| global::<PrefsOpen>().get().0, "Preferences", close, p)
}

/// The tab of the Preferences dialog being shown.
#[derive(Clone, Default, PartialEq)]
pub(super) struct PrefsTab(pub(super) u8);

/// A number kept in the preferences under `key`; `fallback` is shown while it is not set.
pub(super) fn pref_number(label: &'static str, key: &'static str, fallback: f64, min: f64, max: f64) -> impl IntoElement {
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
pub(super) fn pref_switch(label: &'static str, key: &'static str, default: bool) -> impl IntoElement {
    let get = move || {
        let _ = global::<ShortcutGen>().get();
        prefs::get(key).map_or(default, |v| v == "true")
    };
    check_box(move || label.into(), get, move || set_preference(key, if get() { "false" } else { "true" }))
}

/// XCF 預設用 zlib;關掉時存 RLE(舊版 GIMP 可讀)。
fn xcf_compression_switch() -> impl IntoElement {
    let on = || {
        let _ = global::<ShortcutGen>().get();
        prefs::get("xcf-compression").as_deref() != Some("rle")
    };
    check_box(|| "Better XCF Compression".into(), on, move || set_preference("xcf-compression", if on() { "zlib" } else { "rle" }))
}

/// What happens to an image opened from another format than XCF.
pub(super) fn import_preferences() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(pref_switch("Promote imported images to floating point precision", "import-promote-float", false))
        .child(pref_switch("Dither images when promoting to floating point", "import-promote-dither", true))
        .child(pref_switch("Add an alpha channel to imported images", "import-add-alpha", false))
        .child(pref_switch("Merge imported paths", "path-import-merge", false))
        .child(pref_switch("Scale imported paths to fit the image", "path-import-scale", false))
        .child(pref_switch("Export Exif data by default", "export-default-exif", true))
        .child(xcf_compression_switch())
        .child(pref_switch("Export XMP data by default", "export-default-xmp", true))
        .child(pref_switch("Export IPTC data by default", "export-default-iptc", true))
        .child(pref_switch("Export the color profile by default", "export-default-profile", true))
}

/// GIMP's Default New Image: what File > New starts from.
pub(super) fn new_image_preferences() -> impl IntoElement {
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

pub(super) fn grid_preferences() -> impl IntoElement {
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
pub(super) fn resource_preferences() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(pref_number("Minimum undo levels", "undo-levels", 5.0, 0.0, 1024.0))
        .child(pref_number("Maximum undo memory (MB)", "undo-size", work_state::default_undo_mb() as f64, 0.0, 1_048_576.0))
        .child(pref_number("Confirm new images larger than (MB)", "max-new-image-size", NEW_IMAGE_CONFIRM_MB, 1.0, 1_048_576.0))
        .child(pref_switch("Keep record of used files", "keep-record", true))
        .child(pref_number("Threads (after restart)", "threads", app_core::default_threads() as f64, 1.0, std::thread::available_parallelism().map_or(1, |n| n.get()) as f64))
}
