//! 工具面板。

use super::*;

/// The Settings tab: the tool (and the others of its group), then its options one under the other.
/// The Text tool's style buttons: bold, italic, underline, strike, bigger, smaller, sub- and superscript, the foreground colour and
/// clear. On the characters selected on the canvas (Shift+arrows or a drag); without a selection they set the style of the next
/// typed characters, as GIMP's do. A button shows as on when the whole selection has the style (`app_core::text_markup`).
/// The selection `[from, to)` of the active text layer (`from == to`: none).
pub(super) fn text_selection() -> Option<(usize, usize)> {
    let layer = active_layer().filter(|l| l.text.is_some())?;
    let text = layer.text.as_ref().map(|t| t.text.clone()).unwrap_or_default();
    Some(text_caret(layer.id, &text).range())
}

/// A style button or shortcut: the selection takes it, without a selection the next typed characters do.
pub(super) fn apply_text_style(change: app_core::text_markup::StyleChange) {
    let Some((lo, hi)) = text_selection() else { return };
    dispatch(if lo == hi { Intent::PendingTextStyle(change) } else { Intent::StyleLayerText(lo, hi, change) });
    // A button press took the keyboard focus: typing goes on in the text.
    focus_text_field(None);
}

/// A style button (lit while the selection, or the next typed characters, has the style).
pub(super) fn style_button(label: &'static str, change: impl Fn() -> app_core::text_markup::StyleChange + Clone + 'static) -> impl IntoElement {
    let on = {
        let change = change.clone();
        move || !model().layers.is_empty() && text_selection().is_some_and(|(lo, hi)| session().text_style_active(lo, hi, change()))
    };
    let glyph = match label {
        "Bold" => "bold",
        "Italic" => "italic",
        "Underline" => "underline",
        "Strike" => "strikethrough",
        "Subscript" => "subscript",
        "Superscript" => "superscript",
        "Bigger" => "text-bigger",
        _ => "text-smaller",
    };
    view().flex_row().flex_1().min_w(px(PANEL_H)).child(panel::icon_toggle(glyph, label, on, move || apply_text_style(change())))
}

/// 選取字元的數值樣式(任意字級、基線、字距):按 Enter 套用到選取範圍。
pub(super) fn style_value(label: &'static str, min: f64, max: f64, change: impl Fn(f64) -> app_core::text_markup::StyleChange + 'static) -> impl IntoElement {
    let shown = signal(0.0f64);
    panel::number_row(label, "", move || shown.get(), (min, max), move |v| {
        shown.set(v);
        apply_text_style(change(v));
    })
}

/// The quick style bar over the text box while the Text tool edits a text layer (the same buttons as the tool panel's).
pub(super) fn text_quick_bar() -> impl IntoElement {
    use app_core::text_markup::StyleChange;
    when(
        || text_box_on_screen().is_some() && !session().text_pending() && active_layer().is_some_and(|l| l.text.is_some()),
        || {
            view()
                .flex_row()
                .gap(px(MENU_PAD))
                .p(px(MENU_PAD))
                .absolute()
                .left(|| Length::from(px(text_box_on_screen().map_or(0.0, |g| turned(g.0, g.1).0))))
                .top(|| Length::from(px((text_box_on_screen().map_or(0.0, |g| turned(g.0, g.1).1) - 48.0).max(0.0))))
                .bg(rgb(PANEL()))
                .border_1()
                .border_color(rgb(BORDER()))
                .child(style_button("Bold", || StyleChange::Bold))
                .child(style_button("Italic", || StyleChange::Italic))
                .child(style_button("Underline", || StyleChange::Underline))
                .child(style_button("Strike", || StyleChange::Strike))
                .child(style_button("Bigger", || StyleChange::Bigger))
                .child(style_button("Smaller", || StyleChange::Smaller))
                // Font, size and alignment of the whole layer, the Text tool's own options.
                .child(quick_font())
                .child(each(
                    || vec![size_unit("font-size")],
                    |u: &gimp_engine::Unit| u.abbreviation(),
                    |u: ReadSignal<gimp_engine::Unit>, _: ReadSignal<usize>| {
                        let unit = u.get_untracked();
                        let ppi = || model().resolution.y;
                        named_number_field_h(Some("Font size".into()), FIELD_S, PANEL_H, move || text_option_float("font-size").map(|v| round3(unit.from_pixels(v, ppi()))), Some(unit.from_pixels(1.0, ppi())), Some(unit.from_pixels(8192.0, ppi())), move |v| set_text_option("font-size", gimp_engine::Value::Float(unit.to_pixels(v, ppi()))))
                    },
                ))
                .child(quick_align())
        },
    )
}

