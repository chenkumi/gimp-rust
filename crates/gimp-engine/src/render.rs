//! 顯示用的合成結果。UI 不自己合成圖層:它告訴引擎「我要看哪一塊、什麼縮放層級」,
//! 引擎回傳**已合成、已轉成顯示色彩空間**的分塊,UI 只負責把分塊貼到畫面上。
//!
//! 這與畫布原型的做法一致:分塊 + mip 層 + 版本號,版本沒變就不用重新上傳。
//!
//! 重點:
//!
//! - **顯示分塊與儲存分塊是兩回事**。這裡沒有任何公開的固定尺寸常數;每個分塊自帶 `tile_size`,
//!   引擎可以依後端調整(GPU 友善的 512、或更大)而不破壞 API。儲存分塊見 `ImageAccess::tile_size`。
//! - **所有結果都綁定 [`Revision`]**。UI 送出非同步請求後,若收到的 `revision` 已落後文件目前版本,
//!   就丟棄。同一個 `RenderBatch` 內的分塊來自同一個一致的快照。
//! - **可以回傳 GPU 資源**,讓之後的 GPU 合成後端不必先讀回 CPU 再上傳。

use std::any::Any;
use std::sync::Arc;

use crate::color::ColorSpace;
use crate::geometry::Rect;
use crate::ids::{DocId, Revision};

/// 顯示分塊的像素排列。一律預乘 alpha。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DisplayFormat {
    Bgra8,
    Rgba8,
    /// 廣色域 / HDR 螢幕。
    Rgba16F,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RenderRequest {
    pub doc: DocId,
    /// 0 = 原尺寸;n = 縮小 2^n 倍。
    pub level: u8,
    /// 要涵蓋的範圍,**文件座標**(未縮放)。
    pub region: Rect,
    /// 輸出色彩空間(通常是螢幕的描述檔)。
    pub output: ColorSpace,
    pub format: DisplayFormat,
    /// 偏好 GPU 資源;引擎沒有 GPU 後端時仍會回傳 CPU 像素,呼叫端兩種都要處理。
    pub prefer_gpu: bool,
    /// 即時預覽:該文件有開啟中的交易時,回傳**包含交易尚未提交的修改**的畫面(筆刷拖曳中的筆劃)。
    /// 沒有交易、或交易還沒改過東西時,等同已提交的狀態。`false` = 永遠只看最後一次提交。
    /// 預覽分塊與已提交分塊共用版本號空間,內容相同則版本相同,所以兩種畫面來回切換不會重傳沒變的分塊。
    pub include_pending: bool,
}

/// 顯示分塊的識別。`tx`/`ty` 是以該分塊的 `tile_size` 為單位的格座標。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DisplayTileKey {
    pub level: u8,
    pub tx: u32,
    pub ty: u32,
}

/// UI 已持有的分塊版本,隨請求送回引擎,引擎只回傳變動過的。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileVersion {
    pub key: DisplayTileKey,
    pub version: u64,
}

/// 引擎後端的 GPU 資源(實際型別是 `wgpu::Texture` 之類)。公開 API **不依賴 wgpu**:
/// 持有者以 `downcast_ref` 取回具體型別,只有在 UI 與引擎約定同一個 GPU 後端時才會拿到這個變體。
#[derive(Clone)]
pub struct GpuTile(pub Arc<dyn Any + Send + Sync>);

impl std::fmt::Debug for GpuTile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GpuTile(..)")
    }
}

#[derive(Clone, Debug)]
pub enum TilePixels {
    /// 緊密排列、預乘 alpha(`width * height * 每像素位元組數`)。
    /// 以 `Arc` 共享,UI 保留多久都不影響引擎。
    Cpu(Arc<[u8]>),
    Gpu(GpuTile),
}

/// 一個已合成的顯示分塊。
#[derive(Clone, Debug)]
pub struct RenderedTile {
    pub key: DisplayTileKey,
    /// 這個分塊所屬格線的邊長(該 mip 層像素)。邊緣分塊的 `width`/`height` 可能較小。
    pub tile_size: u32,
    pub width: u32,
    pub height: u32,
    /// 內容版本。同一個 (doc, key) 版本相同,內容必定相同。
    pub version: u64,
    pub pixels: TilePixels,
}

#[derive(Clone, Debug)]
pub struct RenderBatch {
    /// 這批分塊對應的文件版本(同一個一致的快照)。
    pub revision: Revision,
    pub format: DisplayFormat,
    /// 新的或變動過的分塊。
    pub tiles: Vec<RenderedTile>,
    /// 請求範圍內、版本與呼叫端 `known` 相同、因此省略的分塊。
    pub unchanged: Vec<DisplayTileKey>,
    /// `true` = 這批畫面包含未提交的交易修改(見 `RenderRequest::include_pending`)。
    /// 此時 `revision` 仍是**最後一次提交**的版本,預覽本身沒有版本號;前端收到 `PreviewChanged` 就重新拉取。
    pub pending: bool,
}
