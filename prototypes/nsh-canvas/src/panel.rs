//! 右側面板的元件:尺寸、排列與元件選用照 `docs/panel-ui-guideline.md`。

use crate::icons::icon;
use crate::theme::*;
use crate::SelectWidth;
use crate::ui::{check_box, text, tr};
use crate::{ChooserOpen, Entry, global, native_select};
use nsh_core::prelude::*;

/// 介面字級下的大約寬度:中日韓字 14,其他 7。用來決定標題要不要自成一行。
fn text_width(s: &str) -> f32 {
    s.chars().map(|c| if c.is_ascii() { 7.0 } else { 14.0 }).sum()
}

/// 標題欄寬,依介面語言。
pub(crate) fn label_w() -> f32 {
    if tr("Size").is_ascii() { PANEL_LABEL_W_LATIN } else { PANEL_LABEL_W }
}

/// 標題放不進標題欄,要自成一行。
pub(crate) fn is_long(label: &str) -> bool {
    text_width(&tr(label)) > label_w()
}

/// `−` `+` 每按一次的量:0～1 的小數 0.01、其他小範圍 0.1、其餘 1。
pub(crate) fn button_step(range: (f64, f64)) -> f64 {
    match range.1 - range.0 {
        span if span <= 1.0 => 0.01,
        span if span <= 50.0 => 0.1,
        _ => 1.0,
    }
}

/// 工具選項的單位(選項規格不帶單位,依名稱對照);沒有單位的回空字串。
pub(crate) fn unit_of(option: &str) -> &'static str {
    match option {
        "average_radius" | "feather-radius" | "stroke-width" | "dash-offset" | "fade-length" | "line-spacing" | "letter-spacing" | "indent" | "padding" | "size" | "effect-size" | "square-size" => "px",
        "rate" | "flow" | "opacity" | "offset" | "preview-opacity" | "effect-hardness" | "effect-strength" | "stroke-spacing" | "exposure" => "%",
        "tilt-angle" | "blob-angle" => "°",
        _ => "",
    }
}


/// `−` 數值 `+`(`nsh-ui` 的 `number_input`),單位放在數值後面。
fn stepper(name: &'static str, unit: &'static str, value: impl Fn() -> Option<f64> + 'static, range: (f64, f64), step: f64, set: impl Fn(f64) + 'static) -> impl IntoElement {
    let mut field = nsh_ui::number_input()
        .size(nsh_ui::Size::Sm)
        .app_class(Some(format!("w-[{}px] flex-none", PANEL_NUM_W + 2.0 * PANEL_H).into()))
        .accessibility_label(Some(tr(name).into()))
        .value(value)
        .min(Some(range.0))
        .max(Some(range.1))
        .step(step)
        .on_change(move |v: &Option<f64>| {
            if let Some(v) = *v {
                set(v);
            }
        })
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)));
    if !unit.is_empty() {
        field = field.suffix(text(move || unit));
    }
    field
}

