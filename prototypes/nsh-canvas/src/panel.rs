//! 右側面板的元件:尺寸、排列與元件選用照 `docs/panel-ui-guideline.md`。

use crate::icons::icon;
use crate::theme::*;
use crate::ui::{check_box, fg_on, text, tr};
use crate::{ChooserOpen, Entry, global, native_select};
use nsh_base::{SliderValue, number_input, slider};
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

/// 單位在數值框內佔的寬度(含與數字的間距)。
fn unit_w(unit: &str) -> f32 {
    if unit == "px" { 24.0 } else { 18.0 }
}

/// `−` 數值 `+`,連成一組(NSH `number_input` 內建的按鈕,按住會連續)。單位畫在數值框裡,不另佔欄位。
fn stepper(name: &'static str, unit: &'static str, value: impl Fn() -> Option<f64> + 'static, range: (f64, f64), step: f64, set: impl Fn(f64) + 'static) -> impl IntoElement {
    let field = number_input()
        .accessibility_label(Some(tr(name).into()))
        .value(value)
        .min(Some(range.0))
        .max(Some(range.1))
        .step(step)
        .flex_none()
        .flex_row()
        .decrement_button(nsh_core::element::text("−"))
        .decrement_button_style(|s| s.w(px(STEP_W)).h(px(PANEL_H)).flex_none().flex_row().items_center().justify_center().bg(rgb(BTN())).border_1().border_color(rgb(BORDER())).text_color(rgb(TEXT())))
        .increment_button(nsh_core::element::text("+"))
        .increment_button_style(|s| s.w(px(STEP_W)).h(px(PANEL_H)).flex_none().flex_row().items_center().justify_center().bg(rgb(BTN())).border_1().border_color(rgb(BORDER())).text_color(rgb(TEXT())))
        .input_style(move |s| {
            let s = s.w(px(PANEL_NUM_W)).h(px(PANEL_H)).px_1().text_color(rgb(TEXT())).bg(rgb(BG())).border_1().border_color(rgb(BORDER()));
            // 有單位時數字靠右,讓出單位的位置。
            if unit.is_empty() { s.text_center() } else { s.text_right().pr(px(unit_w(unit))) }
        })
        .on_change(move |v: &Option<f64>| {
            if let Some(v) = *v {
                set(v);
            }
        })
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)));
    let mut out = view().relative().flex_none().child(field);
    if !unit.is_empty() {
        out = out.child(
            view()
                .absolute()
                .top_0()
                .right(px(STEP_W + 4.0))
                .h(px(PANEL_H))
                .flex_col()
                .justify_center()
                .pointer_events(nsh_core::PointerEvents::None)
                .child(text(move || unit).text_color(rgb(MUTED()))),
        );
    }
    out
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
            slider()
                .accessibility_label(tr(label))
                .min(range.0)
                .max(slider_max)
                .step(slider_step)
                .value(move || Some(SliderValue::Single(on_slider().min(slider_max))))
                .on_change(move |v: &SliderValue| set_slider(v.start()))
                .flex_1()
                .min_w(px(0.0))
                .mx(px(6.0))
                .h(px(16.0))
                .justify_center()
                .track_style(|s| s.h(px(4.0)).rounded(px(2.0)).bg(rgb(BORDER())))
                .range_style(|s| s.bg(rgb(BTN_ON())))
                .thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).bg(rgb(ON_ACCENT())).border_1().border_color(rgb(HOVER_EDGE()))),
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
    let mut group = nsh_base::radio_group().accessibility_label(tr(name)).flex_row().w_full();
    // 有長名稱時依文字寬度分配(等寬會在窄面板裁掉字)。
    let long = options.iter().any(|o| text_width(&tr(o.0)) > PANEL_SEGMENT_LONG);
    for (label, on, press) in options {
        let on: std::rc::Rc<dyn Fn() -> bool> = on.into();
        let fg = on.clone();
        let bg = on.clone();
        group = group.child(
            nsh_base::radio()
                .checked(move || on())
                .on_change(move |_: &bool| press())
                .flex_grow(1.0)
                .basis(if long { Length::Auto } else { Length::from(px(0.0)) })
                .h(px(PANEL_H))
                .flex_row()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(rgb(BORDER()))
                .bg(move || rgb(if bg() { BTN_ON() } else { BTN() }))
                .focus_visible(|s| s.border_color(rgb(TEXT())))
                .child(text(move || label).text_color(move || rgb(fg_on(fg())))),
        );
    }
    group
}

