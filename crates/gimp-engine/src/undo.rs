//! Undo/Redo 的對外介面。實作策略(分塊版本共享、結構變更記錄、記憶體預算)是引擎內部細節,
//! 草案只規定「前端看得到什麼」。
//!
//! 每份文件一條獨立歷史。一個**交易**(或一個單獨執行的命令)= 一個步驟。
//! 步驟以 [`HistoryId`] 識別,所以 `dirty` 的判斷是「目前的 `HistoryId` 是否等於存檔時的」,
//! 不受 `Revision` 增加影響。

use crate::ids::HistoryId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryStep {
    pub id: HistoryId,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UndoState {
    /// 歷史面板用:由舊到新。
    pub steps: Vec<HistoryStep>,
    /// 目前位置:已套用的步驟數(`steps[..current]` 已生效)。
    pub current: usize,
    /// 目前狀態的 ID;`current == 0` 時是初始狀態的 ID。
    pub current_id: HistoryId,
    /// 初始狀態(尚未套用任何步驟)的 ID,歷史面板的「第 0 列」用它跳回去。
    pub initial_id: HistoryId,
}

impl UndoState {
    pub fn can_undo(&self) -> bool {
        self.current > 0
    }

    pub fn can_redo(&self) -> bool {
        self.current < self.steps.len()
    }

    /// 選單文字「復原 xxx」用。
    pub fn undo_label(&self) -> Option<&str> {
        self.current.checked_sub(1).map(|i| self.steps[i].label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.steps.get(self.current).map(|s| s.label.as_str())
    }
}
