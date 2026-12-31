//! Edit > Preferences 與快速鍵:`名稱=值` 一行一項的文字檔。前端用 `set_prefs_file` 指定位置;沒指定時只留在記憶體。
//!
//! 快速鍵的寫法是 `Ctrl+Shift+KeyZ`:修飾鍵加實體按鍵代碼(不受鍵盤配置影響)。一個動作可有多組按鍵(空白分隔),
//! 一組按鍵只屬於一個動作。`Enter`、`Esc`、方向鍵是工具操作用的,不能重新綁定。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

struct Prefs {
    store: Option<PathBuf>,
    values: BTreeMap<String, String>,
}

static PREFS: Mutex<Prefs> = Mutex::new(Prefs { store: None, values: BTreeMap::new() });

/// 讀入設定並記住存放位置。
pub fn set_prefs_file(store: PathBuf) {
    let mut p = PREFS.lock().unwrap();
    p.values = std::fs::read_to_string(&store)
        .map(|t| t.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_owned(), v.to_owned())).collect())
        .unwrap_or_default();
    p.store = Some(store);
}

pub fn get(key: &str) -> Option<String> {
    PREFS.lock().unwrap().values.get(key).cloned()
}

/// 鍵以 `prefix` 開頭的項目(鍵去掉前綴)。
pub fn with_prefix(prefix: &str) -> BTreeMap<String, String> {
    PREFS.lock().unwrap().values.iter().filter_map(|(k, v)| Some((k.strip_prefix(prefix)?.to_owned(), v.clone()))).collect()
}

/// 把 `prefix` 開頭的項目整組換掉,寫一次檔。
pub fn replace_prefix(prefix: &str, entries: &BTreeMap<String, String>) {
    let stale: Vec<String> = PREFS.lock().unwrap().values.keys().filter(|k| k.starts_with(prefix)).cloned().collect();
    PREFS.lock().unwrap().values.retain(|k, _| !stale.contains(k));
    PREFS.lock().unwrap().values.extend(entries.iter().map(|(k, v)| (format!("{prefix}{k}"), v.clone())));
    // 借 `set` 寫檔。
    set("state-version", Some("1"));
}

/// `None` 刪掉該項(回到預設)。寫不進去只是下次不記得。
pub fn set(key: &str, value: Option<&str>) {
    let mut p = PREFS.lock().unwrap();
    match value {
        Some(v) => p.values.insert(key.to_owned(), v.to_owned()),
        None => p.values.remove(key),
    };
    let Some(store) = &p.store else { return };
    let text: String = p.values.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    if let Some(dir) = store.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(store, text);
}

/// 一個可綁定按鍵的動作:`id` 固定,`keys` 是目前的按鍵。
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub id: String,
    pub label: String,
    pub keys: Vec<String>,
}

pub fn combo(ctrl: bool, shift: bool, alt: bool, code: &str) -> String {
    let mut s = String::new();
    for (on, name) in [(ctrl, "Ctrl+"), (alt, "Alt+"), (shift, "Shift+")] {
        if on {
            s.push_str(name);
        }
    }
    s + code
}

/// 能不能綁:修飾鍵本身與工具操作用的鍵不行。
pub fn bindable(code: &str) -> bool {
    !(code.starts_with("Control") || code.starts_with("Shift") || code.starts_with("Alt") || code.starts_with("Meta") || code.starts_with("Arrow") || matches!(code, "Enter" | "Escape" | "Tab"))
}

/// 畫面上的寫法:`Ctrl+Shift+Z`。
pub fn display(combo: &str) -> String {
    let (mods, code) = combo.rsplit_once('+').map_or(("", combo), |(m, c)| (m, c));
    let code = code.strip_prefix("Key").or_else(|| code.strip_prefix("Digit")).unwrap_or(code);
    if mods.is_empty() { code.to_owned() } else { format!("{mods}+{code}") }
}

fn key_of(id: &str) -> String {
    format!("key.{id}")
}

/// 預設按鍵(`defaults`)套上使用者改過的。
pub fn bindings(defaults: Vec<Binding>) -> Vec<Binding> {
    defaults
        .into_iter()
        .map(|mut b| {
            if let Some(v) = get(&key_of(&b.id)) {
                b.keys = v.split_whitespace().map(str::to_owned).collect();
            }
            b
        })
        .collect()
}

/// 把 `combo` 給動作 `id`(取代它原本的按鍵,並從其他動作拿掉);`None` = 清掉按鍵。
pub fn bind(defaults: Vec<Binding>, id: &str, combo: Option<&str>) {
    for b in bindings(defaults) {
        if b.id == id {
            set(&key_of(&b.id), Some(combo.unwrap_or("")));
        } else if combo.is_some_and(|c| b.keys.iter().any(|k| k == c)) {
            let rest: Vec<&str> = b.keys.iter().map(String::as_str).filter(|k| Some(*k) != combo).collect();
            set(&key_of(&b.id), Some(&rest.join(" ")));
        }
    }
}

/// 動作改了識別碼時,把使用者改過的按鍵搬到新的識別碼(新的已經有設定就保留新的)。`old` 底下的 `old/…` 一起搬。
pub fn rename_binding(old: &str, new: &str) {
    for (rest, v) in with_prefix(&key_of(old)) {
        if !(rest.is_empty() || rest.starts_with('/')) {
            continue;
        }
        let to = format!("{}{rest}", key_of(new));
        if get(&to).is_none() {
            set(&to, Some(&v));
        }
        set(&format!("{}{rest}", key_of(old)), None);
    }
}

/// 全部快速鍵回到預設。
pub fn reset_keys() {
    let keys: Vec<String> = PREFS.lock().unwrap().values.keys().filter(|k| k.starts_with("key.")).cloned().collect();
    for k in keys {
        set(&k, None);
    }
}
