//! 引擎的建構設定。這些是**建立引擎時**的參數,不是 `Engine` trait 的一部分:
//! 不同實作(記憶體內測試用、正式用)各自接受,前端不需要知道。

use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct EngineConfig {
    /// 像素資料的記憶體預算;超過時把最久沒用的分塊換出到 `swap_dir`。`None` = 不限制。
    pub memory_budget_mib: Option<u64>,
    /// 換出分塊的磁碟目錄。`None` = 不換出(超過預算時寫入會失敗)。
    pub swap_dir: Option<PathBuf>,
    /// 自動儲存(崩潰復原用的快照)間隔。`None` = 關閉。
    pub autosave_interval: Option<Duration>,
    pub autosave_dir: Option<PathBuf>,
    /// 運算執行緒數。`None` = 依 CPU 核心數。
    pub worker_threads: Option<usize>,
}
