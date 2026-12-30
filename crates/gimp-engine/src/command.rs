//! 命令:前端要引擎做的事。兩種形式,走同一個入口:
//!
//! - [`Command`]:有型別的內建操作(UI 與 CLI 用,編譯期檢查)。
//! - [`ProcedureCall`]:以名稱 + 動態參數呼叫已註冊的程序(腳本、外掛、選單項目用,對應 PDB)。
//!
//! 內建濾鏡既是 `Command::ApplyFilter`,也同時註冊為程序,兩條路徑結果一致。

use std::path::PathBuf;

use crate::color::{BlendSpace, ColorSpace, PixelFormat};
use crate::geometry::{Projective, Point, Rect, Rgba, Size};
use crate::ids::{ChannelId, DocId, EffectId, GuideId, LayerId, Revision};
use crate::model::{BlendMode, LayerKind, Orientation, Rotation};

/// 影像的分量開關,順序 R、G、B、A(`gimp_image_set_component_visible` / `_active`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Components {
    /// 看不見的顏色分量顯示成 0,看不見的 Alpha 顯示成不透明(`gimp:mask-components`)。只影響畫面。
    pub visible: [bool; 4],
    /// 沒有啟用的分量,畫圖時不會被改寫(`gimp_drawable_get_active_mask`)。
    pub active: [bool; 4],
}

impl Default for Components {
    fn default() -> Self {
        Components { visible: [true; 4], active: [true; 4] }
    }
}

/// 顯示的色彩管理設定(GIMP 的 View › Color Management 與偏好設定的 Color Management 頁)。
///
/// 轉換路徑:文件描述檔(沒有就是內建 sRGB)→(可選的軟校樣)→ 螢幕描述檔(`None` = 內建 sRGB)。三者都沒有指定、
/// 文件也沒有描述檔時不做任何轉換。
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayColor {
    /// 螢幕的 ICC 描述檔(`None` = sRGB)。
    pub monitor_profile: Option<Vec<u8>>,
    /// 文件 → 螢幕的顯色對應目標(GIMP 的 `display-rendering-intent`,預設相對比色)。
    pub intent: RenderingIntent,
    /// 黑點補償(GIMP 的 `display-use-black-point-compensation`,預設開)。
    pub black_point_compensation: bool,
    /// 軟校樣(View › Color Management › Soft-Proofing):`Some` = 開。模擬的描述檔、顯色對應目標與黑點補償是**每張影像自己的**
    /// (`DocumentInfo::simulation`);影像沒有模擬描述檔時沒有東西可校樣,等於關。
    pub soft_proof: Option<SoftProof>,
    /// View › Color Management › Color-manage this view 關掉:像素原樣送到螢幕,不做任何轉換。
    pub unmanaged: bool,
    /// View > Display Filters > Clip Warning:合成值超出 0–1(或非有限值)的像素改成警告色。只有浮點文件有這種值。
    pub clip_warning: bool,
}

impl Default for DisplayColor {
    fn default() -> Self {
        Self { monitor_profile: None, intent: RenderingIntent::default(), black_point_compensation: true, soft_proof: None, unmanaged: false, clip_warning: false }
    }
}

/// 軟校樣的檢視設定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoftProof {
    /// 色域外的顏色以警告色標示(GIMP 的「Mark out of gamut colors」)。
    pub gamut_check: bool,
    /// 警告色(sRGB,GIMP 的 `out-of-gamut-color`,預設洋紅);GIMP 把這組 sRGB 數值直接當作螢幕輸出值,不隨螢幕描述檔轉換。
    pub alarm: [u8; 3],
}

impl Default for SoftProof {
    fn default() -> Self {
        Self { gamut_check: false, alarm: [255, 0, 255] }
    }
}

/// 色彩轉換的顯色對應目標(`GimpColorRenderingIntent`)。預設同 GIMP 的轉換對話方塊:相對比色(黑點補償預設開)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderingIntent {
    Perceptual,
    #[default]
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

/// 重新取樣的內插方式(GIMP 的變形工具預設 `Linear`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Interpolation {
    None,
    #[default]
    Linear,
    Cubic,
    /// GEGL 的 NoHalo(`gegl-sampler-nohalo.c`):LBB 非線性內插,縮小時與 EWA 混合。
    NoHalo,
    /// GEGL 的 LoHalo(`gegl-sampler-lohalo.c`):sigmoidal 化的三次內插,縮小時與 Robidoux 核的 EWA 混合。
    LoHalo,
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

/// Select > To Path 的進階選項(`plug-ins/selection-to-path` 的同名參數,預設值同它)。
#[derive(Clone, Debug, PartialEq)]
pub struct TraceOptions {
    pub align_threshold: f32,
    pub corner_always_threshold: f32,
    pub corner_surround: u32,
    pub corner_threshold: f32,
    pub error_threshold: f32,
    pub filter_alternative_surround: u32,
    pub filter_epsilon: f32,
    pub filter_iteration_count: u32,
    pub filter_percent: f32,
    pub filter_surround: u32,
    pub keep_knees: bool,
    pub line_reversion_threshold: f32,
    pub line_threshold: f32,
    pub tangent_surround: u32,
}

impl Default for TraceOptions {
    fn default() -> Self {
        Self {
            align_threshold: 0.5,
            corner_always_threshold: 60.0,
            corner_surround: 4,
            corner_threshold: 100.0,
            error_threshold: 0.4,
            filter_alternative_surround: 1,
            filter_epsilon: 10.0,
            filter_iteration_count: 4,
            filter_percent: 0.33,
            filter_surround: 2,
            keep_knees: false,
            line_reversion_threshold: 0.01,
            line_threshold: 0.5,
            tangent_surround: 3,
        }
    }
}

/// `StrokeWithBrush` 描的對象。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeSource {
    Selection,
    Path(crate::PathId),
}

/// 線的端點(`GimpCapStyle`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StrokeCap {
    #[default]
    Butt,
    Round,
    Square,
}

/// 線的轉角(`GimpJoinStyle`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StrokeJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

/// 描線的線型(`GimpStrokeOptions`;預設值同它:對接端點、斜接轉角、斜接上限 10、實線)。
#[derive(Clone, Debug, PartialEq)]
pub struct StrokeStyle {
    pub cap: StrokeCap,
    pub join: StrokeJoin,
    /// 斜接超過線寬的這個倍數就改成斜切(`miter-limit`)。
    pub miter_limit: f32,
    /// 虛線:實、虛交替的長度,以**線寬**為單位(`GimpDashPattern`);空 = 實線。
    pub dashes: Vec<f32>,
    /// 虛線起點的位移,同樣以線寬為單位(`dash-offset`)。
    pub dash_offset: f32,
    /// 用圖樣描(`GimpStrokeOptions` 的 pattern 樣式);`None` = 單色。*Stroke Selection*、路徑描邊與形狀使用。
    pub pattern: Option<std::sync::Arc<crate::pattern::Pattern>>,
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self { cap: StrokeCap::Butt, join: StrokeJoin::Miter, miter_limit: 10.0, dashes: Vec::new(), dash_offset: 0.0, pattern: None }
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
    pub lock_position: Option<bool>,
    pub lock_alpha: Option<bool>,
    pub lock_visibility: Option<bool>,
    /// `GimpColorTag`(0..=8)。
    pub color_tag: Option<u8>,
    pub clip_to_backdrop: Option<bool>,
    pub clip_to_layer: Option<bool>,
    /// 明確指定 Union(`GIMP_LAYER_COMPOSITE_UNION`);和上面兩個旗標都不開時才有意義。
    pub composite_union: Option<bool>,
    /// 混合範圍;`Some(None)` 是取消限制。
    pub blend_if: Option<Option<crate::BlendIf>>,
    /// 淺挖空(值是填色不透明度);`Some(None)` 是取消。
    pub knockout: Option<Option<u8>>,
    /// 剪裁底層的填色不透明度;`Some(None)` 是取消。
    pub clip_fill: Option<Option<u8>>,
    pub mask_before_effects: Option<bool>,
    pub blend_space: Option<Option<BlendSpace>>,
    pub composite_space: Option<Option<BlendSpace>>,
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
    /// *Transfer layer's alpha channel*:同 `FromLayerAlpha`,之後圖層本身改成完全不透明。
    AlphaTransfer,
    /// 某個通道。
    Channel(crate::ChannelId),
    /// *Grayscale copy of layer*。
    GrayCopy,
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
/// `criterion` 換成別的比對準則時只看那一個分量(見 [`SelectCriterion`])。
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
    /// GIMP 的「Select by」。預設 Composite。
    pub criterion: SelectCriterion,
    /// 油漆桶的線稿填色(`Some` 時不看顏色相近,只看線稿圍出的區域)。
    pub line_art: Option<LineArt>,
}

/// 線稿填色的選項;預設值同 `gimpbucketfilloptions.c`。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineArt {
    /// 0..1:越大越多像素算線條。
    pub threshold: f32,
    /// 自動封住缺口。
    pub closure: bool,
    /// 可封的最大缺口(像素)。
    pub max_gap: u32,
    /// 往線條下方長的最大像素數。
    pub max_grow: u32,
    /// GIMP `fill-color-as-line-art`:`Some(門檻)` 時,作用中圖層上不透明且與填色相近(RGB 各分量差 ≤ 門檻,0..1)的
    /// 像素也當成線稿,用來手動封口。填圖樣時不用。
    pub fill_as_line_art: Option<f32>,
    /// `line-art-source` 的上 / 下圖層:從這個圖層偵測線稿。`None` 照 `WandOptions::sample_merged`(合併或目前圖層)。
    pub source: Option<crate::LayerId>,
}

