//! 應用自己的 `ui` 層:按鈕類控制項的外觀與狀態集中在這裡,功能程式碼只組合它們,不自己決定顏色、圓角與內距。
//! 每個控制項都包在對應的 NSH 元件上(`toggle`、`radio`、`button`),行為、焦點與無障礙由元件提供。

use crate::icons::{icon, icon_rgb};
use crate::theme::*;
use nsh_core::element::{IntoReactive, Reactive};
use nsh_core::prelude::*;
use nsh_ui::{ButtonVariant, Size, ToggleVariant};

/// 翻成介面語言(見 `app_core::i18n`)。
pub(crate) fn tr(s: impl AsRef<str>) -> String {
    app_core::i18n::tr(s.as_ref()).into_owned()
}

/// NSH 的 `text`,顯示前查翻譯表。使用者的資料(圖層名稱、檔名)用 [`raw_text`]。
pub(crate) fn text(content: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    match content.into_reactive() {
        Reactive::Static(s) => nsh_core::element::text(tr(&*s)),
        Reactive::Bound(f) => nsh_core::element::text(move || tr(&*f())),
    }
}

/// 原樣顯示。
pub(crate) fn raw_text(content: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    match content.into_reactive() {
        Reactive::Static(s) => nsh_core::element::text(s),
        Reactive::Bound(f) => nsh_core::element::text(move || f()),
    }
}

/// The look every button-like control shares (text, choice, icon and toolbar buttons): `$bg` is the resting fill (a
/// `Fn() -> u32`, so the selected state shows in it), the 1 px edge follows the fill, and the states are the same
/// everywhere: hover raises the edge, a press darkens fill and edge, the keyboard focus draws the edge in `TEXT()`.
macro_rules! control_look {
    ($b:expr, $bg:expr) => {{
        let bg = $bg;
        let edge = bg.clone();
        $b.rounded(px(RADIUS))
            .border_1()
            .bg(move || rgb(bg()))
            .border_color(move || rgb(edge()))
            .hover(|s| s.border_color(rgb(HOVER_EDGE())))
            .active(|s| s.bg(rgb(PRESSED())).border_color(rgb(PRESSED())))
            .focus_visible(|s| s.border_color(rgb(TEXT())))
            // 狀態顏色(懸停、按下、選取)漸變;NSH 在系統「減少動態」時自己讓它立刻到位。
            .transition_colors()
            .duration(MOTION_FAST)
            .ease_out()
    }};
}

/// `control_look!` plus the text button's padding.
macro_rules! control {
    ($b:expr, $bg:expr) => {
        control_look!($b.px(px(CTL_PX)).py(px(CTL_PY)), $bg)
    };
}

pub(crate) use control;
pub(crate) use control_look;

/// The bubble of an element's tooltip (`nsh-ui`'s, on a plain view's `tooltip`): `label` is read when it shows, so it
/// can follow state.
pub(crate) fn hint(label: impl Fn() -> String + 'static) -> nsh_ui::TooltipElement {
    nsh_ui::tooltip().child(text(move || label()))
}

/// The text colour on a fill that is selected (`BTN_ON`, white on the accent) or not.
pub(crate) fn fg_on(selected: bool) -> u32 {
    if selected { ON_ACCENT() } else { TEXT() }
}

/// An icon in the text colour, or in white while `selected` (the icon's colour is fixed when it is made, so each
/// state is its own icon and `selected` only picks one).
pub(crate) fn icon_fg(name: &'static str, size: f32, selected: impl Fn() -> bool + Clone + 'static) -> impl IntoElement {
    let on = selected.clone();
    view()
        .child(when(move || on(), move || icon_rgb(name, size, ON_ACCENT())))
        .child(when(move || !selected(), move || icon_rgb(name, size, TEXT())))
}

/// A text button; `active` fills it with the primary colour.
pub(crate) fn chip(label: impl Fn() -> String + 'static, active: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    nsh_ui::button()
        .variant(move || if active() { ButtonVariant::Default } else { ButtonVariant::Outline })
        .on_press(move |_: &_| press())
        .child(text(move || label()))
}

/// A button that is on or off (`nsh-ui`'s `toggle`: pressed state for screen readers, Space/Return).
pub(crate) fn toggle_chip(label: impl Fn() -> String + 'static, active: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    nsh_ui::toggle()
        .variant(ToggleVariant::Outline)
        .size(Size::Sm)
        .pressed(active)
        .on_change(move |_: &bool| press())
        .app_class(Some("self-start".into()))
        .child(text(move || label()))
}

/// An on / off option (`nsh-ui`'s `checkbox`).
pub(crate) fn check_box(label: impl Fn() -> String + 'static, checked: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    nsh_ui::checkbox().checked(checked).on_change(move |_: &bool| press()).app_class(Some("self-start".into())).child(text(move || label()))
}

