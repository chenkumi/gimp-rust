//! Gfig 與 Image Map 的編輯器對話框。狀態與檔案格式在 `app-core`(`gfig`、`image_map`),這裡只畫預覽、收輸入。

use std::cell::RefCell;
use std::rc::Rc;

use app_core::gfig::{Figure, Kind, Style};
use app_core::image_map::{ImageMap, MapFormat, Tool};

use super::*;

/// 底圖長邊的上限(螢幕像素)。
const BOARD: u32 = 480;

#[derive(Clone, Copy, Default, PartialEq)]
struct EditorOpen(u8);

/// 編輯器內容改變就加一,讓預覽與清單重畫。
#[derive(Clone, Copy, Default, PartialEq)]
struct EditorRev(u32);

#[derive(Clone, Copy, PartialEq)]
struct GfigOptions {
    tool: Option<Kind>,
    sides: i32,
    turns: i32,
    width: f32,
    /// 0 無、1 前景、2 背景。
    stroke: u8,
    fill: u8,
    snap: bool,
    spacing: i32,
}

impl Default for GfigOptions {
    fn default() -> Self {
        Self { tool: Some(Kind::Line), sides: 5, turns: 4, width: 2.0, stroke: 1, fill: 0, snap: false, spacing: 30 }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct MapTool(Tool);

impl Default for MapTool {
    fn default() -> Self {
        MapTool(Tool::Rect)
    }
}

struct Backdrop {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    scale: f32,
}

thread_local! {
    static BACKDROP: RefCell<Backdrop> = const { RefCell::new(Backdrop { w: 1, h: 1, rgba: Vec::new(), scale: 1.0 }) };
    static FIGURE: RefCell<Figure> = RefCell::new(Figure::default());
    static MAP: RefCell<(usize, ImageMap)> = RefCell::new((0, ImageMap::default()));
}

fn changed() {
    global::<EditorRev>().update(|r| r.0 = r.0.wrapping_add(1));
}

fn close() {
    global::<EditorOpen>().set(EditorOpen(0));
}

fn open(which: u8) {
    if no_document() {
        return;
    }
    match session().editor_backdrop(BOARD) {
        Ok((w, h, rgba, scale)) => {
            BACKDROP.set(Backdrop { w, h, rgba, scale });
            global::<EditorOpen>().set(EditorOpen(which));
            changed();
        }
        Err(e) => global::<FileStatus>().set(FileStatus(e.to_string())),
    }
}

pub(super) fn open_gfig() {
    FIGURE.with_borrow_mut(|f| *f = Figure::default());
    open(1);
}

pub(super) fn open_image_map() {
    // 同一張影像再開,保留畫過的區域。
    let key = session().key();
    MAP.with_borrow_mut(|m| {
        if m.0 != key {
            *m = (key, ImageMap::default());
        }
    });
    open(2);
}

// ───── 預覽的繪製 ─────

fn dot(rgba: &mut [u8], w: u32, h: u32, x: i32, y: i32, c: [u8; 3]) {
    if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
        let at = ((y as u32 * w + x as u32) * 4) as usize;
        rgba[at..at + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
    }
}

fn line(rgba: &mut [u8], w: u32, h: u32, a: (f32, f32), b: (f32, f32), thick: f32, c: [u8; 3]) {
    let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil().clamp(1.0, 4096.0) as i32;
    let r = (thick / 2.0).clamp(0.0, 64.0) as i32;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let (x, y) = ((a.0 + (b.0 - a.0) * t) as i32, (a.1 + (b.1 - a.1) * t) as i32);
        for dy in -r..=r {
            for dx in -r..=r {
                dot(rgba, w, h, x + dx, y + dy, c);
            }
        }
    }
}

fn polyline(rgba: &mut [u8], w: u32, h: u32, points: &[(f32, f32)], closed: bool, thick: f32, c: [u8; 3]) {
    let n = points.len();
    for i in 0..n.saturating_sub(usize::from(!closed)) {
        line(rgba, w, h, points[i], points[(i + 1) % n], thick, c);
    }
}

fn fill(rgba: &mut [u8], w: u32, h: u32, points: &[(f32, f32)], c: [u8; 3]) {
    for y in 0..h {
        let fy = y as f32 + 0.5;
        let mut xs: Vec<f32> = (0..points.len())
            .filter_map(|i| {
                let (a, b) = (points[i], points[(i + 1) % points.len()]);
                ((a.1 > fy) != (b.1 > fy)).then(|| a.0 + (fy - a.1) / (b.1 - a.1) * (b.0 - a.0))
            })
            .collect();
        xs.sort_by(f32::total_cmp);
        for span in xs.chunks_exact(2) {
            for x in (span[0].round() as i32).max(0)..(span[1].round() as i32).min(w as i32) {
                dot(rgba, w, h, x, y as i32, c);
            }
        }
    }
}

fn handle(rgba: &mut [u8], w: u32, h: u32, at: (f32, f32), c: [u8; 3]) {
    for dy in -3..=3 {
        for dx in -3..=3 {
            dot(rgba, w, h, at.0 as i32 + dx, at.1 as i32 + dy, c);
        }
    }
}

fn bytes(c: gimp_engine::Rgba) -> [u8; 3] {
    [c.r, c.g, c.b].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

const SELECTED: [u8; 3] = [255, 128, 0];
const OUTLINE: [u8; 3] = [0, 160, 255];

fn preview(which: u8) -> ImageSrc {
    BACKDROP.with_borrow(|b| {
        let (w, h, k) = (b.w, b.h, b.scale);
        let mut out = b.rgba.clone();
        out.resize((w * h * 4) as usize, 0);
        over_checks(&mut out, w, &renderer::checks_of(global::<Checks>().get_untracked().0, 0, check_rgb(global::<CheckColors>().get_untracked().0)));
        let scaled = |p: &[(f32, f32)]| p.iter().map(|p| (p.0 * k, p.1 * k)).collect::<Vec<_>>();
        if which == 1 {
            FIGURE.with_borrow(|f| {
                for (i, o) in f.objects.iter().enumerate() {
                    let (points, closed) = o.outline();
                    let points = scaled(&points);
                    if let Some(c) = o.style.fill.filter(|_| points.len() > 2) {
                        fill(&mut out, w, h, &points, bytes(c));
                    }
                    if let Some(c) = o.style.stroke {
                        polyline(&mut out, w, h, &points, closed, o.style.width * k, bytes(c));
                    }
                    if f.selected == Some(i) {
                        polyline(&mut out, w, h, &points, closed, 0.0, SELECTED);
                        o.points.iter().for_each(|&p| handle(&mut out, w, h, (p.0 as f32 * k, p.1 as f32 * k), SELECTED));
                    }
                }
            });
        } else {
            MAP.with_borrow(|(_, m)| {
                for (i, a) in m.areas.iter().enumerate() {
                    let color = if m.selected == Some(i) { SELECTED } else { OUTLINE };
                    let closed = !(m.creating && i + 1 == m.areas.len());
                    polyline(&mut out, w, h, &scaled(&a.shape.outline()), closed, 1.0, color);
                    if m.selected == Some(i) {
                        a.shape.handles().iter().for_each(|&p| handle(&mut out, w, h, (p.0 as f32 * k, p.1 as f32 * k), color));
                    }
                }
            });
        }
        ImageSrc::rgba(w, h, out)
    })
}

/// 可拖曳的預覽;`on` 收 (階段, 影像座標, 抓取距離)。
fn board(which: u8, on: impl Fn(nsh_core::TouchPhase, (i32, i32), f32) + 'static) -> impl IntoElement {
    let (w, h) = BACKDROP.with_borrow(|b| (b.w as f32, b.h as f32));
    view()
        .w(px(w))
        .h(px(h))
        .test_id("editor-board")
        .child(image(move || {
            let _ = global::<EditorRev>().get();
            preview(which)
        })
        .w_full()
        .h_full())
        .on_touch(move |e: &nsh_core::TouchEvent| {
            let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
            let k = BACKDROP.with_borrow(|b| b.scale);
            on(e.phase, ((p.location.x.0 / k).round() as i32, (p.location.y.0 / k).round() as i32), 6.0 / k);
            changed();
        })
}

fn text_field(label: &'static str, value: impl Fn() -> String + 'static, set: impl Fn(&str) + 'static) -> impl IntoElement {
    form_row(
        label,
        nsh_core::element::input()
            .label(label)
            .value(move || {
                let _ = global::<EditorRev>().get();
                value()
            })
            .on_change(move |t: &str| set(t))
            .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
            .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
            .w(px(280.0))
            .h(px(FIELD_H))
            .px_2()
            .rounded(px(RADIUS))
            .bg(rgb(BTN()))
            .border_1()
            .border_color(rgb(BORDER()))
            .text_color(rgb(TEXT())),
    )
}

fn row() -> View {
    view().flex_row().flex_wrap().items_center().gap(px(GAP))
}

fn button_(label: &'static str, run: impl Fn() + 'static) -> impl IntoElement {
    chip(move || label.into(), || false, move || {
        run();
        changed();
    })
}

// ───── Gfig ─────

fn style_of(o: GfigOptions) -> Style {
    let pick = |which: u8| {
        let c = match which {
            1 => model().foreground,
            2 => model().background,
            _ => return None,
        };
        let [r, g, b] = c.map(|v| f32::from(v) / 255.0);
        Some(gimp_engine::Rgba { r, g, b, a: 1.0 })
    };
    Style { stroke: pick(o.stroke), width: o.width, fill: pick(o.fill) }
}

/// 改選項;有選取的物件時一起套用到它。
fn gfig_option(change: impl Fn(&mut GfigOptions)) {
    let mut o = global::<GfigOptions>().get_untracked();
    change(&mut o);
    global::<GfigOptions>().set(o);
    FIGURE.with_borrow_mut(|f| {
        f.snap = if o.snap { o.spacing } else { 0 };
        if let Some(object) = f.selected.and_then(|i| f.objects.get_mut(i)) {
            object.style = style_of(o);
            match object.kind {
                Kind::Poly | Kind::Star => object.extra = o.sides,
                Kind::Spiral => object.extra = o.turns,
                _ => {}
            }
        }
    });
    changed();
}

fn gfig_edit(run: impl Fn(&mut Figure)) {
    FIGURE.with_borrow_mut(|f| run(f));
}

fn gfig_file(save: bool) {
    spawn_detached(async move {
        let filter = FileFilter::new("Gfig", ["gfig", "fig"]);
        let note = if save {
            match FileDialog::new().title("Save Gfig").button_label("Save").file_name("figure.gfig").filter(filter).save_file().await {
                Ok(Some(file)) => std::fs::write(&file, FIGURE.with_borrow(Figure::save)).map(|()| format!("Saved {}", file.display())).map_err(|e| format!("Save failed: {e}")),
                Ok(None) => return,
                Err(e) => Err(format!("Save failed: {e}")),
            }
        } else {
            match FileDialog::new().title("Open Gfig").button_label("Open").filter(filter).open_file().await {
                Ok(Some(file)) => std::fs::read_to_string(&file)
                    .map_err(|e| e.to_string())
                    .and_then(|t| Figure::load(&t))
                    .map(|loaded| {
                        // 加到現有圖形上。
                        FIGURE.with_borrow_mut(|f| f.objects.extend(loaded.objects));
                        format!("Opened {}", file.display())
                    })
                    .map_err(|e| format!("Open failed: {e}")),
                Ok(None) => return,
                Err(e) => Err(format!("Open failed: {e}")),
            }
        };
        global::<FileStatus>().set(FileStatus(note.unwrap_or_else(|e| e)));
        changed();
    });
}

fn gfig_panel() -> View {
    let mut tools = row().child(chip(|| "Select".into(), || global::<GfigOptions>().get().tool.is_none(), || {
        gfig_edit(Figure::finish);
        gfig_option(|o| o.tool = None);
    }));
    for kind in Kind::ALL {
        tools = tools.child(chip(move || kind.label().into(), move || global::<GfigOptions>().get().tool == Some(kind), move || {
            // 換工具時取消選取,新的選項不改到舊物件。
            gfig_edit(|f| {
                f.finish();
                f.selected = None;
            });
            gfig_option(|o| o.tool = Some(kind));
        }));
    }
    let paint_choice = |label: &'static str, fill: bool| {
        let mut r = row().child(view().w(px(56.0)).child(text(move || label).text_color(rgb(MUTED()))));
        for (i, name) in ["None", "Foreground", "Background"].into_iter().enumerate() {
            let i = i as u8;
            r = r.child(chip(move || name.into(), move || { let o = global::<GfigOptions>().get(); (if fill { o.fill } else { o.stroke }) == i }, move || gfig_option(|o| if fill { o.fill = i } else { o.stroke = i })));
        }
        r
    };
    let number = |label: &'static str, get: fn(GfigOptions) -> f64, range: (f64, f64), set: fn(&mut GfigOptions, f64)| {
        row()
            .child(text(move || label).text_color(rgb(MUTED())))
            .child(named_number_field(Some(label.into()), FIELD_S, move || Some(get(global::<GfigOptions>().get())), Some(range.0), Some(range.1), move |v| gfig_option(|o| set(o, v))))
    };
    panel()
        .child(heading(|| "Gfig".into()))
        .child(tools)
        .child(board(1, |phase, at, reach| {
            let o = global::<GfigOptions>().get_untracked();
            FIGURE.with_borrow_mut(|f| {
                f.snap = if o.snap { o.spacing } else { 0 };
                match phase {
                    nsh_core::TouchPhase::Start => {
                        let extra = match o.tool {
                            Some(Kind::Spiral) => o.turns,
                            Some(Kind::Bezier) => 0,
                            _ => o.sides,
                        };
                        f.press(at, o.tool, extra, style_of(o), reach);
                    }
                    nsh_core::TouchPhase::Move => f.drag_to(at),
                    _ => f.release(at),
                }
            });
        }))
        .child(paint_choice("Stroke", false))
        .child(paint_choice("Fill", true))
        .child(row()
            .child(number("Width", |o| f64::from(o.width), (1.0, 500.0), |o, v| o.width = v as f32))
            .child(number("Sides", |o| f64::from(o.sides), (3.0, 200.0), |o, v| o.sides = v.round() as i32))
            .child(number("Turns", |o| f64::from(o.turns), (-100.0, 100.0), |o, v| o.turns = v.round() as i32))
            .child(chip(|| "Snap to grid".into(), || global::<GfigOptions>().get().snap, || gfig_option(|o| o.snap = !o.snap)))
            .child(number("Spacing", |o| f64::from(o.spacing), (2.0, 500.0), |o, v| o.spacing = v.round() as i32)))
        .child(row()
            .child(button_("Finish shape", || gfig_edit(Figure::finish)))
            .child(button_("Close curve", || gfig_edit(|f| {
                f.finish();
                if let Some(o) = f.selected.and_then(|i| f.objects.get_mut(i)).filter(|o| o.kind == Kind::Bezier) {
                    o.extra = i32::from(o.extra == 0);
                }
            })))
            .child(button_("Delete", || gfig_edit(Figure::delete_selected)))
            .child(button_("Raise", || gfig_edit(|f| f.raise_selected(true))))
            .child(button_("Lower", || gfig_edit(|f| f.raise_selected(false))))
            .child(button_("Open…", || gfig_file(false)))
            .child(button_("Save…", || gfig_file(true))))
        .child(dialog_buttons(close, || "OK".into(), || {
            gfig_edit(Figure::finish);
            let objects = FIGURE.with_borrow(|f| f.objects.clone());
            close();
            if !objects.is_empty() {
                run_script(Script::Gfig(objects));
            }
        }))
}