impl Default for LineArt {
    fn default() -> Self {
        Self { threshold: 0.92, closure: true, max_gap: 100, max_grow: 3, fill_as_line_art: None, source: None }
    }
}

/// 兩個顏色比什麼(`GimpSelectCriterion`)。差異值都換成 0..1 再與門檻比。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectCriterion {
    #[default]
    Composite,
    Red,
    Green,
    Blue,
    HsvHue,
    HsvSaturation,
    HsvValue,
    LchLightness,
    LchChroma,
    LchHue,
    Alpha,
}

impl Default for WandOptions {
    fn default() -> Self {
        Self { threshold: 15.0, antialias: true, select_transparent: true, diagonal: false, contiguous: true, sample_merged: false, feather_radius: 0.0, criterion: SelectCriterion::Composite, line_art: None }
    }
}

/// 漸層的形狀(`GimpGradientType`;陰影爆發三種要先算距離圖,尚未支援)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GradientShape {
    #[default]
    Linear,
    BiLinear,
    Radial,
    Square,
    ConicalSymmetric,
    ConicalAsymmetric,
    SpiralClockwise,
    SpiralAnticlockwise,
    /// 依到形狀邊緣的距離(選取範圍;沒有選取時是圖層的不透明部分),不看起點終點。
    ShapeburstAngular,
    ShapeburstSpherical,
    ShapeburstDimpled,
}

/// 超出 0..1 時的重複方式(`GimpRepeatMode`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GradientRepeat {
    #[default]
    None,
    Sawtooth,
    Triangular,
    Truncate,
}

/// 兩端顏色之間在哪個色彩空間內插(`GimpGradientBlendColorSpace`);只影響 RGB 類型的線段。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GradientBlendSpace {
    #[default]
    Perceptual,
    Linear,
    CieLab,
}

/// 漸層工具的選項(`gimpgradientoptions.c`:形狀線性、重複無、位移 0、不反轉)。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GradientOptions {
    pub blend_space: GradientBlendSpace,
    pub shape: GradientShape,
    pub repeat: GradientRepeat,
    pub reverse: bool,
    pub offset: f64,
    /// 加入少量雜訊減少色帶(工具的預設是開)。
    pub dither: bool,
    /// 自適應超取樣:`(最大深度 1..=9, 門檻 0..4)`;GIMP 的預設值是 (3, 0.2),預設不啟用。
    pub supersample: Option<(u8, f64)>,
    /// Shapeburst 形狀量距離的方式(`GeglDistanceMetric`,預設歐氏)。
    pub metric: DistanceMetric,
}

/// `GeglDistanceMetric`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DistanceMetric {
    #[default]
    Euclidean,
    Manhattan,
    Chebyshev,
}

/// 合併圖層的範圍(GIMP `GimpMergeType`;整平另有 `FlattenImage`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MergeType {
    /// 所有被合併圖層的聯集,可超出畫布(GIMP 預設)。
    #[default]
    ExpandAsNecessary,
    ClipToImage,
    ClipToBottomLayer,
}

/// *Select > Border* 的邊緣樣式(GIMP `GimpChannelBorderStyle`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BorderStyle {
    Hard,
    /// GIMP 對話框的預設。
    #[default]
    Smooth,
    Feathered,
}

/// 網格變形的一格(圖層座標;左上、右上、右下、左下):`from` 的貼圖畫到 `to`。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshQuad {
    pub from: [(f32, f32); 4],
    pub to: [(f32, f32); 4],
}

/// 前景選取三分圖上的一筆(文件座標):圓頭、寬 `width` 像素。
#[derive(Clone, Debug, PartialEq)]
pub struct TrimapStroke {
    pub mark: TrimapMark,
    pub width: f32,
    pub points: Vec<(f32, f32)>,
}

/// `GimpMattingEngine`;GIMP 預設 Levin。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MattingEngine {
    #[default]
    Levin,
    Global,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrimapMark {
    Foreground,
    Background,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SelectionShape {
    All,
    None,
    Invert,
    Rect(Rect),
    /// 內切於 `rect` 的橢圓。`antialias` 為真時邊緣有 0..255 的漸層(GIMP 的預設),否則是硬邊。
    Ellipse { rect: Rect, antialias: bool },
    /// 圓角矩形(GIMP 的 `gimp_channel_select_round_rect`):四個角是半徑 `radius` 的圓弧,上限為寬高的一半。
    /// 半徑趨近 0 時就是矩形;`antialias` 同橢圓。
    RoundRect { rect: Rect, radius: f32, antialias: bool },
    /// 先把 `shape` 單獨羽化(半徑 `radius`,GIMP 的 `feather_radius`,畫布邊緣以邊緣值延伸),再與現有選取依 `op` 合併 ——
    /// GIMP 的選取工具「Feather edges」就是這個順序(羽化的是新形狀,不是合併後的結果)。
    /// 只用在產生新形狀的變體(矩形、橢圓、圓角矩形…);`shape` 是修改類(羽化、擴張…)或另一個 `Feathered` 時回傳錯誤。
    Feathered { shape: Box<SelectionShape>, radius: f32 },
    /// 自由選取(GIMP 的 `gimp_channel_select_polygon`):`points`(文件座標)圍成的封閉多邊形,終點自動接回起點,
    /// 以 even-odd 規則填滿(自我相交處是洞)。少於 3 個點時什麼都不選。`antialias` 同橢圓。
    Polygon { points: Vec<(f32, f32)>, antialias: bool },
    /// 修改現有選取(沒有選取時不做事,`op` 不使用):高斯羽化,畫布邊緣以邊緣值延伸。
    Feather { radius: f32 },
    /// 修改現有選取:向外擴張 `radius` 像素(圓形)。
    Grow { radius: u32 },
    /// 修改現有選取:整個遮罩平移 `(dx, dy)` 像素(GIMP 移動工具的「選取範圍」模式,`gimp_channel_translate`)。
    /// 超出畫布的部分被裁掉(不會在移回來時恢復),空出來的地方是未選取。沒有選取時不做事。
    Translate { dx: i32, dy: i32 },
    /// 修改現有選取:以 `matrix`(文件座標,正向)變形遮罩(GIMP 變形工具的 *Transform: Selection*,`gimp_item_transform`
    /// 作用在選取通道);畫布外的部分被裁掉。`Nearest` 取最近的像素,其餘一律雙線性(未對齊:沒有三次與 NoHalo / LoHalo)。
    /// 沒有選取時不做事。
    Transform { matrix: Projective, interpolation: Interpolation },
    /// 修改現有選取:向內收縮 `radius` 像素(圓形);畫布外視為未選取。
    Shrink { radius: u32 },
    /// 修改現有選取:只留邊緣的一圈(GIMP *Select > Border*,`gimp_channel_border`)。`radius` 是邊緣兩側各取的寬度。
    Border { radius: u32, style: BorderStyle, edge_lock: bool },
    /// 修改現有選取:每個像素依 50% 門檻變成全選或不選(GIMP *Select > Sharpen*,`gimp_channel_sharpen`)。
    Sharpen,
    /// 修改現有選取:補起被選取包住的洞(GIMP *Select > Remove Holes*,`gimp_channel_flood`);碰到選取外框的洞不算。
    RemoveHoles,
    /// 前景選取(`gimpforegroundselecttool.c`):`outline` 內是未知區、外面是背景,`strokes` 標出前景與背景,
    /// 再從 `layer` 的像素估計遮罩(`iterations` 只有 global 引擎用)。
    Matting { layer: LayerId, outline: Vec<(f32, f32)>, strokes: Vec<TrimapStroke>, engine: MattingEngine, iterations: u32, levels: u32, active_levels: u32 },
    /// 由圖層 alpha 產生。
    FromLayerAlpha(LayerId),
    /// Layer > Mask > Mask to Selection:圖層遮罩的值。
    FromLayerMask(LayerId),
    /// Channel to Selection:自訂通道的值。
    FromChannel(ChannelId),
    /// Select > From Path / Path to Selection:路徑的填色範圍(`gimp_channel_select_path`,even-odd)。
    FromPath(crate::PathId),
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

/// 一支 MyPaint 筆刷裡的一個設定(`.myb` 的 `settings` 項):基準值與各輸入的折線。名稱照 libmypaint。
#[derive(Clone, Debug, PartialEq)]
pub struct MyPaintSetting {
    pub name: String,
    pub base: f32,
    pub inputs: Vec<(String, Vec<(f32, f32)>)>,
}

/// 解析好的 MyPaint 筆刷;沒列出的設定用 libmypaint 的預設值。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MyPaintBrush {
    pub settings: Vec<MyPaintSetting>,
    /// GIMP 的 No erasing this stroke:不降低 Alpha。
    pub no_erasing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColormapChange {
    /// 換掉一個色;用那個色的像素跟著換。
    Set { index: usize, color: [u8; 3] },
    Add([u8; 3]),
    /// 只能刪沒有像素在用的色。
    Delete(usize),
    /// Rearrange Colormap:新的第 i 色是舊的第 `order[i]` 色;影像外觀不變。
    Reorder(Vec<usize>),
    /// Set Colormap:整個換掉;用舊色表第 i 色的像素改用新的第 i 色。
    Replace(Vec<[u8; 3]>),
}

/// 轉成索引色時的色表(`GimpConvertPaletteType`)。
#[derive(Clone, Debug, PartialEq)]
pub enum IndexedPalette {
    /// 由影像產生,最多 `colors`(2..=256)色。
    Generate { colors: u32 },
    Web,
    Mono,
    Custom(Vec<[u8; 3]>),
}

/// `GimpConvertDitherType`
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IndexedDither {
    #[default]
    None,
    FloydSteinberg,
    FloydSteinbergLowBleed,
    Positioned,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BrushSettings {
    /// 下筆時的顯示倍率(螢幕像素 / 影像像素):速度動態以螢幕上的速度計算(`gimpmotionbuffer.c`)。
    pub view_zoom: f32,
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
    /// GIMP `brush-aspect-ratio`(-20..=20,預設 0):正值壓扁 y、負值壓扁 x,換算見 `gimp_brush_transform_get_scale`。
    pub aspect_ratio: f32,
    /// GIMP `brush-angle`(度,-180..=180,預設 0):正值順時針(影像座標 y 向下)轉動筆刷。
    pub angle: f32,
    /// 鏡射對稱繪畫(GIMP `GimpMirror`);預設全關。
    pub mirror: Mirror,
    /// 筆刷左右反射(`core->reflect`:鎖定到翻轉的視圖時)。
    pub reflect: bool,
    /// 繪圖模式(GIMP `paint-mode`);橡皮擦不理會。
    pub mode: PaintMode,
    /// 筆刷動態(GIMP 的 Dynamics 資源,這裡是內建的幾組)。
    pub dynamics: Dynamics,
    /// GIMP `jitter-amount`(0..=50,`use-jitter` 關閉時是 0):印章隨機偏移,單位是筆刷的半寬 / 半高。
    pub jitter: f32,
    /// GIMP `brush-force`(0..=1,預設 0.5 = 遮罩原樣):覆蓋率 = min(2 × 力道 × 遮罩, 1)。硬邊筆刷不套。
    pub force: f32,
    /// 顏色輸出用的漸層取樣(依序等距);`None` = 一律用 `color`。
    pub ramp: Option<std::sync::Arc<[Rgba]>>,
    /// 動態的 Fade 輸入隨筆劃距離怎麼走(`gimp_paint_options_get_fade`)。
    pub fade: Fade,
    /// 畫到圖層外時擴展圖層(GIMP `expand-use`);`None` = 不擴展。
    pub expand: Option<Expand>,
}

/// GIMP 的 Fade options(長度單位只做像素)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    /// `fade-length`:0..32767,預設 100。
    pub length: f32,
    pub reverse: bool,
    pub repeat: FadeRepeat,
}

impl Default for Fade {
    fn default() -> Self {
        Self { length: 100.0, reverse: false, repeat: FadeRepeat::None }
    }
}

/// `fade-repeat`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FadeRepeat {
    #[default]
    None,
    Sawtooth,
    Triangular,
    Truncate,
}

/// GIMP 的 Expand layers。新增的區域是透明的(沒有 Alpha 的圖層用背景色)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Expand {
    /// `expand-amount`:超出時多擴展的像素(1..1000,預設 100)。
    pub amount: u32,
    /// 圖層遮罩新增區域填白(GIMP 預設)或黑。
    pub mask_white: bool,
}

