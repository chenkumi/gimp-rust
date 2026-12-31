//! 存檔、開檔、匯入與由檔案產生影像。

use super::*;

/// File > Save: writes the XCF the document lives in, or asks where when it has none yet.
pub(super) fn save_xcf() {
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
pub(super) fn start_save(path: std::path::PathBuf) {
    global::<FileStatus>().set(FileStatus(String::new()));
    session().save(path);
}

pub(super) fn save_xcf_as() {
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
pub(super) fn create_new() {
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
            if !d.comment.is_empty()
                && let Err(e) = s.set_new_comment(d.comment) {
                    eprintln!("comment failed: {e}");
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
pub(super) fn paste_as_new_image() {
    match Session::from_clipboard() {
        Ok(s) => {
            prepare_session(&s);
            workspace().add(s);
        }
        Err(e) => global::<FileStatus>().set(FileStatus(format!("Paste failed: {e}"))),
    }
}

/// Image > Duplicate: a copy of the active document in a new tab.
pub(super) fn duplicate_image() {
    match session().duplicate() {
        Ok(s) => {
            prepare_session(&s);
            workspace().add(s);
        }
        Err(e) => global::<FileStatus>().set(FileStatus(format!("Duplicate failed: {e}"))),
    }
}

/// Filters > Animation: the result opens in a new tab.
pub(super) fn animation_filter(op: gimp_engine::command::AnimationOp) {
    match session().animation(op) {
        Ok(s) => {
            prepare_session(&s);
            workspace().add(s);
        }
        Err(e) => global::<FileStatus>().set(FileStatus(format!("Animation filter failed: {e}"))),
    }
}

/// Colors > Components > Decompose / Compose: the images go into new tabs.
pub(super) fn open_images(label: &str, images: gimp_engine::Result<Vec<Session>>) {
    match images {
        Ok(images) => images.into_iter().for_each(|s| {
            prepare_session(&s);
            workspace().add(s);
        }),
        Err(e) => global::<FileStatus>().set(FileStatus(format!("{label} failed: {e}"))),
    }
}

pub(super) const COLOR_MODELS: &[&str] = &["RGB", "RGBA", "Alpha", "HSV", "HSL", "CMYK", "LAB", "LCH", "YCbCr ITU R470", "YCbCr ITU R709"];

pub(super) fn decompose_form() {
    use FieldKind::{Choice, Switch};
    open_form("Decompose", vec![field("Color model", Choice(COLOR_MODELS), 0.0), field("Decompose to layers", Switch, 1.0)], |v| {
        let Some(layer) = active_layer() else { return };
        open_images("Decompose", session().decompose(layer.id, v[0] as u32, v[1] != 0.0));
    });
}

pub(super) fn compose_form() {
    open_form("Compose", vec![field("Color model", FieldKind::Choice(COLOR_MODELS), 0.0)], |v| {
        open_images("Compose", session().new_images(|doc| gimp_engine::Command::Compose { doc, kind: v[0] as u32 }));
    });
}

pub(super) fn old_photo_form() {
    use FieldKind::{Number, Switch};
    open_form("Old Photo", vec![field("Defocus", Switch, 1.0), field("Border size", Number(0.0, 300.0), 20.0), field("Sepia", Switch, 1.0), field("Mottle", Switch, 0.0), field("Work on copy", Switch, 1.0)], |v| {
        run_script(Script::OldPhoto { defocus: v[0] != 0.0, border: v[1] as u32, sepia: v[2] != 0.0, mottle: v[3] != 0.0, copy: v[4] != 0.0 });
    });
}

pub(super) fn sample_colorize_form() {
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

pub(super) fn smooth_palette_form() {
    use FieldKind::Number;
    open_form("Smooth Palette", vec![field("Width", Number(2.0, 16384.0), 256.0), field("Height", Number(2.0, 16384.0), 64.0), field("Search depth", Number(1.0, 1024.0), 50.0)], |v| {
        let Some(layer) = active_layer() else { return };
        open_images("Smooth Palette", session().new_images(|doc| gimp_engine::Command::SmoothPalette { doc, layer: layer.id, width: v[0] as u32, height: v[1] as u32, tries: v[2] as u32 }));
    });
}

/// Colors > Map > Rearrange Colormap: sort the entries (GIMP's dialog sorts on hue, saturation or value, or reverses).
pub(super) fn rearrange_colormap_form() {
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
pub(super) fn set_colormap() {
    let Some(palette) = app_core::resources::palette(&model().palette) else { return };
    let colors = palette.colors.iter().map(|c| c.rgb).collect();
    session().run_command("Set Colormap", |doc| gimp_engine::Command::EditColormap { doc, change: gimp_engine::command::ColormapChange::Replace(colors) });
}

/// Filters > Animation > Playback: the composed frames and where playback is.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Playback(pub(super) Option<std::rc::Rc<Film>>);

#[derive(PartialEq)]
pub(super) struct Film {
    pub(super) size: (u32, u32),
    pub(super) frames: Vec<(u32, ImageSrc)>,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct PlayState {
    pub(super) frame: usize,
    pub(super) playing: bool,
    /// Index into [`PLAY_SPEEDS`].
    pub(super) speed: usize,
}

pub(super) const PLAY_SPEEDS: [(&str, f64); 5] = [("0.25×", 0.25), ("0.5×", 0.5), ("1×", 1.0), ("2×", 2.0), ("4×", 4.0)];

pub(super) fn play_animation() {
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

pub(super) fn step_frame(by: usize) {
    let Some(film) = global::<Playback>().get_untracked().0 else { return };
    let mut state = global::<PlayState>().get_untracked();
    state.frame = (state.frame + by) % film.frames.len().max(1);
    global::<PlayState>().set(state);
}

pub(super) fn playback_dialog() -> impl IntoElement {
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

pub(super) fn animation_entries() -> Vec<Entry> {
    use gimp_engine::command::AnimationOp as Op;
    [("Optimize (for GIF)", Op::Optimize), ("Optimize (Difference)", Op::OptimizeDifference), ("Unoptimize", Op::Unoptimize), ("Remove Backdrop", Op::RemoveBackdrop), ("Find Backdrop", Op::FindBackdrop)]
        .into_iter()
        .map(|(label, op)| entry(label, move || animation_filter(op)))
        .chain([entry("Playback…", play_animation)])
        .collect()
}

pub(super) fn screenshot_form() {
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
pub(super) fn open_files() {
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
pub(super) fn images_filter() -> FileFilter {
    let all = app_core::file_formats().into_iter().flat_map(|f| f.extensions).collect::<Vec<_>>();
    FileFilter::new(tr("Images"), all.iter().map(String::as_str))
}

/// A file waiting for the answers to its import questions, and the files after it.
#[derive(Clone, PartialEq)]
pub(super) struct Ask {
    pub(super) path: std::path::PathBuf,
    pub(super) info: app_core::ImportInfo,
    /// JPEG: turn the image upright; PNG: apply the offset; TIFF: the pages to open.
    pub(super) rotate: bool,
    pub(super) offset: bool,
    pub(super) pages: Vec<bool>,
    /// TIFF: keep the empty space above and left of the layers.
    pub(super) empty_space: bool,
    /// SVG: the width to rasterize at (the height follows). Raw data: the image width.
    pub(super) width: f64,
    /// Raw data: height, header bytes to skip and pixel layout.
    pub(super) height: f64,
    pub(super) skip: f64,
    pub(super) layout: &'static str,
    pub(super) rest: Vec<std::path::PathBuf>,
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct ImportAsk(pub(super) Option<Ask>);

/// The image just opened has its own colour profile: keep it or convert to sRGB; the files still to open.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ProfileAsk(pub(super) Option<Vec<std::path::PathBuf>>);

/// Opens each file in a new tab, one after another; the status bar names the one being read. A file with an import
/// question stops the queue until its dialog is answered.
pub(super) async fn open_paths(paths: Vec<std::path::PathBuf>) {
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
pub(super) async fn open_one(path: std::path::PathBuf, options: Vec<(String, gimp_engine::Value)>) -> bool {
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
pub(super) fn answer_import() {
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
pub(super) struct FormAsk(pub(super) Option<Form>);

#[derive(Clone, PartialEq)]
// `run` 只用來呼叫;相等比較是訊號判斷「有沒有變」用的。
#[allow(unpredictable_function_pointer_comparisons)]
pub(super) struct Form {
    pub(super) title: &'static str,
    pub(super) fields: Vec<Field>,
    pub(super) run: fn(&[f64]),
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Field {
    pub(super) label: &'static str,
    pub(super) kind: FieldKind,
    pub(super) value: f64,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum FieldKind {
    Number(f64, f64),
    Switch,
    Choice(&'static [&'static str]),
    /// Like `Choice`, as a drop-down: for lists too long to lay out as buttons.
    List(&'static [&'static str]),
}

pub(super) fn field(label: &'static str, kind: FieldKind, value: f64) -> Field {
    Field { label, kind, value }
}

pub(super) fn open_form(title: &'static str, fields: Vec<Field>, run: fn(&[f64])) {
    global::<FormAsk>().set(FormAsk(Some(Form { title, fields, run })));
}

pub(super) fn form_value(index: usize) -> f64 {
    global::<FormAsk>().get().0.and_then(|f| f.fields.get(index).map(|f| f.value)).unwrap_or(0.0)
}

pub(super) fn set_form_value(index: usize, value: f64) {
    let mut ask = global::<FormAsk>().get_untracked();
    if let Some(f) = ask.0.as_mut().and_then(|f| f.fields.get_mut(index)) {
        f.value = value;
    }
    global::<FormAsk>().set(ask);
}

pub(super) fn form_field(index: usize, field: Field) -> View {
    let label = field.label;
    match field.kind {
        FieldKind::Number(min, max) => view().child(size_field(label, image_ppi, move || Some(form_value(index)), min, max, move |v| set_form_value(index, v.clamp(min, max)))),
        FieldKind::Switch => view().child(check_box(move || label.to_owned(), move || form_value(index) != 0.0, move || set_form_value(index, f64::from(form_value(index) == 0.0)))),
        FieldKind::List(names) => {
            let entries = names.iter().copied().enumerate().map(|(n, name)| entry(name, move || set_form_value(index, n as f64))).collect::<Vec<_>>();
            view().child(panel::dropdown_row(label, move || names.get(form_value(index) as usize).copied().unwrap_or_default().to_owned(), entries))
        }
        FieldKind::Choice(names) => {
            let mut row = radio_row();
            for (n, name) in names.iter().copied().enumerate() {
                row = row.child(radio_chip(move || name.to_owned(), move || form_value(index) == n as f64, move || set_form_value(index, n as f64)));
            }
            view().flex_col().gap(px(GAP)).child(text(move || label.to_owned()).text_color(rgb(MUTED()))).child(row)
        }
    }
}

pub(super) fn form_dialog() -> impl IntoElement {
    let close = || global::<FormAsk>().set(FormAsk(None));
    // Rebuilt only when another form opens, so typing in a field keeps its focus.
    let shape = || global::<FormAsk>().get().0.map_or_else(Vec::new, |f| f.fields.iter().enumerate().map(|(i, x)| (i, f.title, Field { value: 0.0, ..*x })).collect());
    let row = |item: ReadSignal<(usize, &'static str, Field)>, _: ReadSignal<usize>| {
        let (index, _, field) = item.get_untracked();
        form_field(index, field)
    };
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| global::<FormAsk>().get().0.map_or_else(String::new, |f| f.title.to_owned()), close))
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

pub(super) fn wavelet_form() {
    use FieldKind::{Number, Switch};
    open_form("Wavelet Decompose", vec![field("Scales", Number(1.0, 7.0), 5.0), field("Create a layer group", Switch, 1.0), field("Add a layer mask to each scales layer", Switch, 0.0)], |v| {
        let Some(layer) = active_layer() else { return };
        session().run_command("Wavelet Decompose", |doc| gimp_engine::Command::WaveletDecompose { doc, layer: layer.id, scales: v[0] as u32, create_group: v[1] != 0.0, create_masks: v[2] != 0.0 });
    });
}

pub(super) fn import_dialog() -> impl IntoElement {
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
        .child(closable_heading(|| "Import Options".into(), || global::<ImportAsk>().set(ImportAsk(None))))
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
pub(super) fn ask_profile(rest: Vec<std::path::PathBuf>) {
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

pub(super) fn convert_to_srgb() {
    let (intent, black_point_compensation) = conversion_defaults();
    dispatch(Intent::ConvertProfile { profile: None, intent, black_point_compensation });
}

pub(super) fn conversion_defaults() -> (gimp_engine::RenderingIntent, bool) {
    use gimp_engine::RenderingIntent as Ri;
    let intent = [Ri::Perceptual, Ri::RelativeColorimetric, Ri::Saturation, Ri::AbsoluteColorimetric][pref_index("convert-intent", 1).min(3)];
    (intent, prefs::get("convert-bpc").is_none_or(|v| v == "true"))
}

pub(super) fn profile_dialog() -> impl IntoElement {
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
        .child(closable_heading(|| "Embedded Color Profile".into(), move || done(false)))
        .child(text(|| "The image has an embedded color profile.").text_color(rgb(TEXT())))
        .child(button_row().child(chip(|| "Keep".into(), || false, move || done(false))).child(primary_chip(|| "Convert to sRGB".into(), move || done(true))));
    overlay(|| global::<ProfileAsk>().get().0.is_some(), "Embedded Color Profile", move || done(false), content)
}

/// File > Open Location (`file_open_location`): http, https and ftp are downloaded with the system's curl into the
/// temporary folder and opened from there; anything else is a `file:` URL or a local path.
pub(super) async fn open_location(url: String) {
    let url = url.trim().to_owned();
    let lower = url.to_ascii_lowercase();
    if !["http://", "https://", "ftp://"].iter().any(|p| lower.starts_with(p)) {
        let path = if url.starts_with("file://") { file_path(&url) } else { Some(url.as_str().into()) };
        if let Some(path) = path.filter(|p| !p.as_os_str().is_empty()) {
            open_paths(vec![path]).await;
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

pub(super) fn copy_image_location() {
    let s = session();
    let Some(path) = s.overwrite_path().or_else(|| s.revert_path()) else {
        global::<FileStatus>().set(FileStatus("The image has no file yet".into()));
        return;
    };
    spawn_detached(async move {
        let _ = nsh_core::element::set_clipboard_text(path.display().to_string()).await;
    });
}
