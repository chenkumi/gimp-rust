//! 擴充點:引擎向內(內建功能)與向外(外掛)開放的介面。
//!
//! 內建濾鏡、檔案格式與外掛**實作同一組 trait**,所以先做成內建 crate,
//! 等介面穩定後,同一個 trait 再包成 WASM 或獨立行程外掛即可,不用重寫。

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use crate::color::{BlendSpace, ColorSpace, PixelFormat};
use crate::command::{ProcedureCall, Value};
use crate::error::{EngineError, Result};
use crate::geometry::{Point, Rect, Size, TileCoord};
use crate::ids::{DocId, LayerId};
use crate::model::{BlendMode, DocumentInfo};

// ───────────────────────── 程序(濾鏡 / 工具 / 腳本)─────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamType {
    Bool,
    Int,
    Float,
    String,
    Color,
    Rect,
    /// 同一文件裡的另一個圖層(濾鏡的第二張輸入圖)。
    Layer,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParamSpec {
    pub name: String,
    pub label: String,
    pub ty: ParamType,
    pub default: Option<Value>,
    /// 數值型參數的範圍,UI 據此自動產生滑桿。
    pub range: Option<(f64, f64)>,
}

/// 程序的介面版本。名稱(穩定識別)與版本分開:參數有不相容改動時加 major,
/// 引擎與腳本可以據此判斷相容性。外掛自己的發行版本是另一回事,不在這裡。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProcedureVersion {
    pub major: u16,
    pub minor: u16,
}

/// 對外掛等外部程式碼的資源限制;超過時以 `EngineError::Plugin` 終止該次呼叫,不影響主程式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResourceLimits {
    pub max_memory_mib: Option<u64>,
    pub timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProcedureInfo {
    /// 全域唯一,建議 `命名空間:名稱`,例如 `gimp:gaussian-blur`、`acme:oil-paint`。
    pub name: String,
    pub version: ProcedureVersion,
    pub label: String,
    /// 選單路徑,例如 `["Filters", "Blur", "Gaussian Blur"]`;空 = 不出現在選單。
    pub menu_path: Vec<String>,
    pub params: Vec<ParamSpec>,
    /// 是否需要作用中的圖層(濾鏡為 true,「開啟檔案」為 false)。
    pub needs_layer: bool,
    /// 能否當作非破壞性效果掛在圖層的效果堆疊上。要求:結果只依賴輸入區域與參數(純函式)。
    pub effect_capable: bool,
    pub limits: ResourceLimits,
}

/// 執行程序時的上下文:程序透過它存取影像,**不能**直接碰文件。
pub struct ProcedureContext<'a> {
    pub doc: Option<DocId>,
    pub layer: Option<LayerId>,
    /// 目前選取範圍的外框;`None` = 全圖。程序應只處理這個範圍(引擎寫入時會再做遮罩)。
    pub region: Option<Rect>,
    pub image: &'a mut dyn ImageAccess,
    /// `Sync`:程序常把分塊丟給多個工作執行緒,執行緒內也要能回報進度與檢查取消(垂直切片驗證時發現)。
    pub progress: &'a (dyn Fn(f32, &str) + Sync),
    /// 輪詢是否已被取消;長迴圈應定期檢查。`Sync` 理由同上。
    pub is_cancelled: &'a (dyn Fn() -> bool + Sync),
}

pub type Args = BTreeMap<String, Value>;

/// [`Procedure::tile_margin`] 回這個值以上表示要看整個圖層。
pub const WHOLE_LAYER: u32 = 1 << 20;

pub trait Procedure: Send + Sync {
    fn info(&self) -> &ProcedureInfo;

    /// 第三方外掛的實作代號;內建實作是 `None`。
    fn plugin_id(&self) -> Option<&str> {
        None
    }

    // 以下是濾鏡對自己的宣告:引擎只看這些,不依名稱判斷,所以替換同名濾鏡的實作可以有不同的行為。

    /// 結果只依像素本身、和位置與其他像素無關:效果堆疊可以把每個分塊當成一張小圖各自重算。
    fn pointwise(&self) -> bool {
        false
    }

    /// 當非破壞性濾鏡、又不裁切時,輸出比輸入往外長多少像素:左、上、右、下。
    fn output_growth(&self, args: &Args) -> [u32; 4] {
        match self.tile_margin(args) {
            Some(m) if m < WHOLE_LAYER => [m; 4],
            _ => [0; 4],
        }
    }

