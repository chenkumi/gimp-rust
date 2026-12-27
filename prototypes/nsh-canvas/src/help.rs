//! Help:使用手冊連結、提示、歡迎畫面與對話框的說明鈕(GIMP 的 Preferences > Help System 對應的項目)。
//!
//! 本專案沒有自己的手冊,連到 GIMP 的線上手冊(行為照 GIMP);提示是本程式自己寫的。說明鈕預設關閉
//! (GIMP 預設開):手冊沒有對應到本程式各對話框的頁面。

use super::*;

const WEBSITE: &str = "https://www.gimp.org/";
const MANUAL: &str = "https://docs.gimp.org/3.0/";

const TIPS: [&str; 6] = [
    "Right-drag pans the image; the wheel zooms at the pointer.",
    "Help > Search and run a command finds any menu item by name.",
    "Size fields accept arithmetic and units, such as 2in + 30px.",
    "Filters > Render > Gfig draws geometric figures on a new layer.",
    "Preferences > Dialog Defaults sets what New Layer and Merge start with.",
    "Colors > Info shows the histogram of the active layer.",
];

#[derive(Clone, Copy, Default, PartialEq)]
struct Tip(Option<usize>);

#[derive(Clone, Copy, Default, PartialEq)]
struct Welcome(bool);

fn enabled() -> bool {
    prefs::get("help-enabled").is_none_or(|v| v == "true")
}

fn open_link(url: String) {
    spawn_detached(async move {
        if !nsh_core::element::open_url(url.clone()).await {
            global::<FileStatus>().set(FileStatus(format!("Cannot open {url}")));
        }
    });
}

/// 手冊位置:偏好的網址,否則 GIMP 線上手冊的所選語言。
fn manual_url() -> String {
    prefs::get("manual-url").filter(|u| !u.is_empty()).unwrap_or_else(|| {
        let language = prefs::get("manual-language").filter(|l| !l.is_empty()).unwrap_or_else(|| "en".into());
        format!("{MANUAL}{language}/")
    })
}

pub(super) fn open_manual() {
    if enabled() {
        open_link(manual_url());
    }
}

pub(super) fn entries() -> Vec<Entry> {
    vec![
        entry("User Manual", open_manual),
        entry("Tip of the Day…", || global::<Tip>().set(Tip(Some(0)))),
        entry("Welcome…", || global::<Welcome>().set(Welcome(true))),
        entry("GIMP Website", || open_link(WEBSITE.into())),
    ]
}

pub(super) fn show_welcome_at_startup() {
    if prefs::get("welcome-at-startup").is_some_and(|v| v == "true") {
        global::<Welcome>().set(Welcome(true));
    }
}

/// 對話框右上角的說明鈕(Preferences > Help 開啟時)。
pub(super) fn with_help_button(panel: impl IntoElement + 'static) -> View {
    let wanted = move || {
        let _ = global::<ShortcutGen>().get();
        enabled() && prefs::get("help-buttons").is_some_and(|v| v == "true")
    };
    view().relative().child(panel).child(when(wanted, || view().absolute().top(px(GAP)).right(px(GAP)).child(chip(|| "?".into(), || false, open_manual))))
}

pub(super) fn preferences() -> impl IntoElement {
    let field = |label: &'static str, key: &'static str| {
        form_row(label, comment_input(label, move || {
            let _ = global::<ShortcutGen>().get();
            prefs::get(key).unwrap_or_default()
        }, move |t| set_preference(key, t)))
    };
    view()
        .flex_col()
        .gap(px(GAP))
        .child(pref_switch("Use the help system", "help-enabled", true))
        .child(pref_switch("Show help buttons in dialogs", "help-buttons", false))
        .child(pref_switch("Show the welcome dialog at startup", "welcome-at-startup", false))
        .child(field("Manual address", "manual-url"))
        .child(field("Language", "manual-language"))
}

pub(super) fn dialogs() -> impl IntoElement {
    let close_tip = || global::<Tip>().set(Tip(None));
    let step = |by: usize| global::<Tip>().update(|t| t.0 = t.0.map(|i| (i + by) % TIPS.len()));
    let tip = panel()
        .w(px(DIALOG_W))
        .child(text(|| "Tip of the Day").text_color(rgb(TEXT())))
        .child(text(|| global::<Tip>().get().0.map_or("", |i| TIPS[i])).text_color(rgb(MUTED())))
        .child(view().flex_row().justify_end().gap(px(GAP))
            .child(chip(|| "Previous tip".into(), || false, move || step(TIPS.len() - 1)))
            .child(chip(|| "Next tip".into(), || false, move || step(1)))
            .child(chip(|| "Close".into(), || false, close_tip)));
    let close_welcome = || global::<Welcome>().set(Welcome(false));
    let welcome = panel()
        .min_w(px(DIALOG_W))
        .child(text(|| "Welcome to gimp-rust").text_color(rgb(TEXT())))
        .child(view().flex_row().gap(px(GAP))
            .child(chip(|| "New image".into(), || false, move || {
                close_welcome();
                global::<NewDraft>().set(NewDraft::default());
                global::<NewOpen>().set(NewOpen(true));
            }))
            .child(chip(|| "Open image".into(), || false, move || {
                close_welcome();
                open_files();
            }))
            .child(chip(|| "Read the manual".into(), || false, open_manual)))
        .child(pref_switch("Show this at startup", "welcome-at-startup", false))
        .child(view().flex_row().justify_end().child(chip(|| "Close".into(), || false, close_welcome)));
    view()
        .child(overlay(|| global::<Tip>().get().0.is_some(), "Tip of the Day", close_tip, tip))
        .child(overlay(|| global::<Welcome>().get().0, "Welcome", close_welcome, welcome))
}
