// SPDX-License-Identifier: GPL-3.0-or-later
//! PSD 的向量圖層:向量遮罩(`vmsk` / `vsms`)變成路徑,純色形狀圖層讀成向量圖層。
//! 依 `psd-load.c` 的 `get_layer_path`、`get_vector_layer`。
//!
//! 和 GIMP 不同:填色也認 `SoCo` 區塊(GIMP 只看 `vscg`);開著填色但沒有純色可用時維持點陣(GIMP 會套預設色)。
//! 線寬照 GIMP 直接用檔案的數值,不換算單位。像素沿用檔案裡畫好的結果,改了路徑或參數才重畫;
//! 子路徑之間的聯集 / 相減等運算沒有對應,重畫時可能和原圖不同。

use gimp_engine::command::{StrokeCap, StrokeJoin, StrokeStyle};
use gimp_engine::{PathId, Rgba, VectorParams, VectorStroke};

use crate::psd_layerdata::{self as layerdata, Data};

/// 圖層紀錄裡和向量有關的區塊。
#[derive(Default)]
pub(crate) struct Blocks {
    /// `vmsk` / `vsms`。
    pub mask: Option<Vec<u8>>,
    /// `vscg`:4 位元組的填色種類,接著 descriptor。
    pub content: Option<Vec<u8>>,
    /// `vstk`。
    pub stroke: Option<Vec<u8>>,
    /// `SoCo`。
    pub solid: Option<Vec<u8>>,
}

/// 向量遮罩的路徑紀錄(版本與旗標之後,格式同路徑資源)。
pub(crate) fn path_records(block: &[u8]) -> &[u8] {
    block.get(8..).unwrap_or_default()
}

/// 可以讀成向量圖層時的參數。
pub(crate) fn params(blocks: &Blocks, path: PathId) -> Option<VectorParams> {
    if blocks.content.is_none() && blocks.stroke.is_none() {
        return None;
    }
    let fill = match &blocks.content {
        Some(c) if c.get(..4) != Some(b"SoCo".as_slice()) => return None,
        Some(c) => layerdata::versioned(c.get(4..)?),
        None => blocks.solid.as_deref().and_then(layerdata::versioned),
    };
    let stroke = blocks.stroke.as_deref().and_then(layerdata::versioned);
    let flag = |key: &str| stroke.as_ref().and_then(|s| s.get(key)).and_then(Data::flag);
    let fill = if flag("fillEnabled").unwrap_or(true) { Some(rgba(fill.as_ref()?)) } else { None };
    let stroke = match &stroke {
        Some(s) if flag("strokeEnabled").unwrap_or(true) => stroke_params(s)?,
        _ => None,
    };
    Some(VectorParams { path, fill, fill_pattern: None, stroke })
}

fn rgba(descriptor: &Data) -> Rgba {
    match layerdata::color(descriptor) {
        gimp_engine::Value::Color(c) => c,
        _ => Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
    }
}

/// 外層 `None`:描邊的內容不是純色,整層不讀成向量圖層;內層 `None`:沒有描邊。
fn stroke_params(s: &Data) -> Option<Option<VectorStroke>> {
    let num = |key: &str, default: f64| s.get(key).and_then(Data::num).unwrap_or(default) as f32;
    let text = |key: &str| s.get(key).and_then(Data::text).unwrap_or("");
    let width = num("strokeStyleLineWidth", 0.0);
    if width <= 0.0 {
        return Some(None);
    }
    let content = s.get("strokeStyleContent")?;
    if !matches!(content, Data::Obj(class, _) if class == "solidColorLayer") {
        return None;
    }
    let dashes = match s.get("strokeStyleLineDashSet") {
        Some(Data::List(l)) => l.iter().filter_map(Data::num).map(|v| v as f32).collect(),
        _ => Vec::new(),
    };
    let style = StrokeStyle {
        cap: match text("strokeStyleLineCapType") {
            "strokeStyleRoundCap" => StrokeCap::Round,
            "strokeStyleSquareCap" => StrokeCap::Square,
            _ => StrokeCap::Butt,
        },
        join: match text("strokeStyleLineJoinType") {
            "strokeStyleRoundJoin" => StrokeJoin::Round,
            "strokeStyleBevelJoin" => StrokeJoin::Bevel,
            _ => StrokeJoin::Miter,
        },
        miter_limit: num("strokeStyleMiterLimit", 10.0),
        dashes,
        dash_offset: num("strokeStyleLineDashOffset", 0.0),
        pattern: None,
    };
    Some(Some(VectorStroke { width, color: rgba(content), style }))
}
