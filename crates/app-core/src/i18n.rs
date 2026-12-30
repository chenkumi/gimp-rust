//! 介面翻譯。引擎與 `app-core` 的字串一律是英文,前端顯示時用英文原文查表(同 gettext),查不到就顯示英文。
//!
//! 翻譯表 `i18n/zh_TW.tsv` 一行一條 `英文<TAB>譯文`,`{}` 代表訊息裡會變動的部分(譯文依同樣順序填回)。
//! 與 GIMP 同字串的譯文取自 GIMP / GEGL 的 `zh_TW.po`(GPL-3.0-or-later / LGPL-3.0-or-later)。
//! 語言在啟動時決定一次,改偏好設定後重新啟動才生效(同 GIMP)。

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

/// 偏好設定 `language` 可選的值與顯示名稱;空字串跟隨系統。
pub const LANGUAGES: [(&str, &str); 3] = [("", "System"), ("en", "English"), ("zh-TW", "正體中文")];

struct Table {
    exact: HashMap<&'static str, &'static str>,
    /// 含 `{}` 的條目:(以 `{}` 切開的英文, 譯文)。固定文字長的先比。
    patterns: Vec<(Vec<&'static str>, &'static str)>,
}

static TABLE: OnceLock<Option<Table>> = OnceLock::new();
/// 外掛套件帶來的翻譯;內建表查不到才用。
static EXTRA: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// 加入一份 `英文<TAB>譯文` 的翻譯表(不支援 `{}`)。
pub fn add(tsv: &str) {
    EXTRA.lock().unwrap().extend(tsv.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('\t')).map(|(en, to)| (en.to_owned(), to.to_owned())));
}

fn parse(tsv: &'static str) -> Table {
    let mut exact = HashMap::new();
    let mut patterns = Vec::new();
    for (en, to) in tsv.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('\t')) {
        if en.contains("{}") {
            patterns.push((en.split("{}").collect::<Vec<_>>(), to));
        } else {
            exact.insert(en, to);
        }
    }
    patterns.sort_by_key(|p| std::cmp::Reverse(p.0.iter().map(|s| s.len()).sum::<usize>()));
    Table { exact, patterns }
}

/// 中文介面只有正體:系統偏好的第一個語言是 `zh-TW` / `zh-HK` / `zh-MO` / `zh-Hant` 才用。
fn traditional_chinese(tag: &str) -> bool {
    let tag = tag.to_ascii_lowercase().replace('_', "-");
    tag.starts_with("zh") && ["-tw", "-hk", "-mo", "-hant"].iter().any(|s| tag.contains(s))
}

/// 啟動時呼叫一次:`setting` 是偏好設定的值,`system` 是系統偏好的第一個語言。
pub fn init(setting: Option<&str>, system: &str) {
    let chosen = setting.filter(|s| !s.is_empty()).unwrap_or(system);
    let _ = TABLE.set(traditional_chinese(chosen).then(|| parse(include_str!("../i18n/zh_TW.tsv"))));
}

/// `text` 在目前介面語言的說法。
pub fn tr(text: &str) -> Cow<'_, str> {
    match TABLE.get() {
        Some(Some(table)) => lookup(table, text)
            .or_else(|| EXTRA.lock().unwrap().iter().find(|(en, _)| en == text).map(|(_, to)| to.clone()))
            .map_or(Cow::Borrowed(text), Cow::Owned),
        _ => Cow::Borrowed(text),
    }
}

fn lookup(table: &Table, text: &str) -> Option<String> {
    if let Some(&to) = table.exact.get(text) {
        return Some(to.to_owned());
    }
    // 結尾的刪節號與冒號不另立條目。
    for (tail, wide) in [("…", "…"), (":", ":")] {
        if let Some(stem) = text.strip_suffix(tail)
            && let Some(to) = lookup(table, stem) {
                return Some(to + wide);
            }
    }
    // 動作名稱是 `File/New` 這種選單路徑:逐段翻。
    if text.contains('/') && text.split('/').all(|p| table.exact.contains_key(p)) {
        return Some(text.split('/').map(|p| table.exact[p]).collect::<Vec<_>>().join("/"));
    }
    table.patterns.iter().find_map(|(parts, to)| {
        let mut rest = text.strip_prefix(parts[0])?;
        let mut values = Vec::new();
        for (i, part) in parts.iter().enumerate().skip(1) {
            let at = if i + 1 == parts.len() { rest.len().checked_sub(part.len()).filter(|_| rest.ends_with(part))? } else { rest.find(part)? };
            values.push(&rest[..at]);
            rest = &rest[at + part.len()..];
        }
        let mut out = String::new();
        let mut values = values.into_iter();
        for (i, piece) in to.split("{}").enumerate() {
            if i > 0 {
                // 變動的部分本身可能也是介面字串(程序名稱、屬性名稱)。譯文的 `{}` 比原文少時,多的值(英文複數字尾)丟掉。
                let v = values.next().unwrap_or_default();
                out.push_str(table.exact.get(v).copied().unwrap_or(v));
            }
            out.push_str(piece);
        }
        Some(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_suffix_and_pattern_lookups() {
        let t = parse("Open\t開啟\nBlur\t模糊\n{} {}%\t{} {}%\nUndo {}\t復原 {}\n");
        assert_eq!(lookup(&t, "Open…").as_deref(), Some("開啟…"));
        assert_eq!(lookup(&t, "Undo Blur").as_deref(), Some("復原 模糊"));
        assert_eq!(lookup(&t, "Blur 40%").as_deref(), Some("模糊 40%"));
        assert_eq!(lookup(&t, "unknown"), None);
        assert_eq!(lookup(&t, "Open/Blur").as_deref(), Some("開啟/模糊"));
        assert!(traditional_chinese("zh-Hant-TW") && !traditional_chinese("zh-CN") && !traditional_chinese("en-US"));
    }
}
