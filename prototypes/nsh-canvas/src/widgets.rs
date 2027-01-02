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

/// `width` is the room for the digits; `nsh-ui`'s − and + buttons come on top of it.
pub(super) fn named_number_field_h(name: Option<SharedString>, width: f32, height: f32, value: impl Fn() -> Option<f64> + 'static, min: Option<f64>, max: Option<f64>, set: impl Fn(f64) + 'static) -> impl IntoElement {
    let size = if height < FIELD_H { nsh_ui::Size::Sm } else { nsh_ui::Size::Md };
    nsh_ui::number_input()
        .size(size)
        .app_class(Some(format!("w-[{}px]", width + 2.0 * height).into()))
        .accessibility_label(name)
        .value(value)
        .min(min)
        .max(max)
        .on_change(move |v: &Option<f64>| {
            if let Some(v) = *v {
                set(v);
            }
        })
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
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
            nsh_ui::slider()
                .accessibility_label(if label_name.is_empty() { "Alpha".to_owned() } else { label_name })
                .min(range.0)
                .max(slider_max)
                .step(step)
                .value(move || Some(nsh_ui::SliderValue::Single(on_slider().min(slider_max))))
                // 有些設定直接在介面執行緒上重算(圖層或濾鏡的不透明度):逐一套用會排隊,只套用最新的值。
                .on_change(move |v: &nsh_ui::SliderValue| {
                    let (set, to) = (set_slider.clone(), v.start());
                    latest_move(move || set(to));
                })
                .app_class(Some("flex-1 min-w-0 mx-1.5".into()))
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
    // 元件的面板沒有 `label` 屬性,名稱掛在內容上。
    nsh_ui::popover()
        .open(move || Some(open.get()))
        .on_open_change(move |e: &nsh_ui::PopoverEvent| {
            if let nsh_ui::PopoverEvent::OpenChange(now, _) = e {
                open.set(*now);
            }
        })
        .style(|s| s.w(Length::Auto).p(px(MENU_PAD)))
        .trigger(trigger)
        .child(view().label(tr(name)).child(content))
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
        list = match e {
            Entry::Item(label, run) => list.child(
                menu_button(usable, move || {
                    run();
                    open.set(false);
                })
                .child(text(move || label.clone())),
            ),
            Entry::Check(label, checked, run) => list.child(
                menu_button(usable, move || {
                    run();
                    open.set(false);
                })
                .child(view().w(px(14.0)).h(px(14.0)).child(when(move || checked(), || icon("check", 14.0))))
                .child(text(move || label.clone())),
            ),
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
    nsh_ui::dropdown_menu()
        .content_style(|s| s.min_w(px(MENU_MIN_W)))
        .trigger(trigger)
        .children(menu_rows(entries))
}

/// The rows of a menu or of one of its submenus (`nsh-ui`'s menu items).
pub(super) fn menu_rows(entries: Vec<Entry>) -> Vec<AnyElement> {
    entries
        .into_iter()
        .filter_map(|e| {
            let (e, gated) = match e {
                Entry::NeedsDoc(inner) => (*inner, true),
                e => (e, false),
            };
            let off = move || gated && no_document();
            Some(match e {
                Entry::Item(label, run) => nsh_ui::dropdown_menu_item().disabled(off).on_select(move || run()).child(text(move || label.clone())).into_element(),
                Entry::Check(label, checked, run) => nsh_ui::dropdown_menu_checkbox_item()
                    .disabled(off)
                    .checked(move || checked())
                    .on_change(move |_: &bool| run())
                    .child(text(move || label.clone()))
                    .into_element(),
                Entry::Sep => nsh_ui::dropdown_menu_separator().into_element(),
                // Numbers belong to a dialog (`options`), never to the menu bar.
                Entry::Field(..) => return None,
                Entry::Sub(label, entries) => {
                    // A document menu's submenu works on a document too.
                    let entries = if gated { needs_doc(entries) } else { entries };
                    nsh_ui::dropdown_menu_sub()
                        .disabled(off)
                        .trigger(nsh_ui::dropdown_menu_sub_trigger().child(text(move || label.clone())))
                        .children(menu_rows(entries))
                        .into_element()
                }
                Entry::NeedsDoc(_) => return None,
            })
        })
        .collect()
}

/// A form drop-down (`nsh-ui`'s `select`). `entries` are the same [`Entry`] items as [`dropdown_with`]'s; only items
/// count here. `current` names the present choice; when no item has that name (a file was picked), it shows as the
/// placeholder.
pub(super) fn native_select(name: &'static str, width: SelectWidth, current: impl Fn() -> String + Clone + 'static, entries: Vec<Entry>) -> impl IntoElement {
    let (mut labels, mut runs): (Vec<String>, Vec<Rc<dyn Fn()>>) = (Vec::new(), Vec::new());
    for e in entries {
        if let Entry::Item(label, run) = e {
            labels.push(label);
            runs.push(run);
        }
    }
    let items: Vec<nsh_ui::SelectItem> = labels.iter().enumerate().map(|(i, l)| nsh_ui::SelectItem::new(i.to_string(), tr(l))).collect();
    let shown = current.clone();
    let (size, class) = match width {
        SelectWidth::Dialog(w) => (nsh_ui::Size::Md, format!("w-[{w}px]")),
        SelectWidth::Panel(w) => (nsh_ui::Size::Sm, format!("w-[{w}px]")),
        SelectWidth::Fill => (nsh_ui::Size::Sm, "w-full".to_owned()),
    };
    nsh_ui::select()
        .size(size)
        .app_class(Some(class.into()))
        .accessibility_label(tr(name))
        .items(items)
        .value(move || {
            let now = current();
            labels.iter().position(|l| *l == now).map(|i| SharedString::from(i.to_string()))
        })
        .placeholder(move || Some(SharedString::from(tr(shown()))))
        .on_change(move |v: &Option<SharedString>| {
            if let Some(run) = v.as_deref().and_then(|i| i.parse::<usize>().ok()).and_then(|i| runs.get(i)) {
                run();
            }
        })
}

/// [`native_select`] 的寬度:對話框(高 32)、面板固定寬(高 28)、面板裡占滿一行。
#[derive(Clone, Copy)]
pub(super) enum SelectWidth {
    Dialog(f32),
    Panel(f32),
    Fill,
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
        holder.child(native_select("Tool in group", SelectWidth::Panel(160.0), label_of, entries))
    } else {
        holder.child(slot(Box::new(label_of)))
    }
}

/// [`dropdown_with`] 的一列:靠左的 ghost 按鈕。
fn menu_button(usable: impl Fn() -> bool + Clone + 'static, press: impl Fn() + 'static) -> nsh_ui::ButtonElement {
    nsh_ui::button()
        .variant(nsh_ui::ButtonVariant::Ghost)
        .size(nsh_ui::Size::Sm)
        .app_class(Some("w-full justify-start".into()))
        .disabled(move || !usable())
        .on_press(move |_: &_| press())
}
