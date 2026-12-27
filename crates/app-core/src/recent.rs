//! File > Open Recent:最近開啟或儲存的檔案,新的在前,上限同 GIMP 的 `last-opened-size` 預設值(10)。
//! 前端用 `set_recent_file` 指定清單存在哪裡;沒指定時只留在記憶體。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX: usize = 10;

struct Recent {
    store: Option<PathBuf>,
    files: Vec<PathBuf>,
}

static RECENT: Mutex<Recent> = Mutex::new(Recent { store: None, files: Vec::new() });

/// 讀入清單並記住存放位置。
pub fn set_recent_file(store: PathBuf) {
    let mut r = RECENT.lock().unwrap();
    r.files = std::fs::read_to_string(&store).map(|t| t.lines().filter(|l| !l.is_empty()).take(MAX).map(PathBuf::from).collect()).unwrap_or_default();
    r.store = Some(store);
}

pub fn files() -> Vec<PathBuf> {
    RECENT.lock().unwrap().files.clone()
}

pub fn add(path: &Path) {
    // Preferences > Resources 的「Keep record of used files」(GIMP 的 `save-document-history`)。
    if crate::prefs::get("keep-record").as_deref() == Some("false") {
        return;
    }
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut r = RECENT.lock().unwrap();
    r.files.retain(|p| *p != path);
    r.files.insert(0, path);
    r.files.truncate(MAX);
    write(&r);
}

/// 移除一筆。
pub fn remove(path: &Path) {
    let mut r = RECENT.lock().unwrap();
    r.files.retain(|p| p != path);
    write(&r);
}

/// 移除已經不存在的檔案(Clear invalid)。
pub fn remove_missing() {
    let mut r = RECENT.lock().unwrap();
    r.files.retain(|p| p.exists());
    write(&r);
}

pub fn clear() {
    let mut r = RECENT.lock().unwrap();
    r.files.clear();
    write(&r);
}

/// 寫不進去只是下次看不到清單,不打斷開檔或存檔。
fn write(r: &Recent) {
    let Some(store) = &r.store else { return };
    let text: String = r.files.iter().map(|p| format!("{}\n", p.display())).collect();
    if let Some(dir) = store.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(store, text);
}
