//! 尺規、工具列、畫布上的浮動按鈕與縮放控制。

use super::*;

pub(super) const RULER: f32 = 22.0;
/// 垂直尺規上下兩個字元的間距。
const RULER_DIGIT: f32 = 10.0;

/// One graduation of a ruler: `label` is set on the major ones. `i` counts minor steps from zero.
#[derive(Clone, PartialEq)]
pub(super) struct Tick {
    pub(super) i: i64,
    pub(super) at: f32,
    pub(super) label: Option<String>,
}

/// The graduations of a ruler in the document's unit (pixels, or inches, centimetres ... through its resolution): a
/// labelled step of 1, 2 or 5 times a power of ten at least 60 points apart, split into minor steps.
pub(super) fn ruler_ticks(orientation: gimp_engine::Orientation) -> Vec<Tick> {
    let (vp, size, m) = (effective_vp(), global::<ViewSize>().get(), model());
    // With the view turned or mirrored the rulers keep measuring along the screen, from the left / top of the turned
    // image's bounding box (`gimp_display_shell_rulers_update`).
    let (iw, ih) = session().image_size();
    let turn = global::<Turn>().get().0;
    let corners = [(0.0, 0.0), (iw as f32, 0.0), (0.0, ih as f32), (iw as f32, ih as f32)].map(|(x, y)| turn.turn((x * vp.zoom + vp.pan_x, y * vp.zoom + vp.pan_y), (size.0, size.1)));
    let (len, origin, ppi) = match orientation {
        gimp_engine::Orientation::Horizontal => (size.0, corners.iter().fold(f32::MAX, |a, c| a.min(c.0)), m.resolution.x),
        gimp_engine::Orientation::Vertical => (size.1, corners.iter().fold(f32::MAX, |a, c| a.min(c.1)), m.resolution.y),
    };
    let zoom = vp.zoom as f64;
    if len <= 0.0 || zoom <= 0.0 {
        return Vec::new();
    }
    let unit = m.unit;
    let at = |u: f64| (unit.to_pixels(u, ppi) * zoom) as f32 + origin;
    let per_unit = unit.to_pixels(1.0, ppi) * zoom;
    let min_step = 60.0 / per_unit;
    let power = 10f64.powf(min_step.log10().floor());
    let Some(step) = [1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * power).find(|s| *s >= min_step) else { return Vec::new() };
    let split = if (step / power - 2.0).abs() < 1e-9 { 4 } else { 5 };
    let minor = step / split as f64;
    let digits = (-step.log10().floor()).max(0.0) as usize;
    let from = unit.from_pixels(-(origin as f64) / zoom, ppi);
    let to = unit.from_pixels((len as f64 - origin as f64) / zoom, ppi);
    let (first, last) = ((from / minor).floor() as i64, (to / minor).ceil() as i64);
    (first..=last)
        .map(|i| Tick { i, at: at(i as f64 * minor), label: (i % split == 0).then(|| format!("{:.*}", digits, i as f64 * minor)) })
        .collect()
}

