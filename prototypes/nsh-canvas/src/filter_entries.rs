//! 影像指令、顏色與濾鏡選單的項目,以及重複上次濾鏡。

use super::*;

/// Stroke Path's line style from the draft (`GimpStrokeOptions` defaults: butt cap, miter join, limit 10, solid).
pub(super) fn stroke_style() -> gimp_engine::StrokeStyle {
    use gimp_engine::{StrokeCap, StrokeJoin};
    let cap = match color_value("stroke", "cap", 0.0) as u32 {
        1 => StrokeCap::Round,
        2 => StrokeCap::Square,
        _ => StrokeCap::Butt,
    };
    let join = match color_value("stroke", "join", 0.0) as u32 {
        1 => StrokeJoin::Round,
        2 => StrokeJoin::Bevel,
        _ => StrokeJoin::Miter,
    };
    let dash = color_value("stroke", "dash", 0.0) as usize;
    let pattern = (color_value("stroke", "paint", 0.0) == 2.0).then(|| app_core::resources::pattern(&model().pattern)).flatten();
    gimp_engine::StrokeStyle {
        pattern,
        cap,
        join,
        miter_limit: color_value("stroke", "miter", 10.0) as f32,
        dashes: app_core::DASH_PRESETS.get(dash).map(|d| d.1.to_vec()).unwrap_or_default(),
        dash_offset: color_value("stroke", "dash-offset", 0.0) as f32,
    }
}

/// Select > To Path's advanced options from the draft (the plug-in's defaults when untouched).
pub(super) fn trace_options() -> gimp_engine::TraceOptions {
    let d = gimp_engine::TraceOptions::default();
    let f = |k: &'static str, v: f32| color_value("trace", k, v as f64) as f32;
    let u = |k: &'static str, v: u32| color_value("trace", k, v as f64) as u32;
    gimp_engine::TraceOptions {
        align_threshold: f("align", d.align_threshold),
        corner_always_threshold: f("corner-always", d.corner_always_threshold),
        corner_surround: u("corner-surround", d.corner_surround),
        corner_threshold: f("corner", d.corner_threshold),
        error_threshold: f("error", d.error_threshold),
        filter_alternative_surround: u("filter-alt", d.filter_alternative_surround),
        filter_epsilon: f("filter-epsilon", d.filter_epsilon),
        filter_iteration_count: u("filter-iterations", d.filter_iteration_count),
        filter_percent: f("filter-percent", d.filter_percent),
        filter_surround: u("filter-surround", d.filter_surround),
        keep_knees: color_value("trace", "keep-knees", 0.0) == 1.0,
        line_reversion_threshold: f("line-reversion", d.line_reversion_threshold),
        line_threshold: f("line", d.line_threshold),
        tangent_surround: u("tangent-surround", d.tangent_surround),
    }
}

pub(super) fn trace_entries() -> Vec<Entry> {
    let d = gimp_engine::TraceOptions::default();
    let field = |label: &'static str, key: &'static str, default: f32, range: (f64, f64)| {
        Entry::Field(label, Rc::new(move || color_value("trace", key, default as f64)), Rc::new(move |v| set_color_value("trace", key, v)), range)
    };
    vec![
        field("Align threshold", "align", d.align_threshold, (0.0, 2.0)),
        field("Corner always threshold", "corner-always", d.corner_always_threshold, (0.0, 180.0)),
        field("Corner surround", "corner-surround", d.corner_surround as f32, (1.0, 8.0)),
        field("Corner threshold", "corner", d.corner_threshold, (0.0, 180.0)),
        field("Error threshold", "error", d.error_threshold, (0.2, 1.0)),
        field("Filter alternative surround", "filter-alt", d.filter_alternative_surround as f32, (1.0, 10.0)),
        field("Filter epsilon", "filter-epsilon", d.filter_epsilon, (0.0, 1000.0)),
        field("Filter iteration count", "filter-iterations", d.filter_iteration_count as f32, (0.0, 100.0)),
        field("Filter percent", "filter-percent", d.filter_percent, (0.0, 1.0)),
        field("Filter surround", "filter-surround", d.filter_surround as f32, (1.0, 10.0)),
        check_entry("Keep knees", || color_value("trace", "keep-knees", 0.0) == 1.0, || set_color_value("trace", "keep-knees", 1.0 - color_value("trace", "keep-knees", 0.0))),
        field("Line reversion threshold", "line-reversion", d.line_reversion_threshold, (0.0, 1.0)),
        field("Line threshold", "line", d.line_threshold, (0.0, 2.0)),
        field("Tangent surround", "tangent-surround", d.tangent_surround as f32, (1.0, 10.0)),
    ]
}

/// Select > Distort: the script's fields (`distress-selection.scm`) and the button that runs it.
pub(super) fn distort_entries() -> Vec<Entry> {
    let field = |label: &'static str, key: &'static str, default: f64, range: (f64, f64)| {
        Entry::Field(label, Rc::new(move || color_value("distort", key, default)), Rc::new(move |v| set_color_value("distort", key, v)), range)
    };
    let toggle = |label: &'static str, key: &'static str| check_entry(label, move || color_value("distort", key, 1.0) != 0.0, move || set_color_value("distort", key, 1.0 - color_value("distort", key, 1.0)));
    vec![
        field("Threshold", "threshold", 0.5, (0.0, 1.0)),
        field("Spread", "spread", 8.0, (0.0, 512.0)),
        field("Granularity (1 is low)", "granularity", 4.0, (1.0, 25.0)),
        field("Smooth", "smooth", 2.0, (1.0, 150.0)),
        toggle("Smooth horizontally", "smooth-h"),
        toggle("Smooth vertically", "smooth-v"),
        Entry::Sep,
        entry("Distort", || {
            dispatch(Intent::DistortSelection {
                threshold: color_value("distort", "threshold", 0.5) as f32,
                spread: color_value("distort", "spread", 8.0) as u32,
                granularity: color_value("distort", "granularity", 4.0) as u32,
                smooth: color_value("distort", "smooth", 2.0) as f32,
                smooth_h: color_value("distort", "smooth-h", 1.0) != 0.0,
                smooth_v: color_value("distort", "smooth-v", 1.0) != 0.0,
            })
        }),
    ]
}

pub(super) fn set_color_value(filter: &'static str, key: &'static str, v: f64) {
    let mut d = global::<ColorDraft>().get();
    d.0.insert(color_key(filter, key), v);
    global::<ColorDraft>().set(d);
}

/// One check entry per choice of a draft value.
pub(super) fn stroke_choices(key: &'static str, labels: &[&str]) -> Vec<Entry> {
    labels
        .iter()
        .enumerate()
        .map(|(i, l)| check_entry(l, move || color_value("stroke", key, 0.0) as usize == i, move || set_color_value("stroke", key, i as f64)))
        .collect()
}

/// The paint tool stroke with the menu's *Emulate brush dynamics* setting.
pub(super) fn stroke_with_paint(source: gimp_engine::StrokeSource) -> Intent {
    Intent::StrokeWithPaint(source, color_value("stroke", "emulate", 0.0) == 1.0)
}

/// Stroke Selection with the current stroke settings.
pub(super) fn stroke_selection() {
    if color_value("stroke", "paint", 0.0) == 1.0 {
        dispatch(stroke_with_paint(gimp_engine::StrokeSource::Selection));
    } else {
        dispatch(Intent::StrokeSelection { width: color_value("stroke", "width", 6.0) as u32, style: stroke_style() });
    }
}

/// Select > Fill Selection Outline; the choice is kept for "with last values".
pub(super) fn fill_outline(source: f64) {
    set_color_value("fill-outline", "source", source);
    dispatch(match source as u32 {
        1 => Intent::FillSelectionOutlineBackground,
        2 => Intent::FillWithPattern,
        _ => Intent::FillSelectionOutline,
    });
}

/// The Edit > Stroke Selection / Stroke Path submenus: line width, cap, join, miter limit, dash pattern and offset, then `run`.
pub(super) fn stroke_entries(run: fn()) -> Vec<Entry> {
    let field = |label: &'static str, key: &'static str, default: f64, range: (f64, f64)| {
        Entry::Field(label, Rc::new(move || color_value("stroke", key, default)), Rc::new(move |v| set_color_value("stroke", key, v)), range)
    };
    let emulate = check_entry("Emulate brush dynamics", || color_value("stroke", "emulate", 0.0) == 1.0, || set_color_value("stroke", "emulate", f64::from(color_value("stroke", "emulate", 0.0) == 0.0)));
    let mut v = vec![Entry::Sub("Stroke with".into(), stroke_choices("paint", &["Line", "Paint tool", "Pattern"])), emulate, Entry::Sep];
    v.push(field("Line width", "width", 6.0, (1.0, 1000.0)));
    v.push(Entry::Sub("Cap style".into(), stroke_choices("cap", &["Butt", "Round", "Square"])));
    v.push(Entry::Sub("Join style".into(), stroke_choices("join", &["Miter", "Round", "Bevel"])));
    v.push(field("Miter limit", "miter", 10.0, (0.0, 100.0)));
    let names: Vec<&str> = app_core::DASH_PRESETS.iter().map(|d| d.0).collect();
    v.push(Entry::Sub("Dash pattern".into(), stroke_choices("dash", &names)));
    v.push(field("Dash offset", "dash-offset", 0.0, (0.0, 2000.0)));
    v.push(Entry::Sep);
    v.push(entry("Stroke", run));
    v
}

pub(super) fn color_value(filter: &'static str, key: &'static str, default: f64) -> f64 {
    global::<ColorDraft>().get().0.get(&*format!("{filter}.{key}")).copied().unwrap_or(default)
}

/// Draft keys must be `&'static str`; the few `filter.key` strings are leaked once and reused.
pub(super) fn color_key(filter: &'static str, key: &'static str) -> &'static str {
    thread_local!(static KEYS: RefCell<std::collections::BTreeMap<String, &'static str>> = RefCell::default());
    KEYS.with(|k| *k.borrow_mut().entry(format!("{filter}.{key}")).or_insert_with(|| Box::leak(format!("{filter}.{key}").into_boxed_str())))
}

/// A menu entry that opens the dialog of the filter `name`: one slider per parameter plus the extras (choices and switches;
/// each sends its key with the value from the draft, `default` when untouched).
pub(super) fn color_filter(label: &'static str, filter: &'static str, name: &'static str, params: &[ColorParam], extras: Vec<Extra>) -> Entry {
    let histogram: Option<&'static [&'static str]> = match filter {
        "threshold" => Some(&["low", "high"]),
        _ => None,
    };
    adjust_entry(DialogSpec { label, filter, proc: name, params: params.to_vec(), ranged: vec![], ranges: &[], extras, histogram, levels_tools: false, declared: vec![] })
}

/// `text` as a `&'static str`; each string is leaked once.
pub(super) fn intern(text: &str) -> &'static str {
    thread_local!(static ALL: RefCell<std::collections::BTreeSet<&'static str>> = RefCell::default());
    ALL.with(|all| {
        let mut all = all.borrow_mut();
        if let Some(found) = all.get(text) {
            return *found;
        }
        let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
        all.insert(leaked);
        leaked
    })
}