    /// 加上濾鏡時沒指定要不要裁切時的預設:會取樣鄰近像素的裁切(裁切會清掉前面濾鏡畫到圖層外的像素,
    /// 所以色彩類不裁切)。只看濾鏡、不看參數值,介面的勾選框預設才穩定。
    fn clips_by_default(&self) -> bool {
        self.tile_margin(&Args::new()).is_some_and(|m| m > 0)
    }

    /// 縮小 `scale` 倍的草稿預覽要用的參數;`None` = 不支援草稿。
    fn draft_args(&self, _args: &Args, _scale: f64) -> Option<Args> {
        None
    }

    /// 套到沒有 alpha 色版的圖層時要不要加上 alpha(GEGL 運算的 `needs-alpha`)。
    fn needs_alpha(&self) -> bool {
        false
    }

    /// 要算出 `output` 這塊結果,需要讀取輸入的哪個範圍。
    /// 高斯模糊要回傳 `output.inflate(radius * 3)`,否則分塊交界會出現接縫。
    /// 引擎用它切分塊平行運算、做局部快取失效與即時預覽。預設:只需要同一塊(逐像素運算)。
    fn required_input_region(&self, output: Rect, _args: &Args) -> Rect {
        output
    }

    /// 回傳 `Some(n)`:程序逐分塊運算,一個輸出分塊只依賴它向外 `n` 像素內的輸入(位置以圖層為準),所以效果堆疊可以
    /// 只重算受影響的分塊。預設 `None`(要看整層,或不確定)。
    fn tile_margin(&self, _args: &Args) -> Option<u32> {
        None
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>>;
}

/// 像素緩衝區:緊密排列、格式由 `format` 決定。作為**交換格式**(小區域、匯入匯出)很方便,
/// 不是核心儲存模型;大面積處理請用分塊存取。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PixelBuffer {
    pub size: Size,
    pub format: PixelFormat,
    pub data: Vec<u8>,
}

/// 一個儲存分塊的內容。
#[derive(Clone, Debug)]
pub struct PixelTile {
    pub coord: TileCoord,
    /// 此分塊在**圖層座標**中涵蓋的範圍(邊緣分塊可能不是滿格)。
    pub rect: Rect,
    pub format: PixelFormat,
    /// 緊密排列。`Arc` 共享:讀取不複製;寫入時引擎做 Copy-on-Write。
    pub data: Arc<[u8]>,
}

/// 外掛與程序存取像素的**唯一**通道。
/// 寫入會被引擎自動記進 Undo、依選取遮罩裁切,並發出 `PixelsChanged`。
///
/// 核心操作以**分塊**為單位:稀疏圖層沒寫過的分塊讀回 `None`(視為全透明),不會被配置;
/// 程序可以逐塊處理而不必把整層載入記憶體。
pub trait ImageAccess {
    /// 儲存分塊邊長,由引擎決定(可能隨版本或圖層調整),**不可假設為固定值**。
    fn tile_size(&self) -> u32;
    fn layer_format(&self, layer: LayerId) -> Result<PixelFormat>;
    /// 像素值的編碼:`ColorSpace::SRGB` 的圖層存 sRGB 編碼值(非線性精度),`LINEAR_SRGB` 存線性值(線性精度)。
    /// 做混合、模糊、縮放這類要在線性光下計算的程序,要先依它解碼。
    fn layer_color_space(&self, layer: LayerId) -> Result<crate::ColorSpace>;
    /// 圖層目前涵蓋的範圍(圖層座標)。
    fn layer_rect(&self, layer: LayerId) -> Result<Rect>;
    /// 圖層左上角在影像上的位置。
    fn layer_offset(&self, layer: LayerId) -> Result<Point>;

    fn read_tile(&self, layer: LayerId, coord: TileCoord) -> Result<Option<PixelTile>>;
    /// 分塊內每個像素的選取程度(0–255,列優先);`None` = 沒有選取。給要依選取範圍做統計的程序。
    fn selection_tile(&self, _layer: LayerId, _coord: TileCoord) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
    fn write_tile(&mut self, layer: LayerId, tile: &PixelTile) -> Result<()>;

