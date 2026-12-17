//! 命令:前端要引擎做的事。兩種形式,走同一個入口:
//!
//! - [`Command`]:有型別的內建操作(UI 與 CLI 用,編譯期檢查)。
//! - [`ProcedureCall`]:以名稱 + 動態參數呼叫已註冊的程序(腳本、外掛、選單項目用,對應 PDB)。
//!
//! 內建濾鏡既是 `Command::ApplyFilter`,也同時註冊為程序,兩條路徑結果一致。

use std::path::PathBuf;

use crate::color::{BlendSpace, ColorSpace, PixelFormat};
use crate::geometry::{Affine, Point, Rect, Rgba, Size};
use crate::ids::{DocId, EffectId, LayerId, Revision};
use crate::model::{BlendMode, LayerKind};

/// 重新取樣的內插方式(GIMP 的變形工具預設 `Linear`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Interpolation {
    None,
    #[default]
    Linear,
    Cubic,
}

/// 動態參數值(給 [`ProcedureCall`] 與外掛用)。
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Color(Rgba),
    Rect(Rect),
    Doc(DocId),
    Layer(LayerId),
    List(Vec<Value>),
}

/// 以名稱呼叫程序,例如 `ProcedureCall::new("gimp:gaussian-blur").arg("radius", 5.0)`。
#[derive(Clone, Debug, PartialEq)]
pub struct ProcedureCall {
    pub name: String,
    pub args: Vec<(String, Value)>,
}

impl ProcedureCall {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), args: Vec::new() }
    }

    pub fn arg(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.args.push((name.into(), value.into()));
        self
    }
}

macro_rules! value_from {
    ($($t:ty => $v:ident),* $(,)?) => {$(
        impl From<$t> for Value {
            fn from(x: $t) -> Self { Value::$v(x) }
        }
    )*};
}
value_from!(bool => Bool, i64 => Int, f64 => Float, String => String, Rgba => Color, Rect => Rect, DocId => Doc, LayerId => Layer);
impl From<&str> for Value {
    fn from(x: &str) -> Self {
        Value::String(x.to_owned())
    }
}
impl From<i32> for Value {
    fn from(x: i32) -> Self {
        Value::Int(x.into())
    }
}
impl From<f32> for Value {
    fn from(x: f32) -> Self {
        Value::Float(x.into())
    }
}

/// 圖層要插在哪裡。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerPosition {
    Top,
    Above(LayerId),
    Below(LayerId),
    /// 放進群組內最上面。
    IntoGroup(LayerId),
}

/// 只列出要改的欄位;`None` 表示不動。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerPatch {
    pub name: Option<String>,
    pub visible: Option<bool>,
    pub locked: Option<bool>,
    pub opacity: Option<f32>,
    pub blend: Option<BlendMode>,
    pub offset: Option<Point>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskInit {
    White,
    Black,
    FromSelection,
    FromLayerAlpha,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionOp {
    Replace,
    Add,
    Subtract,
    Intersect,
}

/// 魔術棒的選項。預設值就是 GIMP 工具選項的預設值。
///
/// 比較的是非預乘、非線性的 R'G'B' 通道(也就是儲存值 / 255),取三個通道差的最大值,**不含 alpha**。
/// 完全透明的像素預設不選;起點本身完全透明且 `select_transparent` 為真時,改成只比 alpha。
/// 目前只支援 GIMP 的「Composite」比對準則(HSV、LCH、單一通道尚未實作)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WandOptions {
    /// 0–255(GIMP 介面的單位),預設 15。
    pub threshold: f32,
    /// 在 1.0 到 1.5 倍門檻之間做線性漸層,讓邊緣柔和;門檻為 0 時沒有作用。預設開。
    pub antialias: bool,
    /// 起點完全透明時,是否選透明區域。預設開。
    pub select_transparent: bool,
    /// 八鄰接(對角線相鄰也算相連)。預設關,即四鄰接。
    pub diagonal: bool,
    /// 只選與起點相連的區域;關閉時選整張圖所有相近的像素(GIMP 的「依顏色選取」)。預設開。
    pub contiguous: bool,
    /// 取樣整張合成影像而不是單一圖層。預設關。
    pub sample_merged: bool,
    /// 邊緣羽化半徑(像素;GIMP「Feather edges」的半徑,0–100),0 = 不羽化。預設 0。
    pub feather_radius: f32,
}

