//! 檢視:翻轉旋轉、全螢幕、顯示濾鏡、縮放與捲動。

use super::*;

/// GIMP `gimp_image_init`:紅色 50%。
pub(super) fn quick_mask_color() -> gimp_engine::Rgba {
    model().quick_mask_color.unwrap_or(gimp_engine::Rgba { r: 1.0, g: 0.0, b: 0.0, a: 0.5 })
}

/// View > Flip and Rotate of the active display; kept per image with the viewport (`swap_view`).
#[derive(Clone, Default, PartialEq)]
pub(super) struct Turn(pub(super) ViewTurn);

/// The other View menu settings of the canvas (GIMP `GimpDisplayOptions`: both boundaries are on by default).
#[derive(Clone, PartialEq)]
pub(super) struct ViewShow {
    /// View > Shade unpaintable area。
    pub(super) mute: bool,
    pub(super) layer_boundary: bool,
    pub(super) canvas_boundary: bool,
    /// Padding colour: `None` from the theme, else the colour (0..1).
    pub(super) padding: Option<[f32; 3]>,
    /// Which padding entry is checked: 0 theme, 1 light check, 2 dark check, 3 foreground colour.
    pub(super) padding_mode: u8,
    pub(super) fullscreen: bool,
    pub(super) sample_points: bool,
    /// View > Dot for Dot is off: "100%" shows the image at its physical size (by its resolution).
    pub(super) physical_size: bool,
    /// View > Display Filters, in the order they were switched on: three bits each from the low end, 1..3 colour
    /// deficiency (protan, deutan, tritan), 4 gamma, 5 contrast.
    pub(super) filters: u32,
    pub(super) gamma: f32,
    pub(super) contrast: f32,
    pub(super) exposure: f32,
}

impl Default for ViewShow {
    fn default() -> Self {
        Self { mute: true, layer_boundary: true, canvas_boundary: true, padding: None, padding_mode: 0, fullscreen: false, sample_points: true, physical_size: false, filters: 0, gamma: 1.0, contrast: 1.0, exposure: 0.0 }
    }
}

/// A canvas position as the pointer reports it, in the unturned view the viewport maps to.
pub(super) fn unturned(x: f32, y: f32) -> (f32, f32) {
    let size = global::<ViewSize>().get_untracked();
    global::<Turn>().get_untracked().0.unturn((x, y), (size.0, size.1))
}

/// The other way, for what is placed over the canvas.
pub(super) fn turned(x: f32, y: f32) -> (f32, f32) {
    let size = global::<ViewSize>().get();
    global::<Turn>().get().0.turn((x, y), (size.0, size.1))
}

pub(super) fn set_padding(mode: u8) {
    let checks = global::<Checks>().get_untracked();
    let pair = renderer::checks_of(checks.0, 0, check_rgb(global::<CheckColors>().get_untracked().0));
    let padding = match mode {
        1 => Some([pair[0], pair[1], pair[2]]),
        2 => Some([pair[3], pair[4], pair[5]]),
        3 => {
            Some(model().foreground.map(|v| v as f32 / 255.0))
        }
        4 => {
            let c = prefs::get("padding-color").and_then(|v| u32::from_str_radix(&v, 16).ok()).unwrap_or(0x808080);
            Some([16, 8, 0].map(|at| ((c >> at) & 0xff) as f32 / 255.0))
        }
        _ => None,
    };
    global::<ViewShow>().update(|v| (v.padding, v.padding_mode) = (padding, mode));
}

/// The view settings that fullscreen and the normal window each keep for themselves (`GimpDisplayOptionsFullscreen`).
#[derive(Clone, Copy)]
pub(super) struct ShowSet {
    pub(super) menubar: bool,
    pub(super) statusbar: bool,
    pub(super) rulers: bool,
    pub(super) scrollbars: bool,
    pub(super) layer_boundary: bool,
    pub(super) canvas_boundary: bool,
    pub(super) sample_points: bool,
    pub(super) padding: Option<[f32; 3]>,
    pub(super) padding_mode: u8,
}

/// GIMP's fullscreen defaults: nothing but the image, on black.
pub(super) const FULLSCREEN_SHOW: ShowSet = ShowSet { menubar: false, statusbar: false, rulers: false, scrollbars: false, layer_boundary: false, canvas_boundary: false, sample_points: false, padding: Some([0.0; 3]), padding_mode: u8::MAX };

