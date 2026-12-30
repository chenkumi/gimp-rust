//! 筆刷面板、筆刷選擇與對稱繪製。

use super::*;

/// The settings of a tool that paints with a brush, laid out as `docs/panel-ui-guideline.md` says: title, brush,
/// numbers, switches, choices, actions.
pub(super) fn brush_panel(labels: Rc<HashMap<String, String>>, float_controls: impl IntoElement + Clone + 'static) -> impl IntoElement {
    let reset = |all: bool| {
        session().reset_tool_options(all);
        refresh_model();
    };
    view()
        .flex_col()
        .gap(px(PANEL_GROUP_GAP))
        .p(px(PANEL_PAD))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(tool_switcher(labels))
                .child(
                    button()
                        .accessibility_label(tr("Reset"))
                        .tooltip(hint(|| "Reset".into()))
                        .w(px(PANEL_H))
                        .h(px(PANEL_H))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(MUTED()))
                        .hover(|s| s.bg(rgb(HOVER())))
                        .on_press(move || reset(false))
                        .child(icon("undo", 16.0)),
                ),
        )
        .child(brush_picker())
        .child(brush_numbers())
        .child(view().flex_row().flex_wrap().gap(px(PANEL_GAP)).child(each(|| model().tool_options.into_iter().filter(|o| !beside_numbers(&o.name)).collect::<Vec<_>>(), option_key, panel_option)))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap_x(px(PANEL_GAP))
                .gap_y(px(PANEL_TIGHT))
                .child(panel::check_cell(|| "Lock to view".into(), || model().brush_lock_to_view, || set_option("lock-to-view", gimp_engine::Value::Bool(!model().brush_lock_to_view))))
                // The airbrush always builds up its own way (no "Incremental" in GIMP either).
                .child(when(|| !is_source_tool() && !model().tool_id.as_ref().is_some_and(|t| t.0 == paint::AIRBRUSH), || {
                    panel::check_cell(|| "Incremental".into(), || model().brush_incremental, || set_option("incremental", gimp_engine::Value::Bool(!model().brush_incremental)))
                })),
        )
        .child(mirror_options())
        // Clone, Heal and the retouch tools have no stabilizer (their own options are listed with the tool's).
        .child(when(|| !is_source_tool(), stabilizer_row))
        .child(brush_editor())
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .justify_end()
                .gap(px(PANEL_GAP))
                .child(chip(|| "New brush".into(), || false, || {
                    session().new_brush();
                    refresh_model();
                }))
                // GIMP 各欄旁的重設鈕:大小、長寬比、角度、間距、硬度回到目前筆刷的原生值。
                .child(chip(|| "Reset to brush values".into(), || false, || {
                    for name in app_core::tool::builtin::options::LINKED.map(|l| l.0) {
                        session().reset_to_brush(name);
                    }
                    refresh_model();
                }))
                .child(chip(|| "Reset all".into(), || false, move || reset(true))),
        )
        .child(when(|| !global::<Fields>().get().0.is_empty(), pending_fields))
        .child(when(|| !model().tool_info.is_empty(), info_window))
        .child(when(|| model().layers.iter().any(|l| l.floating), move || float_controls.clone()))
}

