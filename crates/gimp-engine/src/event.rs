//! 引擎 → 前端的通知。前端訂閱後,依事件更新介面,**不要輪詢**。
//!
//! 事件只帶「哪裡變了、變到哪個版本」,不帶資料:要資料就用 `Engine::document` 取快照、
//! 用 `Engine::render_tiles` 取分塊。所有會改內容的事件都帶 [`Revision`],
//! 前端可以據此丟棄過期的非同步結果。
//!
//! ## 背壓
//!
//! 每個訂閱者有**有界**佇列(容量由 [`SubscribeOptions`] 決定)。高頻筆刷每秒可產生大量事件,
//! 所以引擎在投遞時依 [`Delivery`] 合併或丟棄舊事件;只有 `Guaranteed` 的事件一定送達。
//! 如果訂閱者落後到連合併都放不下,引擎丟棄佇列並送出 [`EngineEvent::Resync`]:
//! 收到後前端要重新取該文件的快照與可見分塊,而不是試圖補回遺漏的事件。

use crate::geometry::Rect;
use crate::ids::{DocId, HistoryId, Revision, TaskId};
use crate::task::TaskState;

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum EngineEvent {
    DocumentOpened(DocId),
    DocumentClosed(DocId),
    /// 圖層樹或屬性變了(新增、刪除、排序、改名、透明度、效果堆疊…)。重新取 `DocumentInfo`。
    StructureChanged { doc: DocId, revision: Revision },
    /// 像素變了。`region` 是**文件座標**的髒區域;UI 據此讓對應分塊失效。
    PixelsChanged { doc: DocId, revision: Revision, region: Rect },
    SelectionChanged { doc: DocId, revision: Revision },
    /// 開啟中的交易改變了畫面(筆刷拖曳中的筆劃):`region` 是**文件座標**的髒區域。
    /// 交易被放棄(回復)時也會送出,範圍是交易動過的全部區域,前端要重拉 `include_pending` 的畫面才會回到已提交的內容。
    /// 提交時不會另送:提交本身的 `PixelsChanged` 就夠了,而且畫面內容與預覽相同(版本號也相同)。
    PreviewChanged { doc: DocId, region: Rect },
    /// Undo / Redo 狀態或歷史位置變了。
    HistoryChanged { doc: DocId, history: HistoryId },
    /// 任務狀態或進度變了。`fraction` 為 0.0–1.0。
    TaskChanged { task: TaskId, doc: Option<DocId>, state: TaskState, fraction: f32, label: String },
    /// 命令失敗或外掛回報的非致命訊息。
    Message { level: MessageLevel, text: String },
    /// 訂閱者落後而遺失事件。`None` = 全部文件。收到後必須重新同步,見模組說明。
    Resync { doc: Option<DocId> },
}

/// 事件的投遞策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// 一定送達,不合併、不丟棄。
    Guaranteed,
    /// 同一文件、同一類型的待投遞事件合併成一個;`PixelsChanged` 與 `PreviewChanged` 的 `region` 取聯集,`revision` 取最新。
    CoalescePerDoc,
    /// 只保留最新的一個(進度)。
    LatestOnly,
}

impl EngineEvent {
    pub fn delivery(&self) -> Delivery {
        match self {
            Self::DocumentOpened(_) | Self::DocumentClosed(_) | Self::Message { .. } | Self::Resync { .. } => {
                Delivery::Guaranteed
            }
            // 任務結束(成功 / 失敗 / 取消)必須送達;執行中的進度可以丟舊的。
            Self::TaskChanged { state, .. } if state.is_finished() => Delivery::Guaranteed,
            Self::TaskChanged { .. } => Delivery::LatestOnly,
            Self::StructureChanged { .. }
            | Self::PixelsChanged { .. }
            | Self::SelectionChanged { .. }
            | Self::PreviewChanged { .. }
            | Self::HistoryChanged { .. } => Delivery::CoalescePerDoc,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageLevel {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubscribeOptions {
    /// 佇列容量(事件數)。
    pub capacity: usize,
}

impl Default for SubscribeOptions {
    fn default() -> Self {
        Self { capacity: 256 }
    }
}
