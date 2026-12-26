//! 文字圖層標記(Pango markup)的編輯:選取範圍套用粗體、斜體、底線、刪除線與前景色,打字時樣式跟著字元走。
//!
//! 對應 GIMP 的 `GimpTextBuffer`(標籤)與 `gimp_text_buffer_get_markup`:標記是 `<markup>…</markup>`,
//! 樣式用 `<b> <i> <u> <s>` 與 `<span>` 的 `foreground="#rrggbb"`、`size`、`rise`(基線)、`letter_spacing`(字距),
//! 後三者是 Pango 單位(1/1024 點)。新打的字沿用插入點前一個字元的樣式
//! (GtkTextBuffer 的行為,在開頭時用後一個)。
//!
//! 未對齊:只認得上面這幾種加 `<big> <small> <sub> <sup>`;檔案裡有別的標籤或屬性(`span` 的字型、粗細數值、具名字級等)的
//! 標記讀不進來,`parse` 回傳 `None`,此時不能改樣式,打字時標記原樣留著(引擎會視為過期而不畫);
//! 沒有 `GimpTextStyleEditor` 的「清除樣式」以外的重設。

/// 一個字元的樣式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Option<[u8; 3]>,
    /// `<big>` 的層數減 `<small>` 的層數(每層一級,1.2 倍)。
    pub size: i8,
    /// -1 = `<sub>`,1 = `<sup>`。
    pub script: i8,
    /// `span` 的 `size`、`rise`、`letter_spacing`(1/1024 點)。
    pub points: Option<u32>,
    pub rise: i32,
    pub spacing: i32,
}

/// 對選取範圍做的樣式變更。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleChange {
    Bold,
    Italic,
    Underline,
    Strike,
    Bigger,
    Smaller,
    Subscript,
    Superscript,
    Color([u8; 3]),
    /// 任意字級(1/1024 點;0 = 拿掉,回到圖層的字級)。
    Size(u32),
    /// 基線位移(往上為正)。
    Rise(i32),
    /// 字距。
    Spacing(i32),
    /// 清除範圍內所有樣式。
    Clear,
}

fn hex(s: &str) -> Option<[u8; 3]> {
    let h = s.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii())?;
    let v = |i: usize| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok();
    Some([v(0)?, v(1)?, v(2)?])
}

/// 標記 → 每個字元的樣式。標記的純文字要等於 `text`;標籤或屬性是這裡不認得的也是 `None`。
pub fn parse(markup: &str, text: &str) -> Option<Vec<Span>> {
    let mut stack = vec![Span::default()];
    let mut out: Vec<(char, Span)> = Vec::new();
    let mut it = markup.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let top = *stack.last()?;
        match c {
            '<' => {
                let end = markup[i..].find('>')? + i;
                let tag = &markup[i + 1..end];
                while it.peek().is_some_and(|(j, _)| *j <= end) {
                    it.next();
                }
                if tag.starts_with('/') {
                    if stack.len() > 1 {
                        stack.pop();
                    }
                    continue;
                }
                let mut s = top;
                match tag.split_once(char::is_whitespace).map_or(tag, |(n, _)| n) {
                    "markup" => {}
                    "b" => s.bold = true,
                    "i" => s.italic = true,
                    "u" => s.underline = true,
                    "s" => s.strike = true,
                    "big" => s.size = s.size.saturating_add(1),
                    "small" => s.size = s.size.saturating_sub(1),
                    "sub" => s.script = -1,
                    "sup" => s.script = 1,
                    "span" => {
                        let mut rest = tag["span".len()..].trim();
                        while !rest.is_empty() {
                            let (key, after) = rest.split_once('=')?;
                            let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
                            let (v, tail) = after[1..].split_once(quote)?;
                            match key.trim() {
                                "foreground" => s.color = Some(hex(v)?),
                                "size" => s.points = Some(v.parse().ok()?),
                                "rise" => s.rise = v.parse().ok()?,
                                "letter_spacing" => s.spacing = v.parse().ok()?,
                                _ => return None,
                            }
                            rest = tail.trim_start();
                        }
                    }
                    _ => return None,
                }
                stack.push(s);
            }
            '&' => {
                let end = markup[i..].find(';')? + i;
                let ch = match &markup[i + 1..end] {
                    "lt" => '<',
                    "gt" => '>',
                    "amp" => '&',
                    "quot" => '"',
                    "apos" => '\'',
                    _ => return None,
                };
                while it.peek().is_some_and(|(j, _)| *j <= end) {
                    it.next();
                }
                out.push((ch, top));
            }
            c => out.push((c, top)),
        }
    }
    out.iter().map(|(c, _)| *c).eq(text.chars()).then(|| out.into_iter().map(|(_, s)| s).collect())
}