/// 哪些輸入控制筆刷的哪個參數(GIMP `data/dynamics`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dynamics {
    Off,
    /// GIMP 的預設(`GIMP_DEFAULT_DYNAMICS`):壓力控制大小。
    #[default]
    PressureSize,
    PressureOpacity,
    Basic,
    VelocityTapering,
    FadeTapering,
    TiltAngle,
    TrackDirection,
    /// 自選每個輸出用哪些輸入與反應曲線(GIMP 的動態編輯器)。
    Custom(CustomDynamics),
}

/// 每個輸出的輸入集合(位元見 [`CustomDynamics::PRESSURE`] 等常數)與每個「輸出 × 輸入」的反應曲線。
///
/// 曲線是 x = 0..=1 上等距的 [`CustomDynamics::SAMPLES`] 個取樣(值 0..=255,預設直線),中間線性內插;
/// 控制點由呼叫端用 GIMP 的曲線公式取樣。
/// 未對齊:GIMP 的曲線取樣 256 點;沒有滾輪與旋轉輸入(指標事件沒有這些資料)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CustomDynamics {
    pub inputs: [u8; CustomDynamics::OUTPUTS],
    pub curves: [[[u8; CustomDynamics::SAMPLES]; CustomDynamics::INPUTS]; CustomDynamics::OUTPUTS],
}

impl Default for CustomDynamics {
    fn default() -> Self {
        Self { inputs: [0; Self::OUTPUTS], curves: [[Self::LINEAR; Self::INPUTS]; Self::OUTPUTS] }
    }
}

impl CustomDynamics {
    pub const OUTPUTS: usize = 11;
    pub const INPUTS: usize = 6;
    pub const SAMPLES: usize = 33;
    pub const LINEAR: [u8; Self::SAMPLES] = {
        let mut curve = [0; Self::SAMPLES];
        let mut i = 0;
        while i < Self::SAMPLES {
            curve[i] = ((i * 255 + (Self::SAMPLES - 1) / 2) / (Self::SAMPLES - 1)) as u8;
            i += 1;
        }
        curve
    };
    // 輸出。
    pub const SIZE: usize = 0;
    pub const OPACITY: usize = 1;
    pub const ANGLE: usize = 2;
    pub const HARDNESS: usize = 3;
    pub const ASPECT: usize = 4;
    pub const SPACING: usize = 5;
    pub const FLOW: usize = 6;
    pub const RATE: usize = 7;
    pub const COLOR: usize = 8;
    pub const FORCE: usize = 9;
    pub const JITTER: usize = 10;
    // 輸入(位元;曲線的索引是位元位置)。
    pub const PRESSURE: u8 = 1;
    pub const VELOCITY: u8 = 2;
    pub const DIRECTION: u8 = 4;
    pub const TILT: u8 = 8;
    pub const FADE: u8 = 16;
    pub const RANDOM: u8 = 32;
}

/// 墨水筆尖的形狀(`blob-type`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InkShape {
    #[default]
    Circle,
    Square,
    Diamond,
}

/// 墨水工具的選項(`gimpinkoptions.c`,預設值照抄)。`size` 是筆尖半徑的基準(px),角度以度計。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkSettings {
    pub size: f32,
    pub size_sensitivity: f32,
    pub vel_sensitivity: f32,
    pub tilt_sensitivity: f32,
    pub tilt_angle: f32,
    pub shape: InkShape,
    pub aspect: f32,
    pub angle: f32,
}

impl Default for InkSettings {
    fn default() -> Self {
        Self { size: 16.0, size_sensitivity: 1.0, vel_sensitivity: 0.8, tilt_sensitivity: 0.4, tilt_angle: 0.0, shape: InkShape::Circle, aspect: 1.0, angle: 0.0 }
    }
}

/// 繪圖模式(`GimpLayerMode` 中本專案已有的那些,加上只給繪圖用的 `Behind`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaintMode {
    #[default]
    Normal,
    /// 只畫在透明的地方(`gimp:behind`)。
    Behind,
    /// 其他混合模式(`Normal` 與 `PassThrough` 除外)。
    Blend(crate::model::BlendMode),
}

impl PaintMode {
    /// 有混合公式的模式。
    pub fn blend(self) -> Option<crate::model::BlendMode> {
        match self {
            Self::Blend(m) => Some(m),
            Self::Normal | Self::Behind => None,
        }
    }
}

/// 不在目標文件裡的仿製來源;給了就取代 `CloneSource::layer`。`SourceMap` 照舊決定取哪一點。
#[derive(Clone, Debug, PartialEq)]
pub enum ExternalSource {
    /// 圖樣,往四面八方重複;它的中心對在來源點上(`gimp_clone_motion` 的圖樣分支)。
    Pattern(std::sync::Arc<crate::pattern::Pattern>),
    /// 另一張影像的像素(非預乘、sRGB 編碼值;`RGBA8` 或 `RGBA_F32`),左上角在那張影像的 `origin`;超出範圍的部分不畫。
    Image { pixels: std::sync::Arc<crate::extension::PixelBuffer>, origin: Point },
}

/// 仿製 / 修復的來源(`gimpsourcecore.c`)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CloneSource {
    pub layer: LayerId,
    pub map: SourceMap,
    /// 取整張影像的合成(`sample-merged`)而不是 `layer`。
    pub sample_merged: bool,
    /// 修復(`gimpheal.c`):來源的紋理套到目的地的明暗與顏色上。
    pub heal: bool,
}

/// 目的地像素對應到哪個來源像素(文件座標,整數像素)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SourceMap {
    /// 來源 = 目的地 + 偏移(`none` / `aligned` / `registered`)。
    Offset(i32, i32),
    /// 每個印章都取同一個來源點(`fixed`);印章彼此疊加(incremental)。
    Fixed(i32, i32),
    /// 透視仿製(`gimpperspectiveclone.c`):3×3 矩陣(列優先)把目的地的連續座標對到來源,線性取樣。
    Projective([f64; 9]),
}

/// `GimpAlignmentType`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignKind {
    Left,
    HCenter,
    Right,
    Top,
    VCenter,
    Bottom,
    /// 錨點之間等距(`GIMP_ARRANGE_HFILL` / `VFILL`):頭尾兩個不動。
    DistributeHorizontally,
    DistributeVertically,
    /// 邊界之間的空隙等寬(`GIMP_DISTRIBUTE_EVEN_*_GAP`)。
    HorizontalGap,
    VerticalGap,
}