/// A ruler strip with graduations. Dragging from it creates a guide (the top one a horizontal guide, the left one a
/// vertical guide). The strip sits right beside the canvas, so the canvas position is the touch position shifted by the
/// strip's thickness.
pub(super) fn ruler(orientation: gimp_engine::Orientation) -> impl IntoElement {
    let horizontal = orientation == gimp_engine::Orientation::Horizontal;
    let tick = move |item: ReadSignal<Tick>, _i: ReadSignal<usize>| {
        let t = item.get_untracked();
        let length = if t.label.is_some() { RULER * 0.4 } else { RULER * 0.2 };
        let line = view().absolute().bg(rgb(MUTED()));
        let line = if horizontal { line.left(px(t.at)).bottom_0().w(px(1.0)).h(px(length)) } else { line.top(px(t.at)).right_0().h(px(1.0)).w(px(length)) };
        let mut holder = view().absolute().top_0().left_0().right_0().bottom_0().pointer_events(nsh_core::PointerEvents::None).child(line);
        if let Some(label) = t.label {
            let digit = |c: String| text(move || c.clone()).text_color(rgb(MUTED())).text_xs().absolute();
            if horizontal {
                holder = holder.child(digit(label).left(px(t.at + 3.0)).top_0());
            } else {
                // 尺規寬度放不下整個數字:一個字元一行往下排(同 GIMP 的垂直尺規)。
                // 小數點和它後面的數字同一行(`.2`),單獨一行會變成貼在下一個數字上的小點。
                let mut lines: Vec<String> = Vec::new();
                for c in label.chars() {
                    match lines.last_mut() {
                        Some(last) if last.as_str() == "." => last.push(c),
                        _ => lines.push(c.to_string()),
                    }
                }
                for (n, line) in lines.into_iter().enumerate() {
                    holder = holder.child(digit(line).top(px(t.at + 1.0 + n as f32 * RULER_DIGIT)).left(px(2.0)));
                }
            }
        }
        holder
    };
    let strip = view().relative().bg(rgb(PANEL()));
    let strip = if horizontal { strip.h(px(RULER)).flex_1() } else { strip.w(px(RULER)) };
    strip
        .child(each(move || ruler_ticks(orientation), |t: &Tick| (t.i, t.at.round() as i32), tick))
        .on_touch(move |e: &nsh_core::TouchEvent| {
            use nsh_core::TouchPhase;
            let Some(p) = e.points.iter().find(|p| p.changed).or(e.points.first()) else { return };
            let (x, y) = (p.location.x.0, p.location.y.0);
            let at = match orientation {
                gimp_engine::Orientation::Horizontal => (x, y - RULER),
                gimp_engine::Orientation::Vertical => (x - RULER, y),
            };
            let at = unturned(at.0, at.1);
            let img = effective_vp().screen_to_image(at.0, at.1);
            let s = session();
            if e.phase == TouchPhase::Start {
                SAMPLE_DRAG.set(e.modifiers.shift);
            }
            if SAMPLE_DRAG.get() {
                // Shift-drag from a ruler drops a sample point where it is released (`gimp_sample_point_tool`).
                if e.phase == TouchPhase::End {
                    let (w, h) = s.image_size();
                    let (x, y) = (img.0.floor() as i32, img.1.floor() as i32);
                    if x >= 0 && y >= 0 && x < w as i32 && y < h as i32 {
                        set_chrome(|c| c.sample_points = true);
                        dispatch(Intent::AddSamplePoint { x, y });
                    }
                }
                return;
            }
            match e.phase {
                TouchPhase::Start => {
                    s.guide_new_begin(orientation);
                    s.guide_drag_to(img);
                }
                TouchPhase::Move => s.guide_drag_to(img),
                TouchPhase::End => s.guide_drag_end(img),
                _ => s.guide_drag_cancel(),
            }
        })
}

/// One toolbox group: shows the tool used last in it and picks that tool. A group with several tools has a small
/// triangle in its corner (or a long press) that lists them.
/// 工具列下方的前景 / 背景色塊(GIMP 工具箱的 `gimpfgbgeditor`):按色塊切換顏色面板編輯的那一個,並有對調與
/// 還原預設(快捷鍵 X、D)。
/// The height the toolbox has, from its last layout.
#[derive(Clone, Default, PartialEq)]
pub(super) struct RailHeight(pub(super) f32);

/// 一欄放不下所有按鈕(工具組、平移鈕、顏色格、吉祥物)。
pub(super) fn two_columns() -> bool {
    let _ = global::<ToolboxRev>().get();
    let height = global::<RailHeight>().get().0;
    let shown = |key: &str, default: bool| prefs::get(key).map_or(default, |v| v == "true");
    let cells = tool_groups().len() + 1 + usize::from(shown("toolbox-colors", true)) + usize::from(shown("toolbox-mascot", false));
    height > 0.0 && cells as f32 * (HIT + GAP) + 2.0 * PAD > height
}

pub(super) fn rail_width() -> f32 {
    if two_columns() { RAIL_W + HIT + GAP } else { RAIL_W }
}