/// 滑桿列:標題、滑桿、`−` 數值 `+`、單位。`slider_max` 可小於 `range.1`(常用範圍)。
pub(crate) fn slider_row(
    label: &'static str,
    unit: &'static str,
    value: impl Fn() -> f64 + Clone + 'static,
    range: (f64, f64),
    slider_max: f64,
    slider_step: f64,
    set: impl Fn(f64) + Clone + 'static,
) -> impl IntoElement {
    let long = text_width(&tr(label)) > label_w();
    let (shown, on_slider) = (value.clone(), value);
    let (set_field, set_slider) = (set.clone(), set);
    let title = move || text(move || label).text_color(rgb(MUTED()));
    let mut row = view().flex_row().flex_wrap().items_center().gap_x(px(PANEL_GAP)).gap_y(px(PANEL_TITLE_GAP)).min_h(px(PANEL_H));
    if !long {
        let width = if label.chars().count() == 1 { PANEL_LETTER_W } else { label_w() };
        row = row.child(view().w(px(width)).flex_none().child(title()));
    }
    // 滑桿和數值框是一組:面板太窄時整組換到下一行,滑桿才拖得動。
    let controls = view()
        .flex_row()
        .items_center()
        .gap(px(PANEL_GAP))
        .flex_1()
        .min_w(px(PANEL_CONTROLS_MIN))
        .child(
            nsh_ui::slider()
                .accessibility_label(tr(label))
                .min(range.0)
                .max(slider_max)
                .step(slider_step)
                .value(move || Some(nsh_ui::SliderValue::Single(on_slider().min(slider_max))))
                .on_change(move |v: &nsh_ui::SliderValue| set_slider(v.start()))
                .app_class(Some("flex-1 min-w-0 mx-1.5".into()))
        )
        .child(stepper(label, unit, move || Some(shown()), range, button_step(range), set_field));
    let row = row.child(controls);
    let mut out = view().flex_col().gap(px(PANEL_TITLE_GAP));
    if long {
        out = out.child(title());
    }
    out.child(row)
}

/// 開關:兩欄排列中的一格(父層用 `flex_row().flex_wrap()`);文字長的獨佔一列。
pub(crate) fn check_cell(label: impl Fn() -> String + Clone + 'static, checked: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    let long = text_width(&tr(label())) > PANEL_CHECK_W - CHECK - GAP;
    let cell = view().h(px(PANEL_H)).flex_col().justify_center().child(check_box(label, checked, press));
    if long { cell.w_full() } else { cell.basis(px(PANEL_CHECK_W)).flex_grow(1.0) }
}

/// 分段按鈕(單選),佔滿寬度。
pub(crate) fn segmented(name: &'static str, options: Vec<(&'static str, Box<dyn Fn() -> bool>, Box<dyn Fn()>)>) -> impl IntoElement {
    // 有長名稱時依文字寬度分配(等寬會在窄面板裁掉字)。
    let long = options.iter().any(|o| text_width(&tr(o.0)) > PANEL_SEGMENT_LONG);
    let (items, group) = toggles(name, options);
    let mut group = group.app_class(Some("w-full".into()));
    for (i, label) in items.into_iter().enumerate() {
        group = group.child(
            nsh_ui::toggle_group_item()
                .value(i.to_string())
                .app_class(Some(if long { "flex-auto" } else { "flex-1" }.into()))
                .child(text(move || label)),
        );
    }
    group
}

/// [`segmented`] 與 [`icon_segments`] 的外框(`nsh-ui` 的 `toggle_group`,單選);回傳各項的名稱與外框。
fn toggles(name: &'static str, options: Vec<(&'static str, Box<dyn Fn() -> bool>, Box<dyn Fn()>)>) -> (Vec<&'static str>, nsh_ui::ToggleGroupElement) {
    let (mut labels, mut on, mut press) = (Vec::new(), Vec::new(), Vec::new());
    for (label, o, p) in options {
        labels.push(label);
        on.push(o);
        press.push(p);
    }
    let group = nsh_ui::toggle_group()
        .variant(nsh_ui::ToggleVariant::Outline)
        .size(nsh_ui::Size::Sm)
        .accessibility_label(tr(name))
        .value(move || Some(on.iter().position(|o| o()).map(|i| SharedString::from(i.to_string())).into_iter().collect::<Vec<_>>()))
        // 按下已選中的項目會得到空清單:單選,不理會。
        .on_change(move |v: &Vec<SharedString>| {
            if let Some(run) = v.first().and_then(|i| i.parse::<usize>().ok()).and_then(|i| press.get(i)) {
                run();
            }
        });
    (labels, group)
}

