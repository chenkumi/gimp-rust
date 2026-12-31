//! 工具箱設定、圖層組、最近開啟、命名與清除等對話框。

use super::*;

/// Edit > Customize Toolbox… is showing.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ToolboxOpen(pub(super) bool);

/// 工具列的排列:每個工具一列,可上下移動,或併入 / 離開上一組。
pub(super) fn toolbox_dialog() -> impl IntoElement {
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
pub(super) struct LayerSets(pub(super) Option<Vec<String>>);

pub(super) fn layer_sets_dialog() -> impl IntoElement {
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
pub(super) struct RecentOpen(pub(super) Option<Vec<std::path::PathBuf>>);

pub(super) fn recent_dialog() -> impl IntoElement {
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
pub(super) enum Naming {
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
    pub(super) fn verb(self) -> &'static str {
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

    pub(super) fn title(self) -> &'static str {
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
pub(super) struct PresetRenaming(pub(super) String);

/// The name dialog: what for, and the text typed so far.
#[derive(Clone, Default, PartialEq)]
pub(super) struct NameAsk(pub(super) Option<Naming>, pub(super) String);

pub(super) fn ask_name(what: Naming) -> Entry {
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

pub(super) fn open_name(what: Naming) {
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

pub(super) fn name_given() {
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

pub(super) fn name_dialog() -> impl IntoElement {
    let close = || global::<NameAsk>().set(NameAsk::default());
    let title = || global::<NameAsk>().get().0.map_or("", Naming::title);
    let p = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(move || title().to_owned(), close))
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
pub(super) struct ClearAsk(pub(super) bool);

pub(super) fn clear_history_dialog() -> impl IntoElement {
    let close = || global::<ClearAsk>().set(ClearAsk(false));
    let p = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| "Clear Undo History".into(), close))
        .child(text(|| "Really clear the image's undo history?").text_color(rgb(MUTED())))
        .child(dialog_buttons(close, || "Clear".into(), move || {
            close();
            dispatch(Intent::ClearUndoHistory);
        }));
    overlay(|| global::<ClearAsk>().get().0, "Clear Undo History", close, p)
}

/// Edit > Paste Named: the buffers, `None` while the dialog is closed.
#[derive(Clone, Default, PartialEq)]
pub(super) struct BuffersOpen(pub(super) Option<Vec<String>>);

pub(super) fn buffers_dialog() -> impl IntoElement {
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
pub(super) fn show_in_file_manager() {
    let s = session();
    let Some(path) = s.overwrite_path().or_else(|| s.revert_path()) else {
        global::<FileStatus>().set(FileStatus("The image has no file yet".into()));
        return;
    };
    reveal(&path);
}

/// Opens the folder of `path` with the file selected.
pub(super) fn reveal(path: &std::path::Path) {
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
        std::process::Command::new("open").arg("-R").arg(path).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn()
    };
    if let Err(e) = shown {
        global::<FileStatus>().set(FileStatus(format!("Show in File Manager failed: {e}")));
    }
}

/// Image > Transform > Arbitrary Rotation: the angle in degrees clockwise, `None` while the dialog is closed.
#[derive(Clone, Default, PartialEq)]
pub(super) struct TurnAsk(pub(super) Option<f64>);

pub(super) fn turn_dialog() -> impl IntoElement {
    let close = || global::<TurnAsk>().set(TurnAsk(None));
    let angle = || global::<TurnAsk>().get().0.unwrap_or(0.0);
    let p = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| "Arbitrary Rotation".into(), close))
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
