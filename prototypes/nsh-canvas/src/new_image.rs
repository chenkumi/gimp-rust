//! 新影像、轉換、指令搜尋與範本。

use super::*;

/// Layer > Offset…: the dialog is showing, with the edge behaviour picked (wrap, background, transparent).
#[derive(Clone, Default, PartialEq)]
pub(super) struct OffsetOpen(pub(super) Option<u8>);

pub(super) fn offset_dialog() -> impl IntoElement {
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
        .child(closable_heading(|| "Offset Layer".into(), close_offset))
        .child(field("Offset X", false))
        .child(field("Offset Y", true))
        .child(radio_row().child(edge("Wrap around", 0)).child(edge("Fill with background", 1)).child(edge("Make transparent", 2)))
        // `gimpoffsettool.c`: half of the drawable's width and / or height.
        .child(view().flex_row().flex_wrap().gap(px(GAP))
            .child(offset_half("By width/2, height/2", true, true))
            .child(offset_half("By width/2", true, false))
            .child(offset_half("By height/2", false, true)))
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

fn offset_half(label: &'static str, x: bool, y: bool) -> impl IntoElement {
    chip(move || label.into(), || false, move || {
        if let Some(l) = active_layer() {
            let mut d = global::<OffsetDraft>().get();
            if x { d.x = f64::from(l.size.w / 2) }
            if y { d.y = f64::from(l.size.h / 2) }
            global::<OffsetDraft>().set(d);
        }
    })
}

/// Layer > Mask > Mask from path…: the dialog is showing, with the feather radius in its field.
#[derive(Clone, Default, PartialEq)]
pub(super) struct PathMaskDraft(pub(super) Option<f64>);

pub(super) fn path_mask_dialog() -> impl IntoElement {
    let close = || global::<PathMaskDraft>().set(PathMaskDraft(None));
    // 已經連著路徑的沿用那一條,否則用路徑工具目前編輯的路徑。
    let path = || active_layer().and_then(|l| l.vector_mask.map(|v| v.0)).or_else(|| model().paths.iter().find(|p| p.active).map(|p| p.id));
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| "Mask from Path".into(), close))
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
pub(super) fn draft() -> NewDraft {
    global::<NewDraft>().get()
}

