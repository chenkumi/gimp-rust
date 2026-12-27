//! 保存工作狀態(目前工具、顏色、工具選項)與讀回偏好設定裡的引擎上限與新影像格線。
//! 格式是 `preferences` 檔裡的 `key=value` 行;同一套格式也用來讓各輸入裝置各自記住工具與選項。

use std::collections::BTreeMap;

use gimp_engine::{Grid, GridStyle, Rgba, Value};
use gimp_engine_mem::MemEngine;

use crate::prefs;

/// `b:1`、`i:5`、`f:1.5`、`s:文字`、`c:r,g,b,a`;其他型別與含換行的字串不存。
pub fn encode(v: &Value) -> Option<String> {
    Some(match v {
        Value::Bool(b) => format!("b:{}", u8::from(*b)),
        Value::Int(i) => format!("i:{i}"),
        Value::Float(f) => format!("f:{f}"),
        Value::String(s) if !s.contains(['\n', '\r']) => format!("s:{s}"),
        Value::Color(c) => format!("c:{},{},{},{}", c.r, c.g, c.b, c.a),
        _ => return None,
    })
}

pub fn decode(text: &str) -> Option<Value> {
    let (kind, rest) = text.split_once(':')?;
    Some(match kind {
        "b" => Value::Bool(rest == "1"),
        "i" => Value::Int(rest.parse().ok()?),
        "f" => Value::Float(rest.parse().ok()?),
        "s" => Value::String(rest.to_owned()),
        "c" => {
            let mut n = rest.split(',').map(|v| v.parse::<f32>());
            let mut next = || n.next()?.ok();
            Value::Color(Rgba { r: next()?, g: next()?, b: next()?, a: next()? })
        }
        _ => return None,
    })
}

/// 工具狀態的一組 `key=value`。
pub type State = BTreeMap<String, String>;

/// 把 `state` 存進偏好設定,鍵前面加 `prefix.`(先清掉舊的)。
pub fn save(prefix: &str, state: &State) {
    prefs::replace_prefix(&format!("{prefix}."), state);
}

pub fn load(prefix: &str) -> State {
    prefs::with_prefix(&format!("{prefix}."))
}

/// 沒設定 `undo-size` 時的上限(MiB),給偏好設定顯示。
pub fn default_undo_mb() -> u64 {
    MemEngine::default_undo_size() >> 20
}

/// 偏好設定 `undo-levels`(步數)與 `undo-size`(MiB)套到引擎。
pub(crate) fn apply_resources(engine: &MemEngine) {
    let number = |key: &str| prefs::get(key).and_then(|v| v.parse::<u64>().ok());
    if let Some(levels) = number("undo-levels") {
        engine.set_undo_levels(levels);
    }
    if let Some(mb) = number("undo-size") {
        engine.set_undo_size(mb.saturating_mul(1 << 20));
    }
}

/// 偏好設定的 Default Image Grid(沒設定的欄位用 GIMP 的預設)。
pub fn default_grid() -> Grid {
    let number = |key: &str, fallback: f64| prefs::get(key).and_then(|v| v.parse::<f64>().ok()).unwrap_or(fallback);
    let d = Grid::default();
    let styles = [GridStyle::Intersections, GridStyle::Dots, GridStyle::OnOffDash, GridStyle::DoubleDash, GridStyle::Solid];
    let hex = |key: &str| prefs::get(key).and_then(|v| u32::from_str_radix(&v, 16).ok()).map(|c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]);
    Grid {
        style: prefs::get("grid-style").and_then(|v| v.parse::<usize>().ok()).and_then(|i| styles.get(i).cloned()).unwrap_or(d.style),
        xspacing: number("grid-xspacing", d.xspacing).max(1.0),
        yspacing: number("grid-yspacing", d.yspacing).max(1.0),
        xoffset: number("grid-xoffset", d.xoffset),
        yoffset: number("grid-yoffset", d.yoffset),
        color: hex("grid-color").unwrap_or(d.color),
        bgcolor: hex("grid-bgcolor").unwrap_or(d.bgcolor),
    }
}