thread_local! {
    /// The set of the mode that is not showing.
    pub(super) static OTHER_SHOW: Cell<ShowSet> = const { Cell::new(FULLSCREEN_SHOW) };
}

pub(super) fn swap_show() {
    let (chrome, view) = (global::<Chrome>().get_untracked(), global::<ViewShow>().get_untracked());
    let next = OTHER_SHOW.replace(ShowSet { menubar: chrome.menubar, statusbar: chrome.statusbar, rulers: chrome.rulers, scrollbars: chrome.scrollbars, layer_boundary: view.layer_boundary, canvas_boundary: view.canvas_boundary, sample_points: view.sample_points, padding: view.padding, padding_mode: view.padding_mode });
    set_chrome(|c| (c.menubar, c.statusbar, c.rulers, c.scrollbars) = (next.menubar, next.statusbar, next.rulers, next.scrollbars));
    global::<ViewShow>().update(|v| (v.layer_boundary, v.canvas_boundary, v.sample_points, v.padding, v.padding_mode) = (next.layer_boundary, next.canvas_boundary, next.sample_points, next.padding, next.padding_mode));
}

pub(super) fn toggle_fullscreen() {
    swap_show();
    let on = !global::<ViewShow>().get_untracked().fullscreen;
    global::<ViewShow>().update(|v| v.fullscreen = on);
    nsh_core::element::desktop::current_window().set_mode(if on { nsh_core::desktop::WindowMode::FullScreen } else { nsh_core::desktop::WindowMode::Normal });
}

/// The View menu from its groups: `zoom`, `show`, `snap`, `color` (management) and the last `appearance` rows.
pub(super) fn view_menu_entries(zoom: Vec<Entry>, mut show: Vec<Entry>, snap: Vec<Entry>, color: Vec<Entry>, appearance: Vec<Entry>) -> Vec<Entry> {
    let rotate = |label: &str, degrees: f32| entry(label, move || global::<Turn>().update(|t| t.0.rotate(degrees)));
    let padding = |label: &str, mode: u8| check_entry(label, move || global::<ViewShow>().get().padding_mode == mode, move || set_padding(mode));
    show.extend([
        check_entry("Shade unpaintable area", || global::<ViewShow>().get().mute, || global::<ViewShow>().update(|v| v.mute = !v.mute)),
        check_entry("Show layer boundary", || global::<ViewShow>().get().layer_boundary, || global::<ViewShow>().update(|v| v.layer_boundary = !v.layer_boundary)),
        check_entry("Show canvas boundary", || global::<ViewShow>().get().canvas_boundary, || global::<ViewShow>().update(|v| v.canvas_boundary = !v.canvas_boundary)),
        check_entry("Show sample points", || global::<ViewShow>().get().sample_points, || global::<ViewShow>().update(|v| v.sample_points = !v.sample_points)),
    ]);
    let mut all = vec![
        Entry::Sub("Zoom".into(), zoom),
        Entry::Sub(
            "Flip and Rotate".into(),
            vec![
                check_entry("Flip horizontally", || global::<Turn>().get().0.flip_h, || global::<Turn>().update(|t| t.0.flip(true))),
                check_entry("Flip vertically", || global::<Turn>().get().0.flip_v, || global::<Turn>().update(|t| t.0.flip(false))),
                Entry::Sep,
                rotate("Rotate 15° clockwise", 15.0),
                rotate("Rotate 15° counter-clockwise", -15.0),
                rotate("Rotate 90° clockwise", 90.0),
                rotate("Rotate 90° counter-clockwise", -90.0),
                rotate("Rotate 180°", 180.0),
                Entry::Sep,
                options("Rotation Angle", vec![Entry::Field("Rotation angle", Rc::new(|| global::<Turn>().get().0.angle as f64), Rc::new(|v| global::<Turn>().update(|t| t.0.angle = (v as f32).rem_euclid(360.0))), (-360.0, 360.0))]),
                entry("Reset flip and rotate", || global::<Turn>().set(Turn::default())),
            ],
        ),
        Entry::Sub("Show".into(), show),
        Entry::Sub("Snap".into(), snap),
        Entry::Sub("Color Management".into(), color),
        Entry::Sub("Display Filters".into(), display_filter_entries()),
        Entry::Sep,
        entry("Shrink wrap", shrink_wrap),
        check_entry("Dot for dot", || !global::<ViewShow>().get().physical_size, toggle_dot_for_dot),
        check_entry("Fullscreen", || global::<ViewShow>().get().fullscreen, toggle_fullscreen),
        Entry::Sep,
        Entry::Sub("Padding Color".into(), vec![padding("From theme", 0), padding("Light check color", 1), padding("Dark check color", 2), padding("Foreground color", 3), entry("Custom…", || global::<ColorAsk>().set(ColorAsk(3)))]),
    ];
    all.extend(appearance);
    all
}