/// The dialog of a filter built from what the engine says about it (`ProcedureInfo`): a slider per number, a switch per
/// boolean. `choices` names the values of a number parameter that stands for a list.
pub(super) fn generic_filter(name: &str, choices: &[(&str, &[&str])]) -> Entry {
    use gimp_engine::{extension::ParamType, Engine, Value};
    let Some(info) = session().engine().procedures().into_iter().find(|p| p.name == name) else {
        return Entry::Sub(name.to_owned(), vec![]);
    };
    let (label, name) = (intern(&info.label), intern(&info.name));
    let (mut params, mut extras) = (vec![], vec![]);
    for p in &info.params {
        let key = intern(&p.name);
        let default = match p.default {
            Some(Value::Float(v)) => v,
            Some(Value::Int(v)) => v as f64,
            Some(Value::Bool(v)) => v as i64 as f64,
            _ => 0.0,
        };
        if let Some((_, names)) = choices.iter().find(|(n, _)| *n == p.name) {
            let widget = ExtraWidget::Choice(p.label.clone(), names.iter().enumerate().map(|(i, n)| ((*n).to_owned(), i as f64)).collect());
            extras.push(Extra { key, default, widget });
        } else if p.ty == ParamType::Layer {
            // The second input of a filter: any layer of the image, the active one unless chosen. A filter whose second
            // input is optional says so with the default "layer 0" (None).
            extras.push(Extra { key, default: 0.0, widget: ExtraWidget::Layer(p.label.clone(), p.default.is_some()) });
        } else if p.ty == ParamType::Color {
            // The same four choices as the other colour options (`Session::menu_color`); the default is black or white.
            // GEGL's "color-primary" / "color-secondary" roles start as the foreground and background colours.
            let default = match (p.name.as_str(), &p.default) {
                (_, Some(Value::Color(c))) if c.a == 0.0 => 4.0,
                ("color1" | "fg-color", _) => 2.0,
                ("color2" | "bg-color", _) => 3.0,
                (_, Some(Value::Color(c))) if c.r > 0.5 => 1.0,
                _ => 0.0,
            };
            let mut choices = vec![("Black", 0.0), ("White", 1.0), ("Foreground", 2.0), ("Background", 3.0)];
            if default == 4.0 {
                choices.push(("Transparent", 4.0));
            }
            let widget = ExtraWidget::Choice(p.label.clone(), choices.into_iter().map(|(n, v)| (n.to_owned(), v)).collect());
            extras.push(Extra { key, default, widget });
        } else if p.name.len() == 2 && info.name == "gimp:convolution-matrix" {
            extras.push(Extra { key, default, widget: ExtraWidget::Cell });
        } else if p.ty == ParamType::Bool {
            extras.push(Extra { key, default, widget: ExtraWidget::Toggle(p.label.clone()) });
        } else if let Some(range) = p.range {
            params.push((key, intern(&p.label), default, range));
        }
    }
    let declared = info.params.iter().map(|p| intern(&p.name)).collect();
    adjust_entry(DialogSpec { label, filter: name, proc: name, params, ranged: vec![], ranges: &[], extras, histogram: None, levels_tools: false, declared })
}

/// A radio-like group of choices stored in the draft as a number (e.g. Threshold's channel).
pub(super) fn color_choice(_filter: &'static str, key: &'static str, title: &str, default: f64, choices: &[(&str, f64)]) -> Extra {
    Extra { key, default, widget: ExtraWidget::Choice(title.to_owned(), choices.iter().map(|&(l, v)| (l.to_owned(), v)).collect()) }
}

/// An on/off option stored in the draft as 0 / 1.
pub(super) fn color_toggle(_filter: &'static str, key: &'static str, label: &str, default: bool) -> Extra {
    Extra { key, default: default as i64 as f64, widget: ExtraWidget::Toggle(label.to_owned()) }
}

/// 圖樣描邊:圖樣清單在開選單時讀取,濾鏡參數存名稱(`Session` 由序號換算)。
pub(super) fn pattern_stroke_entry(colors: &[(&str, f64)]) -> Entry {
    let names: Vec<String> = app_core::resources::patterns().iter().map(|p| p.name.clone()).collect();
    let patterns: Vec<(&str, f64)> = names.iter().enumerate().map(|(i, n)| (n.as_str(), i as f64)).collect();
    color_filter("Pattern Stroke", "patternstroke", "gimp:pattern-stroke", &[
        ("width", "Width", 6.0, (1.0, 200.0)),
        ("scale", "Scale", 100.0, (10.0, 1000.0)),
        ("opacity", "Opacity", 1.0, (0.0, 1.0)),
    ], vec![
        color_choice("patternstroke", "position", "Position", 0.0, &[("Outside", 0.0), ("Inside", 1.0), ("Center", 2.0)]),
        color_choice("patternstroke", "pattern", "Pattern", 0.0, &patterns),
        color_choice("patternstroke", "color", "Color", 0.0, colors),
    ])
}

/// Colors > Hue-Saturation like GIMP's dialog: pick the range (Master or one of the six colours), then the three sliders
/// act on that range (the engine's `hue` / `hue-N`, `saturation` / `saturation-N`, `lightness` / `lightness-N`; N = 1–6),
/// plus the overlap. Switching the range shows that range's values; the other ranges keep theirs until Apply.
pub(super) fn hue_saturation_entry() -> Entry {
    adjust_entry(DialogSpec {
        label: "Hue-Saturation",
        filter: "hs",
        proc: "gimp:hue-saturation",
        params: vec![("overlap", "Overlap", 0.0, (0.0, 100.0))],
        ranged: [("hue", "Hue", 180.0), ("saturation", "Saturation", 100.0), ("lightness", "Lightness", 100.0)].map(|(n, l, lim)| (n, l, 0.0, (-lim, lim))).to_vec(),
        ranges: &["Master", "Red", "Yellow", "Green", "Cyan", "Blue", "Magenta"],
        extras: vec![],
        histogram: None,
        levels_tools: false,
        declared: vec![],
    })
}

/// One check entry per choice of a draft value of `filter` (the number of the chosen one).
pub(super) fn stroke_choices_for(filter: &'static str, key: &'static str, labels: &[&str]) -> Vec<Entry> {
    labels.iter().enumerate().map(|(i, l)| check_entry(l, move || color_value(filter, key, 0.0) as usize == i, move || set_color_value(filter, key, i as f64))).collect()
}

/// GIMP's precisions, in its menu order.
pub(super) const PRECISIONS: [(gimp_engine::Precision, &str); 6] = [
    (gimp_engine::Precision::U8, "8-bit integer"),
    (gimp_engine::Precision::U16, "16-bit integer"),
    (gimp_engine::Precision::U32, "32-bit integer"),
    (gimp_engine::Precision::F16, "16-bit floating point"),
    (gimp_engine::Precision::F32, "32-bit floating point"),
    (gimp_engine::Precision::F64, "64-bit floating point"),
];

pub(super) fn precision_entries() -> Vec<Entry> {
    PRECISIONS
        .iter()
        .map(|&(precision, label)| {
            check_entry(label, move || model().precision == Some(precision), move || choose_precision(precision))
        })
        .collect()
}

/// `gegl:dither`'s methods, by number.
const DITHER_METHODS: &[&str] = &["None", "Floyd-Steinberg", "Bayer", "Arithmetic Add", "Arithmetic Add (covariant)", "Arithmetic XOR", "Arithmetic XOR (covariant)", "Random", "Random (covariant)", "Blue Noise", "Blue Noise (covariant)"];

/// Lowering to 8 bits asks how to dither (GIMP's Convert Precision dialog); everything else converts at once.
fn choose_precision(precision: gimp_engine::Precision) {
    use gimp_engine::Precision::U8;
    if precision == U8 && model().precision.is_some_and(|p| p != U8) {
        let choice = |label| field(label, FieldKind::List(DITHER_METHODS), 0.0);
        open_form("Convert Precision", vec![choice("Layer dithering"), choice("Text layer dithering")], |v| {
            dispatch(Intent::ConvertPrecision { precision: gimp_engine::Precision::U8, linear: model().linear, dither: v[0] as u8, text_dither: v[1] as u8 });
        });
    } else {
        dispatch(Intent::ConvertPrecision { precision, linear: model().linear, dither: 0, text_dither: 0 });
    }
}

/// Image > Encoding. "Perceptual" is the same curve as non-linear for the built-in sRGB, so it is not listed.
pub(super) fn encoding_entries() -> Vec<Entry> {
    [("Linear light", true), ("Non-linear", false)]
        .into_iter()
        .map(|(label, linear)| {
            check_entry(label, move || model().linear == linear, move || {
                if let Some(precision) = model().precision {
                    dispatch(Intent::ConvertPrecision { precision, linear, dither: 0, text_dither: 0 });
                }
            })
        })
        .collect()
}

pub(super) fn save_color_profile() {
    let name = format!("{}.icc", model().doc_name);
    spawn_detached(async move {
        let picked = FileDialog::new().title(tr("Save Color Profile")).button_label(tr("Save")).file_name(name).filter(FileFilter::new(tr("ICC color profile"), ["icc", "icm"])).save_file().await;
        match picked {
            Ok(Some(path)) => dispatch(Intent::SaveColorProfile(path)),
            Ok(None) => {}
            Err(e) => global::<FileStatus>().set(FileStatus(format!("Saving the profile failed: {e}"))),
        }
    });
}

/// Runs a script and opens the images it made in new tabs.
pub(super) fn run_script(script: Script) {
    for s in session().run_script(script) {
        prepare_session(&s);
        workspace().add(s);
    }
}

/// An on/off option of a small menu dialog whose default is on.
pub(super) fn menu_switch(owner: &'static str, key: &'static str, label: &str, default: bool) -> Entry {
    let on = move || color_value(owner, key, default as i64 as f64) > 0.0;
    check_entry(label, on, move || set_color_value(owner, key, if on() { 0.0 } else { 1.0 }))
}

/// Image > Align Visible Layers.
pub(super) fn align_visible_entry() -> Entry {
    use app_core::scripts::{AlignBase, AlignOptions, AlignStyle};
    let choice = |title: &str, key: &'static str, labels: &[&str]| Entry::Sub(title.into(), stroke_choices_for("align", key, labels));
    Entry::Sub("Align visible layers".into(), vec![
        choice("Horizontal style", "h", &["None", "Collect", "Fill (left to right)", "Fill (right to left)", "Snap to grid"]),
        choice("Horizontal base", "h-base", &["Left edge", "Center", "Right edge"]),
        choice("Vertical style", "v", &["None", "Collect", "Fill (top to bottom)", "Fill (bottom to top)", "Snap to grid"]),
        choice("Vertical base", "v-base", &["Top edge", "Center", "Bottom edge"]),
        menu_number("align", "grid", "Grid size", 10.0, (1.0, 200.0)),
        menu_switch("align", "ignore-bottom", "Ignore the bottom layer", true),
        menu_switch("align", "use-bottom", "Use the bottom layer as the base", false),
        entry("Align", || {
            let v = |key, default| color_value("align", key, default);
            let style = |i: f64| [AlignStyle::None, AlignStyle::Collect, AlignStyle::Forward, AlignStyle::Backward, AlignStyle::Grid][(i as usize).min(4)];
            let base = |i: f64| [AlignBase::Start, AlignBase::Center, AlignBase::End][(i as usize).min(2)];
            run_script(Script::AlignVisibleLayers(AlignOptions {
                horizontal: style(v("h", 0.0)),
                horizontal_base: base(v("h-base", 0.0)),
                vertical: style(v("v", 0.0)),
                vertical_base: base(v("v-base", 0.0)),
                grid: v("grid", 10.0) as i32,
                ignore_bottom: v("ignore-bottom", 1.0) > 0.0,
                use_bottom: v("use-bottom", 0.0) > 0.0,
            }))
        }),
    ])
}