/// The brush library as a grid of thumbnails, with the picked brush's name under it.
pub(super) fn brush_picker() -> impl IntoElement {
    let shown = |name: &str| if name == "round" { "Round".to_string() } else { name.to_string() };
    let tile = move |name: String| {
        let (checked, pick, thumb) = (name.clone(), name.clone(), name.clone());
        let src = move || {
            // An edited brush keeps its name, so the thumbnail follows the brush settings.
            let spec = model().brush_specs.iter().find(|s| s.name == thumb).map(|s| s.to_vbr()).unwrap_or_default();
            let key = format!("{thumb}\n{spec}");
            BRUSH_TIPS.with(|c| c.borrow_mut().entry(key).or_insert_with(|| brush_tip(&thumb)).clone())
        };
        let border = name.clone();
        let picture: AnyElement = if session().brush_mask(&name).is_some() {
            image(src).w(px(PANEL_TILE - 8.0)).h(px(PANEL_TILE - 8.0)).into_element()
        } else {
            view().w(px(18.0)).h(px(18.0)).rounded(px(9.0)).bg(rgb(0x000000)).into_element()
        };
        nsh_base::radio()
            .checked(move || model().brush_name == checked)
            .on_change(move |_: &bool| dispatch(Intent::PickBrush(pick.clone())))
            .accessibility_label(tr(shown(&name)))
            .flex_none()
            .w(px(PANEL_TILE))
            .h(px(PANEL_TILE))
            .flex_row()
            .items_center()
            .justify_center()
            .bg(rgb(0xffffff))
            .border_2()
            .border_color(move || rgb(if model().brush_name == border { BTN_ON() } else { BORDER() }))
            .focus_visible(|s| s.border_color(rgb(TEXT())))
            .child(picture)
    };
    // 超過三列時格子區自己捲動;每列幾格由右欄寬度決定。
    let height = move || {
        let inner = global::<SideWidth>().get().0 - 2.0 * PANEL_PAD;
        let cols = (((inner + PANEL_TIGHT) / (PANEL_TILE + PANEL_TIGHT)).floor() as usize).max(1);
        let n = model().brush_names.len().div_ceil(cols).clamp(1, 3) as f32;
        px(n * PANEL_TILE + (n - 1.0) * PANEL_TIGHT)
    };
    view()
        .flex_col()
        .gap(px(PANEL_TIGHT))
        .child(scroll().h(height).child(nsh_base::radio_group().accessibility_label(tr("Brush")).flex_row().flex_wrap().gap(px(PANEL_TIGHT)).child(each(
            || model().brush_names.clone(),
            |n: &String| n.clone(),
            move |name: ReadSignal<String>, _: ReadSignal<usize>| tile(name.get_untracked()),
        ))))
        .child(text(move || shown(&model().brush_name)).text_color(rgb(MUTED())))
}

/// Size, opacity, hardness, spacing, aspect ratio and angle of the brush.
pub(super) fn brush_numbers() -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(PANEL_GAP))
        .child(panel::slider_row("Size", "px", || model().brush_size as f64, (1.0, 1000.0), 200.0, 1.0, |v| set_option("size", gimp_engine::Value::Float(v))))
        // A painting tool's opacity is the alpha of its colour (Color tab); the eraser has no colour.
        .child(when(
            || !uses_color(),
            || panel::slider_row("Opacity", "%", || (model().brush_opacity * 100.0).round() as f64, (0.0, 100.0), 100.0, 1.0, |v| set_option("opacity", gimp_engine::Value::Float(v / 100.0))),
        ))
        .child(panel::slider_row("Hardness", "%", || (model().brush_hardness * 100.0).round() as f64, (0.0, 100.0), 100.0, 1.0, |v| set_option("hardness", gimp_engine::Value::Float(v / 100.0))))
        .child(panel::slider_row("Spacing", "%", || (model().brush_spacing * 100.0).round() as f64, (1.0, 5000.0), 200.0, 1.0, |v| set_option("spacing", gimp_engine::Value::Float(v / 100.0))))
        .child(panel::slider_row("Aspect ratio", "", || round3(model().brush_aspect as f64), (-20.0, 20.0), 20.0, 0.1, |v| set_option("aspect-ratio", gimp_engine::Value::Float(v))))
        .child(panel::slider_row("Angle", "°", || round3(model().brush_angle as f64), (-180.0, 180.0), 180.0, 1.0, |v| set_option("angle", gimp_engine::Value::Float(v))))
        .child(view().flex_col().gap(px(PANEL_GAP)).child(each(|| model().tool_options.into_iter().filter(|o| beside_numbers(&o.name)).collect::<Vec<_>>(), option_key, panel_option)))
}

