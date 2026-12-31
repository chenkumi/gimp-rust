//! 對話框的草稿狀態。

use super::*;

/// Settings > Layout fields: `None` until edited (the fields then show the document's values).
#[derive(Clone, Default, PartialEq)]
pub(super) struct LayoutDraft {
    pub(super) w: Option<f64>,
    pub(super) h: Option<f64>,
    pub(super) xres: Option<f64>,
    pub(super) yres: Option<f64>,
    pub(super) unit: Option<gimp_engine::Unit>,
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct SettingsOpen(pub(super) bool);

/// Image > Print Size is showing.
#[derive(Clone, Default, PartialEq)]
pub(super) struct PrintSizeOpen(pub(super) bool);

/// Image > Convert color profile: the target profile (name and bytes; `None` = built-in sRGB), intent and black point compensation.
/// The defaults are GIMP's (`image-convert-profile-intent`, `image-convert-profile-black-point-compensation`).
#[derive(Clone, PartialEq)]
pub(super) struct ConvertDraft {
    pub(super) profile: Option<(String, Vec<u8>)>,
    pub(super) intent: gimp_engine::RenderingIntent,
    pub(super) bpc: bool,
}

impl Default for ConvertDraft {
    fn default() -> Self {
        let (intent, bpc) = conversion_defaults();
        Self { profile: None, intent, bpc }
    }
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct ConvertOpen(pub(super) bool);

#[derive(Clone, Default, PartialEq)]
pub(super) struct DisplayOpen(pub(super) bool);

/// View > Transparency: `transparency-type` (0 light, 1 mid-tone, 2 dark, 3 white only, 4 gray only, 5 black only) and
/// `transparency-size` (0 small, 1 medium, 2 large) of `gimpdisplayconfig.c`; the defaults are GIMP's.
#[derive(Clone, PartialEq)]
pub(super) struct Checks(pub(super) usize, pub(super) usize);

/// `transparency-custom-color1/2` as 0xRRGGBB; the defaults are `GIMP_CHECKS_CUSTOM_COLOR1/2` (the mid-tone greys).
#[derive(Clone, PartialEq)]
pub(super) struct CheckColors(pub(super) [u32; 2]);

impl Default for CheckColors {
    fn default() -> Self {
        Self([0x999999, 0x666666])
    }
}

pub(super) fn check_rgb(c: [u32; 2]) -> [[f32; 3]; 2] {
    c.map(|c| [(c >> 16 & 255) as f32 / 255.0, (c >> 8 & 255) as f32 / 255.0, (c & 255) as f32 / 255.0])
}

impl Default for Checks {
    fn default() -> Self {
        Self(1, 1)
    }
}

/// The width of the right-hand panel column, which the user drags (`SIDE_W` at first).
#[derive(Clone, PartialEq)]
pub(super) struct SideWidth(pub(super) f32);

/// The width of the right-hand column, for the tests of dragging its handle.
pub fn side_width() -> f32 {
    f32::from_bits(SIDE_WIDTH_SEEN.load(std::sync::atomic::Ordering::Relaxed))
}

/// The last width the handle set (a signal cannot be read from a test's thread).
pub(super) static SIDE_WIDTH_SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

impl Default for SideWidth {
    fn default() -> Self {
        Self(SIDE_W)
    }
}

/// A brush dynamics response curve being edited: the option's name and label and the editor.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ResponseCurve(pub(super) Option<(String, String, app_core::curve_editor::CurveEditor)>);

/// Colors > Curves: whether the dialog is open, and the curves being edited (kept between openings).
#[derive(Clone, Default, PartialEq)]
pub(super) struct CurvesOpen(pub(super) bool);

#[derive(Clone, Default, PartialEq)]
pub(super) struct CurvesDraft(pub(super) app_core::curve_editor::CurveEditor);

/// The Colors / Filters dialog that is open (`None` = closed). Every filter with options opens it; the values are the menu's
/// draft ([`ColorDraft`]), so they stay between openings.
#[derive(Clone, Default)]
pub(super) struct AdjustOpen(pub(super) Option<Rc<DialogSpec>>);

impl PartialEq for AdjustOpen {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

/// The filter of the active layer's stack whose values the open dialog is changing (`None` = the dialog adds a filter).
#[derive(Clone, Default, PartialEq)]
pub(super) struct EffectEdit(pub(super) Option<(gimp_engine::LayerId, gimp_engine::EffectId)>);

thread_local! {
    /// Every filter dialog by its procedure, so a filter in the stack can reopen it.
    pub(super) static DIALOGS: RefCell<std::collections::BTreeMap<&'static str, Rc<DialogSpec>>> = RefCell::default();
}

/// Shows the values being chosen: a new filter (kept editable unless "Merge filter" is on) or the one being edited.
pub(super) fn preview_values(label: &'static str, proc: &'static str, args: Vec<(&'static str, f64)>) {
    if let Some((layer, effect)) = global::<EffectEdit>().get_untracked().0 {
        session().preview_effect_edit(label, layer, effect, Some(args));
    } else if color_value("filter", "merge", 0.0) != 0.0 {
        session().preview_procedure(label, proc, Some(args));
    } else {
        session().preview_effect(label, proc, args);
    }
}

/// "Merge filter", off by default as in GIMP; an edited filter stays where it is.
pub(super) fn merge_toggle(again: impl Fn() + 'static) -> impl IntoElement {
    let again = Rc::new(again);
    // 直排加置中:核取方塊在 Curves 的按鈕列裡要和按鈕對齊。
    view().flex_col().justify_center().child(when(
        || global::<EffectEdit>().get().0.is_none(),
        move || {
            let again = again.clone();
            check_box(|| "Merge filter".into(), || color_value("filter", "merge", 0.0) != 0.0, move || {
                set_color_value("filter", "merge", if color_value("filter", "merge", 0.0) != 0.0 { 0.0 } else { 1.0 });
                again();
            })
        },
    ))
}

/// Whether the filter of this procedure has a dialog to edit it with.
pub(super) fn editable_effect(proc: &str) -> bool {
    proc == "gimp:curves" || DIALOGS.with(|d| d.borrow().contains_key(proc))
}

/// Reopens the dialog of a filter in the stack with its current values.
pub(super) fn edit_effect(layer: gimp_engine::LayerId, effect: gimp_engine::EffectId, proc: &str) {
    let args = session().effect_args(layer, effect);
    let value = |key: &str| args.iter().find(|(k, _)| k == key).map(|&(_, v)| v);
    if proc == "gimp:curves" {
        let mut d = global::<CurvesDraft>().get();
        d.0.load(&args);
        global::<CurvesDraft>().set(d);
        global::<EffectEdit>().set(EffectEdit(Some((layer, effect))));
        global::<CurvesOpen>().set(CurvesOpen(true));
    } else if let Some(spec) = DIALOGS.with(|d| d.borrow().get(proc).cloned()) {
        for (key, default) in spec.keys() {
            set_color_value(spec.filter, key, value(key).unwrap_or(default));
        }
        global::<EffectEdit>().set(EffectEdit(Some((layer, effect))));
        global::<AdjustOpen>().set(AdjustOpen(Some(spec)));
    }
}

/// A picker of the filter dialog is waiting for a click on the image (the dialog is hidden meanwhile).
#[derive(Clone, Default, PartialEq)]
pub(super) struct AdjustPick(pub(super) Option<PickTarget>);

/// What a click on the image sets (`gimp_filter_tool_add_color_picker`).
#[derive(Clone, Copy, PartialEq)]
pub(super) enum PickTarget {
    Levels(app_core::levels_pick::Pick),
    /// A colour option; the empty key is Color to Alpha's red, green and blue sliders.
    Color(&'static str),
    /// Color to Alpha's thresholds: the largest channel difference from its colour (`threshold_picked`).
    Threshold(&'static str),
    /// A centre: the x and y keys, and whether they are fractions of the layer (GEGL's relative coordinates) or pixels.
    Point(&'static str, &'static str, bool),
}

/// The presets row: a serial that changes with the stored list, and the preset last chosen (the one Delete removes).
#[derive(Clone, Default, PartialEq)]
pub(super) struct PresetState {
    pub(super) serial: u64,
    pub(super) selected: Option<String>,
}

/// The next drag on the image changes the open dialog's brightness and contrast.
#[derive(Clone, Default, PartialEq)]
pub(super) struct AdjustDrag(pub(super) bool);

/// What a filter's option beyond the sliders is: a choice of one (title, choices) or an on / off switch (label).
#[derive(Clone)]
pub(super) enum ExtraWidget {
    Choice(String, Vec<(String, f64)>),
    Toggle(String),
    /// A choice of one of the image's layers (title, whether "None" is allowed). The list is read while the dialog is
    /// shown: the menus are built before the layers they will offer exist.
    Layer(String, bool),
    /// One number of Convolution Matrix; all of them show together as the 5 × 5 grid.
    Cell,
}

/// The layers a filter's second input can be (`ExtraWidget::Layer`).
pub(super) fn input_layers(optional: bool) -> Vec<(String, f64)> {
    let layers = model().layers.clone();
    let none = optional.then(|| ("None".to_owned(), 0.0));
    none.into_iter().chain(layers.iter().filter(|l| !l.group).map(|l| (l.name.clone(), l.id.0 as f64))).collect()
}

/// One choice or switch of a filter: the key it is sent under, its default and how it is shown.
#[derive(Clone)]
pub(super) struct Extra {
    pub(super) key: &'static str,
    pub(super) default: f64,
    pub(super) widget: ExtraWidget,
}

/// A filter's dialog: label, draft prefix, procedure, sliders, choices and switches. `histogram` lists the parameters that are
/// bins (0–255) to draw as lines over the layer's histogram (Levels, Threshold). `ranges` (Hue-Saturation's colour ranges,
/// Levels' channels) make `ranged` sliders per range: the first range uses the plain key, range N the key `name-N`, and a
/// choice of the range (draft key `range`) says which one the sliders show.
pub(super) struct DialogSpec {
    pub(super) label: &'static str,
    pub(super) filter: &'static str,
    pub(super) proc: &'static str,
    pub(super) params: Vec<ColorParam>,
    pub(super) ranged: Vec<ColorParam>,
    pub(super) ranges: &'static [&'static str],
    pub(super) extras: Vec<Extra>,
    pub(super) histogram: Option<&'static [&'static str]>,
    /// Levels: the Auto button and the black, gray and white point pickers.
    pub(super) levels_tools: bool,
    /// 通用對話框:欄位照這個順序(程序宣告的參數順序,即 GEGL 的順序)。其他對話框留空。
    pub(super) declared: Vec<&'static str>,
}

pub(super) fn range_key(range: usize, name: &'static str) -> &'static str {
    if range == 0 { name } else { leak_str(format!("{name}-{range}")) }
}

impl DialogSpec {
    /// Every draft key with its default: the plain parameters, every range's sliders and the extras.
    pub(super) fn keys(&self) -> Vec<(&'static str, f64)> {
        let mut k: Vec<_> = self.params.iter().map(|&(k, _, d, _)| (k, d)).collect();
        for r in 0..self.ranges.len() {
            k.extend(self.ranged.iter().map(|&(n, _, d, _)| (range_key(r, n), d)));
        }
        k.extend(self.extras.iter().map(|e| (e.key, e.default)));
        k
    }
    /// The procedure's arguments from the draft.
    pub(super) fn args(&self) -> Vec<(&'static str, f64)> {
        self.keys().into_iter().map(|(k, d)| (k, self.value(k, d))).collect()
    }
    /// A draft value. A layer that is not there (any more) falls back to "None", or to the active layer when the input is
    /// required.
    pub(super) fn value(&self, key: &'static str, default: f64) -> f64 {
        let v = color_value(self.filter, key, default);
        match self.extras.iter().find(|e| e.key == key).map(|e| &e.widget) {
            Some(&ExtraWidget::Layer(_, optional)) if !input_layers(optional).iter().any(|c| c.1 == v) => {
                if optional { 0.0 } else { model().layers.iter().find(|l| l.active).map_or(0.0, |l| l.id.0 as f64) }
            }
            _ => v,
        }
    }
    /// The arguments with the blending options that differ from their defaults (GIMP's Blending Options).
    pub(super) fn blended_args(&self) -> Vec<(&'static str, f64)> {
        let mut args = self.args();
        for (key, default) in [("filter-opacity", 100.0), ("filter-mode", replace_mode())] {
            let v = color_value(self.filter, key, default);
            if v != default {
                args.push((key, v));
            }
        }
        let clip = color_value(self.filter, "filter-clip", clip_default(self.proc));
        // 沒給就用引擎的預設;編輯堆疊裡的濾鏡時一律送出,才能改回預設。
        if clip != clip_default(self.proc) || global::<EffectEdit>().get_untracked().0.is_some() {
            args.push(("filter-clip", clip));
        }
        args
    }
    /// Shows the result on the canvas; with Split view only on one side of the layer.
    pub(super) fn preview(&self) {
        let mut args = self.blended_args();
        if global::<EffectEdit>().get_untracked().0.is_none() && color_value(self.filter, "split", 0.0) != 0.0 {
            args.push(("split-side", color_value(self.filter, "split-side", 1.0)));
            args.push(("split-at", color_value(self.filter, "split-at", 50.0) / 100.0));
        }
        preview_values(self.label, self.proc, args);
    }
    /// Sets one draft value and shows the result.
    pub(super) fn set(&self, key: &'static str, v: f64) {
        set_color_value(self.filter, key, v);
        if self.proc == "gimp:newsprint" {
            let group = key.trim_end_matches(|c: char| c.is_ascii_digit());
            if ["pattern", "period", "angle"].contains(&group) && color_value(self.filter, newsprint_lock(group), 0.0) != 0.0 {
                for (other, _) in self.keys().into_iter().filter(|k| k.0.trim_end_matches(|c: char| c.is_ascii_digit()) == group) {
                    set_color_value(self.filter, other, v);
                }
            }
        }
        self.preview();
    }
    pub(super) fn reset(&self) {
        let mut d = global::<ColorDraft>().get();
        for (k, v) in self.keys().into_iter().chain([("filter-opacity", 100.0), ("filter-mode", replace_mode()), ("filter-clip", clip_default(self.proc))]) {
            d.0.insert(color_key(self.filter, k), v);
        }
        global::<ColorDraft>().set(d);
        self.preview();
    }
    /// The range the sliders show.
    pub(super) fn range(&self) -> usize {
        (color_value(self.filter, "range", 0.0) as usize).min(self.ranges.len().saturating_sub(1))
    }
}

/// The draft key of one Newsprint lock (not a parameter of the filter).
pub(super) fn newsprint_lock(group: &str) -> &'static str {
    match group {
        "pattern" => "lock-pattern",
        "period" => "lock-period",
        _ => "lock-angle",
    }
}

/// Levels' *Edit these settings as Curves*.
pub(super) fn levels_as_curves(a: &DialogSpec) {
    let value = |range: usize, name: &'static str, default: f64| color_value(a.filter, range_key(range, name), default);
    let levels = std::array::from_fn(|r| {
        [value(r, "low-input", 0.0) / 255.0, value(r, "high-input", 255.0) / 255.0, value(r, "gamma", 1.0), value(r, "low-output", 0.0) / 255.0, value(r, "high-output", 255.0) / 255.0]
    });
    session().preview_procedure(a.label, a.proc, None);
    global::<AdjustOpen>().set(AdjustOpen(None));
    let editor = app_core::curve_editor::CurveEditor::from_levels(levels);
    preview_values("Curves", "gimp:curves", editor.args());
    global::<CurvesDraft>().set(CurvesDraft(editor));
    global::<CurvesOpen>().set(CurvesOpen(true));
}

/// Brightness-Contrast's *Edit these settings as Levels*.
pub(super) fn brightness_contrast_as_levels(a: &DialogSpec) {
    let [low_in, high_in, low_out, high_out] = app_core::levels_pick::from_brightness_contrast(color_value(a.filter, "brightness", 0.0) / 127.0, color_value(a.filter, "contrast", 0.0) / 127.0);
    let Some(levels) = DIALOGS.with_borrow(|d| d.get("gimp:levels").cloned()) else { return };
    session().preview_procedure(a.label, a.proc, None);
    levels.reset();
    for (key, v) in [("low-input", low_in), ("high-input", high_in), ("low-output", low_out), ("high-output", high_out)] {
        set_color_value(levels.filter, key, v * 255.0);
    }
    global::<EffectEdit>().set(EffectEdit(None));
    levels.preview();
    global::<AdjustOpen>().set(AdjustOpen(Some(levels)));
}

/// A slider step that suits a range: whole numbers for wide ones, a hundredth of the width rounded down to a power of ten otherwise.
pub(super) fn slider_step(range: (f64, f64)) -> f64 {
    let span = range.1 - range.0;
    if span >= 50.0 { 1.0 } else { 10f64.powf((span / 200.0).log10().floor()) }
}

/// The pointer's place on the curve graph (0..1, y up) while it is pressed; the readout shows it.
#[derive(Clone, Default, PartialEq)]
pub(super) struct CurvesCursor(pub(super) Option<(f64, f64)>);
/// The nib editor's handle is being dragged.
#[derive(Clone, Default, PartialEq)]
pub(super) struct NibDrag(pub(super) bool);
/// Curves is waiting for a colour from the image (its dialog is hidden meanwhile).
#[derive(Clone, Default, PartialEq)]
pub(super) struct CurvesPick(pub(super) bool);

/// File > New fields. The size is kept in pixels; the fields show it in `unit` (a resolution change keeps the pixels,
/// as GIMP's template editor does).
#[derive(Clone, PartialEq)]
pub(super) struct NewDraft {
    /// The built-in template the fields still match (`None` = custom).
    pub(super) template: Option<usize>,
    pub(super) w: f64,
    pub(super) h: f64,
    pub(super) xres: f64,
    pub(super) yres: f64,
    /// X and Y resolution follow each other.
    pub(super) linked: bool,
    pub(super) unit: gimp_engine::Unit,
    /// The unit the resolution fields count pixels per (`Inch` = ppi); only the fields' face, the document keeps ppi.
    pub(super) res_unit: gimp_engine::Unit,
    pub(super) fill: app_core::new_image::Fill,
    pub(super) comment: String,
    /// Colour space: grayscale instead of RGB.
    pub(super) gray: bool,
    /// Precision.
    pub(super) depth: Depth,
    /// Gamma: linear light instead of perceptual (sRGB).
    pub(super) linear: bool,
    /// The color profile (name and bytes); `None` = built-in sRGB (grayscale: built-in grayscale).
    pub(super) profile: Option<(String, Vec<u8>)>,
    /// The soft-proofing profile of the new image; `None` = no soft-proofing profile.
    pub(super) simulation: Option<(String, Vec<u8>)>,
    /// Rendering intent and black point compensation of that profile (GIMP's template defaults).
    pub(super) sim_intent: gimp_engine::RenderingIntent,
    pub(super) sim_bpc: bool,
    pub(super) advanced: bool,
    /// The size asked for is above `(pref_value("max-new-image-size", NEW_IMAGE_CONFIRM_MB) as u64 * (1 << 20))` and the question is showing.
    pub(super) confirm: bool,
}

/// New Image 的精度(GIMP 的 Precision 欄位)。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Depth {
    U8,
    U16,
    F16,
    F32,
    U32,
    F64,
}

impl Depth {
    pub(super) fn name(self) -> &'static str {
        match self {
            Depth::U8 => "8-bit integer",
            Depth::U16 => "16-bit integer",
            Depth::F16 => "16-bit floating point",
            Depth::F32 => "32-bit floating point",
            Depth::U32 => "32-bit integer",
            Depth::F64 => "64-bit floating point",
        }
    }
}

impl NewDraft {
    /// The pixel format the new document gets.
    pub(super) fn format(&self) -> gimp_engine::PixelFormat {
        use gimp_engine::PixelFormat as F;
        match (self.gray, self.depth) {
            (false, Depth::U8) => F::RGBA8,
            (true, Depth::U8) => F::GRAY_A8,
            (false, Depth::U16) => F::RGBA16,
            (true, Depth::U16) => F::GRAY_A16,
            (false, Depth::F16) => F::new(gimp_engine::ColorModel::Rgb, gimp_engine::Precision::F16, gimp_engine::AlphaMode::Straight),
            (true, Depth::F16) => F::new(gimp_engine::ColorModel::Gray, gimp_engine::Precision::F16, gimp_engine::AlphaMode::Straight),
            (false, Depth::F32) => F::RGBA_F32,
            (false, Depth::U32) => F::new(gimp_engine::ColorModel::Rgb, gimp_engine::Precision::U32, gimp_engine::AlphaMode::Straight),
            (true, Depth::U32) => F::new(gimp_engine::ColorModel::Gray, gimp_engine::Precision::U32, gimp_engine::AlphaMode::Straight),
            (false, Depth::F64) => F::new(gimp_engine::ColorModel::Rgb, gimp_engine::Precision::F64, gimp_engine::AlphaMode::Straight),
            (true, Depth::F64) => F::new(gimp_engine::ColorModel::Gray, gimp_engine::Precision::F64, gimp_engine::AlphaMode::Straight),
            (true, Depth::F32) => F::new(gimp_engine::ColorModel::Gray, gimp_engine::Precision::F32, gimp_engine::AlphaMode::Straight),
        }
    }

