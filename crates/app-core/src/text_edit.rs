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