/// 噴槍最常調的速率與流量排在角度下面,不跟其他工具選項放在後面。
pub(super) fn beside_numbers(name: &str) -> bool {
    matches!(name, "rate" | "flow") && model().tool_id.as_ref().is_some_and(|t| t.0 == paint::AIRBRUSH)
}

/// The unit chosen next to a size option (`font-size-unit`); pixels without one.
pub(super) fn size_unit(name: &str) -> gimp_engine::Unit {
    use gimp_engine::Unit;
    match text_option(&format!("{name}-unit")) {
        Some(app_core::OptionValue::Choice { current, .. }) => match current.as_str() {
            "pt" => Unit::Point,
            "mm" => Unit::Millimeter,
            "in" => Unit::Inch,
            _ => Unit::Pixel,
        },
        _ => Unit::Pixel,
    }
}

/// A size stored in pixels, shown and typed in `unit` through the image resolution (GIMP uses the vertical one).
pub(super) fn sized_row(item: ReadSignal<app_core::OptionRow>, unit: gimp_engine::Unit) -> AnyElement {
    let row = item.get_untracked();
    let app_core::OptionValue::Float { min, max, .. } = row.value else { return view().into_element() };
    let ppi = || model().resolution.y;
    let shown = move |px: f64| round3(unit.from_pixels(px, ppi()));
    let range = (shown(min), shown(max));
    let value = move || match item.get().value {
        app_core::OptionValue::Float { value, .. } => shown(value),
        _ => range.0,
    };
    let set = move |v: f64| set_option(&item.get_untracked().name, gimp_engine::Value::Float(unit.to_pixels(v, ppi())));
    let suffix = match unit {
        gimp_engine::Unit::Point => "pt",
        gimp_engine::Unit::Millimeter => "mm",
        gimp_engine::Unit::Inch => "in",
        _ => "px",
    };
    panel::slider_row(intern(&row.label), suffix, value, range, range.1, slider_step(range), set).into_element()
}

