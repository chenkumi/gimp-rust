//! 背景任務。`Engine::execute` 是阻塞的捷徑(CLI、腳本用);
//! UI 用 [`Engine::submit`](crate::Engine::submit) 取得 [`TaskHandle`],不阻塞、可取消。
//!
//! 排程(執行緒池、Rayon 或其他)是引擎內部的事,公開 API 不規定、也不洩漏任何非同步執行環境。

use crate::command::CommandOutcome;
use crate::error::Result;
use crate::ids::TaskId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    /// 排隊中(例如文件正忙)。取消會直接移出佇列。
    Queued,
    Running,
    /// 已收到取消、正在安全收尾。
    Cancelling,
    /// 運算已完成,正在提交到文件並記入 Undo;此階段**不可再取消**。
    Committing,
    Completed,
    /// 已取消,文件**沒有任何**部分修改、Undo 沒有新步驟。
    Cancelled,
    Failed,
}

impl TaskState {
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled | Self::Failed)
    }
}

/// 一個已提交的任務。`id()` 在 `submit` 回傳時就可用,所以取消不需要等任何事件。
pub trait TaskHandle: Send {
    fn id(&self) -> TaskId;
    fn state(&self) -> TaskState;
    /// 請求取消。對已進入 `Committing` 或已結束的任務沒有效果。
    fn cancel(&self);
    /// 阻塞直到結束,回傳結果。
    fn wait(self: Box<Self>) -> Result<CommandOutcome>;
}