pub(super) fn text_option(name: &str) -> Option<app_core::OptionValue> {
    model().tool_options.into_iter().find(|o| o.name == name).map(|o| o.value)
}

pub(super) fn text_option_float(name: &str) -> Option<f64> {
    match text_option(name)? {
        app_core::OptionValue::Float { value, .. } => Some(round3(value)),
        _ => None,
    }
}

pub(super) fn set_text_option(name: &str, value: gimp_engine::Value) {
    set_option(name, value);
    // The control took the keyboard focus: typing goes on in the text.
    focus_text_field(None);
}

/// 文字對齊(浮動列與工具面板共用):一組三顆圖示按鈕。
pub(super) fn quick_align() -> impl IntoElement {
    let options = [("justify-left", "Left", "left"), ("justify-center", "Center", "center"), ("justify-right", "Right", "right")]
        .into_iter()
        .map(|(glyph, label, value)| {
            let on: Box<dyn Fn() -> bool> = Box::new(move || matches!(text_option("justify"), Some(app_core::OptionValue::Choice { current, .. }) if current == value));
            let press: Box<dyn Fn()> = Box::new(move || set_text_option("justify", gimp_engine::Value::String(value.into())));
            (glyph, label, on, press)
        })
        .collect();
    panel::icon_segments("Justify", options)
}

pub(super) fn quick_font() -> impl IntoElement {
    let entries = session()
        .fonts()
        .map(<[String]>::to_vec)
        .unwrap_or_default()
        .into_iter()
        .map(|name| {
            entry(name.clone().as_str(), move || {
                dispatch(Intent::SelectFont(name.clone()));
                focus_text_field(None);
            })
        })
        .collect();
    native_select("Text font", select_trigger(160.0, || model().font).h(px(PANEL_H)), entries)
}

pub(super) fn text_style_row() -> impl IntoElement {
    use app_core::text_markup::StyleChange;
    // The selection `[from, to)` of the active text layer (`from == to`: none).
    use text_selection as selection;
    use style_button as button;
    let row = || view().flex_row().gap(px(PANEL_GAP));
    view()
        .flex_col()
        .gap(px(PANEL_GAP))
        .child(row()
            .child(button("Bold", || StyleChange::Bold))
            .child(button("Italic", || StyleChange::Italic))
            .child(button("Underline", || StyleChange::Underline))
            .child(button("Strike", || StyleChange::Strike))
            .child(button("Subscript", || StyleChange::Subscript))
            .child(button("Superscript", || StyleChange::Superscript)))
        .child(row().child(button("Bigger", || StyleChange::Bigger)).child(button("Smaller", || StyleChange::Smaller)))
        .child(style_value("Selection size (pt)", 0.0, 1000.0, |v| StyleChange::Size((v * 1024.0).round() as u32)))
        .child(style_value("Baseline (pt)", -1000.0, 1000.0, |v| StyleChange::Rise((v * 1024.0).round() as i32)))
        .child(style_value("Kerning (pt)", -100.0, 100.0, |v| StyleChange::Spacing((v * 1024.0).round() as i32)))
        .child(row()
            .child(chip(|| "Foreground".into(), || false, move || apply_text_style(StyleChange::Color(model().foreground))))
            .child(chip(
                || "Clear".into(),
                || false,
                || {
                    if let Some((lo, hi)) = selection().filter(|(lo, hi)| lo != hi) {
                        dispatch(Intent::StyleLayerText(lo, hi, StyleChange::Clear));
                    }
                },
            )))
}