/// The stack of filters as a list, first applied first.
pub(super) fn filter_stack(mut code: u32) -> Vec<u8> {
    std::iter::from_fn(|| {
        let k = (code & 7) as u8;
        code >>= 3;
        (k != 0).then_some(k)
    })
    .collect()
}

/// Switches a filter on (on top of the stack) or off.
pub(super) fn toggle_filter(code: u32, kind: u8) -> u32 {
    let mut stack = filter_stack(code);
    match stack.iter().position(|k| *k == kind) {
        Some(at) => drop(stack.remove(at)),
        None => stack.push(kind),
    }
    stack.iter().rev().fold(0, |code, k| (code << 3) | u32::from(*k))
}

/// GIMP's Display Filters stack; each kind once here, without Clip Warning (8-bit display values never clip).
pub(super) fn display_filter_entries() -> Vec<Entry> {
    let kind = |label: &str, k: u8| check_entry(label, move || filter_stack(global::<ViewShow>().get().filters).contains(&k), move || global::<ViewShow>().update(|v| v.filters = toggle_filter(v.filters, k)));
    vec![
        check_entry("No filter", || global::<ViewShow>().get().filters == 0, || global::<ViewShow>().update(|v| v.filters = 0)),
        kind("Protanopia", 1),
        kind("Deuteranopia", 2),
        kind("Tritanopia", 3),
        kind("Gamma", 4),
        kind("High contrast", 5),
        kind("ACES RRT", 6),
        Entry::Sep,
        options("Filter Settings", vec![
        Entry::Field("Gamma value", Rc::new(|| global::<ViewShow>().get().gamma as f64), Rc::new(|x| global::<ViewShow>().update(|v| v.gamma = x as f32)), (0.01, 10.0)),
        Entry::Field("Contrast cycles", Rc::new(|| global::<ViewShow>().get().contrast as f64), Rc::new(|x| global::<ViewShow>().update(|v| v.contrast = x as f32)), (0.01, 10.0)),
        Entry::Field("ACES exposure", Rc::new(|| global::<ViewShow>().get().exposure as f64), Rc::new(|x| global::<ViewShow>().update(|v| v.exposure = x as f32)), (-10.0, 10.0)),
        ]),
    ]
}

/// The zoom that counts as 100%. With Dot for Dot off (`gimp_display_shell_scale_set_dot_for_dot`) an image inch covers
/// a screen inch: the monitor resolution (Preferences > Display, GIMP's default 96) over the image's resolution (non-square
/// pixels use the horizontal value).
pub(super) fn view_unit() -> f32 {
    if global::<ViewShow>().get().physical_size { (pref_value("monitor-resolution", 96.0) / session().model().resolution.x) as f32 } else { 1.0 }
}

/// The zoom percentage stays, the pixels on screen change.
pub(super) fn toggle_dot_for_dot() {
    let mut v = effective_vp();
    let size = global::<ViewSize>().get();
    let old = view_unit();
    global::<ViewShow>().update(|s| s.physical_size = !s.physical_size);
    let factor = view_unit() / old;
    (v.pan_x, v.pan_y) = (size.0 / 2.0 - (size.0 / 2.0 - v.pan_x) * factor, size.1 / 2.0 - (size.1 / 2.0 - v.pan_y) * factor);
    v.zoom *= factor;
    store_vp(v);
}

pub(super) fn effective_vp() -> Viewport {
    let size = global::<ViewSize>().get();
    match global::<Vp>().get().0 {
        Some([zoom, pan_x, pan_y]) => Viewport { zoom, pan_x, pan_y },
        None => {
            let (iw, ih) = session().image_size();
            // Preferences > Display 的初始縮放:貼合視窗或 1:1(置中)。
            if pref_index("initial-zoom", 0) == 1 {
                let zoom = view_unit();
                return Viewport { zoom, pan_x: (size.0 - iw as f32 * zoom) / 2.0, pan_y: (size.1 - ih as f32 * zoom) / 2.0 };
            }
            fit_with_margin(iw as f32, ih as f32, size.0, size.1, FIT_MARGIN)
        }
    }
}

