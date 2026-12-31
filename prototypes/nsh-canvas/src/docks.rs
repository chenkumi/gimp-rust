//! 其他停駐面板。

use super::*;

pub(super) fn folded(bit: u32) -> bool {
    global::<Folded>().get().0 & bit != 0
}

/// A section title that folds its section when pressed.
/// The Histogram panel's channel and scale (Windows > Dockable Dialogs > Histogram).
#[derive(Clone, PartialEq)]
pub(super) struct HistoView {
    pub(super) channel: app_core::HistogramChannel,
    pub(super) log: bool,
    /// The bins the statistics cover (`gimphistogramview.c` start / end, both inclusive); `None` = all of them.
    /// Dragging over the graph sets it; choosing a channel resets it.
    pub(super) range: Option<(usize, usize)>,
    /// Show the perceptual (stored) values; off = linear light, the editor's default.
    pub(super) perceptual: bool,
    /// *Compute unique colors*.
    pub(super) unique: bool,
}

impl Default for HistoView {
    fn default() -> Self {
        Self { channel: app_core::HistogramChannel::Value, log: false, range: None, perceptual: false, unique: false }
    }
}

pub(super) const HISTO_COLUMNS: usize = 64;
pub(super) const HISTO_H: f32 = 96.0;
/// The Navigation picture fits a square of this side.
/// Preferences > Display 的導覽預覽大小。
pub(super) fn nav_side() -> f32 {
    let _ = global::<ShortcutGen>().get();
    [140.0, 200.0, 260.0][pref_index("nav-size", 1).min(2)]
}

thread_local! {
    /// The Navigation picture as an image source, kept while the overview it was made from stays the same.
    pub(super) static OVERVIEW_SRC: RefCell<Option<(usize, ImageSrc)>> = const { RefCell::new(None) };
    /// The ruler drag in progress makes a sample point (Shift held when it started) instead of a guide.
    pub(super) static SAMPLE_DRAG: Cell<bool> = const { Cell::new(false) };
}

thread_local! {
    /// The Images panel's thumbnails, by document index, kept while the overview they were made from stays the same.
    pub(super) static DOC_THUMBS: RefCell<std::collections::HashMap<usize, (usize, ImageSrc)>> = RefCell::new(Default::default());
}

/// Thumbnail of document `index` and its size on screen (the image's aspect inside `THUMB_SIDE`).
pub(super) fn doc_thumbnail(index: usize) -> Option<(ImageSrc, f32, f32)> {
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

pub(super) const THUMB_SIDE: f32 = 40.0;

pub(super) fn overview_src() -> Option<ImageSrc> {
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
pub(super) fn nav_box() -> (f32, f32) {
    let (w, h) = session().image_size();
    let scale = nav_side() / w.max(h).max(1) as f32;
    ((w as f32 * scale).max(1.0), (h as f32 * scale).max(1.0))
}

/// The part of the image the view shows, as fractions of the image (left, top, right, bottom), clipped to the image.
pub(super) fn view_fractions() -> [f32; 4] {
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
pub(super) fn scrollbar(horizontal: bool) -> impl IntoElement {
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
pub(super) fn navigation_section() -> impl IntoElement {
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
    pub(super) static SELECTION_SRC: RefCell<Option<((u64, u64, u32, u32), ImageSrc)>> = const { RefCell::new(None) };
}

pub(super) fn selection_src() -> ImageSrc {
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
pub(super) fn selection_editor_section() -> impl IntoElement {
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
    pub(super) static STRIPS: RefCell<HashMap<(String, [u8; 8]), ImageSrc>> = RefCell::new(HashMap::new());
    /// Pattern previews by name.
    pub(super) static TILES: RefCell<HashMap<String, ImageSrc>> = RefCell::new(HashMap::new());
}

pub(super) fn gradient_row(item: ReadSignal<String>, _index: ReadSignal<usize>) -> impl IntoElement {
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

thread_local! {
    /// Brush thumbnails by name.
    pub(super) static BRUSH_TIPS: RefCell<HashMap<String, ImageSrc>> = RefCell::new(HashMap::new());
}

pub(super) const BRUSH_TILE: usize = 48;

/// The brush drawn black on white in a `BRUSH_TILE` square, scaled down when larger.
pub(super) fn brush_tip(name: &str) -> ImageSrc {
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
pub(super) fn brushes_section() -> impl IntoElement {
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
            .tooltip(hint(move || name.clone()))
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
                    .child(dock_more({
                    let mut more = vec![entry("Import…", import_resource)];
                    more.extend(resource_entries(app_core::resources::ResourceKind::Brush, || model().brush_name));
                    more
                })))
        },
    ))
}

/// GIMP's Copy Location / Show in File Manager of a resource dock; brushes and patterns also get Open as Image.
pub(super) fn resource_entries(kind: app_core::resources::ResourceKind, name: fn() -> String) -> Vec<Entry> {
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
            drop(nsh_core::element::set_clipboard_item(item));
        }), entry("Show in File Manager", move || {
            if let Some(path) = file() {
                reveal(&path);
            }
        })];
    if kind == ResourceKind::Brush {
        list.push(entry("Open as image", move || {
            // 參數產生的筆刷(`.vbr`)不是影像,GIMP 停用這一項。
            let Some(path) = file() else { return };
            if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("vbr")) {
                global::<FileStatus>().set(FileStatus("A generated brush is not an image".into()));
            } else {
                spawn_detached(open_paths(vec![path]));
            }
        }));
    }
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