pub(super) fn settings_panel(labels: Rc<HashMap<String, String>>) -> impl IntoElement {
    let float_controls = view()
        .flex_row()
        .flex_wrap()
        .justify_end()
        .gap(px(GAP))
        .child(chip(|| "Anchor".into(), || false, || dispatch(Intent::AnchorFloating)))
        .child(chip(|| "Cancel float".into(), || false, || dispatch(Intent::CancelFloating)));
    let brush = || !global::<Hand>().get().0 && model().has_brush;
    let brush_side = (labels.clone(), float_controls.clone());
    let other = move || view()
        .flex_col()
        .gap(px(PANEL_GROUP_GAP))
        .p(px(PANEL_PAD))
        .child(panel_title(labels.clone()))
        // Ink and MyPaint have no brush fields, but they paint with symmetry too.
        .child(when(|| !global::<Hand>().get().0 && model().tool_id.as_ref().is_some_and(|t| matches!(t.0.as_str(), paint::INK | mypaint_tool::MYPAINT)), mirror_options))
        .child(when(|| !global::<Hand>().get().0 && active_text().is_some() && !session().text_pending() && model().tool_id.as_ref().is_some_and(|t| t.0 == text_tool::TEXT), text_input))
        .child(when(|| active_text().is_some() && model().tool_id.as_ref().is_some_and(|t| t.0 == text_tool::TEXT), || view().flex_row().justify_end().child(chip(|| "Open text file…".into(), || false, open_text_file))))
        .child(when(|| !global::<Hand>().get().0 && active_text().is_some() && !session().text_pending() && model().tool_id.as_ref().is_some_and(|t| t.0 == text_tool::TEXT), text_style_row))
        .child(view().flex_row().flex_wrap().gap(px(PANEL_GAP)).child(each(
            || if global::<Hand>().get().0 { vec![] } else { model().tool_options },
            option_key,
            panel_option,
        )))
        .child(when(|| !global::<Hand>().get().0 && model().tool_id.as_ref().is_some_and(|t| t.0 == paint::INK), nib_editor))
        .child(when(|| !global::<Hand>().get().0 && model().tool_id.as_ref().is_some_and(|t| t.0 == MAGNIFY), zoom_controls))
        .child(when(|| !global::<Hand>().get().0 && model().tool_id.as_ref().is_some_and(|t| t.0 == path_tool::PATH), vector_layer_button))
        .child(when(|| !global::<Hand>().get().0 && !model().tool_info.is_empty(), info_window))
        .child(when(|| !global::<Hand>().get().0 && model().tool_id.as_ref().is_some_and(|t| t.0 == align_tool::ALIGN), align_buttons))
        .child(when(|| !global::<Fields>().get().0.is_empty(), pending_fields))
        .child(when(|| !global::<Hand>().get().0, tool_actions))
        .child(when(|| model().layers.iter().any(|l| l.floating), {
            let float_controls = float_controls.clone();
            move || float_controls.clone()
        }));
    view()
        .flex_col()
        .child(when(brush, move || brush_panel(brush_side.0.clone(), brush_side.1.clone())))
        .child(when(move || !brush(), other))
}

/// 標題列:工具名稱(同組有多個時是下拉),右邊是重設。
pub(super) fn panel_title(labels: Rc<HashMap<String, String>>) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .child(view().flex_row().child(when(|| global::<Hand>().get().0, || view().h(px(PANEL_H)).flex_col().justify_center().child(text(|| "Pan").text_color(rgb(TEXT()))))).child(tool_switcher(labels)))
        .child(when(|| !global::<Hand>().get().0 && !model().tool_options.is_empty(), reset_button))
}

pub(super) fn reset_button() -> impl IntoElement {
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
        .on_press(move || {
            session().reset_tool_options(false);
            refresh_model();
        })
        .child(icon("undo", 16.0))
}

