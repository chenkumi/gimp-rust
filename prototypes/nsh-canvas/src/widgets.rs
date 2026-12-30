//! 共用元件:欄位、下拉選單、彈出視窗。

use super::*;

pub(super) fn model() -> Model {
    global::<ModelSig>().get().0
}

/// The standard number field (`FIELD_S` or `FIELD_L` wide; the height, padding, colours and border are `theme`'s field
/// standard, which the hex field shares). Keys typed in it are not tool shortcuts. `set` gets the typed number.
pub(super) fn number_field(width: f32, value: impl Fn() -> Option<f64> + 'static, min: Option<f64>, max: Option<f64>, set: impl Fn(f64) + 'static) -> impl IntoElement {
    named_number_field(None, width, value, min, max, set)
}

/// [`number_field`] with the name screen readers say; a visible label beside a field does not name it.
pub(super) fn named_number_field(name: Option<SharedString>, width: f32, value: impl Fn() -> Option<f64> + 'static, min: Option<f64>, max: Option<f64>, set: impl Fn(f64) + 'static) -> impl IntoElement {
    named_number_field_h(name, width, FIELD_H, value, min, max, set)
}

pub(super) fn named_number_field_h(name: Option<SharedString>, width: f32, height: f32, value: impl Fn() -> Option<f64> + 'static, min: Option<f64>, max: Option<f64>, set: impl Fn(f64) + 'static) -> impl IntoElement {
    number_input()
        .accessibility_label(name)
        .value(value)
        .min(min)
        .max(max)
        .input_style(move |s| s.w(px(width)).h(px(height)).px_2().rounded(px(RADIUS)).text_color(rgb(TEXT())).bg(rgb(BTN())).border_1().border_color(rgb(BORDER())))
        .on_change(move |v: &Option<f64>| {
            if let Some(v) = *v {
                set(v);
            }
        })
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
}

/// 尺寸欄位:可輸入算式與單位(`1920/2`、`2in+5mm`)。單純的數字邊打邊套用,算式在按 Enter 或離開欄位時計算。
/// `per_inch` 是欄位單位每英吋幾個。
pub(super) fn size_field(label: &'static str, per_inch: impl Fn() -> f64 + Clone + 'static, value: impl Fn() -> Option<f64> + 'static, min: f64, max: f64, set: impl Fn(f64) + Clone + 'static) -> impl IntoElement {
    let draft = nsh_core::element::reactive::signal(None::<String>);
    let commit = {
        let (per_inch, set) = (per_inch.clone(), set.clone());
        move || {
            if let Some(text) = draft.get_untracked() {
                if let Some(v) = app_core::size_entry::evaluate(&text, per_inch(), session().model().resolution.x) {
                    set(v.clamp(min, max));
                }
                draft.set(None);
            }
        }
    };
    let submit = commit.clone();
    nsh_core::element::input()
        .label(label)
        .value(move || draft.get().unwrap_or_else(|| value().map_or_else(String::new, |v| v.to_string())))
        .on_change(move |t: &str| {
            draft.set(Some(t.to_owned()));
            if let Ok(v) = t.trim().parse::<f64>()
                && (min..=max).contains(&v) {
                    set(v);
                }
        })
        .on_submit(move |_: &str| submit())
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(move || {
            commit();
            global::<ChooserOpen>().set(ChooserOpen(false));
        })
        .w(px(FIELD_L))
        .h(px(FIELD_H))
        .px_2()
        .rounded(px(RADIUS))
        .bg(rgb(BTN()))
        .border_1()
        .border_color(rgb(BORDER()))
        .text_color(rgb(TEXT()))
}

/// 像素欄位的 `per_inch`:影像的解析度(沒有影像時 300)。
pub(super) fn image_ppi() -> f64 {
    if no_document() { 300.0 } else { model().resolution.x }
}

/// A label, a slider and a number field with the same value: `value` and `set` are in the field's unit.
pub(super) fn value_field(
    label: &'static str,
    unit: &'static str,
    value: impl Fn() -> f64 + Clone + 'static,
    range: (f64, f64),
    slider_max: f64,
    set: impl Fn(f64) + Clone + 'static,
) -> impl IntoElement {
    value_field_step(label, unit, value, range, slider_max, 1.0, set)
}