/// 下拉:標題照滑桿列的標題欄對齊,下拉佔滿剩下的寬度。
pub(crate) fn dropdown_row(label: &'static str, current: impl Fn() -> String + 'static, entries: Vec<Entry>) -> impl IntoElement {
    let long = text_width(&tr(label)) > label_w();
    let trigger = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(PANEL_GAP))
        .h(px(PANEL_H))
        .px_2()
        .bg(rgb(BTN()))
        .border_1()
        .border_color(rgb(BORDER()))
        .child(view().flex_1().min_w(px(0.0)).overflow_hidden().whitespace_nowrap().child(text(current).text_color(rgb(TEXT()))))
        .child(icon("chevron", 16.0));
    let title = move || text(move || label).text_color(rgb(MUTED()));
    let mut row = view().flex_row().items_center().gap(px(PANEL_GAP));
    if !long {
        row = row.child(view().w(px(label_w())).flex_none().child(title()));
    }
    let row = row.child(view().flex_1().min_w(px(0.0)).flex_col().child(native_select(label, trigger, entries)));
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

/// 一排圖示按鈕裡的一顆:平分寬度,名稱放在提示與無障礙標籤。
pub(crate) fn icon_toggle(glyph: &'static str, name: &'static str, active: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    let (bg, fg) = (active.clone(), active);
    nsh_base::button()
        .accessibility_label(tr(name))
        .tooltip(crate::ui::hint(move || name.into()))
        .flex_1()
        .h(px(PANEL_H))
        .flex_row()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(rgb(BORDER()))
        .bg(move || rgb(if bg() { BTN_ON() } else { BTN() }))
        .focus_visible(|s| s.border_color(rgb(TEXT())))
        .on_press(press)
        .child(crate::ui::icon_fg(glyph, 16.0, fg))
}

/// 一組連在一起的圖示按鈕,幾個裡選一個:(圖示, 名稱, 是否選中, 按下)。
pub(crate) fn icon_segments(name: &'static str, options: Vec<(&'static str, &'static str, Box<dyn Fn() -> bool>, Box<dyn Fn()>)>) -> impl IntoElement {
    let mut group = nsh_base::radio_group().accessibility_label(tr(name)).flex_row();
    for (glyph, label, on, press) in options {
        let on: std::rc::Rc<dyn Fn() -> bool> = on.into();
        let (bg, fg) = (on.clone(), on.clone());
        group = group.child(
            nsh_base::radio()
                .checked(move || on())
                .on_change(move |_: &bool| press())
                .accessibility_label(tr(label))
                .tooltip(crate::ui::hint(move || label.into()))
                .w(px(PANEL_H))
                .h(px(PANEL_H))
                .flex_row()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(rgb(BORDER()))
                .bg(move || rgb(if bg() { BTN_ON() } else { BTN() }))
                .focus_visible(|s| s.border_color(rgb(TEXT())))
                .child(crate::ui::icon_fg(glyph, 16.0, move || fg())),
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

/// 面板裡的文字按鈕(`PANEL_H`)。
pub(crate) fn panel_chip(label: impl Fn() -> String + 'static, active: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    let on = active.clone();
    nsh_base::button()
        .h(px(PANEL_H))
        .px_2()
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .bg(move || rgb(if active() { BTN_ON() } else { BTN() }))
        .focus_visible(|s| s.border_color(rgb(TEXT())))
        .on_press(press)
        .child(text(move || label()).text_color(move || rgb(fg_on(on()))))
}

/// 清單的一列:按下去動作,作用中用淡底色。
pub(crate) fn list_row(label: impl Fn() -> String + 'static, selected: impl Fn() -> bool + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    nsh_base::button()
        .flex_1()
        .min_w(px(0.0))
        .h(px(PANEL_H))
        .px_2()
        .flex_row()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap()
        .bg(move || rgb(if selected() { SELECTED() } else { PANEL() }))
        .on_press(press)
        .child(text(label).flex_1().min_w(px(0.0)).truncate().text_color(rgb(TEXT())))
}

/// 面板裡文字欄位的外觀。
pub(crate) fn field_look(input: nsh_core::element::Input) -> nsh_core::element::Input {
    input.h(px(PANEL_H)).min_w(px(0.0)).px_2().rounded(px(RADIUS)).bg(rgb(BTN())).border_1().border_color(rgb(BORDER())).text_color(rgb(TEXT()))
}
