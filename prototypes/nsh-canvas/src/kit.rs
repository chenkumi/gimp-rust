//! `nsh-ui` 的接口:把它的元件包成本專案的寫法(`docs/nsh-ui-migration-plan.md`)。樣式用 nsh-ui 的原始主題
//! (只有 [`apply_tokens`] 的例外),明暗跟隨 App 的色彩模式。

use super::*;
use nsh_core::element::reactive::signal;
use nsh_ui::ToggleVariant;

/// `nsh-ui` 原始樣式之外的覆寫,都是原本的淡色和面板底色只差一兩階、看不出來:切換鈕「已按下」的底色、滑桿的軌道;
/// 另外讓樹的作用中列和多選的其他圖層列同一個底色。
/// 在 App 的本體呼叫,整個 App 都在這個範圍內。
pub(super) fn apply_tokens() {
    let hex = |c: u32| format!("#{c:06x}");
    nsh_ui::provide_theme_scope(nsh_ui::ScopeTokens::new().set("toggle-pressed", hex(BTN_ON())).set("toggle-pressed-foreground", hex(ON_ACCENT())).set("slider-track", hex(BORDER())).set("tree-item-selected", hex(SELECTED())).set("tree-item-selected-foreground", hex(TEXT())));
}

/// 尺寸欄:可輸入算式與單位(`1920/2`、`2in+5mm`),`NumberInput` 做不到,所以用文字欄。單純的數字邊打邊套用,算式在
/// 按 Enter 或離開欄位時計算。`per_inch` 是欄位單位每英吋幾個。
pub(super) fn size_field(label: &'static str, per_inch: impl Fn() -> f64 + Clone + 'static, value: impl Fn() -> Option<f64> + 'static, min: f64, max: f64, set: impl Fn(f64) + Clone + 'static) -> impl IntoElement {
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
            .value(move || Some(SharedString::from(value())))
            .on_change(move |t: &String| set(t))
            .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
            .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false))),
    )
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

/// 文字欄(`nsh-ui` 的 `input`):名稱給輔助技術,有焦點時按鍵不當工具快捷鍵。呼叫處再接 `value`、`on_change` 等。
pub(super) fn field(name: impl Into<SharedString>) -> nsh_ui::InputElement {
    nsh_ui::input()
        .accessibility_label(tr(name.into()))
        .on_focus(|| global::<ChooserOpen>().set(ChooserOpen(true)))
        .on_blur(|| global::<ChooserOpen>().set(ChooserOpen(false)))
}