    /// 便利方法:讀取任意矩形(可跨多個分塊)。大面積請改用分塊存取。
    fn read_region(&self, layer: LayerId, region: Rect) -> Result<PixelBuffer>;
    fn write_region(&mut self, layer: LayerId, at: Point, pixels: &PixelBuffer) -> Result<()>;

    /// 影像的所有圖層(由上到下),給要讀寫其他圖層的外掛。
    fn layers(&self) -> Result<Vec<LayerEntry>> {
        Err(EngineError::NotAllowed("listing layers is not available here".into()))
    }

    /// 在 `layer` 上執行另一個程序(外掛回呼引擎);結果和同一次套用一起復原。
    fn call(&mut self, _layer: LayerId, _call: &ProcedureCall) -> Result<()> {
        Err(EngineError::NotAllowed("calling procedures is not available here".into()))
    }
}

/// [`ImageAccess::layers`] 的一筆。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerEntry {
    pub id: LayerId,
    pub name: String,
    /// 可以寫入像素:點陣圖層且沒有鎖定。
    pub writable: bool,
}

/// 內建實作的代號。
pub const BUILTIN: &str = "builtin";

/// 已註冊的程序表。內建功能啟動時註冊;外掛宿主發現外掛後也註冊進來。一個名稱可以有多個實作(第一個是內建的,
/// 其他是替換品),呼叫端只用名稱,拿到的是目前選用的那個。
#[derive(Default)]
pub struct ProcedureRegistry {
    procs: BTreeMap<String, Implementations>,
}

struct Implementations {
    all: Vec<(String, Arc<dyn Procedure>)>,
    active: usize,
}

impl Implementations {
    fn active(&self) -> &Arc<dyn Procedure> {
        &self.all[self.active].1
    }
}

impl ProcedureRegistry {
    pub fn register(&mut self, p: Arc<dyn Procedure>) -> Result<()> {
        let name = p.info().name.clone();
        if self.procs.contains_key(&name) {
            return Err(EngineError::InvalidArgument { name, reason: "procedure name is already registered".into() });
        }
        self.procs.insert(name, Implementations { all: vec![(BUILTIN.to_owned(), p)], active: 0 });
        Ok(())
    }

    /// 替同名的程序加一個實作(不會自動選用)。文件與腳本照舊用原本的參數呼叫,所以替換品要接受原本的全部參數,
    /// 多出來的要有預設值;原本能當非破壞性濾鏡的,替換品也要能。
    pub fn add_implementation(&mut self, id: &str, p: Arc<dyn Procedure>) -> Result<()> {
        let info = p.info();
        let refuse = |reason: String| Err(EngineError::InvalidArgument { name: info.name.clone(), reason });
        let Some(slot) = self.procs.get_mut(&info.name) else {
            return refuse("there is no procedure with this name to replace".into());
        };
        if slot.all.iter().any(|(other, _)| other == id) {
            return refuse(format!("the implementation \"{id}\" is already registered"));
        }
        let original = slot.all[0].1.info();
        if let Some(missing) = original.params.iter().find(|o| !info.params.iter().any(|n| n.name == o.name && n.ty == o.ty)) {
            return refuse(format!("the replacement does not take the parameter \"{}\"", missing.name));
        }
        if let Some(extra) = info.params.iter().find(|n| n.default.is_none() && !original.params.iter().any(|o| o.name == n.name)) {
            return refuse(format!("the new parameter \"{}\" has no default", extra.name));
        }
        if (original.effect_capable && !info.effect_capable) || original.needs_layer != info.needs_layer {
            return refuse("the replacement cannot be used everywhere the original can".into());
        }
        slot.all.push((id.to_owned(), p));
        Ok(())
    }

    /// 選用 `name` 的某個實作。
    pub fn select(&mut self, name: &str, id: &str) -> Result<()> {
        let unknown = || EngineError::InvalidArgument { name: name.to_owned(), reason: format!("there is no implementation \"{id}\"") };
        let slot = self.procs.get_mut(name).ok_or_else(unknown)?;
        slot.active = slot.all.iter().position(|(other, _)| other == id).ok_or_else(unknown)?;
        Ok(())
    }

    /// `name` 的所有實作:代號與資訊,內建的在最前面。
    pub fn implementations(&self, name: &str) -> impl Iterator<Item = (&str, &ProcedureInfo)> {
        self.procs.get(name).into_iter().flat_map(|slot| slot.all.iter().map(|(id, p)| (id.as_str(), p.info())))
    }