/// 動作列:工具自己的按鈕,最後是全部重設。漸層的停駐點指令很多,按了才展開。
pub(super) fn tool_actions() -> impl IntoElement {
    let stops = signal(false);
    let is = |id: &'static str| move || model().tool_id.as_ref().is_some_and(|t| t.0 == id);
    let gradient = is(app_core::tool::builtin::gradient::GRADIENT);
    view()
        .flex_col()
        .gap(px(PANEL_GROUP_GAP))
        .child(when(move || gradient() && stops.get(), stop_color_button))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .justify_end()
                .gap(px(PANEL_GAP))
                .child(when(gradient, move || chip(|| "Stop colors…".into(), move || stops.get(), move || stops.set(!stops.get_untracked()))))
                .child(when(is(warp_tool::WARP), animate_button))
                .child(when(is(app_core::tool::builtin::crop_tool::CROP), shrink_button))
                .child(when(is(app_core::tool::builtin::transform_tool::ROTATE), readjust_button))
                .child(when(is(measure_tool::MEASURE), straighten_button))
                .child(when(|| !model().tool_options.is_empty(), || chip(|| "Reset all".into(), || false, || {
                    session().reset_tool_options(true);
                    refresh_model();
                }))),
        )
}

/// 顏色選項:一列色塊,點了彈出選色器。
pub(super) fn color_option(item: ReadSignal<app_core::OptionRow>) -> impl IntoElement {
    use app_core::OptionValue;
    let current = move || match item.get().value {
        OptionValue::Color(c) => c,
        _ => gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
    };
    let bytes = move || {
        let c = current();
        ((c.r * 255.0).round() as u32) << 16 | ((c.g * 255.0).round() as u32) << 8 | (c.b * 255.0).round() as u32
    };
    let pick = move |c: gimp_engine::Rgba| {
        session().set_tool_option(&item.get_untracked().name, gimp_engine::Value::Color(c));
        refresh_model();
    };
    let label = intern(&item.get_untracked().label);
    let mut grid = view().flex_col().gap(px(SWATCH_GAP));
    for line in PALETTE.chunks(10) {
        let mut row = view().flex_row().gap(px(SWATCH_GAP));
        for &c in line {
            row = row.child(view().focusable(true).label(format!("#{c:06x}")).drag_value(nsh_core::DragValue::new(DragColor(rgb_bytes(c)))).flex_1().h(px(20.0)).bg(rgb(c)).on_press(move || {
                let [_, r, g, b] = c.to_be_bytes();
                pick(gimp_engine::Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 });
            }));
        }
        grid = grid.child(row);
    }
    let content = view()
        .flex_col()
        .w(px(240.0))
        .p(px(PAD))
        .gap(px(GAP))
        .child(
            color_picker_widget()
                .value(move || Some(Hsla::from(rgb(bytes()))))
                .on_change(move |e: &ColorPickerEvent| {
                    if let ColorPickerEvent::Change(value, _) = e {
                        let c = nsh_core::Rgba::from(*value);
                        pick(gimp_engine::Rgba { r: c.r, g: c.g, b: c.b, a: 1.0 });
                    }
                })
                .child(
                    view()
                        .flex_row()
                        .gap(px(GAP))
                        .child(color_area().accessibility_label("Saturation and brightness").flex_1().h(px(120.0)).overflow_hidden().thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).border_2().border_color(rgb(ON_ACCENT()))))
                        .child(
                            color_slider()
                                .color_space(ColorSpace::Hsb)
                                .channel(ColorChannel::Hue)
                                .axis(Axis::Vertical)
                                .accessibility_label("Hue")
                                .w(px(18.0))
                                .h(px(120.0))
                                .items_center()
                                .track_style(|s| s.w(px(10.0)).h(px(120.0)).rounded(px(5.0)))
                                .thumb_style(|s| s.size(px(14.0)).rounded(px(7.0)).border_2().border_color(rgb(ON_ACCENT()))),
                        ),
                ),
        )
        .child(labelled_hex_field(PANEL_LABEL_W, "Color code", bytes, move |c| {
            let [_, r, g, b] = c.to_be_bytes();
            pick(gimp_engine::Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 });
        }))
        .child(grid);
    let trigger = button().accessibility_label(tr(label)).w_full().h(px(PANEL_H)).border_1().border_color(rgb(BORDER())).bg(move || rgb(bytes()));
    let long = panel::is_long(label);
    let mut row = view().flex_row().items_center().gap(px(PANEL_GAP));
    if !long {
        row = row.child(view().w(px(panel::label_w())).flex_none().child(text(move || label).text_color(rgb(MUTED()))));
    }
    let row = row
        .child(view().flex_1().min_w(px(0.0)).flex_col().child(popup(label, signal(false), trigger, content)))
        .child(
            // 文字與圖示在按鈕上,用途寫在提示裡。
            control!(button(), || BTN())
                .flex_row()
                .items_center()
                .gap(px(PANEL_TIGHT))
                .tooltip(hint(|| "Use the current foreground color".into()))
                .on_press(move || {
                    // `host()` 是鎖,要先放掉,`pick` 會再上鎖。
                    let fg = session().host().foreground();
                    pick(fg);
                })
                .child(icon("picker", 16.0))
                .child(text(|| "Foreground").text_color(rgb(TEXT()))),
        );
    let mut out = view().flex_col().gap(px(PANEL_TITLE_GAP));
    if long {
        out = out.child(text(move || label).text_color(rgb(MUTED())));
    }
    out.child(row)
}