/// One option of a tool, in the order of its specs; neighbouring switches share a row. The kinds the guideline has no
/// layout for (text, response curve) use [`option_widget`].
pub(super) fn panel_option(item: ReadSignal<app_core::OptionRow>, index: ReadSignal<usize>) -> AnyElement {
    use app_core::OptionValue;
    let row = item.get_untracked();
    let label = intern(&row.label);
    match row.value {
        OptionValue::Bool(_) => panel::check_cell(
            move || item.get().label.to_string(),
            move || matches!(item.get().value, OptionValue::Bool(true)),
            move || {
                if let OptionValue::Bool(b) = item.get_untracked().value {
                    set_option(&item.get_untracked().name, gimp_engine::Value::Bool(!b));
                }
            },
        )
        .into_element(),
        // 文字大小與外框寬度照旁邊的單位顯示。
        OptionValue::Float { .. } if matches!(&*row.name, "font-size" | "outline-width") => {
            let name = row.name.to_string();
            view()
                .w_full()
                .child(each(
                    move || vec![size_unit(&name)],
                    |u: &gimp_engine::Unit| u.abbreviation(),
                    move |u: ReadSignal<gimp_engine::Unit>, _: ReadSignal<usize>| sized_row(item, u.get_untracked()),
                ))
                .into_element()
        }
        OptionValue::Float { min, max, slider, .. } => {
            let value = move || match item.get().value {
                OptionValue::Float { value, .. } => round3(value),
                _ => min,
            };
            let set = move |v| set_option(&item.get_untracked().name, gimp_engine::Value::Float(v));
            let field: AnyElement = if slider {
                panel::slider_row(label, panel::unit_of(&row.name), value, (min, max), max, slider_step((min, max)), set).into_element()
            } else {
                panel::number_row(label, panel::unit_of(&row.name), value, (min, max), set).into_element()
            };
            view().w_full().child(field).into_element()
        }
        // 文字對齊:和浮動列用同一組圖示按鈕。
        OptionValue::Choice { .. } if row.name == "justify" => view().w_full().flex_col().gap(px(PANEL_TITLE_GAP)).child(text(move || label).text_color(rgb(MUTED()))).child(quick_align()).into_element(),
        OptionValue::Choice { ref choices, .. } => {
            let current = move || match item.get().value {
                OptionValue::Choice { current, choices } => choices.into_iter().find(|c| c.0 == current).map(|c| c.1).unwrap_or_default(),
                _ => String::new(),
            };
            // 三個以內、名稱短的用分段按鈕,其餘下拉。
            let short = choices.len() <= 3 && choices.iter().all(|c| tr(&c.1).chars().count() <= 8);
            let field: AnyElement = if short {
                let options = choices
                    .iter()
                    .map(|(value, name)| {
                        let (value, pick) = (value.clone(), value.clone());
                        let on = move || matches!(item.get().value, OptionValue::Choice { ref current, .. } if *current == value);
                        let press = move || set_option(&item.get_untracked().name, gimp_engine::Value::String(pick.clone()));
                        (intern(name), Box::new(on) as Box<dyn Fn() -> bool>, Box::new(press) as Box<dyn Fn()>)
                    })
                    .collect();
                view().flex_col().gap(px(PANEL_TITLE_GAP)).child(text(move || label).text_color(rgb(MUTED()))).child(panel::segmented(label, options)).into_element()
            } else {
                let entries = choices
                    .iter()
                    .map(|(value, name)| {
                        let value = value.clone();
                        entry(name.as_str(), move || set_option(&item.get_untracked().name, gimp_engine::Value::String(value.clone())))
                    })
                    .collect();
                panel::dropdown_row(label, current, entries).into_element()
            };
            view().w_full().child(field).into_element()
        }
        OptionValue::Color(_) => view().w_full().child(color_option(item)).into_element(),
        _ => view().w_full().child(option_widget(item, index)).into_element(),
    }
}

pub(super) fn stabilizer_row() -> impl IntoElement {
    const KINDS: [(&str, StabilizerKind); 4] = [("Raw", StabilizerKind::Raw), ("Curve", StabilizerKind::Curve), ("Smooth", StabilizerKind::Smooth), ("Smooth+Curve", StabilizerKind::SmoothCurve)];
    let current = || KINDS.iter().find(|k| k.1 == model().stabilizer).map_or("", |k| k.0).to_string();
    panel::dropdown_row("Stabilizer", current, KINDS.iter().map(|&(name, kind)| entry(name, move || set_stabilizer(kind))).collect())
}

/// Moves a mirror axis (document pixels; GIMP ignores positions outside the image).
pub(super) fn set_mirror_axis(x: Option<f64>, y: Option<f64>) {
    let (w, h) = session().image_size();
    let mut m = model().mirror;
    if let Some(x) = x.filter(|x| (0.0..w as f64).contains(x)) {
        m.x = x;
    }
    if let Some(y) = y.filter(|y| (0.0..h as f64).contains(y)) {
        m.y = y;
    }
    dispatch(Intent::SetMirror(m));
}

/// A switch of the mirror symmetry (the axes sit in the middle of the canvas until moved).
pub(super) fn mirror_check(label: &'static str, field: fn(&mut gimp_engine::command::Mirror) -> &mut bool, get: fn(&gimp_engine::command::Mirror) -> bool) -> impl IntoElement {
    panel::check_cell(
        move || label.to_string(),
        move || get(&model().mirror),
        move || {
            let mut m = model().mirror;
            *field(&mut m) = !get(&m);
            // GIMP has one symmetry at a time.
            (m.tiling, m.mandala) = (None, None);
            dispatch(Intent::SetMirror(m));
        },
    )
}

