use crate::ids::{DocId, LayerId, Revision};

pub type Result<T, E = EngineError> = std::result::Result<T, E>;

#[derive(Debug)]
#[non_exhaustive]
pub enum EngineError {
    /// ID 不存在或已被刪除。
    DocumentNotFound(DocId),
    LayerNotFound(DocId, LayerId),
    /// 程序名稱未註冊。
    UnknownProcedure(String),
    /// 參數缺少、型別或範圍不符。
    InvalidArgument { name: String, reason: String },
    /// 指令在目前狀態不允許(例如對群組圖層畫筆刷)。
    NotAllowed(String),
    /// 同一份文件已有另一個開啟中的交易(每份文件同時只有一個寫入者)。**不會阻塞等待。**
    DocumentBusy(DocId),
    /// 在舊快照上完成的長時間運算,提交時發現文件已被改動而無法套用。
    Conflict { doc: DocId, based_on: Revision, current: Revision },
    /// 對已 `commit` / `rollback` 的交易再下命令。
    TransactionClosed,
    /// 檔案格式無法辨識或不支援。
    UnsupportedFormat(String),
    Io(std::io::Error),
    /// 外掛當掉、逾時、超出資源限制或違反協定。
    Plugin { procedure: String, message: String },
    /// 使用者或呼叫端取消了長時間作業。
    Cancelled,
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // 這類訊息本身就是給使用者看的句子。
            Self::NotAllowed(message) => f.write_str(message),
            _ => write!(f, "{self:?}"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<std::io::Error> for EngineError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