/// [`value_field`] whose slider moves in `step`s (a gamma needs finer ones than whole numbers).
pub(super) fn value_field_step(
    label: &'static str,
    unit: &'static str,
    value: impl Fn() -> f64 + Clone + 'static,
    range: (f64, f64),
    slider_max: f64,
    step: f64,
    set: impl Fn(f64) + Clone + 'static,
) -> impl IntoElement {
    let (shown, on_slider) = (value.clone(), value);
    let (set_field, set_slider) = (set.clone(), set);
    let label_name = label.to_owned();
    let mut row = view().flex_row().items_center().gap(px(GAP));
    if !label.is_empty() {
        row = row.child(view().w(px(96.0)).child(text(move || label).text_color(rgb(MUTED()))));
    }
    row.child(
            slider()
                .accessibility_label(if label_name.is_empty() { "Alpha".to_owned() } else { label_name })
                .min(range.0)
                .max(slider_max)
                .step(step)
                .value(move || Some(SliderValue::Single(on_slider().min(slider_max))))
                // 有些設定直接在介面執行緒上重算(圖層或濾鏡的不透明度):逐一套用會排隊,只套用最新的值。
                .on_change(move |v: &SliderValue| {
                    let (set, to) = (set_slider.clone(), v.start());
                    latest_move(move || set(to));
                })
                .flex_1()
                .mx(px(6.0))
                .h(px(16.0))
                .justify_center()
                .track_style(|s| s.h(px(4.0)).rounded(px(2.0)).bg(rgb(BORDER())))
                .range_style(|s| s.bg(rgb(BTN_ON())))
                .thumb_style(|s| s.size(px(12.0)).rounded(px(6.0)).bg(rgb(ON_ACCENT()))),
        )
        .child(
            named_number_field((!label.is_empty()).then(|| label.into()), FIELD_S, move || Some(shown()), Some(range.0), Some(range.1), set_field),
        )
        .child(view().w(px(16.0)).child(text(move || unit).text_color(rgb(MUTED()))))
}

/// One row of a menu.
#[derive(Clone)]
pub(super) enum Entry {
    Item(String, Rc<dyn Fn()>),
    /// An item with a check mark in front while `checked` holds.
    Check(String, Rc<dyn Fn() -> bool>, Rc<dyn Fn()>),
    Sep,
    /// The entry works on a document: dimmed and inert while there is none.
    NeedsDoc(Box<Entry>),
    /// A number: label, current value, setter, range.
    Field(&'static str, Rc<dyn Fn() -> f64>, Rc<dyn Fn(f64)>, (f64, f64)),
    /// A group of entries that cascades beside its row.
    Sub(String, Vec<Entry>),
}

pub(super) fn entry(label: &str, run: impl Fn() + 'static) -> Entry {
    Entry::Item(label.to_owned(), Rc::new(run))
}

/// Marks every entry of a menu (or part of one) as working on a document.
pub(super) fn needs_doc(entries: Vec<Entry>) -> Vec<Entry> {
    entries.into_iter().map(|e| if matches!(e, Entry::Sep) { e } else { Entry::NeedsDoc(Box::new(e)) }).collect()
}

pub(super) fn check_entry(label: &str, checked: impl Fn() -> bool + 'static, run: impl Fn() + 'static) -> Entry {
    Entry::Check(label.to_owned(), Rc::new(checked), Rc::new(run))
}

pub(super) fn intent_entry(label: &str, intent: Intent) -> Entry {
    entry(label, move || dispatch(intent.clone()))
}

/// The active layer, if any.
pub(super) fn active_layer() -> Option<LayerRow> {
    model().layers.into_iter().find(|l| l.active)
}

/// `trigger` opens a popup holding `content`; `open` lets the content close it.
pub(super) fn popup(name: &'static str, open: Signal<bool>, trigger: impl IntoElement + 'static, content: impl IntoElement + 'static) -> impl IntoElement {
    popover()
        .accessibility_label(name)
        .open(move || Some(open.get()))
        .on_open_change(move |e: &nsh_base::PopoverEvent| {
            if let nsh_base::PopoverEvent::OpenChange(now, _) = e {
                open.set(*now);
            }
        })
        .popup_style(|s| s.bg(rgb(PANEL())).p(px(MENU_PAD)).border_1().border_color(rgb(BORDER())))
        .trigger(trigger)
        .child(content)
}

/// A menu: its `trigger` opens a list of `entries`, choosing one runs it and closes the menu; `open` is a signal the caller
/// can also set.
pub(super) fn dropdown_with(open: Signal<bool>, trigger: impl IntoElement + 'static, entries: Vec<Entry>) -> impl IntoElement {
    let mut list = view().flex_col().min_w(px(200.0));
    for e in entries {
        let (e, gated) = match e {
            Entry::NeedsDoc(inner) => (*inner, true),
            e => (e, false),
        };
        let usable = move || !gated || !no_document();
        let color = move || rgb(if usable() { TEXT() } else { MUTED() });
        list = match e {
            Entry::Item(label, run) => {
                let row = move |hover: bool| {
                    let (label, run) = (label.clone(), run.clone());
                    let b = button().flex_row().px(px(MENU_ITEM_PX)).py(px(MENU_ITEM_PY)).on_press(move || {
                        if usable() {
                            run();
                            open.set(false);
                        }
                    });
                    let b = if hover { b.hover(|s| s.bg(rgb(HOVER()))) } else { b };
                    b.child(text(move || label.clone()).text_color(color))
                };
                let row = Rc::new(row);
                let row2 = row.clone();
                list.child(when(usable, move || row(true))).child(when(move || !usable(), move || row2(false)))
            }
            Entry::Check(label, checked, run) => {
                let row = move |hover: bool| {
                    let (label, checked, run) = (label.clone(), checked.clone(), run.clone());
                    let b = button().flex_row().items_center().gap(px(GAP)).px(px(MENU_ITEM_PX)).py(px(MENU_ITEM_PY)).on_press(move || {
                        if usable() {
                            run();
                            open.set(false);
                        }
                    });
                    let b = if hover { b.hover(|s| s.bg(rgb(HOVER()))) } else { b };
                    b.child(view().w(px(14.0)).h(px(14.0)).text_color(color).child(when(move || checked(), || icon("check", 14.0))))
                        .child(text(move || label.clone()).text_color(color))
                };
                let row = Rc::new(row);
                let row2 = row.clone();
                list.child(when(usable, move || row(true))).child(when(move || !usable(), move || row2(false)))
            }
            Entry::Sep => list.child(view().py(px(4.0)).child(view().h(px(1.0)).bg(rgb(BORDER())))),
            Entry::Field(label, get, set, range) => list.child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(GAP))
                    .px(px(MENU_ITEM_PX))
                    .py(px(4.0))
                    .child(text(move || label).text_color(rgb(MUTED())))
                    // Without a document there is nothing to edit: an empty slot keeps the row's width.
                    .child(when(move || !usable(), || view().w(px(FIELD_L)).h(px(FIELD_H))))
                    .child(when(usable, move || number_field(FIELD_L, { let get = get.clone(); move || Some(get()) }, Some(range.0), Some(range.1), { let set = set.clone(); move |v| set(v) }))),
            ),
            Entry::NeedsDoc(_) | Entry::Sub(..) => list,
        };
    }
    popup("Tools in group", open, trigger, list)
}

