//! 交易:把多個命令合併成**一個** Undo 步驟,並保證中間狀態不被別人插進來。
//!
//! 規則:
//!
//! - **每份文件同時只有一個寫入者**。`Engine::transaction` 在文件已有開啟中的交易時
//!   回傳 `EngineError::DocumentBusy`,不阻塞。直接呼叫 `Engine::execute` 也算一次
//!   「單一命令交易」,同樣會遇到 `DocumentBusy`。不同文件互不影響。
//! - 唯讀查詢(`document`、`render_tiles`)不受交易影響,預設看到**最後一次提交**的狀態。
//!   交易內的修改在 `commit` 之前,對其他讀者不可見,**唯一的例外是顯示的即時預覽**:
//!   `RenderRequest::include_pending` 為 `true` 時,`render_tiles` 會回傳含交易未提交修改的畫面
//!   (`RenderBatch::pending = true`),每次 `execute` 後引擎發 `EngineEvent::PreviewChanged`。
//!   預覽只影響畫面;`document()`、Undo 狀態、「有未存檔修改」都仍然只反映已提交的內容。
//! - **Drop 未提交的交易 = `rollback`**,所以中途出錯(`?` 提早返回)不會留下半成品或卡住文件。
//! - 長時間運算(濾鏡)可以在不可變快照上平行執行;提交時若文件在期間被改動,
//!   以 `EngineError::Conflict` 失敗,呼叫端決定重試或放棄。

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::command::{Command, CommandOutcome};
use crate::error::Result;
use crate::ids::{DocId, TransactionId};

pub trait Transaction: Send {
    fn id(&self) -> TransactionId;
    fn doc(&self) -> DocId;

    /// 在交易內執行命令。修改只對本交易可見,直到 `commit`。
    /// 命令失敗不會自動中止交易:呼叫端可以選擇繼續、`rollback` 或直接丟棄。
    fn execute(&mut self, command: Command) -> Result<CommandOutcome>;

    /// 丟掉目前的修改、從交易開始時的狀態重來,但即時預覽的畫面保留到下一個命令發布為止。
    /// 拖曳中一再以新參數重算同一個操作時用;回復再重開交易會先把原圖畫出來,畫面就閃爍。
    fn restart(&mut self) -> Result<()>;

    /// 提交:全部命令成為一個 Undo 步驟,並發出事件。
    fn commit(self: Box<Self>) -> Result<CommandOutcome>;

    /// 放棄所有修改,文件回到交易開始前的狀態,Undo 不留痕跡。
    fn rollback(self: Box<Self>) -> Result<()>;

    /// 取消旗標:別的執行緒設為 true 後,進行中與之後的耗時命令以 `EngineError::Cancelled` 結束,
    /// 交易只能回復。`None` = 不支援。
    fn cancel_flag(&self) -> Option<Arc<AtomicBool>> {
        None
    }
}
