//! 畫布上的文字編輯:插入點與選取範圍(字元位置,從 0 算)套用一個按鍵後的結果。
//!
//! 對應 GIMP 的 `GimpTextEditor` / `GimpTextTool` 鍵盤操作(GtkTextBuffer 的標準行為)。未對齊:沒有剪貼簿、復原
//! (整串文字的修改走一般的 Undo)、依視覺行的上下移動(這裡依字元欄位)、字詞跳躍。

/// 編輯狀態:`anchor` 是選取的起點,`caret` 是插入點;兩者相同 = 沒有選取。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Caret {
    pub anchor: usize,
    pub caret: usize,
}

impl Caret {
    pub fn at(i: usize) -> Self {
        Self { anchor: i, caret: i }
    }
    pub fn range(&self) -> (usize, usize) {
        (self.anchor.min(self.caret), self.anchor.max(self.caret))
    }
}

/// 套用 `key`(DOM 的 `key` 名稱或輸入的文字)。回傳新的文字與插入點;按鍵與編輯無關時是 `None`。
pub fn apply_key(text: &str, state: Caret, key: &str, shift: bool) -> Option<(String, Caret)> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let state = Caret { anchor: state.anchor.min(n), caret: state.caret.min(n) };
    let (lo, hi) = state.range();
    let line_start = |i: usize| chars[..i].iter().rposition(|c| *c == '\n').map_or(0, |p| p + 1);
    let line_end = |i: usize| chars[i..].iter().position(|c| *c == '\n').map_or(n, |p| i + p);
    let replace = |with: &str| {
        let mut out: String = chars[..lo].iter().collect();
        out.push_str(with);
        out.extend(&chars[hi..]);
        (out, Caret::at(lo + with.chars().count()))
    };
    let go = |to: usize| Some((text.to_owned(), if shift { Caret { anchor: state.anchor, caret: to } } else { Caret::at(to) }));
    match key {
        // `GTK_MOVEMENT_WORDS` / `GTK_DELETE_WORD_ENDS`(`gimptexttool-editor.c`):往左到字首,往右到字尾。
        "Ctrl+ArrowLeft" => go(word_start_before(&chars, state.caret)),
        "Ctrl+ArrowRight" => go(word_end_after(&chars, state.caret)),
        "Ctrl+Backspace" | "Ctrl+Delete" if lo != hi => Some(replace("")),
        "Ctrl+Backspace" if lo > 0 => {
            let from = word_start_before(&chars, lo);
            Some((chars[..from].iter().chain(&chars[lo..]).collect(), Caret::at(from)))
        }
        "Ctrl+Delete" if hi < n => {
            let to = word_end_after(&chars, lo);
            Some((chars[..lo].iter().chain(&chars[to..]).collect(), Caret::at(lo)))
        }
        "ArrowLeft" if !shift && lo != hi => go(lo),
        "ArrowRight" if !shift && lo != hi => go(hi),
        "ArrowLeft" => go(state.caret.saturating_sub(1)),
        "ArrowRight" => go((state.caret + 1).min(n)),
        "Home" => go(line_start(state.caret)),
        "End" => go(line_end(state.caret)),
        "ArrowUp" | "ArrowDown" => {
            let start = line_start(state.caret);
            let col = state.caret - start;
            if key == "ArrowUp" {
                if start == 0 {
                    return go(0);
                }
                let prev = line_start(start - 1);
                go(prev + col.min(start - 1 - prev))
            } else {
                let end = line_end(state.caret);
                if end >= n {
                    return go(n);
                }
                let next = end + 1;
                go(next + col.min(line_end(next) - next))
            }
        }
        "Backspace" if lo != hi => Some(replace("")),
        "Backspace" if lo > 0 => {
            let mut out: String = chars[..lo - 1].iter().collect();
            out.extend(&chars[lo..]);
            Some((out, Caret::at(lo - 1)))
        }
        "Delete" if lo != hi => Some(replace("")),
        "Delete" if hi < n => {
            let mut out: String = chars[..lo].iter().collect();
            out.extend(&chars[lo + 1..]);
            Some((out, Caret::at(lo)))
        }
        "Enter" => Some(replace("\n")),
        // 一個字元,或一串非 ASCII 字(輸入法送出的字)是要輸入的文字;其他(如 `Shift`、`F1`)是按鍵名稱。
        k if !k.is_empty() && !k.chars().any(char::is_control) && (k.chars().count() == 1 || !k.is_ascii()) => Some(replace(k)),
        _ => None,
    }
}