/// The buttons at the foot of a dialog: at the right, extra ones first, then cancel, then the action.
/// 對話框與空白畫面的主要動作:固定用選取色。
pub(crate) fn primary_chip(label: impl Fn() -> String + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    chip(label, || true, press)
}

pub(crate) fn button_row() -> View {
    view().flex_row().justify_end().gap(px(GAP))
}

pub(crate) fn dialog_buttons(cancel: impl Fn() + 'static, confirm: impl Fn() -> String + 'static, action: impl Fn() + 'static) -> View {
    button_row().child(chip(|| "Cancel".into(), || false, cancel)).child(primary_chip(confirm, action))
}

/// One choice of a [`radio_row`].
pub(crate) struct Choice {
    label: Box<dyn Fn() -> String>,
    active: std::rc::Rc<dyn Fn() -> bool>,
    press: Box<dyn Fn()>,
}

pub(crate) fn radio_chip(label: impl Fn() -> String + 'static, active: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> Choice {
    Choice { label: Box::new(label), active: std::rc::Rc::new(active), press: Box::new(press) }
}

/// The row that holds [`radio_chip`]s: one set (`nsh-ui`'s `radio_group`), built when it becomes an element.
pub(crate) fn radio_row() -> Choices {
    Choices { choices: Vec::new(), column: false }
}

pub(crate) struct Choices {
    choices: Vec<Choice>,
    column: bool,
}

impl Choices {
    pub(crate) fn child(mut self, choice: Choice) -> Self {
        self.choices.push(choice);
        self
    }

    /// One choice under the other.
    pub(crate) fn flex_col(mut self) -> Self {
        self.column = true;
        self
    }

    /// A row always wraps; kept so that call sites read as before.
    pub(crate) fn flex_wrap(self) -> Self {
        self
    }
}

impl IntoElement for Choices {
    fn into_element(self) -> AnyElement {
        let active: Vec<_> = self.choices.iter().map(|c| c.active.clone()).collect();
        let (mut items, mut runs) = (Vec::new(), Vec::new());
        for (i, c) in self.choices.into_iter().enumerate() {
            let label = c.label;
            items.push(nsh_ui::radio_group_item().value(i.to_string()).child(text(move || label())));
            runs.push(c.press);
        }
        let mut group = nsh_ui::radio_group()
            .app_class(Some(if self.column { "flex-col gap-2" } else { "flex-row flex-wrap gap-x-4 gap-y-2" }.into()))
            .value(move || active.iter().position(|a| a()).map(|i| SharedString::from(i.to_string())))
            .on_change(move |v: &SharedString| {
                if let Some(run) = v.parse::<usize>().ok().and_then(|i| runs.get(i)) {
                    run();
                }
            });
        for item in items {
            group = group.child(item);
        }
        group.into_element()
    }
}

/// A square button with an icon; `enabled` false dims it and ignores presses.
pub(crate) fn icon_button(name: &'static str, enabled: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    nsh_ui::button()
        .variant(ButtonVariant::Ghost)
        .size(Size::Lg)
        .icon_only(true)
        .disabled(move || !enabled())
        .on_press(move |_: &_| press())
        .child(icon(name, ICON))
}

/// Every `ui` control in each of its states, one row per kind (opened from Window > UI Gallery, which only shows up when
/// `CANVAS_GALLERY` is set). A control is reviewed here before a feature uses it; hover, press and keyboard focus are
/// tried on the controls themselves.
pub(crate) fn gallery() -> impl IntoElement {
    let row = |name: &'static str, items: Vec<Box<dyn Fn() -> AnyElement>>| {
        let mut r = view().flex_row().items_center().gap(px(GAP));
        for it in items {
            r = r.child(it());
        }
        view().flex_row().items_center().gap(px(PAD)).child(view().w(px(120.0)).child(text(move || name).text_color(rgb(MUTED())))).child(r)
    };
    let on = signal(true);
    let choice = signal(1usize);
    view()
        .flex_col()
        .gap(px(GAP))
        .child(row("Text button", vec![Box::new(|| chip(|| "Rest".into(), || false, || {}).into_element()), Box::new(|| chip(|| "Selected".into(), || true, || {}).into_element())]))
        .child(row(
            "Toggle",
            vec![Box::new(move || toggle_chip(|| "Off".into(), || false, || {}).into_element()), Box::new(move || toggle_chip(|| "On".into(), move || on.get(), move || on.set(!on.get())).into_element())],
        ))
        .child(row(
            "Choice",
            vec![Box::new(move || {
                let mut g = radio_row();
                for (i, l) in ["One", "Two", "Three"].into_iter().enumerate() {
                    g = g.child(radio_chip(move || l.into(), move || choice.get() == i, move || choice.set(i)));
                }
                g.into_element()
            })],
        ))
        .child(row("Icon button", vec![Box::new(|| icon_button("plus", || true, || {}).into_element()), Box::new(|| icon_button("trash", || false, || {}).into_element())]))
}
