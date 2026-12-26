//! 引擎的對外入口。前端(UI、CLI、MCP…)只認這個 trait。
//!
//! 所有方法取 `&self` 並要求 `Send + Sync`:引擎內部用鎖或獨立執行緒保護狀態,
//! 所以 UI 執行緒、外掛宿主執行緒、腳本可以同時呼叫。
//!
//! 一致性模型(細節見 [`crate::transaction`]):**每份文件單一寫入者、多個快照讀取者**。
//! 讀取(`document`、`render_tiles`、`undo_state`)永遠看到最後一次提交的狀態,不會看到交易中間態。

use crate::LayerId;
use crate::command::Interpolation;
use crate::geometry::Projective;
use crate::Point;
use crate::command::WandOptions;
use std::sync::mpsc::Receiver;

use crate::command::{Command, CommandOutcome, ProcedureCall};
use crate::error::Result;
use crate::event::{EngineEvent, SubscribeOptions};
use crate::extension::{FormatCapabilities, LossWarning, ProcedureInfo};
use crate::ids::{DocId, HistoryId, ProfileId, RecoveryId, TaskId};
use crate::model::{DocumentSnapshot, SelectionOutline};
use crate::render::{RenderBatch, RenderRequest, TileVersion};
use crate::task::TaskHandle;
use crate::transaction::Transaction;
use crate::undo::UndoState;

/// 檔案格式的摘要(開啟 / 儲存對話框的篩選器用)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatInfo {
    pub name: String,
    pub extensions: Vec<String>,
    pub can_read: bool,
    pub can_write: bool,
    pub is_native: bool,
    pub capabilities: FormatCapabilities,
}

/// 崩潰後可復原的一份文件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoverableDocument {
    pub id: RecoveryId,
    pub name: String,
    /// 最後一次自動儲存的時間(自 Unix epoch 的秒數)。
    pub saved_at_unix: u64,
}

pub trait Engine: Send + Sync {
    // ── 執行 ──────────────────────────────────────────────

    /// 把 `command` 當作**單一命令交易**同步執行,成功時已記入 Undo、已發出事件。
    /// 適合 CLI 與腳本;UI 請用 [`Engine::submit`],以免阻塞介面執行緒。
    /// 文件已有開啟中的交易時回傳 `EngineError::DocumentBusy`。
    fn execute(&self, command: Command) -> Result<CommandOutcome>;

    /// 以名稱呼叫程序(等同 `Command::Call`)。給選單與腳本用的捷徑。
    fn call(&self, call: ProcedureCall) -> Result<CommandOutcome> {
        self.execute(Command::Call(call))
    }

    /// 非阻塞提交。回傳時 `TaskHandle::id()` 已可用,所以可以立刻取消;
    /// 進度與結果也會以 `EngineEvent::TaskChanged` 通知。
    fn submit(&self, command: Command) -> Result<Box<dyn TaskHandle>>;

    /// 依 ID 取消任務(UI 的取消按鈕只有 ID 時用)。
    fn cancel(&self, task: TaskId);

    // ── 交易 ──────────────────────────────────────────────

    /// 開始一個交易,之後的命令合併成**一個** Undo 步驟。
    /// 文件已有開啟中的交易時回傳 `DocumentBusy`。Drop 未提交的交易 = 回復。
    fn transaction(&self, doc: DocId, label: &str) -> Result<Box<dyn Transaction>>;

    // ── Undo ──────────────────────────────────────────────

    fn undo(&self, doc: DocId) -> Result<()>;
    fn redo(&self, doc: DocId) -> Result<()>;
    /// 跳到歷史面板中的任一狀態。
    fn goto_history(&self, doc: DocId, state: HistoryId) -> Result<()>;
    fn undo_state(&self, doc: DocId) -> Result<UndoState>;
    /// Edit > Clear Undo History(`gimp_image_undo_free`):丟掉復原與重做的步驟,目前的內容與是否已存檔不變。
    fn clear_history(&self, doc: DocId) -> Result<()>;
    fn components(&self, doc: DocId) -> Result<crate::command::Components>;
    /// 路徑寫成 SVG 文字(`gimp_path_export_string`);`path` 是 `None` 時是全部。
    fn export_paths(&self, doc: DocId, path: Option<crate::PathId>) -> Result<String>;

    // ── 查詢(唯讀快照)────────────────────────────────────

    fn documents(&self) -> Vec<DocId>;
    /// O(1):取最後一次提交的快照,見 [`crate::model`] 的效能契約。
    fn document(&self, doc: DocId) -> Result<DocumentSnapshot>;

    /// 目前選取的輪廓(虛線框)。成本與邊界長度成正比,不是與文件面積成正比;
    /// 呼叫端應在 `SelectionChanged` 之後才重取,並快取到下一次變動。
    fn selection_outline(&self, doc: DocId) -> Result<SelectionOutline>;

    /// 浮動選取的邊界(Alpha 過半的區域,文件座標,裁在畫布內);沒有浮動選取時 `loops` 為空。成本與浮動圖層的
    /// 大小成正比,呼叫端不可在 UI 執行緒呼叫。
    fn floating_outline(&self, doc: DocId) -> Result<SelectionOutline>;

