//! `nsh-ui` 的接口:把它的元件包成本專案的寫法(`docs/nsh-ui-migration-plan.md`)。樣式用 nsh-ui 的原始主題,
//! 明暗跟隨 App 的色彩模式。目前只有 File > New 使用。

use super::*;
use nsh_core::element::reactive::signal;
use nsh_ui::{ButtonVariant, SelectItem, ToggleVariant};

/// 下拉選單。`entries` 沿用原本的 [`Entry::Item`] 清單;`current` 是目前值的名稱,清單裡沒有它(例如選了檔案)時
/// 顯示在佔位文字的位置。
pub(super) fn select(name: &'static str, width: f32, current: impl Fn() -> String + Clone + 'static, entries: Vec<Entry>) -> impl IntoElement {
    let (mut labels, mut runs): (Vec<String>, Vec<Rc<dyn Fn()>>) = (Vec::new(), Vec::new());
    for e in entries {
        if let Entry::Item(label, run) = e {
            labels.push(label);
            runs.push(run);
        }
    }
    let items: Vec<SelectItem> = labels.iter().enumerate().map(|(i, l)| SelectItem::new(i.to_string(), tr(l))).collect();
    let shown = current.clone();
    nsh_ui::select()
        .app_class(Some(format!("w-[{width}px]").into()))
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

/// 數值欄(含加減鈕)。輸入中停用單鍵快捷鍵(`ChooserOpen`)。
pub(super) fn number(name: &'static str, width: f32, value: impl Fn() -> Option<f64> + 'static, min: f64, max: f64, set: impl Fn(f64) + 'static) -> impl IntoElement {
    nsh_ui::number_input()
        .app_class(Some(format!("w-[{width}px]").into()))
        .accessibility_label(tr(name))
        .value(value)
        .min(min)
        .max(max)
        .on_change(move |v: &Option<f64>| {
            if let Some(v) = v {
                set(*v);
            }
        })
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
}

/// 尺寸欄:可輸入算式(`50%`、`2in+3`),`NumberInput` 做不到,所以用文字欄。行為同 `size_field`;
/// 表單控制項階段換掉 `size_field` 後,兩者合一。
pub(super) fn size(label: &'static str, per_inch: impl Fn() -> f64 + Clone + 'static, value: impl Fn() -> Option<f64> + 'static, min: f64, max: f64, set: impl Fn(f64) + Clone + 'static) -> impl IntoElement {
    let draft = signal(None::<String>);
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
    nsh_ui::input()
        .app_class(Some(format!("w-[{FIELD_L}px]").into()))
        .accessibility_label(tr(label))
        .value(move || Some(SharedString::from(draft.get().unwrap_or_else(|| value().map_or_else(String::new, |v| v.to_string())))))
        .on_change(move |t: &String| {
            draft.set(Some(t.clone()));
            if let Ok(v) = t.trim().parse::<f64>()
                && (min..=max).contains(&v)
            {
                set(v);
            }
        })
        .on_submit(move |_: &String| submit())
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(move || {
            commit();
            global::<ChooserOpen>().set(ChooserOpen(false));
        })
}

/// 一行文字欄,占滿剩下的寬度。
pub(super) fn line(label: &'static str, value: impl Fn() -> String + 'static, set: impl Fn(&str) + 'static) -> impl IntoElement {
    view().flex_1().child(
        nsh_ui::input()
            .accessibility_label(tr(label))
            .input_test_id(label)
            .value(move || Some(SharedString::from(value())))
            .on_change(move |t: &String| set(t))
            .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
            .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false))),
    )
}

pub(super) fn checkbox(label: &'static str, checked: impl Fn() -> bool + 'static, press: impl Fn() + 'static) -> impl IntoElement {
    nsh_ui::checkbox().checked(checked).on_change(move |_: &bool| press()).child(text(move || label))
}

/// 相連的按鈕組,單選。`chosen` 回傳目前選中的索引(可以沒有)。
pub(super) fn segmented(name: &'static str, labels: [&'static str; 2], chosen: impl Fn() -> Option<usize> + 'static, choose: impl Fn(usize) + 'static) -> impl IntoElement {
    let mut group = nsh_ui::toggle_group()
        .variant(ToggleVariant::Outline)
        .accessibility_label(tr(name))
        .value(move || Some(chosen().map(|i| SharedString::from(i.to_string())).into_iter().collect::<Vec<_>>()))
        .on_change(move |v: &Vec<SharedString>| {
            if let Some(i) = v.first().and_then(|i| i.parse().ok()) {
                choose(i);
            }
        });
    for (i, label) in labels.into_iter().enumerate() {
        group = group.child(nsh_ui::toggle_group_item().value(i.to_string()).child(text(move || label)));
    }
    group
}

/// 對話框底部:取消與主要動作。
pub(super) fn dialog_buttons(cancel: impl Fn() + 'static, confirm: impl Fn() -> String + 'static, action: impl Fn() + 'static) -> View {
    button_row()
        .child(nsh_ui::button().variant(ButtonVariant::Outline).on_press(move |_: &_| cancel()).child(text(|| "Cancel")))
        .child(nsh_ui::button().on_press(move |_: &_| action()).child(text(move || confirm())))
}