/// 換工具時同名選項的範圍與清單可能不同,所以鍵值連工具一起算。
pub(super) fn option_key(o: &app_core::OptionRow) -> String {
    format!("{}/{}", model().tool_id.map(|t| t.0).unwrap_or_default(), o.name)
}

/// Side of the nib editor, in pixels.
pub(super) const NIB_SIZE: u32 = 128;

/// The ink nib's shape, aspect ratio and angle (degrees) from the tool options.
pub(super) fn nib_options() -> (String, f32, f32) {
    let options = model().tool_options;
    let find = |name: &str| options.iter().find(|o| o.name == name).map(|o| o.value.clone());
    let number = |name: &str, default: f32| match find(name) {
        Some(app_core::OptionValue::Float { value, .. }) => value as f32,
        _ => default,
    };
    let shape = match find("blob-type") {
        Some(app_core::OptionValue::Choice { current, .. }) => current,
        _ => "circle".into(),
    };
    (shape, number("blob-aspect", 1.0).max(1.0), number("blob-angle", 0.0))
}

/// Where the handle is, from the middle of the editor (`gimp_blob_editor_get_handle`).
pub(super) fn nib_handle(aspect: f32, degrees: f32) -> (f32, f32) {
    let r = 0.85 * (NIB_SIZE / 2) as f32 * aspect / 10.0;
    let (sin, cos) = degrees.to_radians().sin_cos();
    (r * cos, r * sin)
}

/// The blob with its handle (`gimpblobeditor.c` `gimp_blob_editor_draw_blob`).
pub(super) fn nib_picture() -> Painter {
    let (shape, aspect, degrees) = nib_options();
    let n = NIB_SIZE as f32;
    let middle = n / 2.0;
    let radius = 0.9 * middle;
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (hx, hy) = nib_handle(aspect, degrees);
    // 圖形的座標(長軸為 u)轉到畫面上。
    let at = |u: f32, v: f32| (px(middle + u * radius * cos - v * radius / aspect * sin), px(middle + u * radius * sin + v * radius / aspect * cos));
    // 外框 1 px,畫布比 `NIB_SIZE` 小 2。
    let inner = (n - 2.0) / n;
    let mut p = Painter::new().scale(inner, inner).fill_color(rgb(BG())).fill_rect(px(0.0), px(0.0), px(n), px(n)).fill_color(rgb(TEXT())).begin_path();
    let corners: &[(f32, f32)] = match shape.as_str() {
        "square" => &[(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)],
        "diamond" => &[(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)],
        _ => &[],
    };
    if corners.is_empty() {
        p = p.ellipse(
            nsh_core::geometry::point(px(middle), px(middle)),
            nsh_core::geometry::size(px(radius), px(radius / aspect)),
            nsh_core::geometry::Radians(degrees.to_radians()),
            nsh_core::geometry::Radians(0.0),
            nsh_core::geometry::Radians(std::f32::consts::TAU),
            false,
        );
    } else {
        for (i, &(u, v)) in corners.iter().enumerate() {
            let (x, y) = at(u, v);
            p = if i == 0 { p.move_to(x, y) } else { p.line_to(x, y) };
        }
        p = p.close_path();
    }
    let (x, y) = (middle + hx, middle + hy);
    p.fill()
        .fill_color(rgb(TEXT()))
        .fill_rect(px(x - 5.0), px(y - 5.0), px(10.0), px(10.0))
        .fill_color(rgb(BG()))
        .fill_rect(px(x - 4.0), px(y - 4.0), px(8.0), px(8.0))
}