pub(super) fn toolbox_colors() -> impl IntoElement {
    // 兩欄時色塊與工具按鈕同大、各佔一欄;一欄時受列寬限制。
    let side = if two_columns() { HIT } else { 24.0 };
    let well = move |background: bool, label: &'static str| {
        button()
            .size(px(side))
            .border_1()
            .border_color(move || rgb(if global::<EditBg>().get().0 == background { ON_ACCENT() } else { BORDER() }))
            .bg(move || {
                let m = model();
                let [r, g, b] = if background { m.background } else { m.foreground };
                rgb(u32::from_be_bytes([0, r, g, b]))
            })
            .accessibility_label(label)
            .tooltip(hint(move || label.into()))
            .on_press(move || global::<EditBg>().set(EditBg(background)))
    };
    let action = move |name: &'static str, glyph: &'static str, key: &'static str| {
        button()
            .w(px(side))
            .h(px(24.0))
            .text_size(px(18.0))
            .items_center()
            .justify_center()
            .text_color(rgb(MUTED()))
            .child(text(move || glyph.to_string()))
            .accessibility_label(name)
            .tooltip(hint(move || name.into()))
            .on_press(move || run_action(key))
    };
    // 兩欄時中間的間距與工具按鈕的欄距相同,色塊才會對齊上面兩欄。
    let gap = if two_columns() { GAP } else { 0.0 };
    // 佔滿整列,排在工具按鈕下方。
    view()
        .w_full()
        .flex_col()
        .items_center()
        .gap(px(SWATCH_GAP))
        .child(view().flex_row().gap(px(gap)).child(well(false, "Foreground color")).child(well(true, "Background color")))
        .child(view().flex_row().gap(px(gap)).child(action("Swap colors", "⇄", "swap-colors")).child(action("Default colors", "◩", "default-colors")))
}

/// The shape picked last in the Shape tool, for the toolbox button while another tool is active.
#[derive(Clone, Default, PartialEq)]
pub(super) struct LastShape(pub(super) Option<String>);

/// Shape 工具的六種圖形(選項 `shape-type` 的值與顯示名稱)。
pub(super) const SHAPES: [(&str, &str, &str); 6] = [
    ("line", "Line", "shape-line"),
    ("rectangle", "Rectangle", "shape-rectangle"),
    ("ellipse", "Ellipse", "shape-ellipse"),
    ("polygon", "Polygon", "shape-polygon"),
    ("star", "Star", "shape-star"),
    ("spiral", "Spiral", "shape-spiral"),
];

pub(super) fn current_shape() -> String {
    let active = model().tool_id.is_some_and(|t| t.0 == shape_tool::SHAPE);
    let option = active.then(|| model().tool_options.into_iter().find(|o| o.name == "shape-type").map(|o| o.value)).flatten();
    match option {
        Some(app_core::OptionValue::Choice { current, .. }) => current,
        _ => global::<LastShape>().get().0.unwrap_or_else(|| "line".into()),
    }
}

pub(super) fn rail_button(g: usize, labels: &HashMap<String, String>) -> impl IntoElement {
    let tools: Rc<Vec<&'static str>> = Rc::new(tool_groups()[g].clone());
    // 剛重建時 `Recent` 可能還是舊的分組,超出範圍取第一個。
    let current = {
        let tools = tools.clone();
        move || tools[global::<Recent>().get().0[g].min(tools.len() - 1)]
    };
    let mut icons = view().flex_row().items_center().justify_center().label({
        let (labels, current) = (labels.clone(), current.clone());
        move || labels.get(current()).cloned().unwrap_or_default()
    });
    for &id in tools.iter() {
        let current = current.clone();
        if id == shape_tool::SHAPE {
            // 按鈕顯示目前的圖形。
            for (value, _, glyph) in SHAPES {
                let current = current.clone();
                icons = icons.child(when(move || current() == id && current_shape() == value, move || icon_fg(glyph, icon_size(), move || active_group() == Some(g))));
            }
            continue;
        }
        icons = icons.child(when(move || current() == id, move || icon_fg(tool_icon(id), icon_size(), move || active_group() == Some(g))));
    }
    let shown = current;
    let open = signal(false);
    let main = control_look!(button().w(px(HIT)).h(px(HIT)).flex_row().items_center().justify_center(), move || if active_group() == Some(g) { BTN_ON() } else { PANEL() })
        .text_color(move || rgb(fg_on(active_group() == Some(g))))
        .on_press({
            let shown = shown.clone();
            move || set_tool(&ToolId::new(shown()))
        })
        .tooltip(hint({
            let (labels, shown) = (labels.clone(), shown.clone());
            move || labels.get(shown()).cloned().unwrap_or_default()
        }))
        .child(icons);
    let wrapper = view().relative().w(px(HIT)).h(px(HIT));
    let has_shape = tools.contains(&shape_tool::SHAPE);
    if tools.len() == 1 && !has_shape {
        return wrapper.child(main);
    }
    // Shape 工具在小選單裡直接列出各種圖形。
    let entries = tools
        .iter()
        .flat_map(|&id| {
            if id != shape_tool::SHAPE {
                return vec![entry(&labels[id], move || set_tool(&ToolId::new(id)))];
            }
            SHAPES
                .iter()
                .map(|&(value, label, _)| {
                    entry(label, move || {
                        set_tool(&ToolId::new(id));
                        set_option("shape-type", gimp_engine::Value::String(value.into()));
                    })
                })
                .collect()
        })
        .collect();
    let corner = view()
        .focusable(true)
        .label(if has_shape { "Shapes" } else { "Tools in group" })
        .absolute()
        .bottom_0()
        .right_0()
        .w(px(16.0))
        .h(px(16.0))
        .flex_row()
        .items_center()
        .justify_center()
        .text_color(rgb(MUTED()))
        .child(icon("triangle", 7.0));
    wrapper.on_long_press(move || open.set(true)).child(main).child(dropdown_with(open, corner, entries))
}