/// The brush editor (`gimpbrusheditor.c`): the values of the picked generated brush.
pub(super) fn brush_editor() -> impl IntoElement {
    fn spec() -> Option<app_core::brush_spec::BrushSpec> {
        let m = model();
        m.brush_specs.into_iter().find(|s| s.name == m.brush_name)
    }
    fn change(edit: impl FnOnce(&mut app_core::brush_spec::BrushSpec)) {
        if let Some(mut s) = spec() {
            edit(&mut s);
            session().save_brush(s);
            refresh_model();
        }
    }
    when(
        || spec().is_some(),
        || {
            let field = |label: &'static str, range: (f64, f64), step: f64, get: fn(&app_core::brush_spec::BrushSpec) -> f64, set: fn(&mut app_core::brush_spec::BrushSpec, f64)| {
                panel::slider_row(label, "", move || spec().map_or(range.0, |s| get(&s)), range, range.1, step, move |v| change(|s| set(s, v)))
            };
            let shapes = [("Circle", "circle"), ("Square", "square"), ("Diamond", "diamond")];
            view()
                .flex_col()
                .gap(px(PANEL_GAP))
                .child(text(|| "Brush editor").text_color(rgb(TEXT())))
                .child(panel::segmented("Brush shape", shapes.into_iter().map(|(label, value)| {
                    let on = move || spec().is_some_and(|s| s.shape == value);
                    let press = move || change(|s| s.shape = value.into());
                    (label, Box::new(on) as Box<dyn Fn() -> bool>, Box::new(press) as Box<dyn Fn()>)
                }).collect()))
                .child(field("Radius", (0.1, 1000.0), 1.0, |s| s.radius, |s, v| s.radius = v))
                .child(field("Spikes", (2.0, 20.0), 1.0, |s| s.spikes as f64, |s, v| s.spikes = v.round() as u32))
                .child(field("Brush hardness", (0.0, 1.0), 0.01, |s| s.hardness, |s, v| s.hardness = v))
                .child(field("Brush aspect", (1.0, 20.0), 0.1, |s| s.aspect_ratio, |s, v| s.aspect_ratio = v))
                .child(field("Brush angle", (0.0, 180.0), 1.0, |s| s.angle, |s, v| s.angle = v))
                .child(field("Brush spacing", (1.0, 1000.0), 1.0, |s| s.spacing as f64, |s, v| s.spacing = v.round() as u32))
        },
    )
}

pub(super) fn is_source_tool() -> bool {
    model().tool_id.as_ref().is_some_and(|t| matches!(t.0.as_str(), clone_tool::CLONE | clone_tool::HEAL | clone_tool::PERSPECTIVE_CLONE | retouch_tool::SMUDGE | retouch_tool::CONVOLVE | retouch_tool::DODGE_BURN))
}

/// Symmetry painting: every paint tool has it (`gimpsymmetry-mirror.c`).
pub(super) fn mirror_options() -> impl IntoElement {
    let switches = || view().flex_row().flex_wrap().gap_x(px(PANEL_GAP)).gap_y(px(PANEL_TIGHT));
    view()
        .flex_col()
        .gap(px(PANEL_GAP))
        .child(text(|| "Symmetry").text_color(rgb(TEXT())))
        .child(
            switches()
                .child(mirror_check("Horizontal", |m| &mut m.horizontal, |m| m.horizontal))
                .child(mirror_check("Vertical", |m| &mut m.vertical, |m| m.vertical))
                .child(mirror_check("Central", |m| &mut m.point, |m| m.point))
                .child(mirror_check("Keep brush", |m| &mut m.disable_transform, |m| m.disable_transform)),
        )
        .child(when(
            || model().mirror.vertical || model().mirror.point,
            || panel::slider_row("Axis X", "px", || model().mirror.x, (0.0, 100_000.0), session().image_size().0 as f64, 1.0, |v| set_mirror_axis(Some(v), None)),
        ))
        .child(when(
            || model().mirror.horizontal || model().mirror.point,
            || panel::slider_row("Axis Y", "px", || model().mirror.y, (0.0, 100_000.0), session().image_size().1 as f64, 1.0, |v| set_mirror_axis(None, Some(v))),
        ))
        .child(
            switches()
                .child(panel::check_cell(|| "Mandala".into(), || model().mirror.mandala.is_some(), || {
                    let m = model().mirror;
                    let mandala = m.mandala.is_none().then(Default::default);
                    dispatch(Intent::SetMirror(gimp_engine::command::Mirror { mandala, x: m.x, y: m.y, ..Default::default() }));
                }))
                .child(panel::check_cell(|| "Tiling".into(), || model().mirror.tiling.is_some(), || {
                    let m = model().mirror;
                    let tiling = m.tiling.is_none().then(Default::default);
                    dispatch(Intent::SetMirror(gimp_engine::command::Mirror { tiling, ..Default::default() }));
                })),
        )
        .child(when(|| model().mirror.mandala.is_some(), mandala_options))
        .child(when(|| model().mirror.tiling.is_some(), tiling_options))
}

