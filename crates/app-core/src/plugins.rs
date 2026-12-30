//! 濾鏡外掛套件的管理:安裝、清單、移除,以及替換型外掛要不要用。變更在下次啟動生效。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub use gimp_engine_mem::PluginPackage;

use crate::prefs;

/// 偏好設定 `filter-implementation.<程序名稱>=<實作代號>`。
const CHOICE: &str = "filter-implementation.";

/// 外掛資料夾;`load_plugins` 記下。
static DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

fn dir() -> gimp_engine::Result<PathBuf> {
    DIR.lock().unwrap().clone().ok_or_else(|| gimp_engine::EngineError::NotAllowed("there is no plug-in folder".into()))
}

/// 啟動時:記下資料夾、套用選用的實作、讀進各套件的翻譯。
pub(crate) fn loaded(from: &Path) {
    *DIR.lock().unwrap() = Some(from.to_owned());
    gimp_engine_mem::choose_implementations(prefs::with_prefix(CHOICE));
    for package in installed() {
        if let Some(tsv) = package.translation {
            crate::i18n::add(&tsv);
        }
    }
}

pub fn installed() -> Vec<PluginPackage> {
    dir().map(|d| gimp_engine_mem::installed_plugins(&d)).unwrap_or_default()
}

pub fn install(package: &Path) -> gimp_engine::Result<PluginPackage> {
    if std::fs::metadata(package)?.len() > 1 << 27 {
        return Err(gimp_engine::EngineError::NotAllowed("the plug-in package is larger than 128 MiB".into()));
    }
    gimp_engine_mem::install_plugin(&dir()?, &std::fs::read(package)?)
}

/// 移除套件,一併清掉指到它的選用設定。
pub fn remove(id: &str) -> gimp_engine::Result<()> {
    gimp_engine_mem::remove_plugin(&dir()?, id)?;
    for (name, _) in prefs::with_prefix(CHOICE).into_iter().filter(|(_, chosen)| chosen == id) {
        prefs::set(&format!("{CHOICE}{name}"), None);
    }
    Ok(())
}

/// 這個內建程序目前選用的外掛;`None` = 用內建。
pub fn chosen(name: &str) -> Option<String> {
    prefs::get(&format!("{CHOICE}{name}"))
}

pub fn choose(name: &str, id: Option<&str>) {
    prefs::set(&format!("{CHOICE}{name}"), id);
}