/// The zoom tool's buttons that act on the whole view at once, set apart from the direction option of click / drag.
/// Measure's "Straighten": rotates the active layer by the measured angle (`gimpmeasureoptions.c`).
pub(super) fn animate_button() -> impl IntoElement {
    view().flex_row().child(chip(
        || "Create Animation".into(),
        || false,
        || {
            session().tool_command("animate");
            open_animation();
        },
    ))
}

/// Rotate > Readjust:把軸心移到畫面中央,變形本身不變。
pub(super) fn readjust_button() -> impl IntoElement {
    view().flex_row().child(chip(
        || "Readjust".into(),
        || false,
        || {
            let size = global::<ViewSize>().get();
            let (x, y) = effective_vp().screen_to_image(size.0 / 2.0, size.1 / 2.0);
            session().tool_command(&format!("readjust {x} {y}"));
        },
    ))
}

/// Opens the animation the Warp tool asked for as a new tab.
pub(super) fn open_animation() {
    match session().take_animation() {
        Some(Ok(s)) => {
            prepare_session(&s);
            workspace().add(s);
        }
        Some(Err(e)) => global::<FileStatus>().set(FileStatus(format!("Animation failed: {e}"))),
        None => {}
    }
}

/// The Align tool's buttons (`gimp_align_options_gui`): align, then distribute.
pub(super) fn align_buttons() -> impl IntoElement {
    let row = |buttons: &[(&'static str, &'static str, &'static str)]| {
        let mut row = view().flex_row().flex_1();
        for &(glyph, name, command) in buttons {
            row = row.child(panel::icon_toggle(glyph, name, || false, move || session().tool_command(command)));
        }
        row
    };
    let title = |label: &'static str| text(move || label.to_string()).text_color(rgb(MUTED()));
    view()
        .flex_col()
        .gap(px(PANEL_TITLE_GAP))
        .child(title("Align"))
        .child(view().flex_row().gap(px(PANEL_GAP))
            .child(row(&[("align-left", "Left", "align-left"), ("align-center", "Center", "align-center"), ("align-right", "Right", "align-right")]))
            .child(row(&[("align-top", "Top", "align-top"), ("align-middle", "Middle", "align-middle"), ("align-bottom", "Bottom", "align-bottom")])))
        .child(title("Distribute"))
        .child(view().flex_row().gap(px(PANEL_GAP))
            .child(row(&[("distribute-across", "Across", "distribute-horizontally"), ("distribute-down", "Down", "distribute-vertically")]))
            .child(row(&[("gap-across", "Even gaps across", "gap-horizontally"), ("gap-down", "Even gaps down", "gap-vertically")])))
}

pub(super) fn shrink_button() -> impl IntoElement {
    view().flex_row().child(chip(|| "Auto shrink".into(), || false, || session().tool_command("auto-shrink")))
}

/// Paths: makes a vector layer of the active path, or redraws the active vector layer with the current colours.
pub(super) fn vector_layer_button() -> impl IntoElement {
    let label = || match model().layers.iter().any(|l| l.active && l.vector.is_some()) {
        true => "Update vector layer".into(),
        false => "New vector layer".into(),
    };
    view()
        .flex_row()
        .flex_wrap()
        .justify_end()
        .gap(px(GAP))
        .child(chip(label, || false, || session().tool_command("vector-layer")))
        .child(chip(|| "Reverse stroke".into(), || false, || session().tool_command("reverse-stroke")))
        .child(chip(|| "Move start here".into(), || false, || session().tool_command("shift-start")))
}

pub(super) fn straighten_button() -> impl IntoElement {
    view().flex_row().child(chip(|| "Straighten".into(), || false, || session().tool_command("straighten")))
}

/// A fixed colour typed as `#rrggbb` for one of the gradient editor's colour commands (GIMP opens its colour chooser).
pub(super) fn hex_command_input(label: &'static str, name: &'static str) -> impl IntoElement {
    nsh_core::element::input()
        .label(label)
        .placeholder(tr(label))
        .on_submit(move |t: &str| session().tool_command(&format!("{name} {}", t.trim())))
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
        .w(px(120.0))
        .h(px(PANEL_H))
        .px_2()
        .rounded(px(RADIUS))
        .bg(rgb(BTN()))
        .border_1()
        .border_color(rgb(BORDER()))
        .text_color(rgb(TEXT()))
}

/// A colour chosen in a popup and applied once, with OK (a drag in the picker would otherwise be many undo steps).
pub(super) fn color_command_picker(label: &'static str, name: &'static str) -> impl IntoElement {
    let open = signal(false);
    let chosen = signal(gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 });
    let bytes = move || {
        let c = chosen.get();
        ((c.r * 255.0).round() as u32) << 16 | ((c.g * 255.0).round() as u32) << 8 | (c.b * 255.0).round() as u32
    };
    let trigger = control!(button(), || BTN()).on_press(move || {
        let fg = session().host().foreground();
        chosen.set(fg);
    });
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
                        chosen.set(gimp_engine::Rgba { r: c.r, g: c.g, b: c.b, a: 1.0 });
                    }
                })
                .child(
                    view()
                        .flex_row()
                        .gap(px(GAP))
                        .child(color_area().accessibility_label("Saturation and brightness").flex_1().h(px(120.0)).thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).border_2().border_color(rgb(ON_ACCENT()))))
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
        .child(primary_chip(|| "OK".into(), move || {
            session().tool_command(&format!("{name} #{:06x}", bytes()));
            open.set(false);
            refresh_model();
        }));
    popup(label, open, trigger.child(text(label).text_color(rgb(TEXT()))), content)
}