/// 字的成員;中日韓的表意文字一個字就是一個詞(Pango 的斷詞)。
fn in_word(c: char) -> bool {
    c.is_alphanumeric()
}

fn ideograph(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF)
}

fn word_start_before(chars: &[char], mut i: usize) -> usize {
    while i > 0 && !in_word(chars[i - 1]) {
        i -= 1;
    }
    if i > 0 && ideograph(chars[i - 1]) {
        return i - 1;
    }
    while i > 0 && in_word(chars[i - 1]) && !ideograph(chars[i - 1]) {
        i -= 1;
    }
    i
}

fn word_end_after(chars: &[char], mut i: usize) -> usize {
    let n = chars.len();
    while i < n && !in_word(chars[i]) {
        i += 1;
    }
    if i < n && ideograph(chars[i]) {
        return i + 1;
    }
    while i < n && in_word(chars[i]) && !ideograph(chars[i]) {
        i += 1;
    }
    i
}

/// 雙擊選字(`gimptexttool-editor.c` 的 `gimp_text_tool_editor_button_press`:`gtk_text_iter_backward_word_start` /
/// `forward_word_end`):`index` 所在的字,`[起, 止)`。字 = 同一類字元的連續一段(文字數字底線;空白;其他符號各算一類連續段)。
/// GTK 用 Pango 的斷字規則,這裡是簡化版(中日韓文字整段算一個字,不查字典)。
pub fn word_at(text: &str, index: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    if n == 0 {
        return (0, 0);
    }
    let class = |c: char| if c.is_alphanumeric() || c == '_' { 0 } else if c == '\n' { 1 } else if c.is_whitespace() { 2 } else { 3 };
    // 插入點在字的右邊界上(左邊是字、右邊不是)時取它左邊的字,在最後時也是。
    let index = index.min(n);
    let i = if index > 0 && class(chars[index - 1]) == 0 && (index >= n || class(chars[index]) != 0) { index - 1 } else { index.min(n - 1) };
    let k = class(chars[i]);
    let (mut lo, mut hi) = (i, i + 1);
    while lo > 0 && class(chars[lo - 1]) == k && k != 1 {
        lo -= 1;
    }
    while hi < n && class(chars[hi]) == k && k != 1 {
        hi += 1;
    }
    (lo, hi)
}

/// 三連擊選行:`index` 所在的一行(換行字元分隔的段落,不含換行字元),`[起, 止)`(`gtk_text_iter_set_line_offset 0` 到行尾)。
pub fn line_at(text: &str, index: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    let i = index.min(chars.len());
    let lo = chars[..i].iter().rposition(|c| *c == '\n').map_or(0, |p| p + 1);
    let hi = chars[i..].iter().position(|c| *c == '\n').map_or(chars.len(), |p| i + p);
    (lo, hi)
}

#[cfg(test)]
mod select_tests {
    use super::*;

    #[test]
    fn control_moves_and_deletes_by_words() {
        let t = "one, two 中文 end";
        let run = |at: usize, key: &str| apply_key(t, Caret::at(at), key, false).unwrap();
        assert_eq!(run(0, "Ctrl+ArrowRight").1, Caret::at(3));
        assert_eq!(run(3, "Ctrl+ArrowRight").1, Caret::at(8), "the comma and space are skipped");
        assert_eq!(run(8, "Ctrl+ArrowRight").1, Caret::at(10), "an ideograph is a word");
        assert_eq!(run(15, "Ctrl+ArrowLeft").1, Caret::at(12));
        assert_eq!(run(8, "Ctrl+Backspace").0, "one,  中文 end");
        assert_eq!(run(3, "Ctrl+Delete").0, "one 中文 end");
    }

    #[test]
    fn a_double_click_takes_the_word_and_a_triple_click_the_line() {
        let t = "foo bar_1, baz\nsecond line";
        assert_eq!(word_at(t, 5), (4, 9), "a word with a digit and an underscore");
        assert_eq!(word_at(t, 3), (0, 3), "on a boundary: the word before");
        assert_eq!(word_at(t, 9), (4, 9));
        assert_eq!(word_at(t, 10), (10, 11), "a space");
        assert_eq!(word_at(t, 15), (15, 21), "the second line's first word");
        assert_eq!(word_at(t, 100), (22, 26), "past the end: the last word");
        assert_eq!(line_at(t, 5), (0, 14));
        assert_eq!(line_at(t, 20), (15, 26));
        assert_eq!(line_at("", 0), (0, 0));
    }
}