impl Default for WandOptions {
    fn default() -> Self {
        Self { threshold: 15.0, antialias: true, select_transparent: true, diagonal: false, contiguous: true, sample_merged: false, feather_radius: 0.0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SelectionShape {
    All,
    None,
    Invert,
    Rect(Rect),
    /// 內切於 `rect` 的橢圓。`antialias` 為真時邊緣有 0..255 的漸層(GIMP 的預設),否則是硬邊。
    Ellipse { rect: Rect, antialias: bool },
    /// 修改現有選取(沒有選取時不做事,`op` 不使用):高斯羽化,畫布邊緣以邊緣值延伸。
    Feather { radius: f32 },
    /// 修改現有選取:向外擴張 `radius` 像素(圓形)。
    Grow { radius: u32 },
    /// 修改現有選取:向內收縮 `radius` 像素(圓形);畫布外視為未選取。
    Shrink { radius: u32 },
    /// 由圖層 alpha 產生。
    FromLayerAlpha(LayerId),
    /// 魔術棒(GIMP 的「模糊選取」/「依顏色選取」):取文件座標 `at` 的像素當種子,行為與選項見 [`WandOptions`]。
    /// `layer` 是取樣的圖層(`sample_merged` 時忽略)。
    /// 與其做成程序,不如內建:它需要隨機存取像素與回傳遮罩,而程序介面只有分塊讀寫與像素輸出。
    Wand { layer: LayerId, at: Point, options: WandOptions },
}

/// 筆刷取樣點:座標為文件像素,壓力與傾斜來自輸入裝置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrokeSample {
    pub pos: (f32, f32),
    /// 0.0–1.0;沒有壓感的裝置固定為 1.0。
    pub pressure: f32,
    pub tilt: (f32, f32),
    /// 毫秒,自筆劃開始。
    pub time_ms: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BrushSettings {
    pub brush: String,
    pub size: f32,
    pub hardness: f32,
    pub spacing: f32,
    pub color: Rgba,
    pub erase: bool,
    /// 整筆的不透明度 0..=1(GIMP 的 `Opacity`):同一筆內重疊處不會超過它,分開的兩筆才會疊加。
    pub opacity: f32,
    /// GIMP 的 `Incremental` 繪圖模式:每個印章各自疊加(同一筆重疊處會變深)。`false` = constant。
    pub incremental: bool,
    /// 硬邊(鉛筆):筆刷遮罩非零的像素一律全滿,不抗鋸齒。
    pub hard: bool,
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Command {
    // ── 文件 ──
    NewDocument {
        size: Size,
        format: PixelFormat,
        color_space: ColorSpace,
        blend_space: BlendSpace,
        background: Option<Rgba>,
    },
    /// 開啟**可完整編輯**的文件(XCF 等原生格式;其他格式則等同匯入成新文件)。
    OpenDocument { path: PathBuf },
    /// 儲存成原生格式,保留所有可編輯內容;成功後 `saved_history` 更新。
    SaveDocument { doc: DocId, path: PathBuf },
    /// 輸出成指定格式的**影像結果**(合成後的圖,或格式支援時的多圖層)。
    /// 目標格式放不下的內容會遺失;先用 `Engine::check_export` 取得警告。不改變 `saved_history`。
    ExportImage { doc: DocId, path: PathBuf, format: Option<String>, options: Vec<(String, Value)> },
    /// 把外部檔案的圖層匯入現有文件。
    ImportLayers { doc: DocId, path: PathBuf, at: LayerPosition },
    CloseDocument { doc: DocId },
    ResizeCanvas { doc: DocId, size: Size, offset: Point },

    // ── 圖層 ──
    AddLayer { doc: DocId, name: String, kind: LayerKind, at: LayerPosition },
    RemoveLayer { doc: DocId, layer: LayerId },
    DuplicateLayer { doc: DocId, layer: LayerId },
    MoveLayer { doc: DocId, layer: LayerId, to: LayerPosition },
    MergeDown { doc: DocId, layer: LayerId },
    SetLayer { doc: DocId, layer: LayerId, patch: LayerPatch },
    SetActiveLayer { doc: DocId, layer: LayerId },
    /// 新增或移除圖層遮罩。
    SetLayerMask { doc: DocId, layer: LayerId, mask: Option<MaskInit> },

    // ── 非破壞性濾鏡堆疊 ──
    /// 在圖層的效果堆疊加入一個濾鏡(`at = None` 放最上面)。不改像素,可隨時調整。
    AddEffect { doc: DocId, layer: LayerId, filter: ProcedureCall, at: Option<usize> },
    SetEffect { doc: DocId, layer: LayerId, effect: EffectId, args: Option<Vec<(String, Value)>>, enabled: Option<bool> },
    RemoveEffect { doc: DocId, layer: LayerId, effect: EffectId },
    MoveEffect { doc: DocId, layer: LayerId, effect: EffectId, to: usize },
    /// 把效果「烘焙」進圖層像素(破壞性),`effect = None` 表示全部;之後它們從堆疊移除。
    MergeEffects { doc: DocId, layer: LayerId, effect: Option<EffectId> },

    // ── 選取 ──
    Select { doc: DocId, op: SelectionOp, shape: SelectionShape },

    // ── 影像處理 ──
    /// 破壞性套用濾鏡(等於 `AddEffect` + `MergeEffects`,但只留下一個 Undo 步驟)。
    /// 受選取範圍限制;`region` 再限縮處理範圍。
    ApplyFilter { doc: DocId, layer: LayerId, filter: ProcedureCall, region: Option<Rect> },
    /// 仿射變形並重新取樣(文件座標,正向矩陣)。沒有選取時圖層換成變形後的外框。
    Transform { doc: DocId, layer: LayerId, matrix: Affine, interpolation: Interpolation },
    /// 水平(左右)或垂直(上下)翻轉,軸是圖層(或選取與圖層交集)的中心;不重採樣。
    Flip { doc: DocId, layer: LayerId, horizontal: bool },
    /// 把 `layer` 上選取的像素(沒有選取時整層)剪成浮動選取並清除選取(GIMP 的「浮動選取」)。
    FloatSelection { doc: DocId, layer: LayerId },
    /// 浮動選取疊回它附著的圖層並移除(GIMP 的「錨定圖層」)。
    AnchorFloating { doc: DocId },
    /// 丟掉浮動選取,附著的圖層與選取還原成浮動之前;附著的圖層在浮動之後被改過時失敗。
    CancelFloating { doc: DocId },
    /// 浮動選取變成一般圖層(GIMP 的「浮動選取轉為新圖層」)。
    FloatingToLayer { doc: DocId },
    Fill { doc: DocId, layer: LayerId, color: Rgba },
    /// 油漆桶:填入與 `at`(文件座標)相連、顏色相近的區域(判定同 [`WandOptions`]),受選取範圍限制;
    /// `at = None` 填整個選取範圍。`opacity` 為 0–1,以 Normal 模式疊上。
    BucketFill { doc: DocId, layer: LayerId, at: Option<Point>, color: Rgba, opacity: f32, options: WandOptions },

    // ── 筆刷:一筆劃 = StrokeBegin + 多個 StrokeSegment + StrokeEnd,在同一個交易內 ──
    StrokeBegin { doc: DocId, layer: LayerId, brush: BrushSettings },
    StrokeSegment { doc: DocId, samples: Vec<StrokeSample> },
    StrokeEnd { doc: DocId },

    /// 其他已註冊的程序(外掛、腳本)。
    Call(ProcedureCall),
}

/// 命令執行結果。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandOutcome {
    /// 新建的物件(例如 `NewDocument` 回傳新 `DocId`)。
    pub created_docs: Vec<DocId>,
    pub created_layers: Vec<LayerId>,
    pub created_effects: Vec<EffectId>,
    /// 外掛程序的回傳值。
    pub returns: Vec<Value>,
    /// 本命令提交後的文件版本。
    pub revision: Revision,
}