    /// The transfer function the pixels are stored with.
    pub(super) fn color_space(&self) -> gimp_engine::ColorSpace {
        // 浮點只配線性(GIMP 的浮點預設,引擎也只接受這個)。
        if self.linear { gimp_engine::ColorSpace::LINEAR_SRGB } else { gimp_engine::ColorSpace::SRGB }
    }

    /// What the engine stores per pixel: RGBA, 1 or 2 bytes a channel.
    pub(super) fn bytes_per_pixel(&self) -> u64 {
        match self.depth {
            Depth::U8 => 4,
            Depth::U16 => 8,
            Depth::F16 | Depth::F32 | Depth::U32 | Depth::F64 => 16,
        }
    }
}

impl Default for NewDraft {
    fn default() -> Self {
        // GIMP's default template: 1920 × 1080 pixels at 300 ppi, filled with the background colour.
        // Preferences > New Image overrides the size, resolution, fill and colour space.
        let number = |key: &str, fallback: f64| prefs::get(key).and_then(|v| v.parse::<f64>().ok()).unwrap_or(fallback);
        let res = number("new-resolution", 300.0);
        let fill = NEW_FILLS[(number("new-fill", 0.0) as usize).min(NEW_FILLS.len() - 1)].1;
        Self { comment: String::new(), template: None, w: number("new-width", 1920.0), h: number("new-height", 1080.0), xres: res, yres: res, linked: true, unit: gimp_engine::Unit::Pixel, res_unit: gimp_engine::Unit::Inch, fill, gray: number("new-gray", 0.0) == 1.0, depth: Depth::U8, linear: false, profile: None, simulation: None, sim_intent: Default::default(), sim_bpc: false, advanced: false, confirm: false }
    }
}

/// The fills Preferences > New Image offers (the first is GIMP's default).
pub(super) const NEW_FILLS: [(&str, app_core::new_image::Fill); 4] = [
    ("Background color", app_core::new_image::Fill::Background),
    ("Foreground color", app_core::new_image::Fill::Foreground),
    ("White", app_core::new_image::Fill::White),
    ("Transparency", app_core::new_image::Fill::Transparent),
];

/// GIMP asks before making an image whose layer needs more than this (`max-new-image-size`, 128 MiB).
pub(super) const NEW_IMAGE_CONFIRM_MB: f64 = 128.0;
/// Beyond this the image is refused (the engine keeps every filled tile in memory).
pub(super) const NEW_IMAGE_MAX_BYTES: u64 = 1 << 32;

#[derive(Clone, Default, PartialEq)]
pub(super) struct NewOpen(pub(super) bool);

/// New Image 對話框正在編輯的使用者範本:原名稱與目前輸入的名稱(`None` = 一般的新增影像)。
#[derive(Clone, Default, PartialEq)]
pub(super) struct TemplateEdit(pub(super) Option<(String, String)>);

/// UI-thread viewport in points. `None` = not touched by the user yet, show "fit".
#[derive(Clone, Default, PartialEq)]
pub(super) struct Vp(pub(super) Option<[f32; 3]>);

#[derive(Clone, Default, PartialEq)]
pub(super) struct ViewSize(pub(super) f32, pub(super) f32);

#[derive(Clone, Default, PartialEq)]
pub(super) struct Drag(pub(super) Option<(f32, f32)>);

#[derive(Clone, Default, PartialEq)]
pub(super) struct Hud(pub(super) String);

#[derive(Clone, Default, PartialEq)]
pub(super) struct ModelSig(pub(super) Model);

/// Rubber band of the selection drag in image coordinates: `[kind (0 rect, 1 ellipse, 2 rounded rect), x0, y0, x1, y1, radius]`.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Rubber(pub(super) Option<[f32; 6]>);

/// Lines and handles of the active tool in image coordinates (the transform tools' outline).
#[derive(Clone, Default, PartialEq)]
pub(super) struct Guides {
    pub(super) lines: Vec<Vec<[f32; 2]>>,
    /// 變形網格的線段,每條 4 個數 `x0, y0, x1, y1`,單位是四分之一影像像素。
    pub(super) mesh: Vec<i32>,
    pub(super) handles: Vec<[f32; 3]>,
    /// The rectangle that is not darkened (`[x0, y0, x1, y1]`), image coordinates.
    pub(super) shade: Option<[f32; 5]>,
    /// Translucent filled rectangles (`[x0, y0, x1, y1]`): the Text tool's selected characters.
    pub(super) fills: Vec<[f32; 4]>,
    /// The Text tool's insertion point (a segment `[x0, y0, x1, y1]`, image coordinates): a solid bar, not marching ants.
    pub(super) caret: Option<[f32; 4]>,
    /// 選取的螞蟻線要平移多少(移動選取的拖曳中)。
    pub(super) ant_shift: [f32; 2],
}

/// The typed values of the active tool's pending operation.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Fields(pub(super) Vec<app_core::tool::ToolField>);

/// A colour chooser is open: letters typed into its field are not tool shortcuts.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ChooserOpen(pub(super) bool);

/// The unit of the Scale and Canvas size fields; physical units go through the image resolution.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum SizeUnit {
    #[default]
    Pixel,
    Percent,
    Physical(gimp_engine::Unit),
}

impl SizeUnit {
    /// `pixels` as the field shows it; `whole` is the current size in pixels.
    pub(super) fn show(self, pixels: f64, whole: u32) -> f64 {
        match self {
            SizeUnit::Pixel => pixels,
            SizeUnit::Percent => pixels * 100.0 / whole.max(1) as f64,
            SizeUnit::Physical(u) => u.from_pixels(pixels, model().resolution.x),
        }
    }