// ───── Image Map ─────

fn map_edit(run: impl Fn(&mut ImageMap)) {
    MAP.with_borrow_mut(|(_, m)| run(m));
}

fn map_read<T: Default>(get: impl Fn(&ImageMap) -> T) -> T {
    MAP.with_borrow(|(_, m)| get(m))
}

fn map_save(format: MapFormat) {
    map_edit(ImageMap::finish);
    spawn_detached(async move {
        let stem = model().doc_name;
        let (extension, filter) = match format {
            MapFormat::Csim => ("html", "HTML"),
            _ => ("map", "Image map"),
        };
        let picked = FileDialog::new().title("Save Image Map").button_label("Save").file_name(format!("{stem}.{extension}")).filter(FileFilter::new(filter, [extension])).save_file().await;
        let note = match picked {
            Ok(Some(file)) => {
                let (w, h) = session().image_size();
                let text = map_read(|m| m.write(format, &stem, gimp_engine::Size { w, h }));
                std::fs::write(&file, text).map_or_else(|e| format!("Save failed: {e}"), |()| format!("Saved {}", file.display()))
            }
            Ok(None) => return,
            Err(e) => format!("Save failed: {e}"),
        };
        global::<FileStatus>().set(FileStatus(note));
    });
}

fn map_open() {
    spawn_detached(async move {
        let note = match FileDialog::new().title("Open Image Map").button_label("Open").filter(FileFilter::new("Image map", ["html", "htm", "map"])).open_file().await {
            Ok(Some(file)) => std::fs::read_to_string(&file)
                .map_err(|e| e.to_string())
                .and_then(|t| ImageMap::parse(&t))
                .map(|loaded| {
                    MAP.with_borrow_mut(|(_, m)| *m = loaded);
                    format!("Opened {}", file.display())
                })
                .unwrap_or_else(|e| format!("Open failed: {e}")),
            Ok(None) => return,
            Err(e) => format!("Open failed: {e}"),
        };
        global::<FileStatus>().set(FileStatus(note));
        changed();
    });
}

