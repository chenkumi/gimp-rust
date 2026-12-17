//! 文件模型的**唯讀快照**。UI 用它畫圖層面板、屬性欄;拿到後可以放心在任何執行緒讀。
//!
//! 效能要求:`Engine::document` 必須是 O(1)(取一個 `Arc`),**不可**在每次筆刷取樣時複製圖層樹。
//! 實作上建議把圖層樹放在持久化資料結構(`im` / `rpds`)或 `ArcSwap` 後面,
//! 修改時只複製變動的路徑。這是 `Arc` 本身不保證的,所以寫在這裡當契約。

use std::sync::Arc;

use crate::color::{BlendSpace, ColorSpace, PixelFormat};
use crate::command::Value;
use crate::geometry::{Point, Rect, Size};
use crate::ids::{DocId, EffectId, HistoryId, LayerId, Revision};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    Difference,
    // …依 GIMP 清單補齊;每個模式用 golden image 對照驗證。
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LayerKind {
    Raster,
    Group,
    Text,
}

/// 圖層上的一個非破壞性濾鏡。圖層的 `effects` 由下到上依序套用。
/// 這是 GIMP 3 的模型(每個圖層一串有序濾鏡,可隨時改參數、停用,或「合併」進像素),
/// **不是**任意節點圖。通用運算圖若有需要,是在這個模型之上的擴充。
#[derive(Clone, Debug, PartialEq)]
pub struct EffectInfo {
    pub id: EffectId,
    /// 已註冊的程序名稱,且該程序的 `ProcedureInfo::effect_capable` 必須為 true。
    pub procedure: String,
    pub args: Vec<(String, Value)>,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayerInfo {
    pub id: LayerId,
    pub name: String,
    pub kind: LayerKind,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    /// 圖層左上角在文件中的位置。
    pub offset: Point,
    pub size: Size,
    pub has_mask: bool,
    pub effects: Vec<EffectInfo>,
    /// 浮動選取(附著在別的圖層上、尚未錨定)。
    pub floating: bool,
    /// 只有群組圖層有子層;由上到下排列。
    pub children: Vec<LayerInfo>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DocumentInfo {
    pub id: DocId,
    pub name: String,
    pub size: Size,
    /// 圖層像素的儲存格式(各圖層可以不同時,這是文件預設)。
    pub format: PixelFormat,
    pub color_space: ColorSpace,
    pub blend_space: BlendSpace,
    /// 頂層圖層,由上到下。
    pub layers: Vec<LayerInfo>,
    pub active_layer: Option<LayerId>,
    /// 選取範圍外框;`None` = 沒有選取。
    pub selection_bounds: Option<Rect>,
    /// 內容版本,每次提交(含 Undo/Redo)加一。用來判斷快取與非同步結果是否過期。
    pub revision: Revision,
    /// 目前所在的歷史狀態。回到同一狀態時相同。
    pub history: HistoryId,
    /// 最後一次成功存檔時的歷史狀態;從未存檔為 `None`。
    pub saved_history: Option<HistoryId>,
}

/// 選取邊界的輪廓(虛線框用),由 [`crate::Engine::selection_outline`] 回傳。
///
/// 每個迴圈是封閉折線的轉角頂點(格點,文件座標,首尾不重複),貼齊像素邊緣;
/// 選中的區域在行進方向的左手邊(y 向下)。沒有選取時 `loops` 為空。
/// 判定「選中」的門檻對齊 GIMP:遮罩值大於 0.5。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionOutline {
    /// 這份輪廓對應的文件版本;與 `SelectionChanged` 事件的 `revision` 比對即可判斷是否過期。
    pub revision: Revision,
    pub loops: Vec<Vec<Point>>,
}

impl DocumentInfo {
    /// 是否有未存檔的修改。「存檔 → 修改 → Undo 回存檔狀態」時為 false。
    pub fn is_dirty(&self) -> bool {
        self.saved_history != Some(self.history)
    }
}

pub type DocumentSnapshot = Arc<DocumentInfo>;
