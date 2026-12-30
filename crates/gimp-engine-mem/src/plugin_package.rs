//! 濾鏡外掛套件的安裝、清單與移除。套件是一個 zip:`manifest.toml`、`filter.wasm` 與可選的 `i18n/zh_TW.tsv`,
//! 裝到 `plug-ins/<id>/`。格式見 `docs/wasm-plugin.md`。

use std::path::Path;

use gimp_engine::{EngineError, Result};

use crate::nbhd::wasm;
use crate::zipfile;

const MANIFEST: &str = "manifest.toml";
pub(crate) const WASM: &str = "filter.wasm";
const TRANSLATION: &str = "i18n/zh_TW.tsv";
/// 支援的介面版本(`plugins/wit/filter.wit`)。
const INTERFACE: &str = "0.1.0";

#[derive(Clone, Debug, PartialEq)]
pub struct PluginPackage {
    pub id: String,
    pub version: String,
    pub author: String,
    pub license: String,
    /// 濾鏡名稱(外掛自己回報的)。
    pub label: String,
    /// 替換的內建程序名稱。
    pub replaces: Option<String>,
    /// 正體中文翻譯表。
    pub translation: Option<String>,
}

fn refuse(reason: impl std::fmt::Display) -> EngineError {
    EngineError::NotAllowed(format!("cannot install the plug-in: {reason}"))
}

/// 代號會當資料夾名稱用,所以只收小寫英數、`.`、`-`、`_`,且不能以 `.` 開頭。
fn usable_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 100 && !id.starts_with('.') && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || ".-_".contains(c))
}

/// 只讀 TOML 的 `名稱 = "值"` 一行一項;其他寫法忽略。
fn value<'a>(manifest: &'a str, key: &str) -> Result<&'a str> {
    manifest
        .lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .and_then(|(_, v)| v.trim().strip_prefix('"')?.strip_suffix('"'))
        .ok_or_else(|| refuse(format!("the manifest has no \"{key}\"")))
}

/// 檢查清單、介面版本和外掛本身(在沙箱裡載入一次)是否一致。
fn check(manifest: &str, bytes: Vec<u8>, translation: Option<String>) -> Result<(PluginPackage, wasm::Plugin)> {
    let id = value(manifest, "id")?;
    if !usable_id(id) {
        return Err(refuse("the id may only use a-z, 0-9, '.', '-' and '_'"));
    }
    if value(manifest, "interface")? != INTERFACE {
        return Err(refuse(format!("it needs a different interface version than {INTERFACE}")));
    }
    let plugin = wasm::from_bytes(bytes)?;
    if plugin.id != id {
        return Err(refuse("the manifest and the filter have different ids"));
    }
    let package = PluginPackage {
        id: id.to_owned(),
        version: value(manifest, "version")?.to_owned(),
        author: value(manifest, "author")?.to_owned(),
        license: value(manifest, "license")?.to_owned(),
        label: plugin.label.clone(),
        replaces: plugin.replaces.clone(),
        translation,
    };
    Ok((package, plugin))
}

/// 把套件裝進 `dir`(外掛資料夾);同代號的舊版整個換掉。下次啟動生效。
pub fn install_plugin(dir: &Path, package: &[u8]) -> Result<PluginPackage> {
    let entry = |name: &str, limit: u64| zipfile::read(package, name, limit);
    let manifest = entry(MANIFEST, 1 << 16).and_then(|b| String::from_utf8(b).ok()).ok_or_else(|| refuse("manifest.toml is missing"))?;
    let bytes = entry(WASM, 1 << 26).ok_or_else(|| refuse("filter.wasm is missing or larger than 64 MiB"))?;
    let translation = entry(TRANSLATION, 1 << 20).and_then(|b| String::from_utf8(b).ok());
    let (installed, plugin) = check(&manifest, bytes.clone(), translation)?;
    // 替換品和內建的介面對不上時現在就拒絕,不要等到啟動。
    if installed.replaces.is_some() {
        crate::procs::builtin_registry().add_implementation(&plugin.id, plugin.procedure)?;
    }
    let target = dir.join(&installed.id);
    std::fs::create_dir_all(target.join("i18n"))?;
    std::fs::write(target.join(MANIFEST), manifest)?;
    std::fs::write(target.join(WASM), bytes)?;
    match &installed.translation {
        Some(text) => std::fs::write(target.join(TRANSLATION), text)?,
        None => {
            let _ = std::fs::remove_file(target.join(TRANSLATION));
        }
    }
    Ok(installed)
}

/// `dir` 裡安裝好的套件,依代號排序;壞掉的略過。
pub fn installed_plugins(dir: &Path) -> Vec<PluginPackage> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<PluginPackage> = entries
        .flatten()
        .filter_map(|e| {
            let at = e.path();
            let manifest = std::fs::read_to_string(at.join(MANIFEST)).ok()?;
            let translation = std::fs::read_to_string(at.join(TRANSLATION)).ok();
            let (package, _) = check(&manifest, std::fs::read(at.join(WASM)).ok()?, translation).ok()?;
            (e.file_name().to_str() == Some(&package.id)).then_some(package)
        })
        .collect();
    found.sort_by(|a, b| a.id.cmp(&b.id));
    found
}

/// 移除一個套件:只刪安裝時寫的檔案,資料夾空了才刪掉。
pub fn remove_plugin(dir: &Path, id: &str) -> Result<()> {
    if !usable_id(id) {
        return Err(EngineError::InvalidArgument { name: "id".into(), reason: "not a plug-in id".into() });
    }
    let target = dir.join(id);
    std::fs::remove_file(target.join(MANIFEST))?;
    std::fs::remove_file(target.join(WASM))?;
    let _ = std::fs::remove_file(target.join(TRANSLATION));
    let _ = std::fs::remove_dir(target.join("i18n"));
    let _ = std::fs::remove_dir(target);
    Ok(())
}