    /// The typed value in whole pixels.
    pub(super) fn pixels(self, typed: f64, whole: u32) -> f64 {
        let v = match self {
            SizeUnit::Pixel => typed,
            SizeUnit::Percent => typed / 100.0 * whole as f64,
            SizeUnit::Physical(u) => u.to_pixels(typed, model().resolution.x),
        };
        v.round().max(1.0)
    }
}

pub(super) fn size_unit_entries(current: impl Fn() -> SizeUnit + Clone + 'static, set: impl Fn(SizeUnit) + Clone + 'static) -> Vec<Entry> {
    use gimp_engine::Unit as U;
    [("Pixels", SizeUnit::Pixel), ("Percent", SizeUnit::Percent)]
        .into_iter()
        .chain([("Inches", U::Inch), ("Millimeters", U::Millimeter), ("Centimeters", U::Centimeter), ("Points", U::Point), ("Picas", U::Pica)].map(|(n, u)| (n, SizeUnit::Physical(u))))
        .map(|(name, unit)| {
            let (current, set) = (current.clone(), set.clone());
            check_entry(name, move || current() == unit, move || set(unit))
        })
        .collect()
}

/// What the Image > Canvas size fields hold: the size follows the image until the user types one.
#[derive(Clone, Default, PartialEq)]
pub(super) struct CanvasDraft {
    pub(super) w: Option<f64>,
    pub(super) h: Option<f64>,
    pub(super) ox: f64,
    pub(super) oy: f64,
    /// The dialog's chain (`keep-aspect`, off by default): typing one size sets the other in the image's ratio.
    pub(super) keep: bool,
    /// What the size fields are written in.
    pub(super) unit: SizeUnit,
}

// 重新打開對話框時沿用上次的選擇(`gimpdialogconfig.c` 記的那些),尺寸與位移照目前影像重來。
impl CanvasDraft {
    pub(super) fn reopened() -> Self {
        Self { unit: global::<Self>().get_untracked().unit, ..Self::default() }
    }
}

impl NewLayerDraft {
    pub(super) fn reopened() -> Self {
        Self { size: Default::default(), offset: Default::default(), ..global::<Self>().get_untracked() }
    }
}

impl ConvertDraft {
    pub(super) fn reopened() -> Self {
        let last = global::<Self>().get_untracked();
        Self { intent: last.intent, bpc: last.bpc, ..Self::default() }
    }
}

/// What the Layer > Layer boundary size fields hold: the size follows the active layer until the user types one.
#[derive(Clone, Default, PartialEq)]
pub(super) struct LayerBoundsDraft {
    pub(super) w: Option<f64>,
    pub(super) h: Option<f64>,
    pub(super) ox: f64,
    pub(super) oy: f64,
}

/// The layer size the fields show: the typed one, or the active layer's.
pub(super) fn layer_bounds_size(d: &LayerBoundsDraft) -> (i64, i64) {
    let (w, h) = active_layer().map_or((1, 1), |l| (l.size.w, l.size.h));
    (d.w.unwrap_or(w as f64).round() as i64, d.h.unwrap_or(h as f64).round() as i64)
}

/// What the Scale image / Scale layer fields hold: the size follows the image or layer until one is typed; with the
/// aspect ratio kept (the default, GIMP's chained fields) the other side follows the typed one.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ScaleDraft {
    pub(super) w: Option<f64>,
    pub(super) h: Option<f64>,
    pub(super) unlinked: bool,
    /// `None` = cubic (GIMP's default `interpolation-type`).
    pub(super) interpolation: Option<gimp_engine::Interpolation>,
    /// What the size fields are written in.
    pub(super) unit: SizeUnit,
    /// Image only: the new resolution in ppi (`None` = keep).
    pub(super) resolution: Option<f64>,
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct ImageScaleDraft(pub(super) ScaleDraft);
#[derive(Clone, Default, PartialEq)]
pub(super) struct LayerScaleDraft(pub(super) ScaleDraft);

pub(super) fn scale_size(d: &ScaleDraft, (w, h): (u32, u32)) -> (i64, i64) {
    let (w, h) = (w.max(1) as f64, h.max(1) as f64);
    let (x, y) = match (d.w, d.h) {
        (Some(x), Some(y)) => (x, y),
        (Some(x), None) => (x, if d.unlinked { h } else { h * x / w }),
        (None, Some(y)) => (if d.unlinked { w } else { w * y / h }, y),
        (None, None) => (w, h),
    };
    ((x.round() as i64).max(1), (y.round() as i64).max(1))
}

/// The entries of Image > Scale image and Layer > Scale layer.
pub(super) fn scale_entries(
    draft: fn() -> ScaleDraft,
    set_draft: fn(ScaleDraft),
    current: fn() -> (u32, u32),
    label: &'static str,
    run: fn(u32, u32, gimp_engine::Interpolation) -> Intent,
) -> Vec<Entry> {
    use gimp_engine::Interpolation as I;
    let field = |name: &'static str, height: bool| {
        Entry::Field(
            name,
            Rc::new(move || {
                let (d, c) = (draft(), current());
                let s = scale_size(&d, c);
                let (v, whole) = if height { (s.1, c.1) } else { (s.0, c.0) };
                d.unit.show(v as f64, whole)
            }),
            Rc::new(move |v| {
                let mut d = draft();
                let c = current();
                let v = d.unit.pixels(v, if height { c.1 } else { c.0 });
                let (side, other) = if height { (&mut d.h, &mut d.w) } else { (&mut d.w, &mut d.h) };
                *side = Some(v);
                if !d.unlinked {
                    *other = None;
                }
                set_draft(d);
            }),
            (0.001, 262_144.0),
        )
    };
    let mut entries = vec![
        field("New width", false),
        field("New height", true),
        check_entry("Keep aspect ratio", move || !draft().unlinked, move || {
            let mut d = draft();
            // Keep what the fields show when the chain is opened.
            let s = scale_size(&d, current());
            d.unlinked = !d.unlinked;
            if d.w.is_some() || d.h.is_some() {
                (d.w, d.h) = (Some(s.0 as f64), Some(s.1 as f64));
            }
            set_draft(d);
        }),
        Entry::Sub("Unit".into(), size_unit_entries(move || draft().unit, move |unit| {
            let mut d = draft();
            d.unit = unit;
            set_draft(d);
        })),
        Entry::Sep,
    ];
    let interpolations = [("None", I::None), ("Linear", I::Linear), ("Cubic", I::Cubic), ("NoHalo", I::NoHalo), ("LoHalo", I::LoHalo)]
        .map(|(name, kind)| check_entry(name, move || draft().interpolation.unwrap_or(I::Cubic) == kind, move || {
            let mut d = draft();
            d.interpolation = Some(kind);
            set_draft(d);
        }));
    entries.push(Entry::Sub("Interpolation".into(), interpolations.into()));
    entries.push(Entry::Sep);
    entries.push(entry(label, move || {
        let d = draft();
        let (w, h) = scale_size(&d, current());
        dispatch(run(w as u32, h as u32, d.interpolation.unwrap_or(I::Cubic)));
        if let Some(ppi) = d.resolution {
            dispatch(Intent::SetResolution(gimp_engine::Resolution { x: ppi, y: ppi }, model().unit));
        }
        set_draft(ScaleDraft { unlinked: d.unlinked, interpolation: d.interpolation, unit: d.unit, ..ScaleDraft::default() });
    }));
    entries
}