/// 符合視窗時四周留 `margin`,貼邊的控制點才抓得到(GIMP 是貼滿,這裡刻意不同)。
pub(crate) fn fit_with_margin(iw: f32, ih: f32, w: f32, h: f32, margin: f32) -> Viewport {
    let mut v = Viewport::fit(iw, ih, (w - 2.0 * margin).max(1.0), (h - 2.0 * margin).max(1.0));
    v.pan_by(margin, margin);
    v
}

/// The part of the image the canvas shows, in image pixels; `None` before the canvas has a size.
pub(super) fn visible_rect() -> Option<gimp_engine::Rect> {
    let size = global::<ViewSize>().get_untracked();
    let (w, h) = (size.0, size.1);
    let (iw, ih) = session().image_size();
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let vp = effective_vp();
    let (x0, y0) = vp.screen_to_image(0.0, 0.0);
    let (x1, y1) = vp.screen_to_image(w, h);
    let clamp = |v: f32, max: u32| v.clamp(0.0, max as f32) as u32;
    let (left, top) = (clamp(x0.min(x1), iw), clamp(y0.min(y1), ih));
    let (right, bottom) = (clamp(x0.max(x1), iw), clamp(y0.max(y1), ih));
    Some(gimp_engine::Rect::new(left as i32, top as i32, right - left, bottom - top))
}

pub(super) fn store_vp(v: Viewport) {
    remember_zoom(v.zoom);
    global::<Vp>().set(Vp(Some([v.zoom, v.pan_x, v.pan_y])));
}

thread_local! {
    /// View > Revert Zoom (`gimp_display_shell_scale_save_revert_values`): the viewport before the last zoom change,
    /// and when zooming last happened. Changes closer than `SCALE_TIMEOUT` (2 s) count as one.
    pub(super) static REVERT_ZOOM: Cell<(Option<[f32; 3]>, Option<Instant>)> = const { Cell::new((None, None)) };
}

pub(super) fn remember_zoom(new_zoom: f32) {
    let Some(old @ [zoom, ..]) = global::<Vp>().get_untracked().0 else { return };
    if zoom == new_zoom {
        return;
    }
    let (saved, last) = REVERT_ZOOM.get();
    let keep = last.is_some_and(|t| t.elapsed().as_secs() < 2);
    REVERT_ZOOM.set((if keep { saved } else { Some(old) }, Some(Instant::now())));
}

pub(super) fn revert_zoom() {
    let (Some([zoom, pan_x, pan_y]), _) = REVERT_ZOOM.get() else { return };
    // Reverting saves the current one, so a second revert goes back.
    REVERT_ZOOM.set((REVERT_ZOOM.get().0, None));
    store_vp(Viewport { zoom, pan_x, pan_y });
}

/// Stores a viewport the user scrolled or zoomed, keeping the image reachable.
pub(super) fn store_user_vp(mut v: Viewport) {
    let size = global::<ViewSize>().get();
    let (iw, ih) = session().image_size();
    clamp_pan(&mut v, (size.0, size.1), (iw as f32, ih as f32));
    store_vp(v);
}

/// Every image keeps its own zoom, scroll, flip and rotation (GIMP keeps them per display): stores the ones of the image
/// being left and brings back those of the image now shown, which starts whole the first time.
pub(super) fn swap_view(ws: &Workspace) {
    thread_local! {
        static SHOWN: RefCell<Option<Session>> = const { RefCell::new(None) };
        static VIEWS: RefCell<Vec<(Session, Vp, Turn)>> = const { RefCell::new(Vec::new()) };
    }
    let (now, open) = (ws.active(), ws.sessions());
    let left = SHOWN.replace(Some(now.clone()));
    VIEWS.with_borrow_mut(|views| {
        if let Some(left) = left.filter(|s| !s.is_same(&now)) {
            views.retain(|v| !v.0.is_same(&left));
            views.push((left, global::<Vp>().get_untracked(), global::<Turn>().get_untracked()));
        }
        views.retain(|v| open.iter().any(|s| s.is_same(&v.0)));
        let (vp, turn) = views.iter().find(|v| v.0.is_same(&now)).map_or_else(Default::default, |v| (v.1.clone(), v.2.clone()));
        global::<Vp>().set(vp);
        global::<Turn>().set(turn);
    });
}