/// The gradient editor's commands (`gimpgradienttool-editor.c`): the stop colour and saving; with a midpoint selected, its
/// segment's blending function and coloring type.
pub(super) fn stop_color_button() -> impl IntoElement {
    let command = |label: &'static str, name: &'static str| chip(move || label.to_owned(), || false, move || session().tool_command(name));
    view()
        .flex_row()
        .flex_wrap()
        .gap(px(GAP))
        .child(command("Stop color from FG", "stop-color"))
        .child(hex_command_input("Stop color", "stop-color"))
        .child(color_command_picker("Pick stop color", "stop-color"))
        .child(color_type_dropdown("Color type", "both"))
        .child(command("Save gradient", "save-gradient"))
        .child(command("Flip", "flip"))
        .child(command("Split at midpoints", "split-midpoint"))
        .child(command("Redistribute handles", "redistribute"))
        .child(command("Recenter midpoints", "recenter"))
        .child(load_color_dropdown("Load left color", "left"))
        .child(load_color_dropdown("Load right color", "right"))
        .child(save_color_dropdown("Save left color", "left"))
        .child(save_color_dropdown("Save right color", "right"))
        .child(command("Blend end colors", "blend-colors"))
        .child(command("Blend end opacity", "blend-opacity"))
        .child(count_dropdown("Replicate", "replicate"))
        .child(count_dropdown("Split uniformly", "split-uniform"))
        .child(when(
            || global::<Fields>().get().0.iter().any(|f| f.name == "position"),
            move || {
                view()
                    .flex_row()
                    .flex_wrap()
                    .w_full()
                    .gap(px(GAP))
                    .child(command("Left from FG", "color-left"))
                    .child(command("Right from FG", "color-right"))
                    .child(hex_command_input("Left color", "color-left"))
                    .child(hex_command_input("Right color", "color-right"))
                    .child(color_command_picker("Pick left color", "color-left"))
                    .child(color_command_picker("Pick right color", "color-right"))
                    .child(color_type_dropdown("Left type", "left"))
                    .child(color_type_dropdown("Right type", "right"))
            },
        ))
        .child(when(
            || global::<Fields>().get().0.iter().any(|f| f.name == "middle-position"),
            move || {
                view()
                    .flex_row()
                    .flex_wrap()
                    .w_full()
                    .gap(px(GAP))
                    .child(command("Linear", "blend-linear"))
                    .child(command("Curved", "blend-curved"))
                    .child(command("Sinusoidal", "blend-sine"))
                    .child(command("Spherical (increasing)", "blend-sphere-increasing"))
                    .child(command("Spherical (decreasing)", "blend-sphere-decreasing"))
                    .child(command("Step", "blend-step"))
                    .child(command("RGB", "color-rgb"))
                    .child(command("HSV (counter-clockwise hue)", "color-hsv-ccw"))
                    .child(command("HSV (clockwise hue)", "color-hsv-cw"))
            },
        ))
}

