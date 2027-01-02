//! 影像屬性、新圖層、合併、列印尺寸等對話框與對話框外框。

use super::*;

/// File > Open as Layers: the picked files' layers go onto the current image.
pub(super) fn open_as_layers() {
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
pub(super) fn open_as_link_layer() {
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
pub(super) fn tabs_at_bottom() -> bool {
    let _ = global::<ShortcutGen>().get();
    pref_index("tabs-position", 0) == 1
}

/// The tab strip: one tab per document (name, unsaved mark, close button); the active one is on the accent colour.
pub(super) fn doc_tab() -> impl IntoElement {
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
pub(super) fn gallery_dialog() -> impl IntoElement {
    let close = || global::<GalleryOpen>().set(GalleryOpen(false));
    let panel = panel().child(dialog_heading(|| "UI Gallery".into())).child(gallery());
    overlay(|| global::<GalleryOpen>().get().0, "UI Gallery", close, panel)
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct AboutOpen(pub(super) bool);

/// Help > About:名稱、版本與授權。
pub(super) fn about_dialog() -> impl IntoElement {
    let close = || global::<AboutOpen>().set(AboutOpen(false));
    let p = panel()
        .min_w(px(DIALOG_W))
        .child(dialog_heading(|| "About gimp-rust".into()))
        .child(text(|| concat!("Version ", env!("CARGO_PKG_VERSION"))).text_color(rgb(MUTED())))
        .child(text(|| "An image editor written in Rust, following GIMP.").text_color(rgb(MUTED())))
        .child(text(|| "License: GPL-3.0-or-later").text_color(rgb(MUTED())));
    overlay(|| global::<AboutOpen>().get().0, "About", close, p)
}

pub(super) fn close_dialog() -> impl IntoElement {
    let open = || global::<CloseOpen>().get().0;
    let content = panel()
        .child(dialog_heading(|| if matches!(global::<CloseTarget>().get(), CloseTarget::Revert(_)) { "Revert Image" } else { "Close Image" }.into()))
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
    // 放棄未存檔的內容要使用者明確回答:`alert_dialog`(螢幕閱讀器聽到的是警示,按背景不關閉)。
    when(open, move || {
        nsh_ui::alert_dialog()
            .open(Some(true))
            .on_open_change(|e: &nsh_ui::AlertDialogEvent| {
                if let nsh_ui::AlertDialogEvent::OpenChange(false, _) = e {
                    global::<CloseOpen>().set(CloseOpen(false));
                }
            })
            .child(nsh_ui::alert_dialog_content().style(|s| s.w(Length::Auto).max_w(px(f32::MAX)).p(px(PAD)).gap(px(GAP))).child(content.clone()))
    })
}

/// A modal dialog (NSH's `dialog`: keyboard focus stays inside, screen readers hear `label`, Escape reports `close`)
/// centring `panel` over the whole window, so nothing underneath takes clicks.
pub(super) fn overlay(open: impl Fn() -> bool + 'static, label: &'static str, close: impl Fn() + Clone + 'static, panel: impl IntoElement + Clone + 'static) -> impl IntoElement {
    placed_overlay(false, open, label, close, panel)
}

/// `overlay` for a dialog that previews on the canvas: at the top right, so the middle of the image stays visible.
pub(super) fn preview_overlay(open: impl Fn() -> bool + 'static, label: &'static str, close: impl Fn() + Clone + 'static, panel: impl IntoElement + Clone + 'static) -> impl IntoElement {
    placed_overlay(true, open, label, close, panel)
}

pub(super) fn placed_overlay(aside: bool, open: impl Fn() -> bool + 'static, label: &'static str, close: impl Fn() + Clone + 'static, panel: impl IntoElement + Clone + 'static) -> impl IntoElement {
    // 有焦點的輸入欄位隨對話框卸載時不會收到 `on_blur`,停用快捷鍵的旗標要在這裡收掉。
    let open = Rc::new(open);
    let (shown, was) = (open.clone(), Cell::new(false));
    effect(move || {
        let now = shown();
        if was.replace(now) && !now {
            global::<ChooserOpen>().set(ChooserOpen(false));
        }
    });
    when(move || open(), move || dialog_frame(aside, label, close.clone(), help::with_help_button(panel.clone())))
}

/// 對話框外框(`nsh-ui` 的 `dialog`):焦點、`Esc`、面板外觀由元件處理,內部間距照版面原則(16 / 8)。
/// `aside` 的對話框要在畫布上預覽:靠右上角,而且不壓暗背景,顏色才不失真。按背景不關閉。
pub(super) fn dialog_frame(aside: bool, label: &'static str, close: impl Fn() + 'static, child: impl IntoElement + 'static) -> impl IntoElement {
    let close = Rc::new(close);
    let pressed = close.clone();
    // 記下開著幾個對話框:macOS 的 Cmd 鍵綁定是全域的,要靠它擋下(`bind_command_keys`)。
    OPEN_DIALOGS.set(OPEN_DIALOGS.get() + 1);
    cleanup(|| OPEN_DIALOGS.set(OPEN_DIALOGS.get() - 1));
    // 關閉鈕放在內容之後:開啟時焦點給第一個控制項(文字欄),而不是它。開了說明鈕時,右上角留給說明鈕。
    let close_button = move |right: f32| {
        let close = pressed.clone();
        view().absolute().top(px(0.0)).right(px(right)).child(
            nsh_ui::button()
                .variant(nsh_ui::ButtonVariant::Ghost)
                .icon_only(true)
                .accessibility_label(tr("Close"))
                .on_press(move |_: &_| close())
                .child(icon("close", 16.0)),
        )
    };
    let beside_help = close_button.clone();
    let child = view()
        .relative()
        .child(child)
        .child(when(help::buttons_shown, move || beside_help(FIELD_H + GAP)))
        .child(when(|| !help::buttons_shown(), move || close_button(0.0)));
    // 元件的面板上限是 512 px、內距 24;類別蓋不掉,用行內樣式。
    let content = nsh_ui::dialog_content()
        .close_button(false)
        .style(move |s| {
            let s = s.w(Length::Auto).max_w(px(f32::MAX)).p(px(PAD)).gap(px(GAP));
            if aside { s.self_end().mb(Length::Auto) } else { s }
        })
        .child(child);
    let content = if aside { content.overlay_style(|s| s.bg(nsh_core::color::transparent_black())) } else { content };
    nsh_ui::dialog()
        .open(Some(true))
        .accessibility_label(tr(label))
        .close_on_backdrop_press(false)
        .toasts(false)
        .on_open_change(move |e: &nsh_ui::DialogEvent| {
            if let nsh_ui::DialogEvent::OpenChange(false, _) = e {
                close();
            }
        })
        .child(content)
}

/// 對話框內容的排法;外框(底色、邊、內距)由 [`dialog_frame`] 畫。
pub(super) fn panel() -> View {
    view().flex_col().gap(px(GAP))
}

/// 對話框的標題列(NSH 的 `dialog` 沒有看得見的標題,`label` 只給螢幕閱讀器):每個面板的第一個子元件。
/// 右端的空位給 [`dialog_frame`] 放關閉鈕。
pub(super) fn dialog_heading(title: impl Fn() -> String + 'static) -> View {
    view()
        .flex_col()
        .gap(px(GAP))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(GAP))
                .h(px(FIELD_H))
                .child(view().flex_1().child(text(title).text_size(px(TITLE_SIZE)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT()))))
                .child(view().w(px(FIELD_H)))
                // 開了說明鈕時再多留一格(`help::with_help_button` 疊在面板上)。
                .child(when(help::buttons_shown, || view().w(px(FIELD_H)))),
        )
        .child(hairline())
}

pub(super) fn unit_chips(get: impl Fn() -> gimp_engine::Unit + Clone + 'static, set: impl Fn(gimp_engine::Unit) + Clone + 'static) -> impl IntoElement {
    let mut row = radio_row();
    for u in gimp_engine::Unit::ALL {
        let (g, s) = (get.clone(), set.clone());
        row = row.child(radio_chip(move || u.abbreviation().into(), move || g() == u, move || s(u)));
    }
    row
}

pub(super) fn layout_draft() -> (f64, f64, f64, f64, gimp_engine::Unit) {
    let (m, d) = (model(), global::<LayoutDraft>().get());
    (
        d.w.unwrap_or(m.image_size.0 as f64),
        d.h.unwrap_or(m.image_size.1 as f64),
        d.xres.unwrap_or(m.resolution.x),
        d.yres.unwrap_or(m.resolution.y),
        d.unit.unwrap_or(m.unit),
    )
}

pub(super) fn edit_layout(f: impl FnOnce(&mut LayoutDraft)) {
    let mut d = global::<LayoutDraft>().get();
    f(&mut d);
    global::<LayoutDraft>().set(d);
}

/// Edit > Settings. The Layout tab holds what an XCF file stores about the page: size, resolution and unit.
/// A labelled `#rrggbb` input: applied as soon as the text is a whole colour.
pub(super) fn hex_field(label: &'static str, value: impl Fn() -> u32 + 'static, set: impl Fn(u32) + 'static) -> impl IntoElement {
    labelled_hex_field(110.0, label, value, set)
}

pub(super) fn labelled_hex_field(label_w: f32, label: &'static str, value: impl Fn() -> u32 + 'static, set: impl Fn(u32) + 'static) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .child(view().w(px(label_w)).child(text(move || label).text_color(rgb(MUTED()))))
        .child(
            view().flex_1().child(
                kit::field(label)
                    .value(move || Some(SharedString::from(format!("#{:06x}", value()))))
                    .on_change(move |t: &String| {
                        let h = t.trim().trim_start_matches('#');
                        if h.len() == 6
                            && let Ok(c) = u32::from_str_radix(h, 16)
                        {
                            set(c);
                        }
                    }),
            ),
        )
}

/// The unit of the Print Size fields: the image's, or millimetres when it counts in pixels.
pub(super) fn print_unit() -> gimp_engine::Unit {
    match model().unit {
        gimp_engine::Unit::Pixel => gimp_engine::Unit::Millimeter,
        unit => unit,
    }
}

/// One side of the printed image (0 width, 1 height) in `print_unit`.
pub(super) fn print_side(axis: usize) -> f64 {
    let (w, h) = model().image_size;
    let (_, _, xres, yres, _) = layout_draft();
    print_unit().from_pixels([w, h][axis] as f64, [xres, yres][axis])
}

/// GIMP's Print Size (`print-size-dialog.c`): the pixels stay, only the resolution changes. The two resolutions keep
/// their ratio when a size is typed; a typed resolution sets both while they are equal (the linked chain).
pub(super) fn print_size_dialog() -> impl IntoElement {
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
        .child(dialog_heading(|| "Print Size".into()))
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
pub(super) enum MetadataDialog {
    #[default]
    Closed,
    View(Vec<String>),
    Edit([String; 5]),
}

pub(super) fn view_metadata() {
    let lines = session().metadata().0.into_iter().map(|(group, name, value)| format!("{group} · {name}: {value}")).collect();
    global::<MetadataDialog>().set(MetadataDialog::View(lines));
}

pub(super) fn edit_metadata() {
    global::<MetadataDialog>().set(MetadataDialog::Edit(session().metadata().1));
}

pub(super) fn metadata_dialog() -> impl IntoElement {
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
        .child(dialog_heading(move || if editing() { "Edit Metadata" } else { "View Metadata" }.to_owned()))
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
pub(super) struct PropertiesOpen(pub(super) bool);

/// What the comment field of Image Properties holds until the dialog closes.
#[derive(Clone, Default, PartialEq)]
pub(super) struct CommentDraft(pub(super) Option<String>);

/// GIMP's Image Properties, the values this program has.
pub(super) fn image_properties() -> Vec<(&'static str, String)> {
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
pub(super) struct NewLayerDraft {
    pub(super) name: String,
    pub(super) mode: gimp_engine::BlendMode,
    pub(super) opacity: f64,
    /// Index into `LAYER_FILLS`.
    pub(super) fill: usize,
    pub(super) size: (Option<f64>, Option<f64>),
    pub(super) offset: (f64, f64),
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
pub(super) fn default_layer_mode() -> (gimp_engine::BlendMode, &'static str) {
    let saved = prefs::get("default-layer-mode");
    blends().find(|m| saved.as_deref() == Some(m.1)).unwrap_or((gimp_engine::BlendMode::Normal, "Normal"))
}

pub(super) const LAYER_FILLS: [&str; 4] = ["Transparency", "Foreground color", "Background color", "White"];

#[derive(Clone, Default, PartialEq)]
pub(super) struct NewLayerOpen(pub(super) bool);

pub(super) fn new_layer_dialog() -> impl IntoElement {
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
        .child(dialog_heading(|| "New Layer".into()))
        .child(form_row("Layer name", comment_input("Layer name", move || draft().name, move |t| edit(&|d| d.name = t.to_owned()))))
        .child(form_row("Mode", native_select("Layer mode", SelectWidth::Dialog(FILL_W), mode_name, mode_entries)))
        .child(value_field("Opacity", "%", move || draft().opacity, (0.0, 100.0), 100.0, move |v| edit(&|d| d.opacity = v)))
        .child(view().flex_row().gap(px(GAP)).child(side("Width", false)).child(side("Height", true)))
        .child(view().flex_row().gap(px(GAP)).child(offset("Offset X", false)).child(offset("Offset Y", true)))
        .child(fills)
        .child(dialog_buttons(close, || "Create layer".into(), ok));
    overlay(|| global::<NewLayerOpen>().get().0, "New Layer", close, p)
}

/// Image > Merge Visible Layers… (GIMP's defaults: expanded as necessary, within the active group, hidden layers kept).
#[derive(Clone, PartialEq)]
pub(super) struct MergeDraft {
    pub(super) open: bool,
    pub(super) merge: usize,
    pub(super) discard_invisible: bool,
    pub(super) any_level: bool,
}

impl Default for MergeDraft {
    fn default() -> Self {
        let on = |key: &str| prefs::get(key).is_some_and(|v| v == "true");
        Self { open: false, merge: pref_index("default-merge-type", 0).min(2), discard_invisible: on("default-merge-discard"), any_level: on("default-merge-any-level") }
    }
}

pub(super) const MERGE_TYPES: [&str; 3] = ["Expanded as necessary", "Clipped to image", "Clipped to bottom layer"];

pub(super) fn merge_dialog() -> impl IntoElement {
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
        .child(dialog_heading(|| "Merge Layers".into()))
        .child(kinds)
        .child(toggle_chip(|| "Merge within active group only".into(), move || !draft().any_level, move || edit(&|d| d.any_level = !d.any_level)))
        .child(toggle_chip(|| "Discard invisible layers".into(), move || draft().discard_invisible, move || edit(&|d| d.discard_invisible = !d.discard_invisible)))
        .child(dialog_buttons(close, || "Merge".into(), ok));
    overlay(move || draft().open, "Merge Layers", close, p)
}

pub(super) fn properties_dialog() -> impl IntoElement {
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
    let mut p = panel().min_w(px(DIALOG_W)).child(dialog_heading(|| "Image Properties".into()));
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

pub(super) fn settings_dialog() -> impl IntoElement {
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
        .child(dialog_heading(|| "Settings".into()))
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