/// The menu bar's drop-down on NSH's own `Menu`: the same `entries`, but the popup, rows, check marks, keyboard and
/// accessibility roles are the component's (rows are styled through the app's `theme`). Pilot; other drop-downs still use
/// [`dropdown_with`].
pub(super) fn native_dropdown(trigger: impl IntoElement + 'static, entries: Vec<Entry>) -> impl IntoElement {
    nsh_base::menu()
        .popup_style(|s| s.bg(rgb(PANEL())).p(px(MENU_PAD)).border_1().border_color(rgb(BORDER())).min_w(px(200.0)))
        .trigger(trigger)
        .child(menu_rows(entries))
}

/// The rows of a menu or of one of its submenus.
pub(super) fn menu_rows(entries: Vec<Entry>) -> Vec<AnyElement> {
    macro_rules! row {
        ($item:expr) => {
            $item.flex_row().items_center().gap(px(GAP)).px(px(MENU_ITEM_PX)).py(px(MENU_ITEM_PY)).hover(|s| s.bg(rgb(HOVER())))
        };
    }
    entries
        .into_iter()
        .filter_map(|e| {
            let (e, gated) = match e {
                Entry::NeedsDoc(inner) => (*inner, true),
                e => (e, false),
            };
            let off = move || gated && no_document();
            let color = move || rgb(if off() { MUTED() } else { TEXT() });
            Some(match e {
                Entry::Item(label, run) => {
                    row!(nsh_base::menu_item().disabled(off)).on_select(move || run()).child(text(move || label.clone()).text_color(color)).into_element()
                }
                Entry::Check(label, checked, run) => row!(nsh_base::menu_item().disabled(off).checked({
                    let checked = checked.clone();
                    move || Some(checked())
                }))
                .on_select(move || run())
                .child(view().w(px(14.0)).h(px(14.0)).text_color(color).child(when(move || checked(), || icon("check", 14.0))))
                .child(text(move || label.clone()).text_color(color))
                .into_element(),
                Entry::Sep => nsh_base::menu_separator().my(px(4.0)).h(px(1.0)).bg(rgb(BORDER())).into_element(),
                Entry::Field(label, get, set, range) => {
                    // Not a menu item: a number field needs the keys a menu item would take for itself.
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(GAP))
                        .px(px(MENU_ITEM_PX))
                        .py(px(4.0))
                        .child(text(move || label).text_color(rgb(MUTED())))
                        .child(number_field(FIELD_L, { let get = get.clone(); move || Some(get()) }, Some(range.0), Some(range.1), move |v| set(v)))
                        .into_element()
                }
                Entry::Sub(label, entries) => {
                    // A document menu's submenu works on a document too.
                    let entries = if gated { needs_doc(entries) } else { entries };
                    let trigger = |chevron: &'static str| {
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(GAP))
                            .px(px(MENU_ITEM_PX))
                            .py(px(6.0))
                            .hover(|s| s.bg(rgb(HOVER())))
                            .child(text(label.clone()).text_color(color))
                            .child(view().text_color(color).child(icon(chevron, 14.0)))
                    };
                    nsh_base::submenu().disabled(off).trigger(trigger("chevron-right")).back(trigger("chevron-right")).child(menu_rows(entries)).into_element()
                }
                Entry::NeedsDoc(_) => return None,
            })
        })
        .collect()
}

