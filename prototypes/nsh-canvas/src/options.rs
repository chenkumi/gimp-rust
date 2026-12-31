//! 需要參數的選單功能:選單裡只有一列「名稱…」,參數與執行鈕在這個對話框。

use super::*;

/// The dialog that is open: its title and what it shows.
#[derive(Clone, Default)]
pub(super) struct OptionsAsk(Option<(&'static str, Rc<Vec<Entry>>)>);

impl PartialEq for OptionsAsk {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.0 == b.0 && Rc::ptr_eq(&a.1, &b.1),
            (a, b) => a.is_none() && b.is_none(),
        }
    }
}

/// A menu row "`title`…" that opens `entries` as a dialog: a `Field` is a number, a `Sub` of checks a choice, another
/// `Sub` a headed group, a `Check` a switch and an `Item` a button. A last `Item` runs and closes the dialog; without one
/// the values apply as they are typed and the dialog only closes.
pub(super) fn options(title: &str, entries: Vec<Entry>) -> Entry {
    let title = intern(title);
    let entries = Rc::new(entries);
    Entry::Item(format!("{title}…"), Rc::new(move || global::<OptionsAsk>().set(OptionsAsk(Some((title, entries.clone()))))))
}

/// The choices of a `Sub` that only holds checks (and separators).
fn choices(entries: &[Entry]) -> Option<Vec<(String, Rc<dyn Fn() -> bool>, Rc<dyn Fn()>)>> {
    let mut all = vec![];
    for e in entries {
        match e {
            Entry::Check(label, checked, run) => all.push((label.clone(), checked.clone(), run.clone())),
            Entry::Sep => {}
            Entry::NeedsDoc(inner) => all.extend(choices(std::slice::from_ref(inner))?),
            _ => return None,
        }
    }
    (!all.is_empty()).then_some(all)
}

fn choice(title: String, all: Vec<(String, Rc<dyn Fn() -> bool>, Rc<dyn Fn()>)>) -> View {
    let title = intern(&title);
    // A few short names are laid out as buttons; longer lists become a drop-down.
    if all.len() <= 3 {
        let mut row = radio_row();
        for (label, checked, run) in all {
            row = row.child(radio_chip(move || label.clone(), move || checked(), move || run()));
        }
        return view().flex_col().gap(px(GAP)).child(text(move || title).text_color(rgb(MUTED()))).child(row);
    }
    let current: Vec<(String, Rc<dyn Fn() -> bool>)> = all.iter().map(|c| (c.0.clone(), c.1.clone())).collect();
    let entries = all.into_iter().map(|(label, _, run)| Entry::Item(label, run)).collect();
    view().child(panel::dropdown_row(title, move || current.iter().find(|c| c.1()).map_or_else(String::new, |c| c.0.clone()), entries))
}

/// Everything but the footer.
fn body(entries: &[Entry]) -> View {
    let mut column = view().flex_col().gap(px(GAP));
    for e in entries {
        column = match e.clone() {
            Entry::NeedsDoc(inner) => column.child(body(std::slice::from_ref(&*inner))),
            Entry::Field(label, get, set, range) => column.child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(GAP))
                    .child(text(move || label).text_color(rgb(MUTED())))
                    .child(named_number_field(Some(label.into()), FIELD_L, move || Some(get()), Some(range.0), Some(range.1), move |v| set(v))),
            ),
            Entry::Sub(label, inner) => match choices(&inner) {
                Some(all) => column.child(choice(label, all)),
                None => column.child(text(move || label.clone()).text_color(rgb(TEXT())).font_weight(FontWeight::SEMIBOLD)).child(body(&inner)),
            },
            Entry::Check(label, checked, run) => column.child(check_box(move || label.clone(), move || checked(), move || run())),
            Entry::Item(label, run) => column.child(view().flex_row().child(chip(move || label.clone(), || false, move || run()))),
            Entry::Sep => column,
        };
    }
    column
}

pub(super) fn options_dialog() -> impl IntoElement {
    let close = || global::<OptionsAsk>().set(OptionsAsk(None));
    // Built once per opening, so typing in a field keeps its focus.
    let shown = || Some(global::<OptionsAsk>().get()).filter(|a| a.0.is_some()).into_iter().collect::<Vec<_>>();
    let form = move |item: ReadSignal<OptionsAsk>, _: ReadSignal<usize>| {
        let Some((title, entries)) = item.get_untracked().0 else { return view() };
        let (rows, action) = match entries.last() {
            Some(Entry::Item(label, run)) => (&entries[..entries.len() - 1], Some((label.clone(), run.clone()))),
            _ => (&entries[..], None),
        };
        let footer = match action {
            Some((label, run)) => dialog_buttons(close, move || label.clone(), move || {
                close();
                run();
            }),
            None => button_row().child(chip(|| "Close".into(), || false, close)),
        };
        view()
            .flex_col()
            .gap(px(GAP))
            .child(heading(move || title.to_owned()))
            .child(scroll().max_h(px(DIALOG_BODY_MAX)).child(body(rows)))
            .child(footer)
    };
    let content = panel().min_w(px(DIALOG_W)).child(each(shown, |a: &OptionsAsk| a.0.as_ref().map_or(0, |a| Rc::as_ptr(&a.1) as usize), form));
    overlay(|| global::<OptionsAsk>().get().0.is_some(), "Options", close, content)
}