pub(super) fn save_gradient_as_pov() {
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
pub(super) fn save_as(title: &'static str, file_name: String, filter: FileFilter, data: Vec<u8>) {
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

pub(super) fn save_gradient_as_css() {
    let Some(gradient) = app_core::resources::gradient(&model().gradient) else { return };
    save_as("Save Gradient as CSS", format!("{}.css", gradient.name), FileFilter::new(tr("CSS"), ["css"]), app_core::resources::gradient_to_css(&gradient).into_bytes());
}

pub(super) fn export_palette_as_kpl() {
    let Some(palette) = app_core::resources::palette(&model().palette) else { return };
    save_as("Export as KPL", format!("{}.kpl", palette.name), FileFilter::new(tr("Krita palette"), ["kpl"]), app_core::resources::palette_to_kpl(&palette));
}

pub(super) fn export_histogram() {
    match session().histogram_csv() {
        Ok(csv) => save_as("Export Histogram", "histogram.csv".into(), FileFilter::new(tr("CSV"), ["csv"]), csv.into_bytes()),
        Err(e) => global::<FileStatus>().set(FileStatus(format!("Export failed: {e}"))),
    }
}

/// What the gradient name field holds until Rename is pressed.
#[derive(Clone, Default, PartialEq)]
pub(super) struct GradientName(pub(super) String);

pub(super) fn import_resource() {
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
pub(super) struct PaletteImport {
    pub(super) open: bool,
    pub(super) colors: f64,
    pub(super) interval: f64,
    pub(super) selection_only: bool,
}

impl Default for PaletteImport {
    fn default() -> Self {
        Self { open: false, colors: 256.0, interval: 1.0, selection_only: false }
    }
}

pub(super) fn palette_import_dialog() -> impl IntoElement {
    let now = || global::<PaletteImport>().get();
    let edit = |f: &dyn Fn(&mut PaletteImport)| {
        let mut p = global::<PaletteImport>().get_untracked();
        f(&mut p);
        global::<PaletteImport>().set(p);
    };
    let close = move || edit(&|p| p.open = false);
    let content = panel()
        .min_w(px(DIALOG_W))
        .child(closable_heading(|| "Import Palette".into(), close))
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

pub(super) fn gradient_tools() -> impl IntoElement {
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

/// Gradients: the list with a preview in the current colours; the chosen one is what the Gradient tool draws.
pub(super) fn gradients_section() -> impl IntoElement {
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

/// Which other resource is waiting for its second Delete press.
#[derive(Clone, Default, PartialEq)]
pub(super) struct PendingDelete(pub(super) String);

/// Deleting removes a file, so it takes a second press; `key` names the thing that would go.
/// 刪除資源檔要按兩次:第一次把圖示換成「確認刪除」。
pub(super) fn dock_delete(key: impl Fn() -> String + Clone + 'static, run: impl Fn() + Clone + 'static) -> impl IntoElement {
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
pub(super) fn dock_more(entries: Vec<Entry>) -> impl IntoElement {
    native_dropdown(
        button().accessibility_label(tr("More actions")).tooltip(hint(|| "More actions".into())).w(px(PANEL_H)).h(px(PANEL_H)).flex_row().items_center().justify_center().text_color(rgb(TEXT())).child(icon("more", 16.0)),
        entries,
    )
}


/// The entry "Swap with…" was pressed on; the next swatch pressed trades places with it.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct SwapFrom(pub(super) Option<usize>);

/// The colormap of an indexed image: picking a swatch selects the entry and makes it the foreground colour.
pub(super) fn colormap_section() -> impl IntoElement {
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
pub(super) struct PaletteName(pub(super) String);

/// Sort by a channel, smallest first (`palette-sort.py`); "Reverse order" turns the palette around.
pub(super) fn palette_sort_entries() -> Vec<Entry> {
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
pub(super) fn palettes_section() -> impl IntoElement {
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
pub(super) fn patterns_section() -> impl IntoElement {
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
pub(super) fn choice_section(title: &'static str, bit: u32, home: &'static str, option: &'static str) -> impl IntoElement {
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
pub(super) fn mypaint_buttons() -> impl IntoElement {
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
pub(super) fn saved_dynamics() -> impl IntoElement {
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
pub(super) struct PresetsSerial(pub(super) u64);

pub(super) fn presets_changed() {
    global::<PresetsSerial>().set(PresetsSerial(global::<PresetsSerial>().get_untracked().0 + 1));
}

/// Tool Presets: pressing a name sets the tool, its options and its brush, pattern and gradient as they were saved.
pub(super) fn presets_section() -> impl IntoElement {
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
pub(super) struct FontMapDraft {
    pub(super) filter: String,
    pub(super) use_name: bool,
    pub(super) labels: bool,
    pub(super) active_colors: bool,
}

impl Default for FontMapDraft {
    fn default() -> Self {
        Self { filter: "Sans".into(), use_name: false, labels: true, active_colors: false }
    }
}

pub(super) fn font_map_controls() -> impl IntoElement {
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

pub(super) fn fonts_section() -> impl IntoElement {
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
pub(super) fn pointer_pixel() -> Option<(i32, i32)> {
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
pub(super) fn pointer_section() -> impl IntoElement {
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

pub(super) const PICK_MODES: [(&str, gimp_engine::ColorPickMode); 10] = [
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

pub(super) fn pick_mode_name(mode: gimp_engine::ColorPickMode) -> String {
    PICK_MODES.iter().find(|m| m.1 == mode).map_or_else(String::new, |m| m.0.to_owned())
}

pub(super) fn pointer_mode() -> gimp_engine::ColorPickMode {
    gimp_engine::ColorPickMode::from_index(color_value("pointer", "mode", gimp_engine::ColorPickMode::RgbU8.index() as f64) as u32)
}

/// One sample point: its number and position, its colour in the chosen mode, a menu for the mode and a button to remove it.
pub(super) fn sample_point_row(item: ReadSignal<app_core::SamplePointRow>, index: ReadSignal<usize>) -> impl IntoElement {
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
pub(super) fn images_section() -> impl IntoElement {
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
pub(super) struct ListSerial(pub(super) u32);

pub(super) fn lists_changed() {
    let n = global::<ListSerial>().get_untracked().0;
    global::<ListSerial>().set(ListSerial(n + 1));
}

/// GIMP's Document History dock: the Open Recent list; pressing a file opens it.
pub(super) fn document_history_section() -> impl IntoElement {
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
pub(super) fn buffers_section() -> impl IntoElement {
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

pub(super) fn sample_points_section() -> impl IntoElement {
    view()
        .flex_col()
        .child(hairline())
        .child(section_header("Sample Points", 256))
        .child(when(|| !folded(256), || view().flex_col().child(each(|| model().sample_points, |p: &app_core::SamplePointRow| p.id.0, sample_point_row))))
}

/// The graph's columns: each takes four bins (their maximum), as a height in 0..1 of the channel's maximum.
/// The histogram the dock shows (linear or perceptual).
pub(super) fn dock_histogram() -> Option<std::sync::Arc<app_core::Histogram>> {
    session().dock_histogram(!global::<HistoView>().get().perceptual)
}

pub(super) fn histogram_columns() -> Vec<(usize, f32)> {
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

pub(super) fn histogram_stats() -> String {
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

pub(super) fn histogram_section() -> impl IntoElement {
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
pub(super) fn history_row(item: ReadSignal<(usize, gimp_engine::HistoryId, String)>, _index: ReadSignal<usize>) -> impl IntoElement {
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
pub(super) fn history_rows() -> Vec<(usize, gimp_engine::HistoryId, String)> {
    let m = model();
    // Starts computing the current step's picture.
    let _ = session().overview();
    std::iter::once((0, m.history_initial, "Original".to_owned())).chain(m.history.iter().enumerate().map(|(i, (id, label))| (i + 1, *id, label.clone()))).collect()
}

pub(super) fn history_section() -> impl IntoElement {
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
pub(super) fn list_steps<Id: Copy + 'static>(run: fn(&dyn Fn(&[(Id, bool)]) -> Option<Id>)) -> Vec<Entry> {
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

pub(super) fn channel_row(item: ReadSignal<app_core::ChannelRow>, _index: ReadSignal<usize>) -> impl IntoElement {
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
pub(super) fn path_row(item: ReadSignal<app_core::PathRow>, _index: ReadSignal<usize>) -> impl IntoElement {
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
                    let state = move || model().paths.into_iter().find(|p| p.id == id).is_some_and(|p| [p.locks.strokes, p.locks.position, p.locks.visibility][which as usize]);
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
pub(super) fn paths_section() -> impl IntoElement {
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
pub(super) fn channels_section() -> impl IntoElement {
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
pub(super) fn component_rows() -> impl IntoElement {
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
pub(super) fn copy_path(path: Option<gimp_engine::PathId>) {
    match session().export_paths(path) {
        Ok(svg) => {
            drop(set_clipboard_text(svg));
        }
        Err(e) => global::<FileStatus>().set(FileStatus(format!("Copy failed: {e}"))),
    }
}

pub(super) fn paste_path() {
    spawn_detached(async move {
        let text = clipboard_text().await;
        dispatch(Intent::ImportPaths(text.to_string()));
    });
}

pub(super) fn import_paths() {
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

pub(super) fn export_paths(path: Option<gimp_engine::PathId>) {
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
pub(super) const SIDE_SECTIONS: [u32; 24] = [4, 32, 512, 65536, 32768, 1024, 2048, 4096, 262144, 524288, 8192, 131072, 64, 16384, 1048576, 2097152, 4194304, 8388608, 33554432, 16777216, 128, 256, 16, 8];

/// The order the user dragged them into (`panel-order`); panels it does not name keep their default place at the end.
pub(super) fn panel_order() -> Vec<u32> {
    let _ = global::<ShortcutGen>().get();
    let mut order: Vec<u32> = prefs::get("panel-order").unwrap_or_default().split(',').filter_map(|b| b.parse().ok()).filter(|b| SIDE_SECTIONS.contains(b)).collect();
    order.dedup();
    let rest: Vec<u32> = SIDE_SECTIONS.into_iter().filter(|b| !order.contains(b)).collect();
    order.extend(rest);
    order
}

/// Moves the panel `from` to where `to` is (dragging a header onto another).
pub(super) fn move_panel(from: u32, to: u32) {
    let mut order = panel_order();
    let (Some(a), Some(b)) = (order.iter().position(|&x| x == from), order.iter().position(|&x| x == to)) else { return };
    let moved = order.remove(a);
    order.insert(b, moved);
    set_preference("panel-order", &order.iter().map(u32::to_string).collect::<Vec<_>>().join(","));
}

#[derive(Clone, Copy)]
pub(super) struct DragSection(pub(super) u32);

pub(super) fn side_section(bit: u32) -> impl IntoElement {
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

pub(super) fn section_header(label: &'static str, bit: u32) -> impl IntoElement {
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

pub(super) fn hairline() -> impl IntoElement {
    view().h(px(1.0)).bg(rgb(BORDER()))
}
