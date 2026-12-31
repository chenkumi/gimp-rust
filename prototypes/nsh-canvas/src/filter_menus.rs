//! 外掛與顏色選單的項目、列印。

use super::*;

/// Filters > Plug-ins: what was found in the plug-in folder; no submenu when there is none.
pub(super) fn plugin_entries() -> Option<Entry> {
    use gimp_engine::Engine;
    let names: Vec<String> = session().engine().procedures().into_iter().filter(|p| p.name.starts_with("plugin:")).map(|p| p.name).collect();
    (!names.is_empty()).then(|| Entry::Sub("Plug-ins".to_owned(), names.iter().map(|n| generic_filter(n, &[])).collect()))
}

/// Menu labels and argument names must be `&'static str`: keep one leaked copy per distinct text.
pub(super) fn leak_str(text: String) -> &'static str {
    thread_local!(static TEXTS: RefCell<std::collections::BTreeMap<String, &'static str>> = RefCell::default());
    TEXTS.with(|t| *t.borrow_mut().entry(text.clone()).or_insert_with(|| Box::leak(text.into_boxed_str())))
}

pub(super) fn color_label(group: &str, item: &str) -> &'static str {
    leak_str(format!("{group} {item}"))
}

/// The File > Print… layout dialog is open.
#[cfg(all(windows, target_pointer_width = "64"))]
#[derive(Clone, Default, PartialEq)]
pub(super) struct PrintAsk(pub(super) bool);

/// The layout as last used (GIMP's Image Settings tab).
#[cfg(all(windows, target_pointer_width = "64"))]
#[derive(Clone, Default, PartialEq)]
pub(super) struct PrintChoices(pub(super) print::PrintLayout);

/// File > Print…: the layout first, then the system's printer dialog.
pub(super) fn print_image() {
    #[cfg(all(windows, target_pointer_width = "64"))]
    {
        global::<PrintChoices>().set(PrintChoices(saved_print_layout()));
        global::<PrintAsk>().set(PrintAsk(true));
    }
}

/// The layout kept in the preferences (GIMP saves its Image Settings tab).
#[cfg(all(windows, target_pointer_width = "64"))]
pub(super) fn saved_print_layout() -> print::PrintLayout {
    let saved = prefs::get("print-layout").unwrap_or_default();
    let v: Vec<f64> = saved.split(',').filter_map(|n| n.parse().ok()).collect();
    match v[..] {
        [xres, yres, center, left, top, full, marks] => print::PrintLayout { xres, yres, center: center as u8, left, top, full_page: full != 0.0, crop_marks: marks != 0.0 },
        _ => Default::default(),
    }
}

/// File > Contact Sheet:選一個資料夾,把裡面的影像排成 `index<N>.jpg` 寫回去(白字黑底,同 GIMP 的預設)。
pub(super) fn contact_sheet(size: usize) {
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
pub(super) fn page_setup() {
    #[cfg(all(windows, target_pointer_width = "64"))]
    std::thread::spawn(print::page_setup);
}

#[cfg(all(windows, target_pointer_width = "64"))]
pub(super) fn run_print() {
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
pub(super) fn print_panel() -> View {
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
        .child(closable_heading(|| "Print".into(), || global::<PrintAsk>().set(PrintAsk(false))))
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
pub(super) fn print_preview() -> impl IntoElement {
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

pub(super) fn print_dialog() -> impl IntoElement {
    #[cfg(all(windows, target_pointer_width = "64"))]
    {
        let shown = || global::<PrintAsk>().get().0;
        let content = view().child(when(shown, print_panel));
        placed_overlay(false, shown, "Print", || global::<PrintAsk>().set(PrintAsk(false)), content)
    }
    #[cfg(not(all(windows, target_pointer_width = "64")))]
    view()
}