/// The colour a decor script uses: its own default, or the foreground / background colour.
pub(super) fn decor_color(owner: &'static str, own: gimp_engine::Rgba) -> gimp_engine::Rgba {
    let rgb = |c: [u8; 3]| gimp_engine::Rgba { r: c[0] as f32 / 255.0, g: c[1] as f32 / 255.0, b: c[2] as f32 / 255.0, a: 1.0 };
    match color_value(owner, "color", 0.0) as i64 {
        1 => rgb(model().foreground),
        2 => rgb(model().background),
        _ => own,
    }
}

/// Filters > Light and Shadow > Perspective(`script-fu-perspective-shadow`,預設值照腳本的註冊)。
pub(super) fn perspective_shadow_entry() -> Entry {
    Entry::Sub("Perspective".into(), vec![
        menu_number("perspective-shadow", "angle", "Angle", 45.0, (0.0, 180.0)),
        menu_number("perspective-shadow", "distance", "Relative distance of horizon", 5.0, (0.1, 24.1)),
        menu_number("perspective-shadow", "length", "Relative length of shadow", 1.0, (0.1, 24.0)),
        menu_number("perspective-shadow", "blur", "Blur radius", 3.0, (0.0, 1024.0)),
        menu_number("perspective-shadow", "opacity", "Opacity", 80.0, (0.0, 100.0)),
        Entry::Sub("Color".into(), stroke_choices_for("perspective-shadow", "color", &["Black", "Foreground", "Background"])),
        menu_switch("perspective-shadow", "resize", "Allow resizing", false),
        entry("Add", || {
            let v = |key, default| color_value("perspective-shadow", key, default);
            let black = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
            run_script(Script::PerspectiveShadow { angle: v("angle", 45.0), distance: v("distance", 5.0), length: v("length", 1.0), blur: v("blur", 3.0) as u32, color: decor_color("perspective-shadow", black), opacity: v("opacity", 80.0) as f32 / 100.0, interpolation: gimp_engine::Interpolation::Linear, allow_resize: v("resize", 0.0) > 0.0 })
        }),
    ])
}

/// Filters > Decor.
pub(super) fn decor_entries() -> Vec<Entry> {
    let color = |owner: &'static str, own: &str| Entry::Sub("Color".into(), stroke_choices_for(owner, "color", &[own, "Foreground", "Background"]));
    vec![
        Entry::Sub("Add Border".into(), vec![
            menu_number("add-border", "x", "Border X size", 12.0, (1.0, 250.0)),
            menu_number("add-border", "y", "Border Y size", 12.0, (1.0, 250.0)),
            color("add-border", "Blue"),
            menu_number("add-border", "delta", "Delta value on color", 25.0, (1.0, 255.0)),
            menu_switch("add-border", "resize", "Allow resizing", true),
            entry("Add", || {
                let v = |key, default| color_value("add-border", key, default);
                let own = gimp_engine::Rgba { r: 38.0 / 255.0, g: 31.0 / 255.0, b: 207.0 / 255.0, a: 1.0 };
                run_script(Script::AddBorder { x: v("x", 12.0) as u32, y: v("y", 12.0) as u32, color: decor_color("add-border", own), delta: v("delta", 25.0) as i32, allow_resize: v("resize", 1.0) > 0.0 })
            }),
        ]),
        Entry::Sub("Add Bevel".into(), vec![
            menu_number("bevel", "thickness", "Thickness", 5.0, (0.0, 30.0)),
            menu_switch("bevel", "copy", "Work on copy", true),
            menu_switch("bevel", "keep", "Keep bump layer", false),
            entry("Add", || {
                let v = |key, default| color_value("bevel", key, default);
                run_script(Script::AddBevel { thickness: v("thickness", 5.0) as u32, copy: v("copy", 1.0) > 0.0, keep_bump: v("keep", 0.0) > 0.0 })
            }),
        ]),
        Entry::Sub("Round Corners".into(), vec![
            menu_number("corners", "radius", "Edge radius", 15.0, (0.0, 4096.0)),
            menu_switch("corners", "shadow", "Add drop-shadow", true),
            menu_number("corners", "x", "Shadow X offset", 8.0, (-4096.0, 4096.0)),
            menu_number("corners", "y", "Shadow Y offset", 8.0, (-4096.0, 4096.0)),
            menu_number("corners", "blur", "Blur radius", 15.0, (0.0, 1024.0)),
            menu_switch("corners", "background", "Add background", true),
            menu_switch("corners", "copy", "Work on copy", true),
            entry("Round", || {
                let v = |key, default| color_value("corners", key, default);
                run_script(Script::RoundCorners { radius: v("radius", 15.0) as u32, shadow: v("shadow", 1.0) > 0.0, shadow_x: v("x", 8.0) as i32, shadow_y: v("y", 8.0) as i32, blur: v("blur", 15.0) as u32, background: v("background", 1.0) > 0.0, copy: v("copy", 1.0) > 0.0 })
            }),
        ]),
        entry("Old Photo…", old_photo_form),
        Entry::Sub("Fuzzy Border".into(), vec![
            color("fuzzy", "White"),
            menu_number("fuzzy", "size", "Border size", 16.0, (1.0, 300.0)),
            menu_switch("fuzzy", "blur", "Blur border", true),
            menu_number("fuzzy", "granularity", "Granularity (1 is Low)", 4.0, (1.0, 16.0)),
            menu_switch("fuzzy", "shadow", "Add shadow", false),
            menu_number("fuzzy", "weight", "Shadow weight (%)", 100.0, (0.0, 100.0)),
            menu_switch("fuzzy", "copy", "Work on copy", true),
            menu_switch("fuzzy", "flatten", "Flatten image", true),
            entry("Add", || {
                let v = |key, default| color_value("fuzzy", key, default);
                let white = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
                run_script(Script::FuzzyBorder { color: decor_color("fuzzy", white), size: v("size", 16.0) as u32, blur: v("blur", 1.0) > 0.0, granularity: v("granularity", 4.0), shadow: v("shadow", 0.0) > 0.0, weight: v("weight", 100.0), copy: v("copy", 1.0) > 0.0, flatten: v("flatten", 1.0) > 0.0 })
            }),
        ]),
    ]
}

