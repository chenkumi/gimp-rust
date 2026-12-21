//! 穩定的物件識別碼與版本號。外部(UI、外掛、腳本)只持有 ID,不持有物件本身。
//! ID 在同一個 Engine 生命週期內不會重複使用,所以過期的 ID 會得到 `NotFound`,不會指到別的物件。

macro_rules! id_type {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub u64);
    };
}

id_type!(/// 一份開啟中的文件(對應 GIMP 的 image)。
    DocId);
id_type!(/// 圖層或圖層群組。
    LayerId);
id_type!(/// 影像的一個自訂通道(儲存的選取範圍,`GimpChannel`)。
    ChannelId);
id_type!(/// 影像的一條路徑(`GimpPath`,舊稱 vectors)。
    PathId);
id_type!(/// 影像的一個取樣點(`GimpSamplePoint`)。
    SamplePointId);
id_type!(/// 影像的一條參考線(`GimpGuide`)。
    GuideId);
id_type!(/// 圖層上的一個濾鏡效果(非破壞性濾鏡堆疊的元素)。
    EffectId);
id_type!(/// 已註冊的 ICC 描述檔。
    ProfileId);
id_type!(/// 一個交易。
    TransactionId);
id_type!(/// 一個背景任務。**在 `submit` 時就已配發**,不必等進度事件。
    TaskId);
id_type!(/// 崩潰復原用:一份可復原的文件。
    RecoveryId);

/// 單調遞增的文件版本,**任何**會改變文件內容的提交都加一(含 Undo/Redo)。
/// 只用來判斷「我手上的資料是不是過期了」,不用來判斷「有沒有未存檔的修改」。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Revision(pub u64);

/// 歷史樹上的一個狀態。Undo/Redo 會在狀態之間移動;**回到同一個狀態,`HistoryId` 相同**。
/// 因此「存檔 → 畫一筆 → Undo」會回到已存檔的 `HistoryId`,`dirty` 隨之恢復為 false,
/// 即使 [`Revision`] 已經增加。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HistoryId(pub u64);