    pub fn get(&self, name: &str) -> Option<&Arc<dyn Procedure>> {
        self.procs.get(name).map(Implementations::active)
    }

    pub fn list(&self) -> impl Iterator<Item = &ProcedureInfo> {
        self.procs.values().map(|slot| slot.active().info())
    }
}

// ───────────────────────── 檔案格式 ─────────────────────────

/// 一個格式**能完整保存什麼**。引擎據此在匯出前計算會遺失的內容([`LossWarning`])。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FormatCapabilities {
    pub layers: bool,
    pub groups: bool,
    pub masks: bool,
    pub blend_modes: bool,
    pub text: bool,
    pub effects: bool,
    pub paths: bool,
    pub selections_and_channels: bool,
    pub color_profiles: bool,
    pub high_precision: bool,
    pub animation: bool,
    pub metadata: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LossKind {
    LayersFlattened,
    GroupsLost,
    MasksApplied,
    BlendModesLost,
    TextRasterized,
    EffectsMerged,
    PathsLost,
    ColorProfileLost,
    PrecisionReduced,
    MetadataLost,
}

/// 檔案裡的一個非破壞性濾鏡(欄位意義見 [`crate::EffectInfo`])。
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedEffect {
    pub procedure: String,
    pub args: Args,
    pub enabled: bool,
    pub opacity: f32,
    pub mode: Option<crate::BlendMode>,
    pub mask: Option<PixelBuffer>,
    pub clip: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LossWarning {
    pub kind: LossKind,
    pub detail: String,
}

/// 載入時的圖層節點。圖層樹原樣保留,**不可**在載入階段攤平。
pub struct LoadedLayer {
    /// 連結圖層的來源檔(XCF 的 `PROP_LINK_LAYER`)。
    pub link: Option<crate::model::LinkInfo>,
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub flags: crate::model::LayerFlags,
    pub opacity: f32,
    pub blend: BlendMode,
    pub offset: Point,
    /// 圖層有沒有 Alpha 色版(XCF 的圖層型態 RGB / GRAY 沒有,RGBA / GRAYA 有)。
    pub has_alpha: bool,
    /// 引擎不認得、要原樣存回去的圖層資料。
    pub extra: Vec<ExtraBlock>,
    /// 圖層遮罩(`PixelFormat::GRAY8`,與圖層同大),沒有則為 `None`。
    pub mask: Option<PixelBuffer>,
    /// 遮罩的狀態(`PROP_SHOW_MASK` / `PROP_EDIT_MASK` / `PROP_APPLY_MASK`)。
    pub mask_show: bool,
    pub mask_edit: bool,
    pub mask_apply: bool,
    /// 非破壞性濾鏡,由下到上。
    pub effects: Vec<LoadedEffect>,
    /// 檔案指定它為作用中圖層(整張圖最多一個;都沒有時引擎選最上面的)。
    pub active: bool,
    /// 文字圖層的文字參數(檔案帶有文字資料時)。
    pub text: Option<crate::TextParams>,
    pub content: LoadedContent,
}

pub enum LoadedContent {
    Raster(PixelBuffer),
    Group(Vec<LoadedLayer>),
    Text { text: String, raster: PixelBuffer, extra: Vec<ExtraBlock> },
    /// 向量圖層;`params.path` 是 [`LoadedImage::paths`] 的序號加 1。
    Vector { params: crate::VectorParams, raster: PixelBuffer },
}

/// 引擎看不懂、但必須在存檔時原樣寫回的資料(未知的 XCF 屬性、其他軟體的擴充區塊)。
/// 這是長期格式相容的保險:讀進來、帶著走、寫回去,不遺失。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtraBlock {
    pub key: String,
    pub data: Vec<u8>,
}

/// 載入的自訂通道(灰階遮罩,與影像同大,精度同檔案)與它的疊色屬性。
pub struct LoadedChannel {
    pub name: String,
    pub mask: PixelBuffer,
    pub color: crate::Rgba,
    pub visible: bool,
    pub show_masked: bool,
    pub color_tag: u8,
    pub lock_pixels: bool,
    pub lock_position: bool,
    /// 檔案指定它為編輯目標。
    pub active: bool,
}