/// 每個字元的樣式 → 標記;全是預設樣式時是 `None`(沒有標記)。
pub fn to_markup(text: &str, spans: &[Span]) -> Option<String> {
    if spans.iter().all(|s| *s == Span::default()) {
        return None;
    }
    let mut out = String::from("<markup>");
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let s = spans[i];
        let mut j = i;
        while j < chars.len() && spans[j] == s {
            j += 1;
        }
        let level = if s.size >= 0 { "big" } else { "small" };
        let tags: Vec<(&str, String)> = [(s.bold, "b"), (s.italic, "i"), (s.underline, "u"), (s.strike, "s")]
            .into_iter()
            .filter(|(on, _)| *on)
            .map(|(_, t)| (t, t.to_owned()))
            .chain((0..s.size.unsigned_abs()).map(|_| (level, level.to_owned())))
            .chain((s.script != 0).then(|| if s.script < 0 { ("sub", "sub".to_owned()) } else { ("sup", "sup".to_owned()) }))
            .chain({
                let attrs: String = [
                    s.color.map(|[r, g, b]| format!(" foreground=\"#{r:02x}{g:02x}{b:02x}\"")),
                    s.points.map(|v| format!(" size=\"{v}\"")),
                    (s.rise != 0).then(|| format!(" rise=\"{}\"", s.rise)),
                    (s.spacing != 0).then(|| format!(" letter_spacing=\"{}\"", s.spacing)),
                ]
                .into_iter()
                .flatten()
                .collect();
                (!attrs.is_empty()).then(|| ("span", format!("span{attrs}")))
            })
            .collect();
        for (_, open) in &tags {
            out.push_str(&format!("<{open}>"));
        }
        for &c in &chars[i..j] {
            match c {
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '&' => out.push_str("&amp;"),
                c => out.push(c),
            }
        }
        for (close, _) in tags.iter().rev() {
            out.push_str(&format!("</{close}>"));
        }
        i = j;
    }
    out.push_str("</markup>");
    Some(out)
}

