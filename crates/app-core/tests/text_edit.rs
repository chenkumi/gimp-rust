//! 畫布上的文字編輯:插入點、選取與取代。

use app_core::text_edit::{apply_key, Caret};

fn run(text: &str, c: Caret, key: &str, shift: bool) -> (String, Caret) {
    apply_key(text, c, key, shift).unwrap()
}

#[test]
fn typing_inserts_at_the_caret_and_replaces_the_selection() {
    assert_eq!(run("abc", Caret::at(1), "X", false), ("aXbc".into(), Caret::at(2)));
    assert_eq!(run("abcd", Caret { anchor: 1, caret: 3 }, "Z", false), ("aZd".into(), Caret::at(2)));
    // A string from an input method is text too; key names are not.
    assert_eq!(run("a", Caret::at(1), "你好", false), ("a你好".into(), Caret::at(3)));
    assert_eq!(apply_key("a", Caret::at(1), "Shift", false), None);
    assert_eq!(apply_key("a", Caret::at(1), "F1", false), None);
}

#[test]
fn deleting_arrows_and_lines() {
    assert_eq!(run("abc", Caret::at(2), "Backspace", false), ("ac".into(), Caret::at(1)));
    assert_eq!(run("abc", Caret::at(1), "Delete", false), ("ac".into(), Caret::at(1)));
    assert_eq!(apply_key("abc", Caret::at(0), "Backspace", false), None, "nothing to delete");
    assert_eq!(run("abcd", Caret { anchor: 1, caret: 3 }, "Backspace", false), ("ad".into(), Caret::at(1)));
    // Shift extends from the anchor; a plain arrow collapses a selection to its edge.
    let (_, c) = run("abcd", Caret::at(1), "ArrowRight", true);
    assert_eq!(c, Caret { anchor: 1, caret: 2 });
    assert_eq!(run("abcd", Caret { anchor: 1, caret: 3 }, "ArrowLeft", false).1, Caret::at(1));
    assert_eq!(run("abcd", Caret { anchor: 1, caret: 3 }, "ArrowRight", false).1, Caret::at(3));
    // Enter splits the line; Home / End and Up / Down keep to lines.
    assert_eq!(run("ab", Caret::at(1), "Enter", false), ("a\nb".into(), Caret::at(2)));
    assert_eq!(run("ab\ncdef", Caret::at(5), "Home", false).1, Caret::at(3));
    assert_eq!(run("ab\ncdef", Caret::at(3), "End", false).1, Caret::at(7));
    assert_eq!(run("ab\ncdef", Caret::at(6), "ArrowUp", false).1, Caret::at(2), "the column is kept as far as the shorter line goes");
    assert_eq!(run("abcd\nef", Caret::at(3), "ArrowDown", false).1, Caret::at(7));
}