    /// 魔術棒在 `at` 會選到的區域的輪廓(不含羽化),**不改變選取**;拖曳調門檻時的預覽用。
    /// `level` > 0 時每 2^level 個像素取一個樣(頂點仍是文件座標),供預覽顯示用:比 2^level 還細的線可能漏掉。
    /// 成本與取樣數成正比,呼叫端不可在 UI 執行緒呼叫。
    fn wand_outline(&self, doc: DocId, layer: LayerId, at: Point, options: &WandOptions, level: u8) -> Result<SelectionOutline>;

    /// 只影響顯示的變形預覽(`include_pending` 的渲染看得到):不改文件、不占寫入權;任何提交或 Undo / Redo
    /// 都會清掉它。`None` 取消。畫面是顯示解析度的近似值。
    fn preview_transform(&self, doc: DocId, transform: Option<(LayerId, Projective, Interpolation)>) -> Result<()>;

    /// 之後的變形預覽怎麼畫:`on_top` = 疊在整張影像上面(Normal、以 `opacity`),否則合成在圖層原本的位置。
    fn set_preview_style(&self, _doc: DocId, _on_top: bool, _opacity: f32) -> Result<()> {
        Ok(())
    }

    /// Warp 工具尚未提交的位移圖預覽(語意同 [`preview_transform`](Self::preview_transform)):畫面是顯示解析度的近似值,
    /// 取樣依傳入的內插方式(GIMP 的預覽固定用 Nearest,除非開了高品質預覽)。預設實作什麼都不做。
    fn preview_warp(&self, _doc: DocId, _warp: Option<(LayerId, std::sync::Arc<crate::warp::WarpMap>, Interpolation)>) -> Result<()> {
        Ok(())
    }

    // ── 顯示 ──────────────────────────────────────────────

    /// 取得涵蓋 `request.region` 的已合成分塊。`known` 是呼叫端已持有的分塊版本:
    /// 版本相同的分塊不會重複回傳(列在 `RenderBatch::unchanged`)。
    /// 整個批次來自同一個一致的快照,`RenderBatch::revision` 標明版本。可平行呼叫。
    /// `request.include_pending` 為 `true` 時,畫面包含開啟中交易的未提交修改(即時預覽)。
    fn render_tiles(&self, request: &RenderRequest, known: &[TileVersion]) -> Result<RenderBatch>;

    // ── 事件 ──────────────────────────────────────────────

    /// 訂閱事件。每個訂閱者有自己的**有界**佇列與背壓規則,見 [`crate::event`];
    /// 接收端被丟棄就自動取消訂閱。
    fn subscribe(&self, options: SubscribeOptions) -> Receiver<EngineEvent>;

    // ── 能力探索(選單、命令面板、腳本用)────────────────

    /// 所有已註冊的程序(內建 + 外掛),含參數規格與選單路徑。
    fn procedures(&self) -> Vec<ProcedureInfo>;

    // ── 筆刷資源(全域,不屬於任何文件)─────────────────

    /// 登錄一支筆刷(`.gbr` 檔的位元組),之後 `BrushSettings::brush` 可用它的名稱。同名的取代舊的。
    /// 不支援筆刷檔的實作回傳 `UnsupportedFormat`。
    /// 把筆刷從庫裡拿掉(檔案由呼叫端處理);沒有這支或是內建的回傳 `false`。
    fn remove_brush(&self, _name: &str) -> bool {
        false
    }

    /// 筆刷原生大小的 8 位元遮罩(寬、高、覆蓋率)。
    fn brush_mask(&self, _name: &str) -> Option<(usize, usize, Vec<u8>)> {
        None
    }

    fn register_brush(&self, _gbr: &[u8]) -> Result<crate::model::BrushInfo> {
        Err(crate::EngineError::UnsupportedFormat("brush files".into()))
    }
    /// 已登錄的筆刷(不含內建的 `"round"` 生成式圓形筆刷)。
    fn brushes(&self) -> Vec<crate::model::BrushInfo> {
        Vec::new()
    }
    fn formats(&self) -> Vec<FormatInfo>;

    /// 匯出前預覽:以指定格式輸出這份文件會遺失哪些內容。空 = 無損。
    fn check_export(&self, doc: DocId, format: &str) -> Result<Vec<LossWarning>>;

    // ── 色彩描述檔 ────────────────────────────────────────

    /// 註冊一個 ICC 描述檔(同內容重複註冊回傳同一個 ID),之後可用於 `Primaries::Icc`。
    fn register_icc_profile(&self, name: &str, data: &[u8]) -> Result<ProfileId>;

    // ── 崩潰復原 ──────────────────────────────────────────

    fn recoverable_documents(&self) -> Vec<RecoverableDocument>;
    fn recover(&self, id: RecoveryId) -> Result<DocId>;
    /// 放棄復原資料(使用者選擇不復原)。
    fn discard_recovery(&self, id: RecoveryId) -> Result<()>;
}