/// 文字從 `old` 改成 `new` 之後該存的標記:改動的範圍(去掉共同的前後綴)換成新字元,新字元沿用範圍前一個字元的樣式。
/// 舊標記讀不進來(不認得的標籤或已過期)時原樣回傳。
pub fn after_edit(old: &str, markup: Option<&str>, new: &str) -> Option<String> {
    let Some(m) = markup else { return None };
    let Some(mut spans) = parse(m, old) else { return Some(m.to_owned()) };
    let (a, b): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..].iter().rev().zip(b[prefix..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (lo, hi) = (prefix, a.len() - suffix);
    let inherit = if lo > 0 { spans[lo - 1] } else { spans.get(hi).copied().unwrap_or_default() };
    spans.splice(lo..hi, std::iter::repeat_n(inherit, b.len() - suffix - prefix));
    to_markup(new, &spans)
}

/// 對 `[lo, hi)` 套用 `change` 之後該存的標記。`markup` 讀不進來時是 `None`(不能改);範圍是空的也是 `None`。
/// 粗體、斜體、底線、刪除線是切換:範圍內全都有就關掉,否則全部打開(`gimp_text_buffer_set_bold` 等)。
pub fn apply(text: &str, markup: Option<&str>, lo: usize, hi: usize, change: StyleChange) -> Option<Option<String>> {
    let n = text.chars().count();
    let (lo, hi) = (lo.min(n), hi.min(n));
    if lo >= hi {
        return None;
    }
    let mut spans = match markup {
        Some(m) => parse(m, text)?,
        None => vec![Span::default(); n],
    };
    let range = &mut spans[lo..hi];
    let toggle = |range: &mut [Span], get: fn(&Span) -> bool, set: fn(&mut Span, bool)| {
        let on = !range.iter().all(get);
        range.iter_mut().for_each(|s| set(s, on));
    };
    match change {
        StyleChange::Bold => toggle(range, |s| s.bold, |s, v| s.bold = v),
        StyleChange::Italic => toggle(range, |s| s.italic, |s, v| s.italic = v),
        StyleChange::Underline => toggle(range, |s| s.underline, |s, v| s.underline = v),
        StyleChange::Strike => toggle(range, |s| s.strike, |s, v| s.strike = v),
        StyleChange::Bigger => range.iter_mut().for_each(|s| s.size = s.size.saturating_add(1)),
        StyleChange::Smaller => range.iter_mut().for_each(|s| s.size = s.size.saturating_sub(1)),
        StyleChange::Subscript => toggle(range, |s| s.script < 0, |s, v| s.script = if v { -1 } else { 0 }),
        StyleChange::Superscript => toggle(range, |s| s.script > 0, |s, v| s.script = if v { 1 } else { 0 }),
        StyleChange::Color(c) => range.iter_mut().for_each(|s| s.color = Some(c)),
        StyleChange::Size(v) => range.iter_mut().for_each(|s| s.points = (v > 0).then_some(v)),
        StyleChange::Rise(v) => range.iter_mut().for_each(|s| s.rise = v),
        StyleChange::Spacing(v) => range.iter_mut().for_each(|s| s.spacing = v),
        StyleChange::Clear => range.iter_mut().for_each(|s| *s = Span::default()),
    }
    Some(to_markup(text, &spans))
}

/// 文字從 `old` 改成 `new` 時改動的範圍:新文字裡插入的是 `[lo, lo + inserted)`(去掉共同的前後綴)。
pub fn inserted_range(old: &str, new: &str) -> (usize, usize) {
    let (a, b): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..].iter().rev().zip(b[prefix..].iter().rev()).take_while(|(x, y)| x == y).count();
    (prefix, b.len() - suffix - prefix)
}