pub(super) fn image_scale_entries() -> Vec<Entry> {
    let mut entries = scale_entries(
        || global::<ImageScaleDraft>().get().0,
        |d| global::<ImageScaleDraft>().set(ImageScaleDraft(d)),
        || session().image_size(),
        "Scale image",
        |width, height, interpolation| Intent::ScaleImage { width, height, interpolation },
    );
    // Above the fields' "Scale image" button: the resolution is applied with it.
    entries.insert(
        2,
        Entry::Field(
            "Resolution (ppi)",
            Rc::new(|| global::<ImageScaleDraft>().get().0.resolution.unwrap_or_else(|| model().resolution.x)),
            Rc::new(|v| {
                let mut d = global::<ImageScaleDraft>().get().0;
                d.resolution = Some(v);
                global::<ImageScaleDraft>().set(ImageScaleDraft(d));
            }),
            (gimp_engine::model::MIN_RESOLUTION, gimp_engine::model::MAX_RESOLUTION),
        ),
    );
    entries
}

pub(super) fn layer_scale_entries() -> Vec<Entry> {
    scale_entries(
        || global::<LayerScaleDraft>().get().0,
        |d| global::<LayerScaleDraft>().set(LayerScaleDraft(d)),
        || active_layer().map_or((1, 1), |l| (l.size.w, l.size.h)),
        "Scale layer",
        |width, height, interpolation| Intent::ScaleLayer { width, height, interpolation },
    )
}