pub(super) fn mandala_options() -> impl IntoElement {
    let get = || model().mirror.mandala.unwrap_or_default();
    view()
        .flex_col()
        .gap(px(PANEL_GAP))
        .child(panel::slider_row("Points", "", move || get().size as f64, (1.0, 100.0), 100.0, 1.0, move |v| {
            set_mandala(gimp_engine::command::Mandala { size: v.round() as u32, ..get() })
        }))
        .child(panel::check_cell(|| "Kaleidoscope".into(), move || get().kaleidoscope, move || {
            set_mandala(gimp_engine::command::Mandala { kaleidoscope: !get().kaleidoscope, ..get() })
        }))
        // "Disable brush transform" of the mandala (the mirror switches would switch the mandala off).
        .child(panel::check_cell(|| "Keep brush".into(), || model().mirror.disable_transform, || {
            let m = model().mirror;
            dispatch(Intent::SetMirror(gimp_engine::command::Mirror { disable_transform: !m.disable_transform, ..m }));
        }))
        .child(panel::slider_row("Center X", "px", || model().mirror.x, (0.0, 100_000.0), session().image_size().0 as f64, 1.0, |v| set_mirror_axis(Some(v), None)))
        .child(panel::slider_row("Center Y", "px", || model().mirror.y, (0.0, 100_000.0), session().image_size().1 as f64, 1.0, |v| set_mirror_axis(None, Some(v))))
}

pub(super) fn set_mandala(mandala: gimp_engine::command::Mandala) {
    dispatch(Intent::SetMirror(gimp_engine::command::Mirror { mandala: Some(mandala), ..model().mirror }));
}

pub(super) fn tiling_options() -> impl IntoElement {
    let field = |label: &'static str, unit: &'static str, max: f64, get: fn(&gimp_engine::command::Tiling) -> f64, set: fn(&mut gimp_engine::command::Tiling, f64)| {
        panel::slider_row(label, unit, move || get(&model().mirror.tiling.unwrap_or_default()), (0.0, max), max, 1.0, move |v| {
            let mut t = model().mirror.tiling.unwrap_or_default();
            set(&mut t, v);
            dispatch(Intent::SetMirror(gimp_engine::command::Mirror { tiling: Some(t), ..model().mirror }));
        })
    };
    let (w, h) = session().image_size();
    view()
        .flex_col()
        .gap(px(PANEL_GAP))
        .child(field("Interval X", "px", w as f64, |t| t.interval_x, |t, v| t.interval_x = v))
        .child(field("Interval Y", "px", h as f64, |t| t.interval_y, |t, v| t.interval_y = v))
        .child(field("Shift", "px", w as f64, |t| t.shift, |t, v| t.shift = v))
        .child(field("Max strokes X", "", 100.0, |t| t.max_x as f64, |t, v| t.max_x = v.round() as u32))
        .child(field("Max strokes Y", "", 100.0, |t| t.max_y as f64, |t, v| t.max_y = v.round() as u32))
}