/// `[lo, hi)` 的每個字元是不是都有 `change` 的樣式(按鈕的選取狀態);範圍是空的或標記讀不進來是 `false`。
pub fn has_style(text: &str, markup: Option<&str>, lo: usize, hi: usize, change: StyleChange) -> bool {
    let n = text.chars().count();
    let (lo, hi) = (lo.min(n), hi.min(n));
    if lo >= hi {
        return false;
    }
    let spans = match markup {
        Some(m) => match parse(m, text) {
            Some(s) => s,
            None => return false,
        },
        None => vec![Span::default(); n],
    };
    spans[lo..hi].iter().all(|s| match change {
        StyleChange::Bold => s.bold,
        StyleChange::Italic => s.italic,
        StyleChange::Underline => s.underline,
        StyleChange::Strike => s.strike,
        StyleChange::Subscript => s.script < 0,
        StyleChange::Superscript => s.script > 0,
        StyleChange::Bigger => s.size > 0,
        StyleChange::Smaller => s.size < 0,
        StyleChange::Color(c) => s.color == Some(c),
        StyleChange::Size(v) => s.points == Some(v),
        StyleChange::Rise(v) => s.rise == v,
        StyleChange::Spacing(v) => s.spacing == v,
        StyleChange::Clear => *s == Span::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_is_styled_and_read_back() {
        let m = apply("Hello <world>", None, 6, 13, StyleChange::Bold).unwrap();
        assert_eq!(m.as_deref(), Some("<markup>Hello <b>&lt;world&gt;</b></markup>"));
        let spans = parse(m.as_deref().unwrap(), "Hello <world>").unwrap();
        assert!(spans[5] == Span::default() && spans[6].bold && spans[12].bold);
    }

    #[test]
    fn toggles_turn_off_only_when_the_whole_range_has_the_style() {
        let m = apply("abcd", None, 0, 2, StyleChange::Italic).unwrap().unwrap();
        // 範圍 0..4 只有一半是斜體:全部打開。
        let all = apply("abcd", Some(&m), 0, 4, StyleChange::Italic).unwrap().unwrap();
        assert_eq!(all, "<markup><i>abcd</i></markup>");
        // 再切換一次:全關,沒有標記。
        assert_eq!(apply("abcd", Some(&all), 0, 4, StyleChange::Italic).unwrap(), None);
    }

    #[test]
    fn colours_nest_inside_the_font_style_tags() {
        let m = apply("ab", None, 0, 2, StyleChange::Color([255, 0, 16])).unwrap().unwrap();
        assert_eq!(m, "<markup><span foreground=\"#ff0010\">ab</span></markup>");
        let m = apply("ab", Some(&m), 0, 1, StyleChange::Underline).unwrap().unwrap();
        assert_eq!(m, "<markup><u><span foreground=\"#ff0010\">a</span></u><span foreground=\"#ff0010\">b</span></markup>");
        assert_eq!(apply("ab", Some(&m), 0, 2, StyleChange::Clear).unwrap(), None);
    }

    #[test]
    fn typed_characters_take_the_style_of_the_one_before_them() {
        let m = apply("ab", None, 0, 1, StyleChange::Bold).unwrap().unwrap();
        // 在粗體的 a 後面打 x:x 也是粗體。
        assert_eq!(after_edit("ab", Some(&m), "axb").as_deref(), Some("<markup><b>ax</b>b</markup>"));
        // 刪掉 a:粗體消失。
        assert_eq!(after_edit("ab", Some(&m), "b"), None);
        // 開頭打字沿用後一個字元的樣式。
        assert_eq!(after_edit("ab", Some(&m), "zab").as_deref(), Some("<markup><b>za</b>b</markup>"));
    }

    #[test]
    fn sizes_and_scripts_nest_and_come_back() {
        let m = apply("abc", None, 0, 2, StyleChange::Bigger).unwrap().unwrap();
        let m = apply("abc", Some(&m), 0, 1, StyleChange::Bigger).unwrap().unwrap();
        assert_eq!(m, "<markup><big><big>a</big></big><big>b</big>c</markup>");
        assert!(parse(&m, "abc").unwrap()[0].size == 2);
        let m = apply("abc", Some(&m), 2, 3, StyleChange::Superscript).unwrap().unwrap();
        assert!(m.ends_with("<sup>c</sup></markup>"), "{m}");
        assert!(has_style("abc", Some(&m), 2, 3, StyleChange::Superscript) && !has_style("abc", Some(&m), 1, 3, StyleChange::Superscript));
        let m = apply("abc", Some(&m), 0, 3, StyleChange::Smaller).unwrap().unwrap();
        assert!(parse(&m, "abc").unwrap().iter().map(|s| s.size).eq([1, 0, -1]));
    }

    #[test]
    fn the_inserted_range_is_what_the_edit_added() {
        assert_eq!(inserted_range("abcd", "abXYcd"), (2, 2));
        assert_eq!(inserted_range("abcd", "abd"), (2, 0));
    }

    #[test]
    fn markup_with_other_tags_cannot_be_edited_and_stays_as_it_is() {
        let m = "<markup>a<span size=\"large\">b</span></markup>";
        assert_eq!(parse(m, "ab"), None);
        assert_eq!(apply("ab", Some(m), 0, 1, StyleChange::Bold), None);
        assert_eq!(after_edit("ab", Some(m), "abc").as_deref(), Some(m));
        // 空範圍不改。
        assert_eq!(apply("ab", None, 1, 1, StyleChange::Bold), None);
    }
}