/// GIMP's blob editor: dragging the handle sets the nib's aspect ratio and angle (`gimp_blob_editor_motion_notify`).
pub(super) fn nib_editor() -> impl IntoElement {
    view()
        .relative()
        .w(px(NIB_SIZE as f32))
        .h(px(NIB_SIZE as f32))
        .border_1()
        .border_color(|| rgb(BORDER()))
        .test_id("nib-editor")
        .child(canvas(nib_picture).w_full().h_full())
        .on_touch(|e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            let Some(point) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
            let middle = (NIB_SIZE / 2) as f32;
            let (x, y) = (point.location.x.0 - middle, point.location.y.0 - middle);
            match e.phase {
                TouchPhase::Start => {
                    let (_, aspect, degrees) = nib_options();
                    let (hx, hy) = nib_handle(aspect, degrees);
                    global::<NibDrag>().set(NibDrag((x - hx).abs() <= 5.0 && (y - hy).abs() <= 5.0));
                }
                TouchPhase::Move if global::<NibDrag>().get().0 && x * x + y * y > 0.0 => {
                    let aspect = (10.0 * x.hypot(y) / middle / 0.85).clamp(1.0, 10.0);
                    latest_move(move || {
                        set_option("blob-aspect", gimp_engine::Value::Float((f64::from(aspect) * 100.0).round() / 100.0));
                        set_option("blob-angle", gimp_engine::Value::Float(y.atan2(x).to_degrees().round() as f64));
                    });
                }
                TouchPhase::Move => {}
                _ => {
                    flush_move();
                    global::<NibDrag>().set(NibDrag(false));
                }
            }
        })
}

/// The tool's info window (the Measure tool's Distance, Angle, Width, Height): label and value, one row each.
pub(super) fn info_window() -> impl IntoElement {
    view().flex_col().gap(px(GAP)).child(each(
        || model().tool_info,
        |r: &(String, String)| r.0.clone(),
        |item: ReadSignal<(String, String)>, _| {
            view()
                .flex_row()
                .justify_between()
                .gap(px(GAP))
                .child(text(move || item.get().0).text_color(rgb(MUTED())))
                .child(if is_user_name(&item.get_untracked()) {
                    raw_text(move || item.get().1).text_color(rgb(TEXT())).into_element()
                } else {
                    text(move || item.get().1).text_color(rgb(TEXT())).into_element()
                })
        },
    ))
}

/// 資訊列的值是不是使用者取的名稱(對齊工具列出的圖層與路徑)。
pub(super) fn is_user_name((label, value): &(String, String)) -> bool {
    match label.as_str() {
        "Layers" => true,
        "Also" => !value.contains("guide(s)"),
        "Reference" => !value.starts_with("Click") && !value.contains(" guide at "),
        _ => false,
    }
}

