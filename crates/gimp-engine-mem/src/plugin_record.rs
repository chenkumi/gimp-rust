//! XCF 記下哪些非破壞性濾鏡是用第三方外掛算的(代號與版本),開檔時和目前選用的實作比對。
//!
//! 記在影像 parasite 裡:GIMP 不認得的 parasite 會原樣保留,濾鏡本身的寫法不受影響。

use gimp_engine::extension::{ExtraBlock, ProcedureRegistry};

use crate::state::State;
use crate::MemEngine;

/// 一行一項:`程序名稱<TAB>外掛代號<TAB>版本`。
/// `meta:` 開頭的保留區塊寫成本專案自己的影像 parasite(`gimp-rust-meta:filter-plugins`)。
const KEY: &str = "meta:filter-plugins";

fn current(registry: &ProcedureRegistry, procedure: &str) -> Option<(String, String)> {
    let p = registry.get(procedure)?;
    let version = p.info().version;
    Some((p.plugin_id()?.to_owned(), format!("{}.{}", version.major, version.minor)))
}

/// 存檔用的保留區塊:依目前的效果重寫這份紀錄。
pub(crate) fn written(st: &State, registry: &ProcedureRegistry, mut extra: Vec<ExtraBlock>) -> Vec<ExtraBlock> {
    extra.retain(|b| b.key != KEY);
    let mut lines: Vec<String> = st
        .layers
        .iter()
        .flat_map(|l| l.effects.iter())
        .filter_map(|e| current(registry, &e.procedure).map(|(id, version)| format!("{}\t{id}\t{version}\n", e.procedure)))
        .collect();
    lines.sort();
    lines.dedup();
    if !lines.is_empty() {
        extra.push(ExtraBlock { key: KEY.to_owned(), data: lines.concat().into_bytes() });
    }
    extra
}

impl MemEngine {
    /// 剛開啟的文件和目前外掛狀態的出入,一項一句;沒有出入回空的。
    pub fn plugin_warnings(&self, doc: gimp_engine::DocId) -> Vec<String> {
        let Ok(slot) = self.inner.slot(doc) else { return Vec::new() };
        let extra = slot.core.lock().unwrap().state().extra.clone();
        let Some(record) = extra.iter().find(|b| b.key == KEY) else { return Vec::new() };
        let text = String::from_utf8_lossy(&record.data).into_owned();
        text.lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let (name, id, version) = (fields.next()?, fields.next()?, fields.next()?);
                let Some(procedure) = self.inner.registry.get(name) else {
                    return Some(format!("A filter from the plug-in {id} is missing and was removed"));
                };
                (current(&self.inner.registry, name) != Some((id.to_owned(), version.to_owned())))
                    .then(|| format!("{} was made with the plug-in {id} {version}; the result may differ", procedure.info().label))
            })
            .collect()
    }
}