/// A form drop-down on NSH's `select` (a combobox for screen readers: typeahead, Up/Down, Return, Escape). `entries` are
/// the same `Entry` items as [`dropdown_with`]'s; only items count here. The value stays unset (controlled, none) because the
/// current choice lives in the caller's draft, so every choice is a change and runs its closure, the chosen row included.
pub(super) fn native_select(name: &'static str, trigger: impl IntoElement + 'static, entries: Vec<Entry>) -> impl IntoElement {
    let mut items = Vec::new();
    let mut runs: Vec<Rc<dyn Fn()>> = Vec::new();
    for e in entries {
        if let Entry::Item(label, run) = e {
            items.push(nsh_base::SelectItem::new(runs.len().to_string(), tr(&label)));
            runs.push(run);
        }
    }
    nsh_base::select()
        .accessibility_label(name)
        .items(items)
        .value(None::<SharedString>)
        .popup_style(|s| s.bg(rgb(PANEL())).p(px(MENU_PAD)).border_1().border_color(rgb(BORDER())).min_w(px(200.0)))
        .item_class(format!("px-3 py-1.5 focus:bg-[#{:06x}]", HOVER()))
        .item_style(|s| s.text_color(rgb(TEXT())))
        .on_change(move |v: &Option<SharedString>| {
            if let Some(run) = v.as_deref().and_then(|i| i.parse::<usize>().ok()).and_then(|i| runs.get(i)) {
                run();
            }
        })
        .trigger(trigger)
}

/// The group the active tool belongs to shows its own way to pick a variant: the tools of the group, or the brush.
pub(super) fn tool_switcher(labels: Rc<HashMap<String, String>>) -> impl IntoElement {
    let mut row = view().flex_row().items_center();
    // 組數最多是工具數;超出目前組數的格子永遠不會顯示。
    for g in 0..default_toolbox().len() {
        let labels = labels.clone();
        row = row.child(when(move || active_group() == Some(g), move || switcher_for(g, labels.clone())));
    }
    row
}

pub(super) fn switcher_for(g: usize, labels: Rc<HashMap<String, String>>) -> impl IntoElement {
    let tools = tool_groups()[g].clone();

    let label_of = {
        let labels = labels.clone();
        move || model().tool_id.as_ref().and_then(|t| labels.get(&t.0).cloned()).unwrap_or_default()
    };
    let slot = |label: Box<dyn Fn() -> String>| {
        view().flex_row().items_center().gap(px(GAP)).h(px(PANEL_H)).text_color(rgb(TEXT())).child(text(move || label()).text_color(rgb(TEXT())))
    };
    let holder = view().flex_row().items_center();
    if tools.len() > 1 {
        let entries = tools
            .iter()
            .map(|id| {
                let id = *id;
                entry(labels.get(id).map_or(id, String::as_str), move || set_tool(&ToolId::new(id)))
            })
            .collect();
        holder.child(native_select("Tool in group", slot(Box::new(label_of)).child(icon("chevron", 16.0)), entries))
    } else {
        holder.child(slot(Box::new(label_of)))
    }
}
