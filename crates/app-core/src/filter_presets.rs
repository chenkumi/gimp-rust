//! 濾鏡預設組(GIMP 濾鏡對話框的 Presets:儲存、載入、匯入、匯出設定)。
//! 存成自己的文字檔(一行一筆:名稱、程序名、`參數=數值`…,定位字元分隔),不讀寫 GIMP 的 settings 檔。
//! 數值就是對話框欄位的值(顏色是選項序號或 `PICKED_COLOR` + RGB)。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq)]
pub struct FilterPreset {
    pub name: String,
    pub proc: String,
    pub args: Vec<(String, f64)>,
}

struct Presets {
    store: Option<PathBuf>,
    list: Vec<FilterPreset>,
}

static PRESETS: Mutex<Presets> = Mutex::new(Presets { store: None, list: Vec::new() });

pub fn set_file(store: PathBuf) {
    let mut p = PRESETS.lock().unwrap();
    p.list = read(&store).unwrap_or_default();
    p.store = Some(store);
}

/// 某個濾鏡的預設組,依儲存順序。
pub fn list(proc: &str) -> Vec<FilterPreset> {
    PRESETS.lock().unwrap().list.iter().filter(|x| x.proc == proc).cloned().collect()
}

/// 同一濾鏡的同名預設直接覆寫。
pub fn save(preset: FilterPreset) {
    let mut p = PRESETS.lock().unwrap();
    insert(&mut p.list, preset);
    write(&p);
}

pub fn remove(proc: &str, name: &str) {
    let mut p = PRESETS.lock().unwrap();
    p.list.retain(|x| x.proc != proc || x.name != name);
    write(&p);
}

/// 把某個濾鏡的所有預設寫到檔案。
pub fn export(proc: &str, path: &Path) -> Result<(), String> {
    let text: String = list(proc).iter().map(line).collect();
    std::fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// 讀入檔案裡屬於這個濾鏡的預設;回傳讀到幾筆。
pub fn import(proc: &str, path: &Path) -> Result<usize, String> {
    let found: Vec<FilterPreset> = read(path)?.into_iter().filter(|x| x.proc == proc).collect();
    if found.is_empty() {
        return Err(format!("{} holds no settings of this filter", path.display()));
    }
    let n = found.len();
    let mut p = PRESETS.lock().unwrap();
    for preset in found {
        insert(&mut p.list, preset);
    }
    write(&p);
    Ok(n)
}

fn insert(list: &mut Vec<FilterPreset>, preset: FilterPreset) {
    let preset = FilterPreset { name: clean(&preset.name), ..preset };
    match list.iter_mut().find(|x| x.proc == preset.proc && x.name == preset.name) {
        Some(old) => *old = preset,
        None => list.push(preset),
    }
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

fn line(p: &FilterPreset) -> String {
    let mut s = format!("{}\t{}", clean(&p.name), p.proc);
    for (name, v) in &p.args {
        s += &format!("\t{name}={v}");
    }
    s + "\n"
}

fn parse(line: &str) -> Option<FilterPreset> {
    let mut f = line.split('\t');
    let (name, proc) = (f.next()?.to_owned(), f.next()?.to_owned());
    let args = f.map(|a| a.split_once('=').and_then(|(k, v)| Some((k.to_owned(), v.parse().ok()?)))).collect::<Option<_>>()?;
    Some(FilterPreset { name, proc, args })
}

fn read(path: &Path) -> Result<Vec<FilterPreset>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(text.lines().filter_map(parse).collect())
}

fn write(p: &Presets) {
    let Some(store) = &p.store else { return };
    if let Some(dir) = store.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(store, p.list.iter().map(line).collect::<String>());
}