/// A plug-in with too many parameters for one dialog: a submenu per parameter prefix in `groups`, the rest below, and a
/// "Draw" entry that runs it. `choices` names the values of a numbered parameter (by the part after the prefix).
pub(super) fn grouped_filter(owner: &'static str, proc: &'static str, title: &'static str, groups: &[(&str, &str)], choices: fn(&str) -> &'static [&'static str]) -> Entry {
    use gimp_engine::{extension::ParamType, Engine, Value};
    let params = move || session().engine().procedures().into_iter().find(|p| p.name == proc).map(|p| p.params).unwrap_or_default();
    let item = |p: &gimp_engine::extension::ParamSpec| {
        let (key, label) = (intern(&p.name), intern(p.label.as_str()));
        let default = match p.default {
            Some(Value::Float(v)) => v,
            Some(Value::Int(v)) => v as f64,
            Some(Value::Bool(v)) => v as i64 as f64,
            _ => -1.0,
        };
        let names = choices(p.name.rsplit_once('-').map_or(p.name.as_str(), |(_, k)| k));
        let names: &[&str] = if p.ty == ParamType::Color { &["Black", "White", "Foreground", "Background"] } else { names };
        if !names.is_empty() {
            let list = names.iter().enumerate().map(|(i, l)| check_entry(l, move || color_value(owner, key, default) == i as f64, move || set_color_value(owner, key, i as f64))).collect();
            Entry::Sub(label.into(), list)
        } else if p.ty == ParamType::Bool {
            menu_switch(owner, key, label, default > 0.0)
        } else {
            menu_number(owner, key, label, default, p.range.unwrap_or((0.0, 1.0)))
        }
    };
    let all = params();
    let grouped = |name: &str| groups.iter().any(|(prefix, _)| name.starts_with(prefix));
    let mut list: Vec<Entry> = groups.iter().map(|&(prefix, label)| Entry::Sub(label.into(), all.iter().filter(|p| p.name.starts_with(prefix)).map(item).collect())).collect();
    list.extend(all.iter().filter(|p| !grouped(&p.name)).map(item));
    list.push(entry("Draw", move || {
        // Only what was changed here is sent; everything else keeps the plug-in's default.
        let drafts = global::<ColorDraft>().get().0;
        let args = params().iter().filter_map(|p| Some((intern(&p.name), *drafts.get(&*format!("{owner}.{}", p.name))?))).collect();
        dispatch(Intent::ApplyProcedure { label: title, name: proc, args });
    }));
    Entry::Sub(title.into(), list)
}

/// Filters > Render > Pattern > CML Explorer (`cml-explorer.c`).
pub(super) fn cml_entry() -> Entry {
    grouped_filter("cml", "gimp:cml-explorer", "CML Explorer", &[("hue-", "Hue"), ("sat-", "Saturation"), ("val-", "Value")], |key| match key {
        "function" => &["Keep image's values", "Keep the first value", "Fill with parameter k", "k{x(1-x)}^p", "k{x(1-x)}^p stepped", "kx^p", "kx^p stepped", "k(1-x^p)", "k(1-x^p) stepped", "Delta function", "Delta function stepped", "sin^p-based function", "sin^p, stepped"],
        "composition" => &["None", "Max (x, -)", "Max (x+d, -)", "Max (x-d, -)", "Min (x, -)", "Min (x+d, -)", "Min (x-d, -)", "Max (x+d, -), (x < 0.5)", "Max (x+d, -), (0.5 < x)", "Max (x-d, -), (x < 0.5)", "Max (x-d, -), (0.5 < x)", "Min (x+d, -), (x < 0.5)", "Min (x+d, -), (0.5 < x)", "Min (x-d, -), (x < 0.5)", "Min (x-d, -), (0.5 < x)"],
        "arrange" => &["Standard", "Use average value", "Use reverse value", "With random power (0,10)", "With random power (0,1)", "With gradient power (0,1)", "Multiply random value (0,1)", "Multiply random value (0,2)", "Multiply gradient (0,1)", "With p and random (0,1)"],
        // "initial-value"
        "value" => &["All black", "All gray", "All white", "The first row of the image", "Continuous gradient", "Continuous gradient, without gap", "Random, channel independent", "Random shared", "Random from seed", "Random from seed (shared)"],
        _ => &[],
    })
}

/// Filters > Render > Fractals > IFS Fractal (`ifs-compose`).
pub(super) fn ifs_entry() -> Entry {
    grouped_filter("ifs", "gimp:ifs-compose", "IFS Fractal", &[("e1-", "Element 1"), ("e2-", "Element 2"), ("e3-", "Element 3"), ("e4-", "Element 4")], |_| &[])
}

/// Filters > Render > Sphere Designer (`sphere-designer.c`).
pub(super) fn sphere_designer_entry() -> Entry {
    grouped_filter("sphere", "gimp:sphere-designer", "Sphere Designer", &[("t1-", "Texture 1"), ("t2-", "Texture 2"), ("t3-", "Texture 3"), ("light1-", "Light 1"), ("light2-", "Light 2")], |key| match key {
        "type" => &["None", "Solid", "Checker", "Marble", "Lizard", "Noise", "Wood", "Spiral", "Spots", "Phong"],
        "role" => &["Texture", "Bumpmap"],
        _ => &[],
    })
}

/// Filters > Render > Spyrogimp (`spyro-plus.py`).
pub(super) fn spyrogimp_entry() -> Entry {
    let choice = |title: &str, key: &'static str, labels: &[&str]| Entry::Sub(title.into(), stroke_choices_for("spyro", key, labels));
    let number = |key: &'static str, label: &'static str, default: f64, range: (f64, f64)| menu_number("spyro", key, label, default, range);
    Entry::Sub("Spyrogimp".into(), vec![
        choice("Curve type", "curve", &["Spyrograph", "Epitrochoid", "Sine", "Lissajous"]),
        choice("Fixed gear", "shape", &["Circle", "Polygon-Star", "Sine", "Bumps"]),
        number("outer", "Fixed gear teeth", 96.0, (1.0, 1000.0)),
        number("inner", "Moving gear teeth", 36.0, (1.0, 1000.0)),
        number("hole", "Hole radius (%)", 100.0, (0.0, 100.0)),
        number("sides", "Sides", 5.0, (3.0, 60.0)),
        number("morph", "Morph", 0.5, (0.0, 1.0)),
        number("rotation", "Pattern rotation", 0.0, (-360.0, 360.0)),
        number("shape-rotation", "Shape rotation", 0.0, (-360.0, 360.0)),
        number("margin", "Margin (px)", 0.0, (0.0, 10000.0)),
        number("width", "Line width", 1.0, (1.0, 100.0)),
        menu_toggle("spyro", "equal", "Equal width and height"),
        entry("Draw", || {
            let v = |key, default: f64| color_value("spyro", key, default);
            run_script(Script::Spyrograph(Spyro {
                curve: v("curve", 0.0) as u32,
                shape: v("shape", 0.0) as u32,
                outer_teeth: v("outer", 96.0) as u32,
                inner_teeth: v("inner", 36.0) as u32,
                hole_percent: v("hole", 100.0) as f32,
                sides: v("sides", 5.0) as u32,
                morph: v("morph", 0.5) as f32,
                pattern_rotation: v("rotation", 0.0) as f32,
                shape_rotation: v("shape-rotation", 0.0) as f32,
                equal_w_h: v("equal", 0.0) > 0.0,
                margin: v("margin", 0.0) as f32,
                width: v("width", 1.0) as f32,
            }));
        }),
    ])
}

/// Filters > Distorts > Curve Bend (`curve-bend.c`).
pub(super) fn curve_bend_entry() -> Entry {
    let height = |key: &'static str, label: &'static str| menu_number("curvebend", key, label, 0.5, (0.0, 1.0));
    Entry::Sub("Curve bend".into(), vec![
        height("upper-left", "Upper curve, left"),
        height("upper-middle", "Upper curve, middle"),
        height("upper-right", "Upper curve, right"),
        height("lower-left", "Lower curve, left"),
        height("lower-middle", "Lower curve, middle"),
        height("lower-right", "Lower curve, right"),
        menu_number("curvebend", "rotation", "Rotate", 0.0, (0.0, 360.0)),
        menu_switch("curvebend", "smoothing", "Smoothing", true),
        menu_switch("curvebend", "antialias", "Antialiasing", true),
        menu_toggle("curvebend", "copy", "Work on copy"),
        entry("Bend", || {
            let v = |key, default: f64| color_value("curvebend", key, default);
            run_script(Script::CurveBend {
                upper: [v("upper-left", 0.5), v("upper-middle", 0.5), v("upper-right", 0.5)],
                lower: [v("lower-left", 0.5), v("lower-middle", 0.5), v("lower-right", 0.5)],
                rotation: v("rotation", 0.0),
                smoothing: v("smoothing", 1.0) > 0.0,
                antialias: v("antialias", 1.0) > 0.0,
                copy: v("copy", 0.0) > 0.0,
            });
        }),
    ])
}

/// Filters > Distorts > Page Curl (`pagecurl.c`).
pub(super) fn page_curl_entry() -> Entry {
    let choice = |title: &str, key: &'static str, labels: &[&str]| Entry::Sub(title.into(), stroke_choices_for("pagecurl", key, labels));
    Entry::Sub("Page curl".into(), vec![
        choice("Location", "edge", &["Lower right", "Lower left", "Upper left", "Upper right"]),
        choice("Orientation", "orientation", &["Vertical", "Horizontal"]),
        choice("Colors", "colors", &["Foreground / background", "Current gradient", "Current gradient (reversed)"]),
        menu_switch("pagecurl", "shade", "Shade under curl", true),
        menu_number("pagecurl", "opacity", "Opacity", 0.0, (0.0, 1.0)),
        entry("Curl", || {
            let v = |key, default: f64| color_value("pagecurl", key, default);
            run_script(Script::PageCurl { edge: v("edge", 0.0) as u32, horizontal: v("orientation", 0.0) > 0.0, shade: v("shade", 1.0) > 0.0, opacity: v("opacity", 0.0), colors: v("colors", 0.0) as u32 });
        }),
    ])
}

/// Filters > Map > Tile; a size of 0 means the current image size.
pub(super) fn tile_entry() -> Entry {
    Entry::Sub("Tile".into(), vec![
        menu_number("tile", "width", "New width", 0.0, (0.0, 262_144.0)),
        menu_number("tile", "height", "New height", 0.0, (0.0, 262_144.0)),
        menu_switch("tile", "new-image", "Create new image", true),
        entry("Tile image", || {
            let (w, h) = session().image_size();
            let v = |key, default: f64| color_value("tile", key, default);
            let size = |typed: f64, current: u32| if typed >= 1.0 { typed as u32 } else { current };
            run_script(Script::Tile { width: size(v("width", 0.0), w), height: size(v("height", 0.0), h), new_image: v("new-image", 1.0) > 0.0 })
        }),
    ])
}

/// A number of a small menu dialog, kept like the filter drafts.
pub(super) fn menu_number(owner: &'static str, key: &'static str, label: &'static str, default: f64, range: (f64, f64)) -> Entry {
    Entry::Field(label, Rc::new(move || color_value(owner, key, default)), Rc::new(move |v| set_color_value(owner, key, v)), range)
}

/// An on/off option of a small menu dialog.
pub(super) fn menu_toggle(owner: &'static str, key: &'static str, label: &str) -> Entry {
    let on = move || color_value(owner, key, 0.0) > 0.0;
    check_entry(label, on, move || set_color_value(owner, key, if on() { 0.0 } else { 1.0 }))
}

/// Colors > Info > Border Average.
pub(super) fn border_average_entry() -> Entry {
    Entry::Sub("Border Average".into(), vec![
        menu_number("border", "thickness", "Border size", 3.0, (0.0, 4096.0)),
        menu_number("border", "exponent", "Bucket size (bits)", 4.0, (0.0, 8.0)),
        entry("Set foreground color", || {
            dispatch(Intent::BorderAverage { thickness: color_value("border", "thickness", 3.0) as u32, exponent: color_value("border", "exponent", 4.0) as u32 })
        }),
    ])
}

/// Filters > Render > Difference Clouds.
pub(super) fn difference_clouds_entry() -> Entry {
    Entry::Sub("Difference Clouds".into(), vec![
        menu_number("clouds", "seed", "Random seed", 0.0, (0.0, 1024.0)),
        menu_number("clouds", "detail", "Levels", 1.0, (0.0, 15.0)),
        menu_toggle("clouds", "tileable", "Tileable"),
        menu_toggle("clouds", "turbulent", "Turbulent"),
        menu_number("clouds", "x-size", "X size", 4.0, (0.1, 16.0)),
        menu_number("clouds", "y-size", "Y size", 4.0, (0.1, 16.0)),
        entry("Render", || {
            let v = |key, default| color_value("clouds", key, default);
            dispatch(Intent::DifferenceClouds { seed: v("seed", 0.0).round(), detail: v("detail", 1.0).round(), tileable: v("tileable", 0.0) > 0.0, turbulent: v("turbulent", 0.0) > 0.0, x_size: v("x-size", 4.0), y_size: v("y-size", 4.0) })
        }),
    ])
}

/// Image > Mode: the options of the indexed conversion (GIMP's dialog) and the two conversions.
pub(super) fn mode_entries() -> Vec<Entry> {
    use gimp_engine::command::{IndexedDither, IndexedPalette};
    let on = |key: &'static str, default: f64| color_value("indexed", key, default) > 0.0;
    let toggle = move |label: &str, key: &'static str, default: f64| {
        check_entry(label, move || on(key, default), move || set_color_value("indexed", key, if on(key, default) { 0.0 } else { 1.0 }))
    };
    vec![
        intent_entry("RGB", Intent::ConvertToRgb),
        intent_entry("Grayscale", Intent::ConvertToGrayscale),
        Entry::Sep,
        Entry::Sub("Palette".into(), stroke_choices_for("indexed", "palette", &["Generate optimum palette", "Web-optimized", "Black and white (1-bit)", "Current palette"])),
        Entry::Field("Maximum colors", Rc::new(|| color_value("indexed", "colors", 256.0)), Rc::new(|v| set_color_value("indexed", "colors", v)), (2.0, 256.0)),
        Entry::Sub("Color dithering".into(), stroke_choices_for("indexed", "dither", &["None", "Floyd-Steinberg (normal)", "Floyd-Steinberg (reduced color bleeding)", "Positioned"])),
        toggle("Dither transparency", "alpha", 0.0),
        toggle("Dither text layers", "text", 0.0),
        toggle("Remove unused and duplicate colors", "unused", 1.0),
        entry("Convert to Indexed", move || {
            let palette = match color_value("indexed", "palette", 0.0) as i64 {
                1 => IndexedPalette::Web,
                2 => IndexedPalette::Mono,
                3 => IndexedPalette::Custom(app_core::resources::palette(&model().palette).map_or_else(Vec::new, |p| p.colors.iter().map(|c| c.rgb).collect())),
                _ => IndexedPalette::Generate { colors: color_value("indexed", "colors", 256.0).round() as u32 },
            };
            let dither = [IndexedDither::None, IndexedDither::FloydSteinberg, IndexedDither::FloydSteinbergLowBleed, IndexedDither::Positioned]
                [(color_value("indexed", "dither", 0.0) as usize).min(3)];
            dispatch(Intent::ConvertToIndexed { palette, dither, dither_alpha: on("alpha", 0.0), dither_text: on("text", 0.0), remove_unused: on("unused", 1.0) });
        }),
    ]
}

/// A filter without options: applies right away.
pub(super) fn color_action(label: &'static str, name: &'static str) -> Entry {
    entry(label, move || {
        remember_filter(LastFilter { label, proc: name, dialog: None, args: vec![] });
        dispatch(Intent::ApplyProcedure { label, name, args: vec![] })
    })
}