pub(super) fn new_dialog() -> impl IntoElement {
    let shown = |px_: f64, res: f64, unit: gimp_engine::Unit| {
        let k = 10f64.powi(unit.digits() as i32);
        (unit.from_pixels(px_, res) * k).round() / k
    };
    let per_inch = move |y: bool| move || { let d = draft(); let res = if y { d.yres } else { d.xres }; d.unit.from_pixels(res, res) };
    let width = kit::size("Width", per_inch(false), move || { let d = draft(); Some(shown(d.w, d.xres, d.unit)) }, 0.0, 524_288.0, move |v| {
        edit_new(|d| d.w = d.unit.to_pixels(v, d.xres).round().clamp(1.0, 524_288.0));
    });
    let height = kit::size("Height", per_inch(true), move || { let d = draft(); Some(shown(d.h, d.yres, d.unit)) }, 0.0, 524_288.0, move |v| {
        edit_new(|d| d.h = d.unit.to_pixels(v, d.yres).round().clamp(1.0, 524_288.0));
    });
    let units = gimp_engine::Unit::ALL
        .into_iter()
        .map(|u| entry(u.abbreviation(), move || edit_new(|d| d.unit = u)))
        .collect();
    let unit = kit::select("Unit", FILL_W / 3.0, || draft().unit.abbreviation().to_owned(), units);
    // Landscape / portrait swap the size and the resolutions (nothing to do for a square).
    let orientation = kit::segmented(
        "Orientation",
        ["Landscape", "Portrait"],
        || { let d = draft(); (d.w != d.h).then_some(usize::from(d.h > d.w)) },
        |i| {
            let d = draft();
            if d.w != d.h && usize::from(d.h > d.w) != i {
                edit_new(|d| {
                    std::mem::swap(&mut d.w, &mut d.h);
                    std::mem::swap(&mut d.xres, &mut d.yres);
                });
            }
        },
    );
    let size_rows = view()
        .flex_col()
        .gap(px(GAP))
        .child(form_row("Width", view().flex_row().items_center().gap(px(GAP)).child(width).child(unit)))
        .child(form_row("Height", view().flex_row().items_center().gap(px(GAP)).child(height).child(orientation)));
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
    let fill = kit::select("Fill with", FILL_W, || draft().fill.label().to_owned(), fills);
    let advanced = view()
        .flex_col()
        .gap(px(GAP))
        .child(
            nsh_ui::button()
                .variant(nsh_ui::ButtonVariant::Ghost)
                .icon(move || Some(if draft().advanced { nsh_ui::IconName::ChevronDown } else { nsh_ui::IconName::ChevronRight }))
                .expandable(true)
                .expanded(move || draft().advanced)
                .on_press(|_: &_| edit_new(|d| d.advanced = !d.advanced))
                .child(text(|| "Advanced Options")),
        )
        .child(when(
            || draft().advanced,
            move || {
                // The fields count pixels per `res_unit`; the draft keeps ppi.
                let per_unit = |d: &NewDraft| d.res_unit.inches().unwrap_or(1.0);
                let res = move |x: bool| {
                    kit::number(
                        if x { "X resolution" } else { "Y resolution" },
                        FILL_W / 2.0,
                        move || {
                            let d = draft();
                            Some(((if x { d.xres } else { d.yres }) * per_unit(&d) * 1000.0).round() / 1000.0)
                        },
                        0.0,
                        f64::MAX,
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
                let res_unit = kit::select("Resolution unit", 96.0, || res_unit_name(draft().res_unit), res_units);
                let spaces = [("RGB color", false), ("Grayscale", true)].map(|(name, gray)| entry(name, move || edit_new(|d| (d.gray, d.profile) = (gray, None)))).into();
                let space = kit::select("Color space", FILL_W, || if draft().gray { "Grayscale" } else { "RGB color" }.to_owned(), spaces);
                let depths = [Depth::U8, Depth::U16, Depth::U32, Depth::F16, Depth::F32, Depth::F64].map(|depth| entry(depth.name(), move || edit_new(|d| {
                    d.depth = depth;
                    // GIMP: floating point images default to linear light (the gamma can still be changed).
                    d.linear = d.linear || matches!(depth, Depth::F16 | Depth::F32 | Depth::F64);
                }))).into();
                let depth = kit::select("Precision", FILL_W, || draft().depth.name().to_owned(), depths);
                let gammas = [("Perceptual (sRGB)", false), ("Linear light", true)].map(|(name, linear)| entry(name, move || edit_new(|d| d.linear = linear))).into();
                let gamma = kit::select("Blending gamma", FILL_W, || if draft().linear { "Linear light" } else { "Perceptual (sRGB)" }.to_owned(), gammas);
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
                let profile = kit::select("Profile", FILL_W, || draft().profile.map_or_else(|| "Built-in".to_owned(), |(name, _)| name), profiles);
                let simulations = vec![
                    entry("None", || edit_new(|d| d.simulation = None)),
                    entry("Choose a file…", || {
                        pick_profile("Soft-proof profile", move |name, bytes| match Session::check_simulation_profile(&bytes) {
                            Ok(()) => edit_new(|d| d.simulation = Some((name, bytes))),
                            Err(e) => global::<FileStatus>().set(FileStatus(format!("Soft-proof profile: {e}"))),
                        })
                    }),
                ];
                let simulation = kit::select("Simulation profile", FILL_W, || draft().simulation.map_or_else(|| "None".to_owned(), |(name, _)| name), simulations);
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
                            .child(form_row("Rendering intent", kit::select("Rendering intent", FILL_W, || intent_name(draft().sim_intent).to_owned(), {
                                use gimp_engine::RenderingIntent as I;
                                [I::Perceptual, I::RelativeColorimetric, I::Saturation, I::AbsoluteColorimetric]
                                    .into_iter()
                                    .map(|intent| entry(intent_name(intent), move || edit_new(|d| d.sim_intent = intent)))
                                    .collect()
                            })))
                            .child(form_row("", kit::checkbox("Black point compensation", || draft().sim_bpc, || edit_new(|d| d.sim_bpc = !d.sim_bpc))))
                    }))
                    .child(form_row("Comment", kit::line("Comment", || draft().comment, |t| edit_new(|d| d.comment = t.to_owned()))))
                    .child(form_row("X resolution", view().flex_row().items_center().gap(px(GAP)).child(res(true)).child(res_unit)))
                    .child(form_row(
                        "Y resolution",
                        view().flex_row().items_center().gap(px(GAP)).child(res(false)).child(kit::checkbox(
                            "Link",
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
        .child(closable_heading(|| if global::<TemplateEdit>().get().0.is_some() { "Edit Template" } else { "Create a New Image" }.into(), close_new))
        .child(when(
            || global::<TemplateEdit>().get().0.is_some(),
            || form_row("Name", kit::line("Template name", || global::<TemplateEdit>().get().0.map_or_else(String::new, |e| e.1), |name| {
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
            kit::dialog_buttons(close_new, || if global::<TemplateEdit>().get().0.is_some() { "Save Template".into() } else if draft().confirm { "Create anyway".into() } else { "Create".into() }, || {
                if global::<TemplateEdit>().get().0.is_some() { save_template() } else { create_new() }
            }),
        );
    overlay(|| global::<NewOpen>().get().0, "Create a New Image", close_new, content)
}

pub(super) fn close_new() {
    global::<NewOpen>().set(NewOpen(false));
    global::<TemplateEdit>().set(TemplateEdit(None));
}

pub(super) fn open_new_image() {
    global::<NewDraft>().set(NewDraft::default());
    global::<NewOpen>().set(NewOpen(true));
}

/// Templates 面板的 Edit:用 New Image 對話框的欄位編輯範本。
pub(super) fn edit_template(t: &app_core::templates::UserTemplate) {
    global::<NewDraft>().set(NewDraft::default());
    apply_user_template(t);
    global::<TemplateEdit>().set(TemplateEdit(Some((t.name.clone(), t.name.clone()))));
    global::<NewOpen>().set(NewOpen(true));
}

pub(super) fn save_template() {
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

pub(super) const FILL_W: f32 = 240.0;

/// What the resolution fields count: "ppi", or "px/mm" and the like.
pub(super) fn res_unit_name(u: gimp_engine::Unit) -> String {
    if u == gimp_engine::Unit::Inch { "ppi".into() } else { format!("px/{}", u.abbreviation()) }
}

/// A form line: the label in a fixed column, then the field.
/// The image comment, one line (GIMP's is a multi-line box).
/// Help > Search and Run a Command: what has been typed, `None` while the dialog is closed.
#[derive(Clone, Default, PartialEq)]
pub(super) struct CommandSearch(pub(super) Option<String>);

pub(super) fn open_command_search() {
    global::<CommandSearch>().set(CommandSearch(Some(String::new())));
}

/// 搜尋框執行過的指令,最新在前;筆數上限是偏好 `command-history-size`(GIMP `action-history-size`,預設 100)。
pub(super) fn command_history() -> Vec<String> {
    let max = pref_value("command-history-size", 100.0) as usize;
    prefs::get("command-history").map_or_else(Vec::new, |v| v.split('\t').filter(|p| !p.is_empty()).take(max).map(str::to_owned).collect())
}

pub(super) fn remember_command(path: &str) {
    let mut history = command_history();
    history.retain(|p| p != path);
    history.insert(0, path.to_owned());
    history.truncate(pref_value("command-history-size", 100.0) as usize);
    prefs::set("command-history", Some(&history.join("\t")));
}

/// The menu items whose path has every typed word (GIMP lists matches as you type).
pub(super) fn matching_commands() -> Vec<String> {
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
pub(super) fn translated_path(path: &str) -> String {
    path.split('/').map(tr).collect::<Vec<_>>().join(" \u{203a} ")
}

pub(super) fn command_search_dialog() -> impl IntoElement {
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

pub(super) fn comment_input(label: &'static str, value: impl Fn() -> String + 'static, set: impl Fn(&str) + 'static) -> impl IntoElement {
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

pub(super) fn form_row(label: &'static str, field: impl IntoElement + 'static) -> impl IntoElement {
    view().flex_row().items_center().gap(px(GAP)).child(view().w(px(84.0)).child(text(move || label).text_color(rgb(MUTED())))).child(field)
}

/// The draft after `f`; any edit takes the confirmation question back (and a changed size leaves the template).
pub(super) fn edit_new(f: impl FnOnce(&mut NewDraft)) {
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
pub(super) fn memory_text(bytes: u64) -> String {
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
pub(super) fn select_trigger(width: f32, label: impl Fn() -> String + 'static) -> View {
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
pub(super) fn template_picker() -> impl IntoElement {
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
pub(super) struct TemplatesSerial(pub(super) u64);

/// Puts a built-in template into the New Image fields.
pub(super) fn apply_template(i: usize) {
    let t = app_core::new_image::TEMPLATES[i];
    let mut d = global::<NewDraft>().get();
    (d.w, d.h, d.unit, d.xres, d.yres, d.linked) = (t.size.0 as f64, t.size.1 as f64, t.unit, t.ppi, t.ppi, true);
    d.template = Some(i);
    d.confirm = false;
    global::<NewDraft>().set(d);
}

/// Puts a template of File > Create Template into the New Image fields.
pub(super) fn apply_user_template(t: &app_core::templates::UserTemplate) {
    let mut d = global::<NewDraft>().get();
    (d.w, d.h, d.unit, d.xres, d.yres, d.linked) = (t.width as f64, t.height as f64, t.unit, t.xres, t.yres, t.xres == t.yres);
    (d.gray, d.linear) = (t.gray, t.linear);
    d.depth = [Depth::U8, Depth::U16, Depth::F16, Depth::F32, Depth::U32, Depth::F64][t.depth.min(5) as usize];
    d.template = None;
    d.confirm = false;
    global::<NewDraft>().set(d);
}

/// GIMP's Templates dock: the user's templates, then the built-in ones; pressing one opens New Image filled in from it.
pub(super) fn templates_section() -> impl IntoElement {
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