pub struct LoadedImage {
    /// 索引色影像的色表。
    pub colormap: Option<Vec<[u8; 3]>>,
    pub size: Size,
    pub format: PixelFormat,
    pub color_space: ColorSpace,
    /// 該格式中嵌入的 ICC 描述檔原始資料,引擎會註冊並引用。
    pub icc_profile: Option<Vec<u8>>,
    pub blend_space: BlendSpace,
    pub layers: Vec<LoadedLayer>,
    /// 選取遮罩(灰階)與自訂通道。
    pub selection: Option<PixelBuffer>,
    pub channels: Vec<LoadedChannel>,
    /// 檔案裡的路徑(`id` 由引擎重新配發)與目前路徑在清單裡的位置。
    pub paths: Vec<crate::PathInfo>,
    pub active_path: Option<usize>,
    /// 檔案裡的取樣點(`id` 由引擎重新配發)。
    pub sample_points: Vec<crate::SamplePoint>,
    pub metadata: BTreeMap<String, String>,
    pub extra: Vec<ExtraBlock>,
    /// 檔案帶來的版面資訊;檔案沒有就維持預設(解析度 300 ppi、英吋、沒有輔助線、預設格線)。
    pub resolution: Option<crate::Resolution>,
    pub unit: Option<crate::Unit>,
    pub guides: Vec<(crate::Orientation, i32)>,
    pub grid: Option<crate::Grid>,
    pub comment: String,
    /// 檔案帶來的軟校樣設定;沒有就是預設。
    pub simulation: crate::Simulation,
}

/// 唯讀輸入給 `save` 用,避免格式實作持有引擎內部結構。
pub struct SaveInput<'a> {
    pub info: &'a DocumentInfo,
    /// 取某個圖層的完整像素,或合成後的整張圖(`None`)。
    pub read_layer: &'a dyn Fn(Option<LayerId>) -> Result<PixelBuffer>,
    /// 取某個圖層的遮罩(`PixelFormat::GRAY8`),沒有遮罩為 `None`。
    pub read_mask: &'a dyn Fn(LayerId) -> Result<Option<PixelBuffer>>,
    /// 取某個自訂通道(`PixelFormat::GRAY8`,與影像同大)。
    pub read_channel: &'a dyn Fn(crate::ChannelId) -> Result<PixelBuffer>,
    /// 載入時保留下來、要原樣寫回的資料。
    pub extra: &'a [ExtraBlock],
}

pub trait FileFormat: Send + Sync {
    fn name(&self) -> &str;
    /// 小寫、不含點,例如 `["xcf"]`、`["jpg", "jpeg"]`。
    fn extensions(&self) -> &[&str];
    /// 依檔頭位元組判斷是否為此格式(優先於副檔名)。
    fn probe(&self, header: &[u8]) -> bool;
    fn capabilities(&self) -> FormatCapabilities;
    fn can_read(&self) -> bool {
        true
    }
    fn can_write(&self) -> bool;
    /// 是否為可完整保存可編輯文件的原生格式(決定它走 `SaveDocument` 還是 `ExportImage`)。
    fn is_native(&self) -> bool {
        false
    }
    fn load(&self, source: &mut dyn Read, path_hint: Option<&Path>) -> Result<LoadedImage>;
    /// 帶匯入選項的開檔(使用者對匯入詢問的回答);沒有選項的格式照 `load`。
    fn load_with(&self, source: &mut dyn Read, path_hint: Option<&Path>, options: &Args) -> Result<LoadedImage> {
        let _ = options;
        self.load(source, path_hint)
    }
    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()>;
}

// ───────────────────────── 外掛宿主 ─────────────────────────

/// 外掛宿主:把「外部的程式碼」轉成 [`Procedure`]。
/// 實作可以是 WASM(wasmtime)、獨立行程 + IPC、或嵌入式腳本(Python / Lua)。
/// 引擎不關心外掛怎麼跑,只要宿主能列出程序並代為執行,並遵守 `ProcedureInfo::limits`。
pub trait PluginHost: Send + Sync {
    /// 宿主名稱,例如 `wasm`、`process`。
    fn name(&self) -> &str;

    /// 掃描目錄,回傳發現的程序。每個回傳的 `Procedure::run` 負責把
    /// 參數序列化給外掛,並處理外掛對 [`ImageAccess`] 的請求。
    fn discover(&self, dir: &Path) -> Result<Vec<Arc<dyn Procedure>>>;
}