/// The last filter applied from the menus, for Filters > Repeat Last / Re-Show Last (GIMP keeps a list of them; only the
/// latest is kept here).
#[derive(Clone)]
pub(super) struct LastFilter {
    pub(super) label: &'static str,
    pub(super) proc: &'static str,
    /// The dialog it was applied from; `None` = a filter without options.
    pub(super) dialog: Option<Rc<DialogSpec>>,
    pub(super) args: Vec<(&'static str, f64)>,
}

thread_local! {
    /// Newest first, at most 10 (GIMP's `filter-history-size`).
    pub(super) static FILTER_HISTORY: RefCell<Vec<LastFilter>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn remember_filter(f: LastFilter) {
    FILTER_HISTORY.with_borrow_mut(|h| {
        h.retain(|o| (o.proc, o.label) != (f.proc, f.label));
        h.insert(0, f);
        h.truncate(pref_value("filter-history-size", 10.0) as usize);
    });
}

pub(super) fn last_filter() -> Option<LastFilter> {
    FILTER_HISTORY.with_borrow(|h| h.first().cloned())
}

pub(super) fn repeat_last_filter() {
    let Some(f) = last_filter() else {
        return global::<FileStatus>().set(FileStatus("No filter has been applied yet".into()));
    };
    if f.dialog.is_none() {
        return dispatch(Intent::ApplyProcedure { label: f.label, name: f.proc, args: f.args });
    }
    global::<EffectEdit>().set(EffectEdit(None));
    preview_values(f.label, f.proc, f.args);
    session().commit_procedure_preview();
}

/// Opens the last filter's dialog with the values it was applied with; a filter without options is simply applied again.
pub(super) fn reshow_last_filter() {
    match last_filter() {
        Some(f) if f.dialog.is_some() => reshow_filter(f),
        _ => repeat_last_filter(),
    }
}

/// Opens `f`'s dialog with its values; a filter without options is simply applied.
pub(super) fn reshow_filter(f: LastFilter) {
    let args = f.args;
    let Some(spec) = f.dialog else {
        remember_filter(LastFilter { label: f.label, proc: f.proc, dialog: None, args: args.clone() });
        return dispatch(Intent::ApplyProcedure { label: f.label, name: f.proc, args });
    };
    for (key, v) in args {
        set_color_value(spec.filter, key, v);
    }
    global::<EffectEdit>().set(EffectEdit(None));
    spec.preview();
    global::<AdjustOpen>().set(AdjustOpen(Some(spec)));
}

/// Filters > Reset all Filters: every filter dialog starts from its defaults again.
pub(super) fn reset_all_filters() {
    let specs: Vec<Rc<DialogSpec>> = DIALOGS.with(|d| d.borrow().values().cloned().collect());
    let mut d = global::<ColorDraft>().get();
    for spec in specs {
        for (k, v) in spec.keys() {
            d.0.insert(color_key(spec.filter, k), v);
        }
    }
    global::<ColorDraft>().set(d);
    FILTER_HISTORY.with_borrow_mut(Vec::clear);
}

/// Filters > Recently Used: the list as it was when opened.
#[derive(Clone, Default, PartialEq)]
pub(super) struct RecentFilters(pub(super) Vec<&'static str>);

pub(super) fn recent_filters_dialog() -> impl IntoElement {
    let labels = || global::<RecentFilters>().get().0;
    let close = || global::<RecentFilters>().set(RecentFilters::default());
    let mut p = panel().min_w(px(DIALOG_W)).child(closable_heading(|| "Recently Used".into(), close));
    for i in 0..10 {
        p = p.child(when(
            move || i < labels().len(),
            move || {
                chip(move || labels().get(i).map_or_else(String::new, |l| (*l).to_owned()), || false, move || {
                    close();
                    if let Some(f) = FILTER_HISTORY.with_borrow(|h| h.get(i).cloned()) {
                        reshow_filter(f);
                    }
                })
            },
        ));
    }
    overlay(move || !labels().is_empty(), "Recently Used", close, p)
}

/// The Colors menu: GIMP's Colors filters that need no curve editor or histogram dialog (see `colorprocs.rs` for what is not ported).
/// Colors > Info > Histogram: GIMP raises the histogram dock; here it shows the panel, unfolded.
pub(super) fn show_histogram() {
    set_chrome(|c| c.histogram = true);
    global::<Folded>().update(|f| f.0 &= !16);
}

pub(super) fn colors_entries() -> Vec<Entry> {
    let desaturate = [("Lightness (HSL)", 0.0), ("Luma", 1.0), ("Average (HSI Intensity)", 2.0), ("Luminance", 3.0), ("Value (HSV)", 4.0)];
    let component = [
        ("Red", 0.0),
        ("Green", 1.0),
        ("Blue", 2.0),
        ("Alpha", 3.0),
        ("HSV Hue", 4.0),
        ("HSV Saturation", 5.0),
        ("HSV Value", 6.0),
        ("HSL Hue", 7.0),
        ("HSL Saturation", 8.0),
        ("HSL Lightness", 9.0),
        ("Luma Y'", 10.0),
        ("Chroma Cb", 11.0),
        ("Chroma Cr", 12.0),
    ];
    let balance: Vec<ColorParam> = [("shadows", "Shadows"), ("midtones", "Midtones"), ("highlights", "Highlights")]
        .iter()
        .flat_map(|&(r, l)| {
            [("cyan-red", "Cyan-Red"), ("magenta-green", "Magenta-Green"), ("yellow-blue", "Yellow-Blue")]
                .map(|(c, cl)| (leak_str(format!("{c}-{r}")), color_label(l, cl), 0.0, (-100.0, 100.0)))
        })
        .collect();
    let mixer: Vec<ColorParam> = [("r", "Red"), ("g", "Green"), ("b", "Blue")]
        .iter()
        .flat_map(|&(o, ol)| {
            [("r", "Red"), ("g", "Green"), ("b", "Blue")]
                .map(|(i, il)| (leak_str(format!("{o}{i}-gain")), color_label(&format!("{ol} channel"), il), if i == o { 1.0 } else { 0.0 }, (-2.0, 2.0)))
        })
        .collect();
    let dither_method = [
        ("None", 0.0),
        ("Floyd-Steinberg", 1.0),
        ("Bayer", 2.0),
        ("Arithmetic Add", 3.0),
        ("Arithmetic Add (covariant)", 4.0),
        ("Arithmetic XOR", 5.0),
        ("Arithmetic XOR (covariant)", 6.0),
        ("Random", 7.0),
        ("Random (covariant)", 8.0),
        ("Blue Noise", 9.0),
        ("Blue Noise (covariant)", 10.0),
    ];
    let exchange: Vec<ColorParam> = [("from", "From", 255.0), ("to", "To", 0.0)]
        .iter()
        .flat_map(|&(k, l, d)| [("red", "red"), ("green", "green"), ("blue", "blue")].map(|(c, cl)| (leak_str(format!("{k}-{c}")), color_label(l, cl), d, (0.0, 255.0))))
        .collect();
    vec![
        color_filter("Color Balance", "cb", "gimp:color-balance", &balance, vec![color_toggle("cb", "preserve-luminosity", "Preserve luminosity", true)]),
        color_filter("Color Temperature", "ct", "gimp:color-temperature", &[
            ("original-temperature", "Original temperature", 6500.0, (1000.0, 12000.0)),
            ("intended-temperature", "Intended temperature", 6500.0, (1000.0, 12000.0)),
        ], vec![]),
        color_filter("Hue-Chroma", "hc", "gegl:hue-chroma", &[
            ("hue", "Hue", 0.0, (-180.0, 180.0)),
            ("chroma", "Chroma", 0.0, (-100.0, 100.0)),
            ("lightness", "Lightness", 0.0, (-100.0, 100.0)),
        ], vec![]),
        hue_saturation_entry(),
        color_filter("Saturation", "sat", "gegl:saturation", &[("scale", "Scale", 1.0, (0.0, 10.0))], vec![color_choice("sat", "colorspace", "Interpolation color space", 0.0, &[("Native", 0.0), ("CIE Lab", 1.0), ("CIE LCH(ab)", 2.0)])]),
        color_filter("Brightness-Contrast (Photoshop)", "psd-bc", "gimp:psd-brightness-contrast", &[("brightness", "Brightness", 0.0, (-150.0, 150.0)), ("contrast", "Contrast", 0.0, (-100.0, 100.0))], vec![color_toggle("psd-bc", "legacy", "Use legacy", true)]),
        generic_filter("gimp:psd-black-white", &[]),
        color_filter("Exposure (Photoshop)", "psd-exposure", "gimp:psd-exposure", &[("exposure", "Exposure", 0.0, (-20.0, 20.0)), ("offset", "Offset", 0.0, (-0.5, 0.5)), ("gamma", "Gamma", 1.0, (0.01, 9.99))], vec![]),
        color_filter("Exposure", "exposure", "gimp:exposure", &[("black-level", "Black level", 0.0, (-0.1, 0.1)), ("exposure", "Exposure", 0.0, (-10.0, 10.0))], vec![]),
        color_filter("Shadows-Highlights", "shadows", "gimp:shadows-highlights", &[
            ("shadows", "Shadows", 0.0, (-100.0, 100.0)),
            ("highlights", "Highlights", 0.0, (-100.0, 100.0)),
            ("whitepoint", "White point adjustment", 0.0, (-10.0, 10.0)),
            ("radius", "Radius", 100.0, (0.1, 1500.0)),
            ("compress", "Compress", 50.0, (0.0, 100.0)),
            ("shadows-ccorrect", "Shadows color adjustment", 100.0, (0.0, 100.0)),
            ("highlights-ccorrect", "Highlights color adjustment", 50.0, (0.0, 100.0)),
        ], vec![]),
        color_filter(
            "Brightness-Contrast",
            "bc",
            "gimp:brightness-contrast",
            &[("brightness", "Brightness", 0.0, (-127.0, 127.0)), ("contrast", "Contrast", 0.0, (-127.0, 127.0))],
            vec![],
        ),
        entry("Curves…", || {
            // The curves kept from last time show at once.
            global::<EffectEdit>().set(EffectEdit(None));
            preview_values("Curves", "gimp:curves", global::<CurvesDraft>().get().0.args());
            global::<CurvesOpen>().set(CurvesOpen(true));
        }),
        adjust_entry(DialogSpec {
            label: "Levels",
            filter: "levels",
            proc: "gimp:levels",
            params: vec![],
            ranged: vec![
                ("low-input", "Low input", 0.0, (0.0, 255.0)),
                ("high-input", "High input", 255.0, (0.0, 255.0)),
                ("gamma", "Gamma", 1.0, (0.1, 10.0)),
                ("low-output", "Low output", 0.0, (0.0, 255.0)),
                ("high-output", "High output", 255.0, (0.0, 255.0)),
            ],
            ranges: &["Value", "Red", "Green", "Blue", "Alpha"],
            extras: vec![],
            histogram: Some(&["low-input", "high-input"]),
            levels_tools: true,
            declared: vec![],
        }),
        Entry::Sep,
        intent_entry("Invert", Intent::Invert),
        color_action("Linear Invert", "gimp:linear-invert"),
        color_action("Value Invert", "gimp:value-invert"),
        Entry::Sep,
        Entry::Sub(
            "Auto".to_owned(),
            vec![
                color_action("Equalize", "gimp:equalize"),
                color_filter("Stretch Contrast", "stretch", "gimp:stretch-contrast", &[], vec![
                    color_toggle("stretch", "keep-colors", "Keep colors", true),
                    color_toggle("stretch", "perceptual", "Non-linear components", false),
                ]),
                color_action("Stretch Contrast HSV", "gegl:stretch-contrast-hsv"),
                color_action("Color Enhance", "gegl:color-enhance"),
                color_action("White Balance", "gimp:white-balance"),
            ],
        ),
        generic_filter("gimp:hot", &[("mode", &["NTSC", "PAL"]), ("action", &["Reduce luminance", "Reduce saturation", "Blacken"])]),
        Entry::Sub(
            "Map".to_owned(),
            vec![entry("Rearrange Colormap…", rearrange_colormap_form), entry("Set Colormap", set_colormap), entry("Sample Colorize…", sample_colorize_form), color_action("Gradient Map", "gimp:gradient-map"), color_action("Palette Map", "gimp:palette-map"), color_filter("Color Exchange", "exchange", "gegl:color-exchange", &exchange.iter().copied().chain([
                ("red-threshold", "Red threshold", 0.0, (0.0, 1.0)),
                ("green-threshold", "Green threshold", 0.0, (0.0, 1.0)),
                ("blue-threshold", "Blue threshold", 0.0, (0.0, 1.0)),
            ]).collect::<Vec<_>>(), vec![]),
            color_filter("Rotate Colors", "rotate", "gegl:color-rotate", &[
                ("src-from", "Source from", 0.0, (0.0, 360.0)),
                ("src-to", "Source to", 90.0, (0.0, 360.0)),
                ("dest-from", "Destination from", 0.0, (0.0, 360.0)),
                ("dest-to", "Destination to", 90.0, (0.0, 360.0)),
                ("threshold", "Gray threshold", 0.0, (0.0, 1.0)),
                ("hue", "Hue", 0.0, (0.0, 360.0)),
                ("saturation", "Saturation", 0.0, (0.0, 1.0)),
            ], vec![
                color_toggle("rotate", "src-clockwise", "Source clockwise", false),
                color_toggle("rotate", "dest-clockwise", "Destination clockwise", false),
                color_choice("rotate", "gray-mode", "Gray mode", 1.0, &[("Treat as this", 0.0), ("Change to this", 1.0)]),
            ]),
            color_filter("Alien Map", "alien", "gegl:alien-map", &[
                ("cpn-1-frequency", "Component 1 frequency", 1.0, (0.0, 20.0)),
                ("cpn-2-frequency", "Component 2 frequency", 1.0, (0.0, 20.0)),
                ("cpn-3-frequency", "Component 3 frequency", 1.0, (0.0, 20.0)),
                ("cpn-1-phaseshift", "Component 1 phase shift", 0.0, (0.0, 360.0)),
                ("cpn-2-phaseshift", "Component 2 phase shift", 0.0, (0.0, 360.0)),
                ("cpn-3-phaseshift", "Component 3 phase shift", 0.0, (0.0, 360.0)),
            ], vec![
                color_choice("alien", "color-model", "Color model", 0.0, &[("RGB", 0.0), ("HSL", 1.0)]),
                color_toggle("alien", "cpn-1-keep", "Keep component 1", false),
                color_toggle("alien", "cpn-2-keep", "Keep component 2", false),
                color_toggle("alien", "cpn-3-keep", "Keep component 3", false),
            ])],
        ),
        Entry::Sub("Info".to_owned(), vec![entry("Histogram", show_histogram), entry("Export Histogram…", export_histogram), border_average_entry(), entry("Smooth Palette…", smooth_palette_form)]),
        Entry::Sub(
            "Components".to_owned(),
            vec![
                entry("Decompose…", decompose_form),
                entry("Compose…", compose_form),
                entry("Recompose", || {
                    if let Err(e) = session().recompose() {
                        global::<FileStatus>().set(FileStatus(format!("Recompose failed: {e}")));
                    }
                }),
                color_filter("Channel Mixer", "cm", "gimp:channel-mixer", &mixer, vec![color_toggle("cm", "preserve-luminosity", "Preserve luminosity", false)]),
                color_filter("Extract Component", "extract", "gimp:extract-component", &[], vec![
                    color_choice("extract", "component", "Component", 0.0, &component),
                    color_toggle("extract", "invert", "Invert component", false),
                    color_toggle("extract", "linear", "Linear output", false),
                ]),
                color_filter("Mono Mixer", "mono", "gimp:mono-mixer", &[
                    ("red", "Red channel multiplier", 0.333, (-5.0, 5.0)),
                    ("green", "Green channel multiplier", 0.333, (-5.0, 5.0)),
                    ("blue", "Blue channel multiplier", 0.333, (-5.0, 5.0)),
                ], vec![color_toggle("mono", "preserve-luminosity", "Preserve luminosity", false)]),
            ],
        ),
        Entry::Sub(
            "Tone Mapping".to_owned(),
            vec![
                color_filter("Fattal 2002", "fattal02", "gegl:fattal02", &[
                    ("alpha", "Alpha", 1.0, (0.0, 2.0)),
                    ("beta", "Beta", 0.9, (0.1, 2.0)),
                    ("saturation", "Saturation", 0.8, (0.0, 1.0)),
                    ("noise", "Noise", 0.0, (0.0, 1.0)),
                ], vec![]),
                color_filter("Mantiuk 2006", "mantiuk06", "gegl:mantiuk06", &[
                    ("contrast", "Contrast", 0.1, (0.0, 1.0)),
                    ("saturation", "Saturation", 0.8, (0.0, 2.0)),
                    ("detail", "Detail", 1.0, (1.0, 99.0)),
                ], vec![]),
                color_filter("Reinhard 2005", "reinhard", "gegl:reinhard05", &[
                    ("brightness", "Brightness", 0.0, (-100.0, 100.0)),
                    ("chromatic", "Chromatic adaptation", 0.0, (0.0, 1.0)),
                    ("light", "Light adaptation", 1.0, (0.0, 1.0)),
                ], vec![]),
                color_filter("Stress", "stress", "gegl:stress", &[
                    ("radius", "Radius", 300.0, (2.0, 1000.0)),
                    ("samples", "Samples", 5.0, (2.0, 100.0)),
                    ("iterations", "Iterations", 5.0, (1.0, 100.0)),
                ], vec![color_toggle("stress", "enhance-shadows", "Enhance shadows", false)]),
            ],
        ),
        color_filter("Sepia", "sepia", "gegl:sepia", &[("scale", "Effect strength", 1.0, (0.0, 1.0))], vec![color_toggle("sepia", "srgb", "sRGB", true)]),
        Entry::Sub(
            "Desaturate".to_owned(),
            desaturate
                .iter()
                .map(|&(label, mode)| {
                    entry(label, move || dispatch(Intent::ApplyProcedure { label: "Desaturate", name: "gimp:desaturate", args: vec![("mode", mode)] }))
                })
                .chain([color_filter("Color to Grayscale", "c2g", "gegl:c2g", &[
                    ("radius", "Radius", 300.0, (2.0, 1000.0)),
                    ("samples", "Samples", 4.0, (1.0, 100.0)),
                    ("iterations", "Iterations", 10.0, (1.0, 100.0)),
                ], vec![color_toggle("c2g", "enhance-shadows", "Enhance shadows", false)])])
                .collect(),
        ),
        Entry::Sep,
        color_filter(
            "Threshold",
            "threshold",
            "gimp:threshold",
            &[("low", "Low threshold", 127.0, (0.0, 255.0)), ("high", "High threshold", 255.0, (0.0, 255.0))],
            vec![color_choice("threshold", "channel", "Channel", 0.0, &[("Value", 0.0), ("Red", 1.0), ("Green", 2.0), ("Blue", 3.0), ("Alpha", 4.0), ("Luminance", 5.0), ("RGB", 6.0)])],
        ),
        color_filter("Colorize", "colorize", "gimp:colorize", &[
            ("hue", "Hue", 180.0, (0.0, 360.0)),
            ("saturation", "Saturation", 50.0, (0.0, 100.0)),
            ("lightness", "Lightness", 0.0, (-100.0, 100.0)),
        ], vec![]),
        color_filter("Posterize", "posterize", "gimp:posterize", &[("levels", "Posterize levels", 3.0, (2.0, 256.0))], vec![]),
        color_filter("Color to Alpha", "c2a", "gimp:color-to-alpha", &[
            ("red", "Red", 255.0, (0.0, 255.0)),
            ("green", "Green", 255.0, (0.0, 255.0)),
            ("blue", "Blue", 255.0, (0.0, 255.0)),
            ("transparency-threshold", "Transparency threshold", 0.0, (0.0, 1.0)),
            ("opacity-threshold", "Opacity threshold", 1.0, (0.0, 1.0)),
        ], vec![]),
        color_filter("Dither", "dither", "gegl:dither", &[
            ("red-levels", "Red levels", 6.0, (2.0, 256.0)),
            ("green-levels", "Green levels", 6.0, (2.0, 256.0)),
            ("blue-levels", "Blue levels", 6.0, (2.0, 256.0)),
            ("alpha-levels", "Alpha levels", 256.0, (2.0, 256.0)),
            ("seed", "Random seed", 0.0, (0.0, 999_999.0)),
        ], vec![color_choice("dither", "method", "Dithering method", 1.0, &dither_method)]),
        color_filter("Clip RGB", "clip", "gegl:rgb-clip", &[("low-limit", "Low limit", 0.0, (-1.0, 1.0)), ("high-limit", "High limit", 1.0, (0.0, 2.0))], vec![
            color_toggle("clip", "clip-low", "Clip low pixel values", true),
            color_toggle("clip", "clip-high", "Clip high pixel values", true),
        ]),
    ]
}

/// The Filters menu (GIMP's Filters submenus, only the filters that are ported; see `nbhd.rs` for what is not).
/// `gaussian` are the entries of the existing Gaussian Blur (radius field + apply).
pub(super) fn filters_entries() -> Vec<Entry> {
    let neighborhood = [("Square", 0.0), ("Circle", 1.0), ("Diamond", 2.0)];
    let emboss = [("Emboss", 0.0), ("Bumpmap (preserve original colors)", 1.0)];
    let algorithm = [("Sobel", 0.0), ("Prewitt compass", 1.0), ("Gradient", 2.0), ("Roberts", 3.0), ("Differential", 4.0), ("Laplace", 5.0)];
    let border = [("None", 0.0), ("Clamp", 1.0), ("Loop", 2.0), ("Black", 3.0), ("White", 4.0)];
    let wave = [("Sine", 0.0), ("Triangle", 1.0), ("Sawtooth", 2.0)];
    let sampler = [("Nearest", 0.0), ("Linear", 1.0), ("Cubic", 2.0)];
    let spherize = [("Radial", 0.0), ("Horizontal", 1.0), ("Vertical", 2.0)];
    let vignette = [("Circle", 0.0), ("Square", 1.0), ("Diamond", 2.0), ("Horizontal", 3.0), ("Vertical", 4.0)];
    let long_style = [("Finite", 0.0), ("Infinite", 1.0), ("Fading", 2.0), ("Fading (fixed length)", 3.0)];
    let composition = [("Shadow plus image", 0.0), ("Shadow only", 1.0), ("Shadow minus image", 2.0)];
    let colors = [("Black", 0.0), ("White", 1.0), ("Foreground color", 2.0), ("Background color", 3.0)];
    let seed = ("seed", "Random seed", 0.0, (0.0, 999_999.0));
    vec![
        Entry::Sub(
            "Blur".to_owned(),
            vec![
                generic_filter("gimp:pixelize", &[("norm", &["Diamond", "Round", "Square"])]),
                color_filter("Median Blur", "median", "gimp:median-blur", &[
                    ("radius", "Radius", 3.0, (-400.0, 400.0)),
                    ("percentile", "Percentile", 50.0, (0.0, 100.0)),
                    ("alpha-percentile", "Alpha percentile", 50.0, (0.0, 100.0)),
                ], vec![color_choice("median", "neighborhood", "Neighborhood", 1.0, &neighborhood)]),
                color_filter("Linear Motion Blur", "motion", "gimp:motion-blur-linear", &[("length", "Length", 10.0, (0.0, 1000.0)), ("angle", "Angle", 0.0, (-180.0, 180.0))], vec![color_toggle("motion", "perceptual", "Blur in perceptual space", false)]),
                generic_filter("gimp:gaussian-blur-fir", &[("filter", &["Auto", "FIR", "IIR"]), ("abyss-policy", &["None", "Clamp", "Black", "White"])]),
                color_filter("Mean Curvature Blur", "curvature", "gimp:mean-curvature-blur", &[("iterations", "Iterations", 20.0, (0.0, 500.0))], vec![]),
                color_filter("Circular Motion Blur", "circular", "gimp:motion-blur-circular", &[
                    ("center-x", "Center X", 0.5, (0.0, 1.0)),
                    ("center-y", "Center Y", 0.5, (0.0, 1.0)),
                    ("angle", "Angle", 5.0, (0.0, 360.0)),
                ], vec![]),
                color_filter("Zoom Motion Blur", "zoom", "gimp:motion-blur-zoom", &[
                    ("center-x", "Center X", 0.5, (-10.0, 10.0)),
                    ("center-y", "Center Y", 0.5, (-10.0, 10.0)),
                    ("factor", "Blurring factor", 0.1, (-10.0, 1.0)),
                ], vec![]),
                generic_filter("gimp:gaussian-blur-selective", &[]),
                generic_filter("gimp:variable-blur", &[]),
                generic_filter("gimp:lens-blur", &[]),
                generic_filter("gimp:focus-blur", &[("blur-type", &["Gaussian", "Lens"]), ("shape", &["Circle", "Square", "Diamond", "Horizontal", "Vertical"])]),
                generic_filter("gimp:tile-blur", &[]),
            ],
        ),
        Entry::Sub(
            "Enhance".to_owned(),
            vec![
                generic_filter("gegl:red-eye-removal", &[]),
                generic_filter("gimp:despeckle", &[("type", &["Median", "Adaptive", "Recursive median", "Recursive adaptive"])]),
                generic_filter("gimp:retinex", &[("scales-mode", &["Uniform", "Low", "High"])]),
                entry("Wavelet Decompose…", wavelet_form),
                generic_filter("gimp:destripe", &[]),
                generic_filter("gimp:nl-filter", &[("filter", &["Alpha trimmed mean", "Optimal estimation", "Edge enhancement"])]),
                color_action("Antialias", "gimp:antialias"),
                generic_filter("gimp:deinterlace", &[("keep", &["Even fields", "Odd fields"]), ("orientation", &["Horizontal", "Vertical"])]),
                generic_filter("gimp:snn-mean", &[]),
                color_filter("Unsharp Mask", "unsharp", "gimp:unsharp-mask", &[("std-dev", "Radius", 3.0, (0.0, 1500.0)), ("scale", "Amount", 0.5, (0.0, 300.0)), ("threshold", "Threshold", 0.0, (0.0, 1.0))], vec![color_toggle("unsharp", "perceptual", "Blur in perceptual space", false)]),
                color_filter("High Pass", "highpass", "gimp:high-pass", &[("std-dev", "Standard deviation", 4.0, (0.0, 200.0)), ("contrast", "Contrast", 1.0, (0.0, 5.0))], vec![color_toggle("highpass", "perceptual", "Blur in perceptual space", false)]),
                color_filter("Noise Reduction", "denoise", "gimp:noise-reduction", &[("iterations", "Strength", 4.0, (0.0, 32.0))], vec![]),
            ],
        ),
        Entry::Sub(
            "Distorts".to_owned(),
            vec![
                generic_filter("gimp:kaleidoscope", &[]),
                generic_filter("gimp:lens-distortion", &[]),
                curve_bend_entry(),
                page_curl_entry(),
                generic_filter("gimp:apply-lens", &[]),
                generic_filter("gimp:engrave", &[]),
                generic_filter("gimp:newsprint", &[("color-model", &["White on Black", "Black on White", "RGB", "CMYK"]), ("pattern", &["Line", "Circle", "Diamond", "PSSquare", "Cross"]), ("pattern2", &["Line", "Circle", "Diamond", "PSSquare", "Cross"]), ("pattern3", &["Line", "Circle", "Diamond", "PSSquare", "Cross"]), ("pattern4", &["Line", "Circle", "Diamond", "PSSquare", "Cross"])]),
                generic_filter("gimp:value-propagate", &[("mode", &["More white", "More black", "Middle to peaks", "Color to peaks", "Only color", "More opaque", "More transparent"])]),
                generic_filter("gimp:mosaic", &[("tile-type", &["Squares", "Hexagons", "Octagons", "Triangles"])]),
                generic_filter("gimp:blinds", &[("orientation", &["Horizontal", "Vertical"])]),
                generic_filter("gimp:wind", &[("style", &["Wind", "Blast"]), ("direction", &["Left", "Right", "Top", "Bottom"]), ("edge", &["Both", "Leading", "Trailing"])]),
                generic_filter("gimp:shift", &[("direction", &["Horizontal", "Vertical"])]),
                generic_filter("gegl:video-degradation", &[("pattern", &["Staggered", "Large staggered", "Striped", "Wide striped", "Long staggered", "3x3", "Large 3x3", "Hex", "Dots"])]),
                color_filter("Emboss", "emboss", "gimp:emboss", &[
                    ("azimuth", "Azimuth", 30.0, (0.0, 360.0)),
                    ("elevation", "Elevation", 45.0, (0.0, 180.0)),
                    ("depth", "Depth", 20.0, (1.0, 100.0)),
                ], vec![color_choice("emboss", "type", "Emboss type", 0.0, &emboss)]),
                color_filter("Ripple", "ripple", "gimp:ripple", &[
                    ("amplitude", "Amplitude", 25.0, (0.0, 1000.0)),
                    ("period", "Period", 200.0, (0.0, 1000.0)),
                    ("phi", "Phase shift", 0.0, (-1.0, 1.0)),
                    ("angle", "Angle", 0.0, (-180.0, 180.0)),
                ], vec![
                    color_choice("ripple", "wave-type", "Wave type", 0.0, &wave),
                    color_choice("ripple", "sampler-type", "Resampling method", 2.0, &sampler),
                    color_toggle("ripple", "tileable", "Tileable", false),
                ]),
                color_filter("Waves", "waves", "gimp:waves", &[
                    ("x", "Center X", 0.5, (-10.0, 10.0)),
                    ("y", "Center Y", 0.5, (-10.0, 10.0)),
                    ("amplitude", "Amplitude", 25.0, (0.0, 1000.0)),
                    ("period", "Period", 100.0, (0.1, 1000.0)),
                    ("phi", "Phase shift", 0.0, (-1.0, 1.0)),
                    ("aspect", "Aspect ratio", 1.0, (0.1, 10.0)),
                ], vec![
                    color_choice("waves", "sampler-type", "Resampling method", 2.0, &sampler),
                    color_toggle("waves", "clamp", "Clamp deformation", false),
                ]),
                color_filter("Whirl and Pinch", "whirl", "gimp:whirl-pinch", &[
                    ("whirl", "Whirl", 90.0, (-720.0, 720.0)),
                    ("pinch", "Pinch", 0.0, (-1.0, 1.0)),
                    ("radius", "Radius", 1.0, (0.0, 2.0)),
                ], vec![]),
                color_filter("Spherize", "spherize", "gimp:spherize", &[
                    ("angle-of-view", "Angle of view", 0.0, (0.0, 180.0)),
                    ("curvature", "Curvature", 1.0, (0.0, 1.0)),
                    ("amount", "Amount", 1.0, (-1.0, 1.0)),
                ], vec![
                    color_choice("spherize", "mode", "Mode", 0.0, &spherize),
                    color_choice("spherize", "sampler-type", "Resampling method", 1.0, &sampler),
                ]),
                color_filter("Polar Coordinates", "polar", "gimp:polar-coordinates", &[
                    ("depth", "Circle depth in percent", 100.0, (0.0, 100.0)),
                    ("angle", "Offset angle", 0.0, (0.0, 360.0)),
                ], vec![
                    color_toggle("polar", "bw", "Map backwards", false),
                    color_toggle("polar", "top", "Map from top", true),
                    color_toggle("polar", "polar", "To polar", true),
                ]),
            ],
        ),
        Entry::Sub(
            "Light and Shadow".to_owned(),
            vec![
                generic_filter("gimp:bloom", &[]),
                generic_filter("gimp:supernova", &[]),
                generic_filter("gimp:lens-flare", &[]),
                generic_filter("gimp:gradient-flare", &[("gflare", &["Default", "Bright Star", "Classic", "Distant Sun", "GFlare 101", "GFlare 102", "Hidden Planet"])]),
                generic_filter("gimp:sparkle", &[("color-type", &["Natural color", "Foreground color", "Background color"])]),
                color_filter("Vignette", "vignette", "gimp:vignette", &[
                    ("radius", "Radius", 1.2, (0.0, 3.0)),
                    ("softness", "Softness", 0.8, (0.0, 1.0)),
                    ("gamma", "Gamma", 2.0, (0.0, 20.0)),
                    ("proportion", "Proportion", 1.0, (0.0, 1.0)),
                    ("squeeze", "Squeeze", 0.0, (-1.0, 1.0)),
                    ("x", "Center X", 0.5, (-10.0, 10.0)),
                    ("y", "Center Y", 0.5, (-10.0, 10.0)),
                    ("rotation", "Rotation", 0.0, (0.0, 360.0)),
                ], vec![color_choice("vignette", "shape", "Shape", 0.0, &vignette), color_choice("vignette", "color", "Color", 0.0, &colors)]),
                color_filter("Drop Shadow", "dropshadow", "gimp:drop-shadow", &[
                    ("x", "X", 20.0, (-400.0, 400.0)),
                    ("y", "Y", 20.0, (-400.0, 400.0)),
                    ("radius", "Blur radius", 10.0, (0.0, 200.0)),
                    ("grow-radius", "Grow radius", 0.0, (-100.0, 100.0)),
                    ("opacity", "Opacity", 0.5, (0.0, 1.0)),
                ], vec![color_choice("dropshadow", "grow-shape", "Grow shape", 1.0, &neighborhood), color_choice("dropshadow", "color", "Color", 0.0, &colors)]),
                perspective_shadow_entry(),
                color_filter("Bevel and Emboss", "bevel", "gimp:bevel-emboss", &[
                    ("size", "Size", 10.0, (1.0, 200.0)),
                    ("depth", "Depth", 100.0, (1.0, 1000.0)),
                    ("soften", "Soften", 1.0, (0.0, 20.0)),
                    ("angle", "Angle", 135.0, (-360.0, 360.0)),
                    ("altitude", "Altitude", 30.0, (1.0, 89.0)),
                    ("highlight-opacity", "Light opacity", 0.75, (0.0, 1.0)),
                    ("shadow-opacity", "Shadow opacity", 0.75, (0.0, 1.0)),
                ], vec![
                    color_choice("bevel", "style", "Style", 0.0, &[("Inner bevel", 0.0), ("Outer bevel", 1.0), ("Emboss", 2.0), ("Pillow emboss", 3.0)]),
                    color_choice("bevel", "highlight-color", "Highlight color", 1.0, &colors),
                    color_choice("bevel", "shadow-color", "Shadow color", 0.0, &colors),
                ]),
                color_filter("Satin", "satin", "gimp:satin", &[
                    ("opacity", "Opacity", 0.8, (0.0, 1.0)),
                    ("angle", "Angle", 19.0, (-360.0, 360.0)),
                    ("distance", "Distance", 11.0, (0.0, 250.0)),
                    ("size", "Size", 14.0, (0.0, 250.0)),
                ], vec![color_toggle("satin", "invert", "Invert", false), color_choice("satin", "color", "Color", 1.0, &colors)]),
                pattern_stroke_entry(&colors),
                color_filter("Long Shadow", "longshadow", "gimp:long-shadow", &[
                    ("angle", "Angle", 45.0, (-180.0, 180.0)),
                    ("length", "Length", 100.0, (0.0, 4000.0)),
                    ("midpoint", "Midpoint", 100.0, (0.0, 4000.0)),
                    ("midpoint-rel", "Midpoint (relative)", 0.5, (0.0, 1.0)),
                ], vec![
                    color_choice("longshadow", "style", "Style", 0.0, &long_style),
                    color_choice("longshadow", "color", "Color", 0.0, &colors),
                    color_choice("longshadow", "composition", "Composition", 0.0, &composition),
                ]),
            ],
        ),
        Entry::Sub(
            "Noise".to_owned(),
            vec![
                generic_filter("gegl:noise-slur", &[]),
                color_filter("Hurl", "hurl", "gimp:noise-hurl", &[("pct-random", "Randomization (%)", 50.0, (0.0, 100.0)), ("repeat", "Repeat", 1.0, (1.0, 100.0)), seed], vec![]),
                color_filter("Pick", "pick", "gimp:noise-pick", &[("pct-random", "Randomization (%)", 50.0, (0.0, 100.0)), ("repeat", "Repeat", 1.0, (1.0, 100.0)), seed], vec![]),
                color_filter("Spread", "spread", "gimp:noise-spread", &[("amount-x", "Horizontal", 5.0, (0.0, 512.0)), ("amount-y", "Vertical", 5.0, (0.0, 512.0)), seed], vec![]),
                color_filter("HSV Noise", "hsvnoise", "gimp:noise-hsv", &[
                    ("holdness", "Dulling", 2.0, (1.0, 8.0)),
                    ("hue-distance", "Hue", 3.0, (0.0, 180.0)),
                    ("saturation-distance", "Saturation", 0.04, (0.0, 1.0)),
                    ("value-distance", "Value", 0.04, (0.0, 1.0)),
                    seed,
                ], vec![]),
                color_filter("CIE lch Noise", "lchnoise", "gimp:noise-cie-lch", &[
                    ("holdness", "Dulling", 2.0, (1.0, 8.0)),
                    ("lightness-distance", "Lightness", 40.0, (0.0, 100.0)),
                    ("chroma-distance", "Chroma", 40.0, (0.0, 100.0)),
                    ("hue-distance", "Hue", 3.0, (0.0, 180.0)),
                    seed,
                ], vec![]),
                color_filter("RGB Noise", "noise", "gimp:noise-rgb", &[
                ("red", "Red", 0.2, (0.0, 1.0)),
                ("green", "Green", 0.2, (0.0, 1.0)),
                ("blue", "Blue", 0.2, (0.0, 1.0)),
                ("alpha", "Alpha", 0.0, (0.0, 1.0)),
                ("seed", "Random seed", 0.0, (0.0, 999_999.0)),
            ], vec![
                color_toggle("noise", "correlated", "Correlated noise", false),
                color_toggle("noise", "independent", "Independent RGB", true),
                color_toggle("noise", "linear", "Linear RGB", true),
                color_toggle("noise", "gaussian", "Gaussian distribution", true),
            ]),
            ],
        ),
        Entry::Sub("Render".to_owned(), vec![
            generic_filter("gimp:checkerboard", &[]),
            generic_filter("gimp:jigsaw", &[("style", &["Square", "Curved"])]),
            generic_filter("gimp:bayer-matrix", &[("rotation", &["0°", "90°", "180°", "270°"])]),
            generic_filter("gimp:sinus", &[("blend-mode", &["Linear", "Bilinear", "Sinusoidal"])]),
            generic_filter("gimp:maze", &[("algorithm-type", &["Depth first", "Prim's algorithm"])]),
            generic_filter("gimp:qbist", &[]),
            spyrogimp_entry(),
            entry("Gfig…", editors::open_gfig),
            cml_entry(),
            generic_filter("gimp:fractal-explorer", &[("fractal-type", &["Mandelbrot", "Julia", "Barnsley 1", "Barnsley 2", "Barnsley 3", "Spider", "Man'o'war", "Lambda", "Sierpinski"]), ("color-mode", &["As specified below", "Active gradient"]), ("red-mode", &["Sine", "Cosine", "None"]), ("green-mode", &["Sine", "Cosine", "None"]), ("blue-mode", &["Sine", "Cosine", "None"])]),
            sphere_designer_entry(),
            ifs_entry(),
            generic_filter("gimp:flame", &[]),
            generic_filter("gimp:noise-solid", &[]),
            generic_filter("gimp:plasma", &[]),
            generic_filter("gimp:perlin-noise", &[]),
            generic_filter("gimp:cell-noise", &[]),
            generic_filter("gimp:simplex-noise", &[]),
            generic_filter("gimp:diffraction-patterns", &[]),
            generic_filter("gimp:linear-sinusoid", &[]),
            generic_filter("gimp:spiral", &[("type", &["Linear", "Logarithmic"]), ("direction", &["Clockwise", "Counter-clockwise"])]),
            generic_filter("gegl:grid", &[]),
            difference_clouds_entry(),
        ]),
        Entry::Sub("Combine".to_owned(), vec![generic_filter("gimp:depth-merge", &[])]),
        Entry::Sub("Artistic".to_owned(), vec![generic_filter("gimp:gimpressionist", &[("brush", &["Default", "Paintbrush", "Chalk", "Crayon", "Splat", "Sponge"]), ("orient-type", &["Value", "Radius", "Random", "Radial", "Flowing", "Hue", "Adaptive"]), ("size-type", &["Value", "Radius", "Random", "Radial", "Flowing", "Hue", "Adaptive"]), ("placement", &["Random", "Evenly distributed"]), ("color-type", &["Average", "Center"]), ("background", &["Solid color", "Keep original", "From paper", "Transparent"]), ("paper", &["Default", "Canvas", "Burlap", "Marble", "Bricks"])]), generic_filter("gimp:van-gogh-lic", &[("effect-channel", &["Hue", "Saturation", "Brightness"]), ("effect-operator", &["Derivative", "Gradient"]), ("effect-convolve", &["With white noise", "With source image"])]), generic_filter("gimp:oilify", &[]), generic_filter("gimp:cartoon", &[]), generic_filter("gimp:cubism", &[]), generic_filter("gimp:softglow", &[]), generic_filter("gimp:photocopy", &[]), generic_filter("gimp:apply-canvas", &[("direction", &["Top-right", "Top-left", "Bottom-left", "Bottom-right"])]), generic_filter("gimp:tile-glass", &[]), generic_filter("gimp:slic", &[]), generic_filter("gimp:waterpixels", &[("fill", &["Average", "Random"])])]),
        Entry::Sub("Map".to_owned(), vec![
            generic_filter("gimp:map-object", &[("map-type", &["Plane", "Sphere", "Box", "Cylinder"]), ("light-type", &["Point light", "Directional light", "No light"])]),
            generic_filter("gimp:bump-map", &[("type", &["Linear", "Spherical", "Sinusoidal"])]),
            generic_filter("gimp:lighting-effects", &[("light-type", &["None", "Directional", "Point"]), ("bumpmap-type", &["Linear", "Logarithmic", "Sinusoidal", "Spherical"])]),
            generic_filter("gimp:displace", &[("displace-mode", &["Cartesian", "Polar"]), ("sampler-type", &["Nearest", "Linear", "Cubic", "NoHalo", "LoHalo"]), ("abyss-policy", &["None", "Clamp", "Loop", "Black", "White"])]),
            color_action("Tile Seamless", "gimp:tile-seamless"),
            generic_filter("gimp:fractal-trace", &[("fractal", &["Mandelbrot", "Julia"]), ("abyss-policy", &["None", "Clamp", "Loop", "Black", "White"])]),
            generic_filter("gimp:illusion", &[("illusion-type", &["Type 1", "Type 2"])]),
            generic_filter("gimp:little-planet", &[("sampler-type", &["Nearest", "Linear", "Cubic", "NoHalo", "LoHalo"])]),
            generic_filter("gimp:panorama-projection", &[("sampler-type", &["Nearest", "Linear", "Cubic", "NoHalo", "LoHalo"])]),
            generic_filter("gimp:recursive-transform", &[("sampler-type", &["Nearest", "Linear", "Cubic", "NoHalo", "LoHalo"])]),
            generic_filter("gimp:tile-paper", &[("fractional-type", &["Background", "Ignore", "Force"]), ("background-type", &["Transparent", "Inverted image", "Image", "Color"])]),
            tile_entry(),
            generic_filter("gimp:small-tiles", &[("tiles", &["All tiles", "Alternate tiles"])]),
        ]),
        Entry::Sub("Animation".to_owned(), animation_entries()),
        Entry::Sub("Web".to_owned(), vec![generic_filter("gimp:semi-flatten", &[]), entry("Image Map…", editors::open_image_map)]),
        Entry::Sub("Decor".to_owned(), decor_entries()),
        Entry::Sub(
            "Edge-Detect".to_owned(),
            vec![
                color_filter("Edge", "edge", "gimp:edge", &[("amount", "Amount", 2.0, (1.0, 10.0))], vec![
                    color_choice("edge", "algorithm", "Algorithm", 0.0, &algorithm),
                    color_choice("edge", "border-behavior", "Border behavior", 1.0, &border),
                ]),
                color_action("Laplace", "gimp:edge-laplace"),
                generic_filter("gimp:edge-neon", &[]),
                generic_filter("gimp:difference-of-gaussians", &[]),
                generic_filter("gimp:image-gradient", &[("output-mode", &["Magnitude", "Direction"])]),
                color_filter("Sobel", "sobel", "gimp:edge-sobel", &[], vec![
                    color_toggle("sobel", "horizontal", "Horizontal", true),
                    color_toggle("sobel", "vertical", "Vertical", true),
                    color_toggle("sobel", "keep-sign", "Keep sign", true),
                ]),
            ],
        ),
        Entry::Sub("Generic".to_owned(), vec![
            generic_filter("gimp:convolution-matrix", &[("border", &["None", "Clamp", "Loop", "Black", "White"])]),
            generic_filter("gimp:distance-map", &[("metric", &["Euclidean", "Manhattan", "Chebyshev"]), ("edge-handling", &["Above threshold", "Below threshold"])]),
            generic_filter("gimp:normal-map", &[("x-component", &["Red", "Green", "Blue"]), ("y-component", &["Red", "Green", "Blue"])]),
            Entry::Sep,
            color_action("Dilate", "gimp:dilate"),
            color_action("Erode", "gimp:erode"),
            Entry::Sep,
            ask_name(Naming::GeglGraph),
        ]),
    ]
    .into_iter()
    .chain(plugin_entries())
    .collect()
}