fn map_panel() -> View {
    let mut tools = row();
    for (tool, name) in [(Tool::Select, "Select"), (Tool::Rect, "Rectangle"), (Tool::Circle, "Circle"), (Tool::Poly, "Polygon")] {
        tools = tools.child(chip(move || name.into(), move || global::<MapTool>().get().0 == tool, move || {
            map_edit(ImageMap::finish);
            global::<MapTool>().set(MapTool(tool));
            changed();
        }));
    }
    let selected = |get: fn(&app_core::image_map::Area) -> &String| move || map_read(|m| m.selected.and_then(|i| m.areas.get(i)).map(|a| get(a).clone()).unwrap_or_default());
    let set_selected = |set: fn(&mut app_core::image_map::Area, String)| move |t: &str| {
        let t = t.to_owned();
        map_edit(|m| {
            if let Some(a) = m.selected.and_then(|i| m.areas.get_mut(i)) {
                set(a, t.clone());
            }
        });
    };
    let info = |get: fn(&ImageMap) -> &String| move || map_read(|m| get(m).clone());
    let set_info = |set: fn(&mut ImageMap, String)| move |t: &str| {
        let t = t.to_owned();
        map_edit(|m| set(m, t.clone()));
    };
    let count = text(|| {
        let _ = global::<EditorRev>().get();
        map_read(|m| match m.selected {
            Some(i) => format!("Area {} of {}", i + 1, m.areas.len()),
            None => format!("{} areas", m.areas.len()),
        })
    })
    .text_color(rgb(MUTED()));
    panel()
        .child(heading(|| "Image Map".into()))
        .child(tools.child(count))
        .child(board(2, |phase, at, reach| {
            let tool = global::<MapTool>().get_untracked().0;
            map_edit(|m| match phase {
                nsh_core::TouchPhase::Start => m.press(at, tool, reach),
                nsh_core::TouchPhase::Move => m.drag_to(at),
                _ => m.release(),
            });
        }))
        .child(text_field("URL", selected(|a| &a.url), set_selected(|a, t| a.url = t)))
        .child(text_field("Alt text", selected(|a| &a.alt), set_selected(|a, t| a.alt = t)))
        .child(text_field("Default URL", info(|m| &m.default_url), set_info(|m, t| m.default_url = t)))
        .child(text_field("Title", info(|m| &m.title), set_info(|m, t| m.title = t)))
        .child(text_field("Author", info(|m| &m.author), set_info(|m, t| m.author = t)))
        .child(text_field("Description", info(|m| &m.description), set_info(|m, t| m.description = t)))
        .child(row()
            .child(button_("Finish polygon", || map_edit(ImageMap::finish)))
            .child(button_("Delete", || map_edit(ImageMap::delete_selected)))
            .child(button_("Move up", || map_edit(|m| m.move_selected(true))))
            .child(button_("Move down", || map_edit(|m| m.move_selected(false))))
            .child(button_("From paths", || map_edit(|m| {
                let _ = session().image_map_from_paths(m);
            })))
            .child(button_("Open…", map_open))
            .child(button_("Save CSIM…", || map_save(MapFormat::Csim)))
            .child(button_("Save CERN…", || map_save(MapFormat::Cern)))
            .child(button_("Save NCSA…", || map_save(MapFormat::Ncsa))))
        .child(row().justify_end().child(chip(|| "Close".into(), || false, close)))
}

pub(super) fn dialogs() -> impl IntoElement {
    let dialog = |which: u8, label: &'static str, content: Rc<dyn Fn() -> View>| {
        when(move || global::<EditorOpen>().get().0 == which, move || {
            let frame = view().absolute().top_0().left_0().right_0().bottom_0().flex_col().items_center().justify_center();
            nsh_base::dialog().label(label).animation(nsh_core::ModalAnimation::None).on_cancel(close).child(frame.child(content()))
        })
    };
    view().child(dialog(1, "Gfig", Rc::new(gfig_panel))).child(dialog(2, "Image Map", Rc::new(map_panel)))
}