/// 漸層編輯的份數指令(`replicate-3`、`split-uniform-3`)。
pub(super) fn count_dropdown(label: &'static str, command: &'static str) -> impl IntoElement {
    let entries = [2usize, 3, 4, 5, 10].into_iter().map(|n| entry(&format!("{n} parts"), move || session().tool_command(&format!("{command}-{n}")))).collect::<Vec<_>>();
    native_dropdown(control!(button(), || BTN()).child(text(move || label.to_string()).text_color(rgb(TEXT()))), entries)
}

/// Where an end of the range takes its colour from; the range then blends from end to end.
pub(super) fn load_color_dropdown(label: &'static str, side: &'static str) -> impl IntoElement {
    let neighbor = if side == "left" { "Left neighbor's right endpoint" } else { "Right neighbor's left endpoint" };
    let other = if side == "left" { "Right endpoint" } else { "Left endpoint" };
    let named = [(neighbor, "neighbor"), (other, "other"), ("Foreground", "fg"), ("Background", "bg")].into_iter().map(|(name, source)| entry(name, move || session().tool_command(&format!("load-{side}-{source}"))));
    let saved = (0..10).map(|i| entry(&format!("Color {}", i + 1), move || session().tool_command(&format!("load-{side}-{i}"))));
    native_dropdown(control!(button(), || BTN()).child(text(move || label.to_string()).text_color(rgb(TEXT()))), named.chain(saved).collect::<Vec<_>>())
}

/// Keeps an end's colour in one of the ten saved colours.
pub(super) fn save_color_dropdown(label: &'static str, side: &'static str) -> impl IntoElement {
    let entries = (0..10).map(|i| entry(&format!("Color {}", i + 1), move || session().tool_command(&format!("save-{side}-{i}")))).collect::<Vec<_>>();
    native_dropdown(control!(button(), || BTN()).child(text(move || label.to_string()).text_color(rgb(TEXT()))), entries)
}

/// A gradient stop's colour type, for both sides or one of them.
pub(super) fn color_type_dropdown(label: &'static str, side: &'static str) -> impl IntoElement {
    let kinds = [("Fixed", "fixed"), ("Foreground", "foreground"), ("Foreground (transparent)", "foreground-transparent"), ("Background", "background"), ("Background (transparent)", "background-transparent")];
    let entries = kinds
        .into_iter()
        .map(|(name, kind)| entry(name, move || session().tool_command(&format!("type-{side}-{kind}"))))
        .collect::<Vec<_>>();
    native_dropdown(control!(button(), || BTN()).child(text(move || label.to_string()).text_color(rgb(TEXT()))), entries)
}