/// 對齊到什麼(`GimpAlignReferenceType`)。分散不使用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignReference {
    Image,
    /// 沒有選取時等於整張影像。
    Selection,
    Layer(LayerId),
    /// 參考線:垂直線只用於水平方向的對齊,水平線只用於垂直方向;方向不合時不移動。分散不看參考。
    Guide(crate::GuideId),
}

/// 用畫面本身算出印章顏色的繪圖工具。數值都是 0..100,同 GIMP 的選項。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RetouchEffect {
    /// `gimpsmudge.c`:`rate` 越高拖得越長;`flow` 混入前景色;`no_erasing` 不讓 Alpha 變小;`sample_merged` 從整張
    /// 合成影像拿顏色(仍畫在目前圖層)。
    Smudge { rate: f32, flow: f32, no_erasing: bool, sample_merged: bool },
    /// `gimpconvolve.c`。
    Blur { rate: f32 },
    Sharpen { rate: f32 },
    /// `gimpdodgeburn.c`。
    Dodge { range: DodgeBurnRange, exposure: f32 },
    Burn { range: DodgeBurnRange, exposure: f32 },
}

/// `GimpTransferMode`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DodgeBurnRange {
    Shadows,
    Midtones,
    Highlights,
}

fn rotate(x: f64, y: f64, a: f64) -> (f64, f64) {
    let (s, c) = a.sin_cos();
    (c * x - s * y, s * x + c * y)
}

/// `gimp_tiling_update_strokes` 的無狀態分支。
// ponytail: 單一落筆點最多 10000 個複本,間距極小時才碰得到。
fn tile(t: Tiling, origin: (f64, f64), (width, height): (f64, f64)) -> Vec<(f64, f64)> {
    let (mut start_x, mut start_y) = origin;
    if origin.0 > 0.0 && t.max_x == 0 && t.interval_x >= 1.0 {
        start_x = origin.0 % t.interval_x - t.interval_x;
    }
    if origin.1 > 0.0 && t.max_y == 0 && t.interval_y >= 1.0 {
        start_y = origin.1 % t.interval_y - t.interval_y;
        if t.shift > 0.0 {
            start_x -= t.shift * (origin.1 / t.interval_y + 1.0).floor();
        }
    }
    let mut out = Vec::new();
    let (mut y, mut rows) = (start_y, 0);
    while y < height + t.interval_y && out.len() < 10_000 && (t.max_y == 0 || rows < t.max_y) {
        let (mut x, mut n) = (start_x, 0);
        while x < width + t.interval_x && out.len() < 10_000 && (t.max_x == 0 || n < t.max_x) {
            out.push((x, y));
            if t.interval_x < 1.0 {
                break;
            }
            (x, n) = (x + t.interval_x, n + 1);
        }
        start_x += if t.max_x != 0 || start_x + t.shift <= 0.0 { t.shift } else { t.shift - t.interval_x };
        if t.interval_y < 1.0 {
            break;
        }
        (y, rows) = (y + t.interval_y, rows + 1);
    }
    out
}

/// 鏡射對稱(`gimpsymmetry-mirror.c`):依軸位置把原筆畫複製到水平 / 垂直 / 中心對稱的位置。
/// 軸的位置是**文件座標**,`0` = 尚未設定(GIMP:第一次啟用時放在畫布中央)。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mirror {
    /// 水平軸(`horizontal-symmetry`):沿 y 反射。
    pub horizontal: bool,
    /// 垂直軸(`vertical-symmetry`):沿 x 反射。
    pub vertical: bool,
    /// 中心對稱(`point-symmetry`):通過軸的交點反轉。
    pub point: bool,
    /// `disable-transformation`:只複製位置,筆刷不跟著翻轉。
    pub disable_transform: bool,
    /// 垂直軸的 x(`mirror-position-x`)。
    pub x: f64,
    /// 水平軸的 y(`mirror-position-y`)。
    pub y: f64,
    /// GIMP 一次只用一種對稱:`tiling` 有值時取代鏡射,其次是 `mandala`。
    pub tiling: Option<Tiling>,
    /// 繞 `(x, y)` 旋轉對稱。
    pub mandala: Option<Mandala>,
}

/// 平鋪對稱(`gimpsymmetry-tiling.c`):GIMP 的預設間距是影像寬、高的一半。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tiling {
    pub interval_x: f64,
    pub interval_y: f64,
    /// 相鄰兩列的水平位移。
    pub shift: f64,
    /// 0 = 鋪滿圖層。
    pub max_x: u32,
    pub max_y: u32,
}

/// 旋轉對稱(`gimpsymmetry-mandala.c`):GIMP 預設 6 份、不反射。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mandala {
    /// 份數 1..=100。
    pub size: u32,
    /// `enable-reflection`(Kaleidoscope):奇數份反射。
    pub kaleidoscope: bool,
}

impl Default for Mandala {
    fn default() -> Self {
        Self { size: 6, kaleidoscope: false }
    }
}

impl Mirror {
    pub fn is_active(&self) -> bool {
        self.horizontal || self.vertical || self.point || self.tiling.is_some() || self.mandala.is_some()
    }

    /// 落筆點 `p` 的所有複本(含原位置),各帶筆刷要轉的角度(度)與是否反射。座標與軸都是圖層座標,`size` 是圖層大小
    /// (`gimp_mirror_update_strokes` / `gimp_tiling_update_strokes` / `gimp_mandala_update_strokes` 與各自的
    /// `get_transform`)。回傳的第一欄是筆刷遮罩快取的編號。
    pub fn copies(&self, p: (f64, f64), axis: (f64, f64), size: (f64, f64)) -> Vec<(usize, (f64, f64), (f64, bool))> {
        let tf = |t: (f64, bool)| if self.disable_transform { (0.0, false) } else { t };
        let (dx, dy) = p;
        if let Some(t) = self.tiling {
            return tile(t, p, size).into_iter().enumerate().map(|(i, at)| (i, at, (0.0, false))).collect();
        }
        if let Some(m) = self.mandala {
            let slice = std::f64::consts::TAU / m.size.clamp(1, 100) as f64;
            let (x, y) = (dx - axis.0, dy - axis.1);
            // 目前畫在哪一份,和那一份中線的角度。
            let mid = (y.atan2(x) / slice).floor() * slice + slice / 2.0;
            return (0..m.size.clamp(1, 100) as usize)
                .map(|i| {
                    let turn = i as f64 * slice;
                    let reflect = m.kaleidoscope && i % 2 == 1;
                    let (x, y, angle) = if reflect {
                        let (a, b) = rotate(x, y, -mid);
                        let (a, b) = rotate(a, -b, mid - turn);
                        (a, b, 180.0 - (turn - 2.0 * mid).to_degrees())
                    } else {
                        let (a, b) = rotate(x, y, -turn);
                        (a, b, turn.to_degrees())
                    };
                    let at = if i == 0 { p } else { (x + axis.0, y + axis.1) };
                    (i, at, if i == 0 { (0.0, false) } else { tf((angle, reflect)) })
                })
                .collect();
        }
        let mut out = vec![(0, p, (0.0, false))];
        if self.horizontal {
            out.push((1, (dx, 2.0 * axis.1 - dy), tf((180.0, true))));
        }
        if self.vertical {
            out.push((2, (2.0 * axis.0 - dx, dy), tf((0.0, true))));
        }
        if self.point {
            out.push((3, (2.0 * axis.0 - dx, 2.0 * axis.1 - dy), tf((180.0, false))));
        }
        out
    }
}

/// `Command::SetItemColorTag` 的對象。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaggedItem {
    Channel(ChannelId),
    Path(crate::PathId),
}