/// 下拉:標題照滑桿列的標題欄對齊,下拉佔滿剩下的寬度。
pub(crate) fn dropdown_row(label: &'static str, current: impl Fn() -> String + Clone + 'static, entries: Vec<Entry>) -> impl IntoElement {
    let long = text_width(&tr(label)) > label_w();
    let title = move || text(move || label).text_color(rgb(MUTED()));
    let mut row = view().flex_row().items_center().gap(px(PANEL_GAP));
    if !long {
        row = row.child(view().w(px(label_w())).flex_none().child(title()));
    }
    let row = row.child(view().flex_1().min_w(px(0.0)).flex_col().child(native_select(label, SelectWidth::Fill, current, entries)));
    let mut out = view().flex_col().gap(px(PANEL_TITLE_GAP));
    if long {
        out = out.child(title());
    }
    out.child(row)
}

/// 沒有意義範圍或不放滑桿的數值:標題與 `−` 數值 `+`。
pub(crate) fn number_row(label: &'static str, unit: &'static str, value: impl Fn() -> f64 + 'static, range: (f64, f64), set: impl Fn(f64) + 'static) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(PANEL_GAP))
        .min_h(px(PANEL_H))
        .child(text(move || label).text_color(rgb(MUTED())))
        .child(stepper(label, unit, move || Some(value()), range, button_step(range), set))
}

pub(crate) fn icon_toggle(glyph: &'static str, name: &'static str, active: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    view().flex_1().flex_col().tooltip(crate::ui::hint(move || name.into())).child(
        nsh_ui::toggle()
            .variant(nsh_ui::ToggleVariant::Outline)
            .size(nsh_ui::Size::Sm)
            .accessibility_label(tr(name))
            .pressed(active)
            .on_change(move |_: &bool| press())
            .child(icon(glyph, 16.0)),
    )
}

/// 一組連在一起的圖示按鈕,幾個裡選一個:(圖示, 名稱, 是否選中, 按下)。
pub(crate) fn icon_segments(name: &'static str, options: Vec<(&'static str, &'static str, Box<dyn Fn() -> bool>, Box<dyn Fn()>)>) -> impl IntoElement {
    let glyphs: Vec<_> = options.iter().map(|o| o.0).collect();
    let (labels, mut group) = toggles(name, options.into_iter().map(|(_, label, on, press)| (label, on, press)).collect());
    for (i, (glyph, label)) in glyphs.into_iter().zip(labels).enumerate() {
        group = group.child(
            nsh_ui::toggle_group_item()
                .value(i.to_string())
                .accessibility_label(tr(label))
                .child(view().tooltip(crate::ui::hint(move || label.into())).child(icon(glyph, 16.0))),
        );
    }
    group
}

/// 停駐面板的內容區。
pub(crate) fn dock_body() -> View {
    view().flex_col().gap(px(PANEL_GAP)).p(px(PANEL_PAD))
}

/// 停駐面板底部的按鈕列。
pub(crate) fn dock_bar() -> View {
    view().flex_row().flex_wrap().justify_end().gap(px(PANEL_TIGHT)).p(px(PANEL_TIGHT)).border_t_1().border_color(rgb(BORDER()))
}

/// 面板裡的文字按鈕(高 `PANEL_H`)。
pub(crate) fn panel_chip(label: impl Fn() -> String + 'static, active: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    nsh_ui::button()
        .variant(move || if active() { nsh_ui::ButtonVariant::Default } else { nsh_ui::ButtonVariant::Outline })
        .size(nsh_ui::Size::Sm)
        .on_press(move |_: &_| press())
        .child(text(move || label()))
}

/// 清單的一列:按下去動作,作用中用淡底色。
pub(crate) fn list_row(label: impl Fn() -> String + 'static, selected: impl Fn() -> bool + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    nsh_ui::button()
        .variant(move || if selected() { nsh_ui::ButtonVariant::Secondary } else { nsh_ui::ButtonVariant::Ghost })
        .size(nsh_ui::Size::Sm)
        .app_class(Some("flex-1 min-w-0 justify-start".into()))
        .on_press(move |_: &nsh_ui::PressEvent| press())
        .child(text(label).flex_1().min_w(px(0.0)).truncate())
}