pub(super) fn zoom_controls() -> impl IntoElement {
    let step = |label: &'static str, action: ViewAction| panel::panel_chip(move || label.to_owned(), || false, move || apply_view_action(action));
    view()
        .flex_row()
        .justify_end()
        .gap(px(PANEL_GAP))
        .child(step("+", ViewAction::Step { out: false }))
        .child(step("−", ViewAction::Step { out: true }))
        .child(step("100%", ViewAction::ActualSize))
}

pub(super) fn apply_view_action(action: ViewAction) {
    let mut v = effective_vp();
    let size = global::<ViewSize>().get();
    let (iw, ih) = session().image_size();
    // Zoom steps and exact ratios count in the user's zoom: with `zoom / unit` and an image `unit` times as large the
    // screen positions are the same.
    let unit = if matches!(action, ViewAction::Step { .. } | ViewAction::ActualSize | ViewAction::ZoomTo(_)) { view_unit() } else { 1.0 };
    v.zoom /= unit;
    action.apply(&mut v, (size.0, size.1), (iw as f32 * unit, ih as f32 * unit));
    v.zoom *= unit;
    store_vp(v);
    // GIMP「Resize window on zoom」。
    if matches!(action, ViewAction::Step { .. } | ViewAction::ActualSize | ViewAction::ZoomTo(_)) && prefs::get("resize-on-zoom").is_some_and(|v| v == "true") {
        shrink_wrap();
    }
}

/// View > Shrink Wrap(`gimp_display_shell_scale_shrink_wrap`):視窗改成讓畫布剛好放下目前縮放的影像。
/// 最大化或全螢幕時不動;視窗不小於 640×480。
pub(super) fn shrink_wrap() {
    let Some(window) = MAIN_WINDOW.with_borrow(|w| w.clone()) else { return };
    let Some(state) = window.state() else { return };
    if state.placement.mode != nsh_core::desktop::WindowMode::Normal {
        return;
    }
    let (vp, size) = (effective_vp(), global::<ViewSize>().get_untracked());
    let (iw, ih) = session().image_size();
    let mut placement = state.placement;
    let b = placement.bounds;
    let width = (b.size.width.0 + iw as f32 * vp.zoom - size.0).max(640.0).round();
    let height = (b.size.height.0 + ih as f32 * vp.zoom - size.1).max(480.0).round();
    placement.bounds = nsh_core::Bounds::new(b.origin, nsh_core::Size::new(px(width), px(height)));
    // 影像置中在新的畫布。
    let canvas = (size.0 + width - b.size.width.0, size.1 + height - b.size.height.0);
    store_vp(Viewport { zoom: vp.zoom, pan_x: (canvas.0 - iw as f32 * vp.zoom) / 2.0, pan_y: (canvas.1 - ih as f32 * vp.zoom) / 2.0 });
    window.set_placement(placement);
}

/// Preferences > Display 的視窗標題格式(GIMP 的 Image Window Title 預設組)。
pub(super) fn window_title() -> String {
    const APP: &str = "GIMP Rust";
    if no_document() {
        return APP.into();
    }
    let m = model();
    let doc = if m.doc_name == "Untitled" { app_core::i18n::tr("Untitled").to_string() } else { m.doc_name.clone() };
    let name = format!("{}{doc}", if m.dirty { "*" } else { "" });
    match pref_index("title-format", 0) {
        1 => format!("{name} \u{2013} {:.0}% \u{2013} {APP}", effective_vp().zoom / view_unit() * 100.0),
        2 => {
            let (w, h) = session().image_size();
            format!("{name} \u{2013} {w}\u{d7}{h} px, {} layers \u{2013} {APP}", m.layers.len())
        }
        _ => format!("{name} \u{2013} {APP}"),
    }
}

thread_local! {
    /// Mask chips of one document revision.
    pub(super) static MASK_THUMBS: RefCell<((usize, u64), HashMap<u64, ImageSrc>)> = RefCell::new(((0, 0), HashMap::new()));
    /// Layer thumbnails of one document revision.
    pub(super) static THUMBS: RefCell<((usize, u64), HashMap<u64, ImageSrc>)> = RefCell::new(((0, 0), HashMap::new()));
}
