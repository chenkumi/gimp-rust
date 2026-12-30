//! XCF 記下 GEGL 沒有、寫不進 `filterfx` 的濾鏡參數(目前只有模糊類的 `perceptual`)。
//!
//! 記在影像 parasite 裡:GIMP 開啟時照它自己的算法(線性光),parasite 原樣保留。

use gimp_engine::Value;
use gimp_engine::extension::ExtraBlock;

use crate::state::State;

/// 一行一項:`圖層序號<TAB>濾鏡序號<TAB>程序名稱<TAB>參數名稱`,參數值都是「開」。
/// 序號對不上程序名稱(別的程式改過圖層)的行略過。
const KEY: &str = "meta:filter-params";

/// 存檔用的保留區塊:依目前的效果重寫這份紀錄。
pub(crate) fn written(st: &State, mut extra: Vec<ExtraBlock>) -> Vec<ExtraBlock> {
    extra.retain(|b| b.key != KEY);
    let mut lines = String::new();
    for (i, layer) in st.layers.iter().enumerate() {
        for (j, e) in layer.effects.iter().enumerate() {
            if crate::args::perceptual_pairs(&e.args) {
                lines.push_str(&format!("{i}\t{j}\t{}\tperceptual\n", e.procedure));
            }
        }
    }
    if !lines.is_empty() {
        extra.push(ExtraBlock { key: KEY.to_owned(), data: lines.into_bytes() });
    }
    extra
}

/// 開檔後把紀錄裡的參數放回濾鏡。
pub(crate) fn apply(st: &mut State) {
    let Some(record) = st.extra.iter().find(|b| b.key == KEY) else { return };
    let text = String::from_utf8_lossy(&record.data).into_owned();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [layer, effect, procedure, name] = fields[..] else { continue };
        let (Ok(layer), Ok(effect)) = (layer.parse::<usize>(), effect.parse::<usize>()) else { continue };
        let Some(e) = st.layers.get_mut(layer).and_then(|l| l.effects.get_mut(effect)).filter(|e| e.procedure == procedure) else { continue };
        e.args.retain(|(k, _)| k != name);
        e.args.push((name.to_owned(), Value::Bool(true)));
    }
}