/// The panel of the active tool: Color and Settings tabs for a tool that paints, else just its settings.
pub(super) fn tool_panel(labels: Rc<HashMap<String, String>>) -> impl IntoElement {
    // NSH's `tabs` / `tab`: the selected state and the arrow keys are the component's; the underline slides like the
    // document tabs'.
    let tab = |label: &'static str, settings: bool| {
        let on = move || global::<ShowSettings>().get().0 == settings;
        nsh_base::tab()
            .selected(on)
            .flex_1()
            .h(px(FIELD_H))
            .flex_row()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(rgb(HOVER())))
            .active(|s| s.bg(rgb(PRESSED())))
            .focus_visible(|s| s.bg(rgb(HOVER())))
            .on_press(move |_: &()| global::<ShowSettings>().set(ShowSettings(settings)))
            .child(text(move || label).text_color(move || rgb(if on() { TEXT() } else { MUTED() })))
    };
    let tabs = move || {
        nsh_base::tabs()
            .orientation(Axis::Horizontal)
            .accessibility_label("Tool panel")
            .flex_row()
            .indicator_style(|s| s.bottom_0().h(px(UNDERLINE)).bg(rgb(BTN_ON())))
            .child(tab("Color", false))
            .child(tab("Settings", true))
    };
    let settings_shown = || !uses_color() || global::<ShowSettings>().get().0;
    view()
        // 沒拖過分隔條:工具選項與圖層區平分。拖過就用那個高度,放不下時讓給圖層區的最小高度。
        .flex_grow(|| if tool_height().is_some() { 0.0 } else { 1.0_f32 })
        .flex_shrink(1.0)
        .basis(|| px(tool_height().unwrap_or(0.0)))
        .flex_col()
        .min_h(px(TOOL_PANEL_MIN))
        .on_layout(|b: &nsh_core::Bounds<nsh_core::Points>| TOOL_LAID.set(b.size.height.0))
        .child(when(uses_color, move || tabs()))
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .child(when(move || !settings_shown(), color_panel))
                .child(when(settings_shown, move || settings_panel(labels.clone()))),
        )
}

/// The height the splitter was dragged to; `None` until it is (then the saved one, then the default share).
#[derive(Clone, Default, PartialEq)]
pub(super) struct ToolHeight(pub(super) Option<f32>);

thread_local! {
    /// The tool panel's height as laid out, where a drag of the splitter starts from.
    pub(super) static TOOL_LAID: Cell<f32> = const { Cell::new(0.0) };
    /// The pointer's height and the panel's when the drag started.
    pub(super) static SPLIT_FROM: Cell<(f32, f32)> = const { Cell::new((0.0, 0.0)) };
}

pub(super) fn tool_height() -> Option<f32> {
    global::<ToolHeight>().get().0.or_else(|| prefs::get("tool-panel-height").and_then(|v| v.parse().ok()))
}

/// Between the tool panel and the layers panel: drag to share the height.
pub(super) fn split_handle() -> impl IntoElement {
    view()
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(SPLIT_H))
        .bg(rgb(BG()))
        .border_t_1()
        .border_b_1()
        .border_color(rgb(BORDER()))
        .cursor(nsh_core::Cursor::NsResize)
        .test_id("panel-splitter")
        .child(view().w(px(32.0)).h(px(3.0)).rounded(px(2.0)).bg(rgb(HOVER_EDGE())))
        .on_touch(|e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            let Some(point) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
            match e.phase {
                TouchPhase::Start => SPLIT_FROM.set((point.page.y.0, TOOL_LAID.get())),
                TouchPhase::Move => {
                    let (y, height) = SPLIT_FROM.get();
                    global::<ToolHeight>().set(ToolHeight(Some((height + point.page.y.0 - y).max(TOOL_PANEL_MIN).round())));
                }
                _ => {
                    // What the layout allowed, not how far the pointer went.
                    if let Some(h) = global::<ToolHeight>().get_untracked().0 {
                        let h = h.min(TOOL_LAID.get().max(TOOL_PANEL_MIN)).round();
                        global::<ToolHeight>().set(ToolHeight(Some(h)));
                        prefs::set("tool-panel-height", Some(&h.to_string()));
                    }
                }
            }
        })
}