/// 變形結果的範圍(`GimpTransformResize`,GIMP 工具選項的 Clipping,預設 Adjust)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TransformResize {
    /// 容納整個結果。
    #[default]
    Adjust,
    /// 維持原本的範圍。
    Clip,
    /// 結果裡面積最大的矩形。
    Crop,
    /// 同上,且寬高比與原本相同。
    CropWithAspect,
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Command {
    /// 把 `doc` 的圖層當動畫格處理,結果開成新影像。
    Animation { doc: DocId, op: AnimationOp },
    // ── 文件 ──
    NewDocument {
        size: Size,
        format: PixelFormat,
        color_space: ColorSpace,
        blend_space: BlendSpace,
        background: Option<Rgba>,
        /// 解析度與單位(GIMP 範本預設 300 ppi、英吋)。
        resolution: crate::Resolution,
        unit: crate::Unit,
        /// 文件的 ICC 描述檔(對應 GIMP 範本的 `color-profile`);`None` = 內建 sRGB(灰階為內建灰階)。必須與色彩模型相符。
        icc_profile: Option<Vec<u8>>,
    },
    /// 開啟**可完整編輯**的文件(XCF 等原生格式;其他格式則等同匯入成新文件)。
    OpenDocument { path: PathBuf },
    /// 帶匯入選項的開檔(見 [`crate::extension::FileFormat::load_with`])。
    OpenDocumentWith { path: PathBuf, options: Vec<(String, Value)> },
    /// 儲存成原生格式,保留所有可編輯內容;成功後 `saved_history` 更新。
    SaveDocument { doc: DocId, path: PathBuf },
    /// 帶格式選項的存檔(XCF 的 `compression`)。
    SaveDocumentWith { doc: DocId, path: PathBuf, options: Vec<(String, Value)> },
    /// 輸出成指定格式的**影像結果**(合成後的圖,或格式支援時的多圖層)。
    /// 目標格式放不下的內容會遺失;先用 `Engine::check_export` 取得警告。不改變 `saved_history`。
    ExportImage { doc: DocId, path: PathBuf, format: Option<String>, options: Vec<(String, Value)> },
    /// 把外部檔案的圖層匯入現有文件。
    ImportLayers { doc: DocId, path: PathBuf, at: LayerPosition },
    /// *File > Open as Link Layer*:整張影像成為一個記住來源檔的圖層。
    ImportLinkLayer { doc: DocId, path: PathBuf, at: LayerPosition },
    /// 從來源檔重新算連結圖層的像素(GIMP 監看檔案自動做,這裡由使用者要求)。
    ReloadLink { doc: DocId, layer: LayerId },
    CloseDocument { doc: DocId },
    /// 改變畫布大小(GIMP 的 *Image > Canvas Size*,圖層「None」):`offset` 是舊影像原點在新畫布上的位置
    /// (置中放大時為正,縮小時為負)。圖層與選取遮罩跟著平移,圖層的像素都保留(不裁切、不填色),等同
    /// `Crop { rect: (-offset, size), delete_pixels: false }`,Undo 標籤「Resize Image」。有浮動選取時先錨定。
    ResizeCanvas { doc: DocId, size: Size, offset: Point },
    /// 裁切影像(GIMP 的 `gimp_image_crop`):新畫布是舊文件座標下的 `rect`(可超出舊畫布 = 放大,新區域沒有內容),
    /// 所有圖層與選取遮罩跟著平移 `(-rect.x, -rect.y)`;選取遮罩裁到新畫布。`delete_pixels` 時各圖層(內容鎖定的除外)
    /// 另外裁到新畫布(完全在外的圖層被刪除),Undo 標籤為「Crop Image」,否則是「Resize Image」且圖層保留超出畫布的像素。
    /// 有浮動選取時先錨定。`rect` 空或邊長超過 262144 時回傳錯誤。
    Crop { doc: DocId, rect: Rect, delete_pixels: bool },
    /// 改變一個圖層的邊界(GIMP 的 *Layer > Layer Boundary Size* 與 *Layers to Image Size*,`gimp_item_resize` 填透明):
    /// 新圖層是 `size` 大,`offset` 是舊圖層左上角在新圖層上的位置(新圖層比較大時為正)。圖層位置跟著搬,
    /// 所以舊像素在文件上的位置不變;超出新邊界的像素被裁掉,新增的區域透明(沒有 Alpha 的圖層填背景色);
    /// `fill` 有值時新增的區域填它(裁切工具的 "Fill with")。標籤「Resize Layer」。
    ResizeLayer { doc: DocId, layer: LayerId, size: Size, offset: Point, fill: Option<Rgba> },
    /// 縮放影像(*Image > Scale Image*,`gimp_image_scale`):圖層、遮罩、選取、通道、路徑、參考線與取樣點一起縮放;
    /// 縮到寬或高為 0 的圖層移除。有浮動選取時先錨定。標籤「Scale Image」。
    ScaleImage { doc: DocId, size: Size, interpolation: Interpolation },
    /// 縮放一個圖層(*Layer > Scale Layer*,`gimp_item_scale_by_origin`,中心不動)。標籤「Scale Layer」。
    ScaleLayer { doc: DocId, layer: LayerId, size: Size, interpolation: Interpolation },
    /// 翻轉影像(GIMP 的 *Image > Transform > Flip*,`gimp_image_flip`):軸是影像中心,所有圖層(含隱藏、鎖定的)、
    /// 選取遮罩與參考線跟著翻;像素只搬移不重採樣。有浮動選取時先錨定。標籤「Flip Image Horizontally」/「Flip Image Vertically」。
    FlipImage { doc: DocId, horizontal: bool },
    /// 旋轉影像(*Image > Transform > Rotate 90° …*,`gimp_image_rotate`):90° 與 270° 時畫布寬高對調(解析度也對調),
    /// 圖層、選取遮罩與參考線一起轉。有浮動選取時先錨定。標籤「Rotate Image 90° clockwise」等。
    RotateImage { doc: DocId, rotation: Rotation },
    /// *Image > Transform > Arbitrary Rotation*(GIMP 影像模式的旋轉工具,裁切方式 Adjust):順時針轉 `degrees` 度,
    /// 畫布變成旋轉後的外框,圖層、遮罩、選取、通道、路徑、參考線與取樣點一起轉。標籤「Rotate Image」。
    RotateImageBy { doc: DocId, degrees: f32, interpolation: Interpolation },
    /// 變形工具的 *Transform: Image*(`gimp_image_transform`):以正向矩陣變形整張影像;圖層取外框,
    /// `resize` 決定畫布、選取與通道。標籤「Transform Image」。
    TransformImage { doc: DocId, matrix: Projective, interpolation: Interpolation, resize: TransformResize },
    /// *Layer > Rasterize*:文字圖層變成一般點陣圖層。
    Rasterize { doc: DocId, layer: LayerId },
    /// *Layer > Revert Rasterize*:點陣化過的文字 / 連結圖層變回原來的種類,像素依文字或來源重畫(之後畫上去的不留)。
    /// 只在這次開啟期間有效:XCF 不記點陣化前的資料。
    RevertRasterize { doc: DocId, layer: LayerId },
    /// 翻轉一個圖層(*Layer > Transform > Flip*,`gimp_item_flip`):整個圖層(**不看選取**,與翻轉工具不同)以圖層中心為軸。
    FlipLayer { doc: DocId, layer: LayerId, horizontal: bool },
    /// 旋轉一個圖層(*Layer > Transform > Rotate 90° …*,`gimp_item_rotate`):整個圖層(不看選取)繞圖層中心轉,圖層可超出畫布。
    RotateLayer { doc: DocId, layer: LayerId, rotation: Rotation },
    /// 整平影像(*Image > Flatten Image*,`gimp_image_flatten`):所有可見圖層合成一個填滿畫布的不透明圖層,
    /// 以 `background`(GIMP 用目前的背景色)墊底,隱藏的圖層被丟棄。沒有可見圖層時失敗。
    FlattenImage { doc: DocId, background: Rgba },
    /// *Layer > Transparency > Add Alpha Channel*(`gimp_layer_add_alpha`):圖層得到 Alpha 色版,現有像素維持不透明。
    /// 已經有時什麼都不做。
    AddAlphaChannel { doc: DocId, layer: LayerId },
    /// *Layer > Transparency > Remove Alpha Channel*(`gimp_layer_remove_alpha`):圖層墊上目前的背景色
    /// (引擎的背景色,見 `MemEngine::set_background`)合成成不透明,Alpha 色版移除。已經沒有時什麼都不做。
    RemoveAlphaChannel { doc: DocId, layer: LayerId },
    /// 合併可見圖層(*Image > Merge Visible Layers*,`gimp_image_merge_visible_layers`):所有可見圖層合成一層,
    /// 取最下面那層的名稱、不透明度 100%、Normal,放在它的位置;隱藏的圖層留著,`discard_invisible` 時丟棄。
    /// 沒有可見圖層時失敗。
    ///
    /// `active_group_only`:只合併作用中圖層所在群組裡的圖層(GIMP 預設開)。
    MergeVisibleLayers { doc: DocId, merge: MergeType, discard_invisible: bool, active_group_only: bool },

    // ── 參考線(`gimpimage-guides.c`;每個命令一個 Undo 步驟) ──
    /// 新增參考線。位置不檢查範圍(GIMP 的 PDB 才限制在影像內;拖曳新增的範圍由工具負責)。
    /// Undo 標籤「Add Horizontal Guide」/「Add Vertical Guide」。
    AddGuide { doc: DocId, orientation: Orientation, position: i32 },
    /// 移動參考線,標籤「Move Guide」。
    MoveGuide { doc: DocId, guide: GuideId, position: i32 },
    /// Image > Configure Grid(`gimp_image_set_grid`):設定影像的格線,標籤「Grid」,可 Undo;與目前相同時什麼都不做
    /// (不產生 Undo 步驟)。間距要在 `[0, MAX_GRID]`、偏移在 `[-MAX_GRID, MAX_GRID]`。
    SetGrid { doc: DocId, grid: crate::Grid },
    /// Image > Print Size / Set Resolution:解析度與單位(`gimp_image_set_resolution` / `gimp_image_set_unit`)。
    /// 解析度在 `[MIN_RESOLUTION, MAX_RESOLUTION]`;標籤「Change Image Resolution」(GIMP 只換單位時是「Change Image Unit」,
    /// 這裡兩者共用一個標籤);解析度差不到 1e-5 且單位相同就什麼都不做。
    SetResolution { doc: DocId, resolution: crate::Resolution, unit: crate::Unit },
    /// 影像註解(XCF 的 `gimp-comment` parasite;空字串 = 沒有)。
    SetImageComment { doc: DocId, comment: String },
    /// 顯示的色彩管理(螢幕描述檔與軟校樣):**不進 Undo、不算文件修改**,立即生效,整張圖的顯示分塊重算。
    /// 只影響畫面(`render_tiles`),不影響像素、`flatten`、匯出。預設值 = 沒有轉換(文件描述檔當作螢幕的色彩)。
    SetDisplayColor { doc: DocId, display: DisplayColor },
    /// Channels dock 的 R / G / B / A 列。同 GIMP,不進 Undo,也不存檔。
    SetComponents { doc: DocId, components: Components },
    /// 影像自己的軟校樣設定(`gimp_image_set_simulation_profile` / `_intent` / `_bpc`):不進 Undo、不算修改(GIMP 以不可還原的 parasite 存)。
    /// `profile` 為 `None` = 沒有模擬描述檔。
    SetSimulation { doc: DocId, profile: Option<Vec<u8>>, intent: RenderingIntent, black_point_compensation: bool },
    /// 指派色彩描述檔(`gimp_image_assign_color_profile`):只換描述檔,**像素不動**。`None` = 內建 sRGB(捨棄描述檔)。
    /// 標籤「Assign color profile」(`None` 為「Discard color profile」)。只支援 RGB 文件,描述檔必須是 RGB。
    AssignProfile { doc: DocId, profile: Option<Vec<u8>> },
    /// 轉換到色彩描述檔(`gimp_image_convert_color_profile`):像素從目前的描述檔轉到目標,文件改帶目標描述檔。
    /// `None` = 內建 sRGB。標籤「Color profile conversion」。只支援 RGB、非線性的 8 / 16 位元整數文件;不看選取。
    ConvertProfile { doc: DocId, profile: Option<Vec<u8>>, intent: RenderingIntent, black_point_compensation: bool },
    /// 移除參考線,標籤「Remove Guide」。
    RemoveGuide { doc: DocId, guide: GuideId },
    /// 對稱繪畫的軸(`GIMP_GUIDE_STYLE_MIRROR` 的自訂參考線):每個方向最多一條;`Some` = 建立或移動,`None` = 移除。
    /// **不進 Undo**、不算文件修改(`gimp_guide_is_custom` 的參考線 `push_undo` 一律為 FALSE),Undo / Redo 也不會
    /// 改變它們;裁切與畫布大小照常搬移或移除。這個命令不在交易裡執行,立即生效。
    SetMirrorGuide { doc: DocId, orientation: Orientation, position: Option<i32> },

    // ── 圖層 ──
    AddLayer { doc: DocId, name: String, kind: LayerKind, at: LayerPosition },
    /// Layer > New Layer 對話框:指定大小、位置、不透明度、模式與填色(`None` = 透明)的點陣圖層。
    NewLayer { doc: DocId, name: String, at: LayerPosition, size: Size, offset: Point, opacity: f32, blend: crate::BlendMode, fill: Option<Rgba> },
    RemoveLayer { doc: DocId, layer: LayerId },
    DuplicateLayer { doc: DocId, layer: LayerId },
    MoveLayer { doc: DocId, layer: LayerId, to: LayerPosition },
    MergeDown { doc: DocId, layer: LayerId },
    /// Layer > Merge Layer Group:群組換成一個普通圖層。
    MergeGroup { doc: DocId, layer: LayerId },
    SetLayer { doc: DocId, layer: LayerId, patch: LayerPatch },
    SetActiveLayer { doc: DocId, layer: LayerId },
    /// 選一個通道當編輯目標(`None` = 回到圖層);筆刷與填色畫在通道上。
    SetActiveChannel { doc: DocId, channel: Option<ChannelId> },
    /// 通道的疊色屬性(`gimp_channel_set_color`、`gimp_item_set_visible`、`gimp_channel_set_show_masked`)。
    SetChannelProps { doc: DocId, channel: ChannelId, visible: Option<bool>, color: Option<Rgba>, show_masked: Option<bool> },
    /// 通道的鎖定(`gimp_item_set_lock_content`、`gimp_item_set_lock_position`)。
    SetChannelLock { doc: DocId, channel: ChannelId, pixels: Option<bool>, position: Option<bool> },
    /// 通道或路徑的色彩標籤(`gimp_item_set_color_tag`;圖層走 `SetLayerProps`)。
    SetItemColorTag { doc: DocId, item: TaggedItem, tag: u8 },
    /// 把通道在選取範圍內的值設成 `value`(沒有選取時整個通道),Edit > Fill / Clear 在通道上用。
    FillChannel { doc: DocId, channel: ChannelId, value: u8 },
    /// Select > Toggle Quick Mask。
    SetQuickMask { doc: DocId, enabled: bool },
    /// Quick Mask 怎麼畫:疊色(`color`),或把遮罩本身當灰階影像蓋上去(前景選取的 Grayscale 預覽)。
    SetQuickMaskStyle { doc: DocId, color: Rgba, grayscale: bool },
    /// Quick Mask 的顏色與不透明度(Alpha);影像記住,之後開 Quick Mask 也用它。
    SetQuickMaskColor { doc: DocId, color: Rgba },
    /// Quick Mask 標記被選取的區域(`true`)或被遮住的區域(`false`);Quick Mask 開著時通道當場反相。
    SetQuickMaskInverted { doc: DocId, inverted: bool },
    /// 新增或移除圖層遮罩。
    /// `invert`:建立後反相(`layer-add-mask-invert`);移除遮罩時忽略。
    SetLayerMask { doc: DocId, layer: LayerId, mask: Option<MaskInit>, invert: bool },
    /// 由路徑圍成的區域(羽化 `feather` 像素)建立圖層遮罩;圖層已經是這種遮罩時改路徑或羽化值(本專案自己的功能)。
    /// 路徑改變、圖層移動或縮放時遮罩自動重算;直接改遮罩像素則解除連結,成為一般遮罩。
    SetVectorMask { doc: DocId, layer: LayerId, path: crate::PathId, feather: f32 },
    /// Colors > Components > Decompose:把圖層拆成灰階分量,開成新影像(`as_layers`:一張多層;否則每分量一張)。
    Decompose { doc: DocId, layer: LayerId, kind: u32, as_layers: bool },
    /// Colors > Components > Compose:目前影像的圖層依序當各分量,合成新的 RGB 影像。
    Compose { doc: DocId, kind: u32 },
    /// Image > Metadata > Edit Metadata:把 `values`(標題、作者、描述、關鍵字、版權)寫進 XMP;空字串移除。
    SetMetadata { doc: DocId, values: Vec<String> },
    /// Colors > Info > Smooth Palette:從圖層取樣出漸進排列的顏色,開成 `width`×`height` 的新影像。
    SmoothPalette { doc: DocId, layer: LayerId, width: u32, height: u32, tries: u32 },
    /// Colors > Components > Recompose:把 `rgba` 寫回原圖層(`keep_alpha`:沿用圖層原本的 alpha)。
    ReplacePixels { doc: DocId, layer: LayerId, size: Size, rgba: std::sync::Arc<Vec<u8>>, keep_alpha: bool },
    /// Filters > Enhance > Wavelet Decompose:把圖層拆成 `scales` 個細節層(Grain merge)與一個剩餘層。
    WaveletDecompose { doc: DocId, layer: LayerId, scales: u32, create_group: bool, create_masks: bool },
    /// Layer > Mask > Apply Layer Mask:遮罩乘進 Alpha 色版後移除(沒有 Alpha 色版時先加上)。
    ApplyLayerMask { doc: DocId, layer: LayerId },
    /// Layer > Mask > Show / Edit / Disable Layer Mask(`None` = 不改)。
    SetMaskState { doc: DocId, layer: LayerId, show: Option<bool>, edit: Option<bool>, apply: Option<bool> },
    /// 把選取範圍內(沒有選取時整個)的遮罩值設成 `value`(0 = 透明,255 = 不透明);編輯遮罩時的填滿與清除。
    FillMask { doc: DocId, layer: LayerId, value: u8 },

    // ── 非破壞性濾鏡堆疊 ──
    /// 在圖層的效果堆疊加入一個濾鏡(`at = None` 放最上面)。不改像素,可隨時調整。
    AddEffect { doc: DocId, layer: LayerId, filter: ProcedureCall, at: Option<usize> },
    SetEffect { doc: DocId, layer: LayerId, effect: EffectId, args: Option<Vec<(String, Value)>>, enabled: Option<bool> },
    RemoveEffect { doc: DocId, layer: LayerId, effect: EffectId },
    /// 濾鏡結果蓋回輸入的不透明度與混合模式(`mode: None` = Replace)。
    SetEffectBlend { doc: DocId, layer: LayerId, effect: EffectId, opacity: f32, mode: Option<crate::BlendMode> },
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
    Transform { doc: DocId, layer: LayerId, matrix: Projective, interpolation: Interpolation, resize: TransformResize },
    /// Warp 工具提交(`gegl:map-relative`):依位移圖(圖層座標)重新取樣圖層,受選取限制;圖層大小不變。
    Warp { doc: DocId, layer: LayerId, map: std::sync::Arc<crate::warp::WarpMap>, interpolation: Interpolation },
    /// 水平(左右)或垂直(上下)翻轉,軸是圖層(或選取與圖層交集)的中心;不重採樣。
    Flip { doc: DocId, layer: LayerId, horizontal: bool },
    /// 把 `layer` 上選取的像素(沒有選取時整層)剪成浮動選取並清除選取(GIMP 的「浮動選取」)。
    FloatSelection { doc: DocId, layer: LayerId },
    /// Edit > Copy:把 `layer` 上選取的像素(沒有選取時整層)放進引擎的剪貼簿;不改文件、不進歷史。
    Copy { doc: DocId, layer: LayerId },
    /// Edit > Paste / Paste In Place / Paste as New Layer:`floating` = 貼成附著在作用中圖層的浮動選取,否則新圖層;
    /// `in_place` = 保留複製時的位置,否則置中。
    Paste { doc: DocId, floating: bool, in_place: bool },
    /// *Edit > Paste Into Selection*:浮動選取,只在目前的選取內顯示;沒有選取時同一般貼上。
    PasteInto { doc: DocId, in_place: bool },
    /// Seamless Clone(`gimpseamlessclonetool.c` + GEGL `seamless-clone`):剪貼簿置中在 `center`(文件座標),
    /// 色調沿輪廓對齊底圖後貼進 `layer`;限圖層範圍與選取。
    SeamlessClone { doc: DocId, layer: LayerId, center: Point, refine: u32 },
    /// N 點變形(`gimpnpointdeformationtool.c`):清空圖層後依 `quads` 貼回,限選取。
    /// `draft`(籠形變形同):拖曳中的預覽,大圖層可以用一半解析度算;要提交的結果必須是 `false`。
    MeshWarp { doc: DocId, layer: LayerId, quads: std::sync::Arc<Vec<MeshQuad>>, draft: bool },
    /// 籠形變形(`gimpcagetool.c`):`source` 圍起的部分依 `dest` 變形(圖層座標,頂點一一對應);
    /// `fill` 把原位置填成第一個頂點下的顏色。限選取。
    CageTransform { doc: DocId, layer: LayerId, source: Vec<(f32, f32)>, dest: Vec<(f32, f32)>, fill: bool, draft: bool },
    /// Edit > Paste as New Image:剪貼簿變成新文件(`created_docs`)。
    PasteAsNewImage,
    /// 選取工具的 Ctrl+Alt / Shift+Alt 拖曳:把選取的像素浮動起來(`copy` 時原圖層不剪掉)再移 `offset`。
    MoveSelectedPixels { doc: DocId, layer: LayerId, offset: Point, copy: bool },
    /// Select > Copy and Float:同 `FloatSelection`,但原圖層不剪掉(`gimp_selection_float` 的 `cut_image` = FALSE)。
    CopyFloatSelection { doc: DocId, layer: LayerId },
    /// Layer > New from Visible:目前看得到的結果做成一個新圖層(與影像同大),放在作用中圖層所在那一層的最上面。
    NewLayerFromVisible { doc: DocId },
    /// File > Save a Copy:寫出原生檔案,但不改文件的檔名與「已存檔」狀態。
    SaveCopy { doc: DocId, path: PathBuf },
    /// Edit > Copy Visible:目前看得到的結果(有選取時只取選取部分)放進剪貼簿。
    CopyVisible { doc: DocId },
    /// *Edit > Buffer > Copy Named*:像複製,但存成具名緩衝區、不動剪貼簿;`layer = None` 是 Copy Visible Named。
    CopyNamed { doc: DocId, layer: Option<LayerId>, name: String },
    /// 貼上具名緩衝區(其餘同 [`Command::Paste`])。
    PasteNamed { doc: DocId, name: String, floating: bool, in_place: bool },
    /// 具名緩衝區貼進選取範圍(同 [`Command::PasteInto`])。
    PasteNamedInto { doc: DocId, name: String, in_place: bool },
    /// Edit > Paste,置中於檢視範圍 `view`(影像座標;`gimp_edit_paste_get_viewport_offset`)。
    PasteInView { doc: DocId, floating: bool, view: Rect },
    /// 具名緩衝區變成新文件。
    PasteNamedAsNewImage { name: String },
    /// *Select > Fill Selection Outline*:用 `color` 填滿選取邊界(50% 門檻)圍住的像素。
    FillSelectionOutline { doc: DocId, layer: LayerId, color: Rgba },
    /// Image > Crop to Content:依看得到的結果(`gimp_pickable_auto_shrink`)裁切整張影像。
    CropImageToContent { doc: DocId },
    /// Layer > Crop to Content(`gimp_pickable_auto_shrink`):裁掉圖層四周全透明或同一底色的部分。
    CropLayerToContent { doc: DocId, layer: LayerId },
    /// 浮動選取疊回它附著的圖層並移除(GIMP 的「錨定圖層」)。
    AnchorFloating { doc: DocId },
    /// 丟掉浮動選取,附著的圖層與選取還原成浮動之前;附著的圖層在浮動之後被改過時失敗。
    CancelFloating { doc: DocId },
    /// 浮動選取變成一般圖層(GIMP 的「浮動選取轉為新圖層」)。
    FloatingToLayer { doc: DocId },
    Fill { doc: DocId, layer: LayerId, color: Rgba },
    /// *Edit > Stroke Selection*:沿選取範圍的邊界畫一條寬 `width` 像素、顏色 `color` 的線(畫在 `layer`,不改選取)。
    /// 沒有選取範圍時失敗。邊界帶用 *Select > Border* 的 Smooth 樣式求得,與 GIMP 以 cairo 描路徑的結果不完全相同(見 `apply.rs`)。
    StrokeSelection { doc: DocId, layer: LayerId, width: u32, color: Rgba, style: StrokeStyle },
    /// *Select > Save to Channel*:把目前的選取範圍存成一個新的自訂通道(沒有選取範圍 = 全黑的通道)。
    SaveSelectionToChannel { doc: DocId },
    DeleteChannel { doc: DocId, channel: ChannelId },
    RenameChannel { doc: DocId, channel: ChannelId, name: String },
    /// 複製通道;副本叫「原名 copy」,排在原通道之後。
    DuplicateChannel { doc: DocId, channel: ChannelId },
    /// 把通道拖到畫布上(`gimp_display_shell_drop_drawable`):通道的灰階值成為一個不透明的新圖層。
    LayerFromChannel { doc: DocId, channel: ChannelId },
    /// Channels dock > New Channel:全空的通道,黑色 50%。
    NewChannel { doc: DocId },
    /// Raise / Lower Channel:清單上移(-1)或下移(1)。
    MoveChannel { doc: DocId, channel: ChannelId, by: i32 },
    /// New Path(空的)與 Paste Path。名稱重複時加「 #n」。
    AddPath { doc: DocId, name: String, strokes: Vec<crate::PathStroke> },
    MovePath { doc: DocId, path: crate::PathId, by: i32 },
    /// `gimp_image_merge_visible_paths`:至少要兩條可見路徑。
    MergeVisiblePaths { doc: DocId },
    /// Paths dock > Import Path(`gimp_path_import`);`svg` 是檔案內容。
    ImportPaths { doc: DocId, svg: String, merge: bool, scale: bool },
    /// 在影像的 `(x, y)` 加一個取樣點(`gimp_image_add_sample_point_at_pos`);落在影像外失敗。
    AddSamplePoint { doc: DocId, x: i32, y: i32 },
    MoveSamplePoint { doc: DocId, id: crate::SamplePointId, x: i32, y: i32 },
    RemoveSamplePoint { doc: DocId, id: crate::SamplePointId },
    SetSamplePointMode { doc: DocId, id: crate::SamplePointId, mode: crate::ColorPickMode },
    /// 路徑工具的編輯:把目前路徑的筆劃換成 `strokes`;沒有目前路徑時先建立一條(名稱 "Unnamed")並設為目前。
    EditPath { doc: DocId, strokes: Vec<crate::PathStroke> },
    /// 以 `matrix`(文件座標,正向)變形目前路徑的所有錨點與控制柄(GIMP 變形工具的 *Transform: Path*)。沒有目前路徑時失敗。
    TransformPath { doc: DocId, matrix: Projective },
    SetActivePath { doc: DocId, path: Option<crate::PathId> },
    SetPathVisible { doc: DocId, path: crate::PathId, visible: bool },
    /// 鎖定路徑的筆劃、位置或可見性;`None` = 不變。鎖定只在本次工作階段,不寫進 XCF。
    SetPathLock { doc: DocId, path: crate::PathId, strokes: Option<bool>, position: Option<bool>, visibility: Option<bool> },
    DeletePath { doc: DocId, path: crate::PathId },
    RenamePath { doc: DocId, path: crate::PathId, name: String },
    /// 複製路徑;副本叫「原名 copy」,排在原路徑之後並成為目前路徑。
    DuplicatePath { doc: DocId, path: crate::PathId },
    /// *Select > To Path*:把選取範圍的輪廓轉成新路徑(見 `path.rs` 的未對齊說明)。沒有選取範圍時失敗。
    SelectionToPath { doc: DocId, options: TraceOptions },
    /// Layer > Text to Path(`gimp_text_vectors_new`):文字圖層的字形輪廓變成一條新路徑(貝茲曲線,名稱是圖層名稱,設為目前路徑)。
    /// 圖層不是文字圖層時失敗。
    /// `along` 有值時是 Layer > Text along Path(`layers_text_along_path_cmd_callback` + `gimp_path_warp_path`):輪廓依該路徑彎曲,
    /// 文字的 x 沿路徑的弧長、y 沿法線,垂直中心(圖層高的一半)落在路徑上;新路徑的名稱同樣是圖層名稱。
    TextToPath { doc: DocId, layer: crate::LayerId, along: Option<crate::PathId> },
    /// Select > Distort(`distress-selection.scm`):選取的 Alpha 縮小、打散、模糊、放大、以門檻取回。
    /// `granularity` = 縮小的倍數,`spread` = 打散的距離,`smooth` = 模糊強度(× 0.32 為標準差)。
    DistortSelection { doc: DocId, threshold: f32, spread: u32, granularity: u32, smooth: f32, smooth_h: bool, smooth_v: bool, seed: u32 },
    /// 形狀工具(`gimpshapetool.c`):填滿及 / 或描邊 `strokes`(影像座標),受選取範圍限制。`new_layer` 有名稱時先在
    /// `layer` 上方新增透明圖層、畫在上面(GIMP 建向量圖層;這裡沒有,直接點陣化);`None` = 畫在 `layer` 上。
    DrawShape {
        doc: DocId,
        layer: LayerId,
        new_layer: Option<String>,
        /// `new_layer` 是 `None` 但 `layer` 不能直接畫(鎖住內容、群組、文字或向量圖層)時,改建向量圖層用的名稱
        /// (`gimp_shape_tool_check_drawables`)。
        fallback: String,
        strokes: Vec<crate::PathStroke>,
        fill: Option<Rgba>,
        /// 用圖樣填色;`None` = 用 `fill` 的顏色。描邊的圖樣在 `StrokeStyle::pattern`。
        fill_pattern: Option<std::sync::Arc<crate::pattern::Pattern>>,
        stroke: Option<(Rgba, f32, StrokeStyle)>,
    },
    /// *Edit > Fill Path*:用 `color` 填路徑圍成的區域(even-odd),受選取範圍限制。
    FillPath { doc: DocId, layer: LayerId, path: crate::PathId, color: Rgba },
    /// *Edit > Stroke Path*:沿路徑畫一條寬 `width` 像素、顏色 `color` 的線,受選取範圍限制。
    StrokePath { doc: DocId, layer: LayerId, path: crate::PathId, width: u32, color: Rgba, style: StrokeStyle },
    /// Stroke 的「用繪圖工具描」:沿選取邊界或路徑畫一筆(每條輪廓一筆,同一個復原步驟),筆刷參數同 `StrokeBegin`。
    /// `emulate_dynamics`:*Emulate brush dynamics*(預設關),每條筆劃模擬手繪的壓力與速度。
    StrokeWithBrush { doc: DocId, layer: LayerId, source: StrokeSource, brush: BrushSettings, emulate_dynamics: bool },
    /// 油漆桶:填入與 `at`(文件座標)相連、顏色相近的區域(判定同 [`WandOptions`]),受選取範圍限制;
    /// `at = None` 填整個選取範圍。`opacity` 為 0–1,以 `mode` 疊上。
    /// `border`:線稿填色的 *Stroke borders*,用這支筆刷沿填色區域的邊界描一圈,併進填色範圍(不是線稿填色時忽略)。
    /// `also`:和 `at` 一起填的其他起點(油漆桶拖曳);各點的相似色區域取聯集後只填一次。
    BucketFill { doc: DocId, layer: LayerId, at: Option<Point>, also: Vec<Point>, color: Rgba, opacity: f32, options: WandOptions, mode: PaintMode, border: Option<Box<BrushSettings>> },
    /// 同 `BucketFill`,但填的是平鋪的圖樣(對齊影像原點);`opacity` 乘上圖樣自己的 alpha。
    PatternFill { doc: DocId, layer: LayerId, at: Option<Point>, also: Vec<Point>, pattern: std::sync::Arc<crate::pattern::Pattern>, opacity: f32, options: WandOptions, mode: PaintMode, border: Option<Box<BrushSettings>> },

    /// 文字圖層:`at` 是圖層左上角(文件座標);圖層大小由排版結果決定,名稱取文字的第一行。內容不能是空的。
    AddTextLayer { doc: DocId, text: crate::model::TextParams, at: Point },
    /// 改文字圖層的內容(重畫像素,左上角不動)。
    SetText { doc: DocId, layer: LayerId, text: crate::model::TextParams },
    /// 由路徑建立向量圖層,放在作用中圖層上面(`gimp_vector_layer_new`;名稱同路徑)。
    AddVectorLayer { doc: DocId, params: crate::model::VectorParams },
    SetVectorLayer { doc: DocId, layer: LayerId, params: crate::model::VectorParams },
    /// 漸層:在 `start`、`end`(文件座標)之間以 `gradient` 畫滿圖層(受選取範圍限制),`opacity` 為 0–1,以 `mode` 疊上。
    /// `fg` / `bg` 給片段端點的「前景 / 背景色」;`offset` 為 0–100(GIMP 的 Offset 選項)。
    Gradient { doc: DocId, layer: LayerId, gradient: std::sync::Arc<crate::gradient::Gradient>, start: (f64, f64), end: (f64, f64), options: GradientOptions, fg: Rgba, bg: Rgba, opacity: f32, mode: PaintMode },

    // ── 筆刷:一筆劃 = StrokeBegin + 多個 StrokeSegment + StrokeEnd,在同一個交易內 ──
    StrokeBegin { doc: DocId, layer: LayerId, brush: BrushSettings },
    /// 墨水的一筆:之後同樣接 `StrokeSegment` 與 `StrokeEnd`。`brush` 只用顏色、不透明度、模式與鏡射。
    InkBegin { doc: DocId, layer: LayerId, brush: BrushSettings, ink: InkSettings },
    /// 仿製 / 修復的一筆:之後同樣接 `StrokeSegment` 與 `StrokeEnd`。鏡射對稱與筆刷動態同畫筆。
    CloneBegin { doc: DocId, layer: LayerId, brush: BrushSettings, source: CloneSource, external: Option<ExternalSource> },
    /// 塗抹 / 模糊 / 銳利化 / 加深 / 加亮的一筆:之後同樣接 `StrokeSegment` 與 `StrokeEnd`。鏡射對稱與筆刷動態同畫筆。
    /// `brush.incremental` 是加深 / 加亮的繪圖模式,`brush.color` 是塗抹 `flow` 混入的顏色。
    RetouchBegin { doc: DocId, layer: LayerId, brush: BrushSettings, effect: RetouchEffect },
    /// MyPaint 畫筆的一筆:之後同樣接 `StrokeSegment` 與 `StrokeEnd`。`brush` 只用顏色;其餘在 `mypaint`。
    /// 不能畫在遮罩或通道上。
    MyPaintBegin { doc: DocId, layer: LayerId, brush: BrushSettings, mypaint: std::sync::Arc<MyPaintBrush> },
    /// Image > Mode > Indexed(`gimp_image_convert_indexed`)。只接受 8 位元影像;灰階影像轉完是 RGB 色表。
    /// `remove_unused` 只用在網頁與自訂色表。
    /// `dither_text`:文字圖層也抖色(GIMP 預設關)。
    ConvertToIndexed { doc: DocId, palette: IndexedPalette, dither: IndexedDither, dither_alpha: bool, dither_text: bool, remove_unused: bool },
    /// Image > Mode > RGB:索引色影像丟掉色表、灰階影像改回 RGB(像素都不變)。
    ConvertToRgb { doc: DocId },
    /// Image > Mode > Grayscale(`gimp_image_convert_type`)。
    ConvertToGrayscale { doc: DocId },
    /// Image > Precision 與 Encoding(`gimp_image_convert_precision`):`linear` 是顏色通道是否存線性值。
    /// `dither` / `text_dither`:`gegl:dither` 的方法編號(0 不抖色,GIMP 的預設),分別用在一般圖層與文字圖層;
    /// 只在從較高精度轉成 8 位元時生效。
    ConvertPrecision { doc: DocId, precision: crate::Precision, linear: bool, dither: u8, text_dither: u8 },
    /// Image > Color Management > Use sRGB Profile:暫時收起嵌入的描述檔(`false` 還原)。
    SetUseSrgbProfile { doc: DocId, on: bool },
    /// 色表面板的改色、加色、刪色(`gimpimage-colormap.c`)。
    EditColormap { doc: DocId, change: ColormapChange },
    /// 對齊或分散圖層(`gimpimage-arrange.c`),一個 Undo 步驟。`anchor` 是各圖層上拿來對齊的點(0..1,GIMP 預設中央;
    /// 等間距分散不使用);`contents` = 用內容範圍而不是圖層邊界。分散至少要三個圖層,否則不動。
    AlignLayers { doc: DocId, layers: Vec<LayerId>, guides: Vec<GuideId>, paths: Vec<crate::PathId>, kind: AlignKind, reference: AlignReference, anchor: (f32, f32), contents: bool },
    /// 噴槍的一筆(`gimpairbrush.c`):每個印章的覆蓋率乘上 `flow`(0..1),同一筆內持續累積到 1
    /// (`gimp_gegl_combine_mask_weird` 的 stipple 分支);之後同樣接 `StrokeSegment`、`StrokeStamp` 與 `StrokeEnd`。
    AirbrushBegin { doc: DocId, layer: LayerId, brush: BrushSettings, flow: f32 },
    /// 橡皮擦的 Anti erase(`gimpoperationantierase.c`):不改顏色,把擦掉的 Alpha 加回來
    /// (`a + (1 − a) × 覆蓋率`);沒有 Alpha 色版的圖層上沒有效果。之後同樣接 `StrokeSegment` 與 `StrokeEnd`。
    AntiEraseBegin { doc: DocId, layer: LayerId, brush: BrushSettings },
    /// 在筆劃目前的位置再蓋一次(噴槍停住不動時由計時器送出)。
    StrokeStamp { doc: DocId },
    StrokeSegment { doc: DocId, samples: Vec<StrokeSample> },
    /// 換掉進行中的修飾筆劃的效果(筆劃中途按放 Ctrl 切換類型,GIMP 改的是工具選項,下一個印章就生效)。
    RetouchSetEffect { doc: DocId, effect: RetouchEffect },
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
    pub created_guides: Vec<GuideId>,
    pub created_channels: Vec<ChannelId>,
    pub created_effects: Vec<EffectId>,
    /// 外掛程序的回傳值。
    pub returns: Vec<Value>,
    /// 本命令提交後的文件版本。
    pub revision: Revision,
}

/// Filters > Animation 的操作(`animation-optimize.c`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationOp {
    Unoptimize,
    Optimize,
    OptimizeDifference,
    RemoveBackdrop,
    FindBackdrop,
}
