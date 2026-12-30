//! 文件模型的**唯讀快照**。UI 用它畫圖層面板、屬性欄;拿到後可以放心在任何執行緒讀。
//!
//! 效能要求:`Engine::document` 必須是 O(1)(取一個 `Arc`),**不可**在每次筆刷取樣時複製圖層樹。
//! 實作上建議把圖層樹放在持久化資料結構(`im` / `rpds`)或 `ArcSwap` 後面,
//! 修改時只複製變動的路徑。這是 `Arc` 本身不保證的,所以寫在這裡當契約。

use std::sync::Arc;

use crate::color::{BlendSpace, ColorSpace, PixelFormat};
use crate::command::Value;
use crate::geometry::{Point, Rect, Rgba, Size};
use crate::ids::{SamplePointId, PathId, ChannelId, DocId, EffectId, GuideId, HistoryId, LayerId, Revision};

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
    /// 穿透(`GIMP_LAYER_MODE_PASS_THROUGH`):只對群組有意義,群組內的圖層直接與下方圖層混合。
    PassThrough,
    // 以下依 GIMP 的 `GimpLayerMode`(公式見 `gimp-engine-mem/src/blend.rs`)。
    LumaLighten,
    Dodge,
    Addition,
    LumaDarken,
    Burn,
    LinearBurn,
    SoftLight,
    HardLight,
    VividLight,
    PinLight,
    LinearLight,
    HardMix,
    Exclusion,
    Subtract,
    GrainExtract,
    GrainMerge,
    Divide,
    HsvHue,
    HsvSaturation,
    HslColor,
    HsvValue,
    LchHue,
    LchChroma,
    LchColor,
    LchLightness,
    Luminance,
    // 以下會改變 alpha(公式見 `gimp-engine-mem/src/blend.rs`)。
    Dissolve,
    ColorErase,
    Erase,
    Merge,
    Split,
    // 舊版模式(GIMP 2.8 以前;`operations/layer-modes-legacy`):在感知色彩空間運算、不改變下方的 alpha。
    LegacyMultiply,
    LegacyScreen,
    LegacyOverlay,
    LegacyDifference,
    LegacyAddition,
    LegacySubtract,
    LegacyDarken,
    LegacyLighten,
    LegacyHsvHue,
    LegacyHsvSaturation,
    LegacyHslColor,
    LegacyHsvValue,
    LegacyDivide,
    LegacyDodge,
    LegacyBurn,
    LegacyHardLight,
    LegacySoftLight,
    LegacyGrainExtract,
    LegacyGrainMerge,
}

impl BlendMode {
    /// 舊版模式與顯示名稱(另列,只用於圖層;繪圖模式不提供)。
    pub const LEGACY: [(BlendMode, &'static str); 19] = [
        (Self::LegacyMultiply, "Multiply (legacy)"),
        (Self::LegacyScreen, "Screen (legacy)"),
        (Self::LegacyOverlay, "Old broken Overlay (legacy)"),
        (Self::LegacyDifference, "Difference (legacy)"),
        (Self::LegacyAddition, "Addition (legacy)"),
        (Self::LegacySubtract, "Subtract (legacy)"),
        (Self::LegacyDarken, "Darken only (legacy)"),
        (Self::LegacyLighten, "Lighten only (legacy)"),
        (Self::LegacyHsvHue, "HSV Hue (legacy)"),
        (Self::LegacyHsvSaturation, "HSV Saturation (legacy)"),
        (Self::LegacyHslColor, "HSL Color (legacy)"),
        (Self::LegacyHsvValue, "HSV Value (legacy)"),
        (Self::LegacyDivide, "Divide (legacy)"),
        (Self::LegacyDodge, "Dodge (legacy)"),
        (Self::LegacyBurn, "Burn (legacy)"),
        (Self::LegacyHardLight, "Hard light (legacy)"),
        (Self::LegacySoftLight, "Soft light (legacy)"),
        (Self::LegacyGrainExtract, "Grain extract (legacy)"),
        (Self::LegacyGrainMerge, "Grain merge (legacy)"),
    ];

    /// 所有圖層模式(穿透除外)與顯示名稱,依 GIMP 選單的分組順序。
    pub const LIST: [(BlendMode, &'static str); 38] = [
        (Self::Normal, "Normal"),
        (Self::Dissolve, "Dissolve"),
        (Self::ColorErase, "Color erase"),
        (Self::Erase, "Erase"),
        (Self::Merge, "Merge"),
        (Self::Split, "Split"),
        (Self::Lighten, "Lighten only"),
        (Self::LumaLighten, "Luma lighten only"),
        (Self::Screen, "Screen"),
        (Self::Dodge, "Dodge"),
        (Self::Addition, "Addition"),
        (Self::Darken, "Darken only"),
        (Self::LumaDarken, "Luma darken only"),
        (Self::Multiply, "Multiply"),
        (Self::Burn, "Burn"),
        (Self::LinearBurn, "Linear burn"),
        (Self::Overlay, "Overlay"),
        (Self::SoftLight, "Soft light"),
        (Self::HardLight, "Hard light"),
        (Self::VividLight, "Vivid light"),
        (Self::PinLight, "Pin light"),
        (Self::LinearLight, "Linear light"),
        (Self::HardMix, "Hard mix"),
        (Self::Difference, "Difference"),
        (Self::Exclusion, "Exclusion"),
        (Self::Subtract, "Subtract"),
        (Self::GrainExtract, "Grain extract"),
        (Self::GrainMerge, "Grain merge"),
        (Self::Divide, "Divide"),
        (Self::HsvHue, "HSV hue"),
        (Self::HsvSaturation, "HSV saturation"),
        (Self::HslColor, "HSL color"),
        (Self::HsvValue, "HSV value"),
        (Self::LchHue, "LCh hue"),
        (Self::LchChroma, "LCh chroma"),
        (Self::LchColor, "LCh color"),
        (Self::LchLightness, "LCh lightness"),
        (Self::Luminance, "Luminance"),
    ];
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LayerKind {
    Raster,
    Group,
    Text,
    Vector,
}

/// 向量圖層(`GimpVectorLayer`)的內容:畫哪一條路徑、怎麼填色與描邊(`GimpVectorLayerOptions`)。
#[derive(Clone, Debug, PartialEq)]
pub struct VectorParams {
    pub path: PathId,
    pub fill: Option<crate::Rgba>,
    /// 用圖樣填色(`fill` 是找不到圖樣時的顏色)。
    pub fill_pattern: Option<std::sync::Arc<crate::pattern::Pattern>>,
    pub stroke: Option<VectorStroke>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VectorStroke {
    /// 線寬(像素);GIMP 預設 6。
    pub width: f32,
    pub color: crate::Rgba,
    pub style: crate::command::StrokeStyle,
}

/// 連結圖層:像素來自 `path` 這個檔案,可以重新載入。
#[derive(Clone, Debug, PartialEq)]
pub struct LinkInfo {
    pub path: std::path::PathBuf,
    /// 像素在算出之後又改過(GIMP 的 `LINK_LAYER_XCF_MODIFIED`)。
    pub modified: bool,
    /// 來源檔內嵌在文件裡(智慧型物件);`path` 只是檔名。
    pub embedded: bool,
    /// 來源影像的大小(變換前)。
    pub source: Size,
    /// 累積的變換(來源座標 → 文件座標,`[a, b, c, d, e, f, g, h, i]`)與插值;`None` = 沒有變換過。
    pub transform: Option<([f64; 9], crate::command::Interpolation)>,
}

/// 文字圖層的對齊(`GimpTextJustification`,順序同 GIMP)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextJustify {
    #[default]
    Left,
    Right,
    Center,
    Fill,
}

/// 文字外框的模式(`GimpTextOutline`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextOutlineMode {
    /// Filled:只填色,沒有外框。
    #[default]
    None,
    /// Outlined:只畫外框。
    StrokeOnly,
    /// Outlined and filled。
    StrokeFill,
}

/// 外框相對字形邊緣的位置(`GimpTextOutlineDirection`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextOutlineDirection {
    #[default]
    Outer,
    Inner,
    Centered,
}

/// 外框的轉角(`GimpJoinStyle`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

/// 外框的線頭(`GimpCapStyle`),只在有虛線時看得到(字形輪廓是封閉的)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextCap {
    #[default]
    Butt,
    Round,
    Square,
}

/// 外框的虛線預設(`GimpDashPreset`,`gimpdashpattern.c`);`Line` 是實線。GIMP 還有自訂樣式,這裡沒有。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextDash {
    #[default]
    Line,
    LongDash,
    MediumDash,
    ShortDash,
    SparseDots,
    NormalDots,
    DenseDots,
    Stipples,
    DashDot,
    DashDotDot,
    /// 用 `TextOutline::custom_dash` 的長度(GIMP 的自訂樣式)。
    Custom,
}

/// 自訂虛線最多幾個長度。
pub const MAX_CUSTOM_DASH: usize = 8;

impl TextDash {
    /// 樣式的「線 / 空」長度(線寬的倍數),`gimp_dash_pattern_new_from_preset`。
    pub fn pattern(self) -> Vec<f32> {
        match self {
            Self::Line => vec![],
            Self::LongDash => vec![9.0, 3.0],
            Self::MediumDash => vec![6.0, 6.0],
            Self::ShortDash => vec![3.0, 9.0],
            Self::SparseDots => [1.0, 5.0].repeat(2),
            Self::NormalDots => [1.0, 3.0].repeat(3),
            Self::DenseDots => vec![1.0; 12],
            Self::Stipples => vec![0.5; 24],
            Self::DashDot => vec![7.0, 2.0, 1.0, 2.0],
            Self::DashDotDot => vec![7.0, 1.0, 1.0, 1.0, 1.0, 1.0],
            // 自訂樣式的長度在 `TextOutline` 裡(`TextOutline::dash_pattern`)。
            Self::Custom => vec![],
        }
    }
}

/// 文字的外框(`GimpText` 的 `outline*`)。預設值取自 `gimptext.c`:寬 4 px、外側、灰色、斜接(上限 2)。
/// 寬度是離字形邊緣的距離(GIMP 以 2 倍寬度描線再裁切)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextOutline {
    pub mode: TextOutlineMode,
    pub direction: TextOutlineDirection,
    pub width: f32,
    pub color: Rgba,
    pub join: TextJoin,
    pub miter_limit: f32,
    /// `outline-antialias`(預設開)。
    pub antialias: bool,
    pub cap: TextCap,
    pub dash: TextDash,
    /// `outline-dash-offset`:虛線樣式起點的位移(線寬的倍數)。
    pub dash_offset: f32,
    /// `dash` 是 `Custom` 時的「線 / 空」長度(線寬的倍數),前 `custom_dash_len` 個有效。
    pub custom_dash: [f32; MAX_CUSTOM_DASH],
    pub custom_dash_len: u8,
}

impl TextOutline {
    /// 目前虛線樣式的「線 / 空」長度。
    pub fn dash_pattern(&self) -> Vec<f32> {
        match self.dash {
            TextDash::Custom => self.custom_dash[..(self.custom_dash_len as usize).min(MAX_CUSTOM_DASH)].to_vec(),
            d => d.pattern(),
        }
    }
}

impl Default for TextOutline {
    fn default() -> Self {
        Self {
            mode: TextOutlineMode::None,
            direction: TextOutlineDirection::Outer,
            width: 4.0,
            color: Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 },
            join: TextJoin::Miter,
            miter_limit: 2.0,
            antialias: true,
            cap: TextCap::Butt,
            dash: TextDash::Line,
            dash_offset: 0.0,
            custom_dash: [0.0; MAX_CUSTOM_DASH],
            custom_dash_len: 0,
        }
    }
}

/// `GimpTextDirection` 的直排四種:整個版面轉 90°(`gimptextlayout-render.c`)。由右到左是順時針,由左到右是逆時針;
/// `Upright` 讓每個字都直立,否則只有中日韓文字直立、其他跟著轉。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextDirection {
    #[default]
    Horizontal,
    TtbRtl,
    TtbRtlUpright,
    TtbLtr,
    TtbLtrUpright,
}

impl TextDirection {
    pub fn is_vertical(self) -> bool {
        self != TextDirection::Horizontal
    }

    /// GIMP 列舉的暱稱(`base-direction`)。
    pub const VERTICAL: [(TextDirection, &str); 4] =
        [(Self::TtbRtl, "ttb-rtl"), (Self::TtbRtlUpright, "ttb-rtl-upright"), (Self::TtbLtr, "ttb-ltr"), (Self::TtbLtrUpright, "ttb-ltr-upright")];
}

/// 文字圖層的內容(GIMP `GimpText` 的一部分)。預設值取自 `gimptext.c`:大小 24 px、反鋸齒開、靠左、行距與字距 0、黑色。
#[derive(Clone, Debug, PartialEq)]
pub struct TextParams {
    pub text: String,
    /// `base-direction` 的直排值;水平(含 `rtl`,雙向排版自動處理)是預設。
    pub direction: TextDirection,
    /// 字型家族名稱;`Sans-serif`、`Serif`、`Monospace` 取系統的對應字型。
    pub font: String,
    /// 像素。
    pub size: f32,
    pub color: Rgba,
    pub antialias: bool,
    pub justify: TextJustify,
    /// 行距與字距的增量(像素)。
    pub line_spacing: f32,
    pub letter_spacing: f32,
    /// 每行起頭的縮排(像素,`GimpText` 的 `indent`)。
    pub indent: f32,
    /// 文字框內距(像素,四邊相同)。**本專案自己的擴充,GIMP 沒有**:圖層 = 文字範圍 + 兩邊內距,固定框則是整個框,文字區
    /// 是框縮 2 倍內距。XCF 的 `gimp-text-layer` 沒有這個欄位,所以另存成自己的圖層 parasite `gimp-rust-text-padding`(見 `xcf.rs`),
    /// GIMP 開啟時當一般 parasite 保留、不認得內距。
    pub padding: f32,
    /// 固定文字框的寬與高(像素;`box-mode fixed`):文字依寬度折行,圖層就是這個大小。`None` = 動態(`box-mode dynamic`)。
    pub box_size: Option<(f32, f32)>,
    pub outline: TextOutline,
    /// 影像的垂直解析度(ppi):Pango 標記裡的絕對字級(1/1024 點)換成像素要用。引擎在 `AddTextLayer` / `SetText` 時以文件的為準。
    pub dpi: f32,
    /// GIMP 的 Pango 標記(粗體、斜體、字級等)。引擎只畫純文字 `text`,這裡原樣帶著,存檔時文字沒變才寫回。
    pub markup: Option<String>,
    /// GIMP 檔裡引擎還不認得的 `GimpText` 屬性(文字框、外框、變形等),原樣的 GimpConfig 文字,存檔時寫回,不讓開關一次檔案就丟資料。
    pub extra: String,
    /// `hint-style`(GIMP 預設 medium)。
    pub hinting: TextHinting,
    /// `language`(例如 `zh-tw`);空字串 = 依文字的書寫系統猜(GIMP 預設是介面語言)。
    pub language: String,
}

/// `GimpTextHintStyle`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextHinting {
    None,
    Slight,
    #[default]
    Medium,
    Full,
}

impl TextHinting {
    /// XCF 與工具選項用的名稱。
    pub const ALL: [(TextHinting, &str, &str); 4] =
        [(TextHinting::None, "none", "None"), (TextHinting::Slight, "slight", "Slight"), (TextHinting::Medium, "medium", "Medium"), (TextHinting::Full, "full", "Full")];
}

impl Default for TextParams {
    fn default() -> Self {
        Self {
            text: String::new(),
            direction: TextDirection::Horizontal,
            font: "Sans-serif".into(),
            size: 24.0,
            color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
            antialias: true,
            justify: TextJustify::Left,
            line_spacing: 0.0,
            letter_spacing: 0.0,
            indent: 0.0,
            padding: 0.0,
            box_size: None,
            outline: TextOutline::default(),
            dpi: 72.0,
            markup: None,
            extra: String::new(),
            hinting: TextHinting::default(),
            language: String::new(),
        }
    }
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
    /// 濾鏡結果蓋回輸入的不透明度(0–1,`gimp_drawable_filter_set_opacity`)。
    pub opacity: f32,
    /// 蓋回去的混合模式;`None` = Replace(GIMP 的預設)。
    pub mode: Option<crate::BlendMode>,
    /// 濾鏡遮罩(`GRAY8`,圖層座標):加入濾鏡時的選取範圍;`None` = 整層。
    pub mask: Option<std::sync::Arc<crate::extension::PixelBuffer>>,
    /// 輸出裁在圖層範圍內(`gimp_drawable_filter_set_clip`);false 時鄰域濾鏡的結果可超出圖層。
    pub clip: bool,
}

/// 一個自訂通道:與影像同大的 8 位元灰階遮罩(值 = 選取程度)。
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelInfo {
    pub id: ChannelId,
    pub name: String,
    /// 疊在畫布上的顏色與不透明度(Alpha),`gimp_channel_get_color`。
    pub color: Rgba,
    pub visible: bool,
    /// `true`:顏色蓋在遮罩值低(未選取)的地方(Quick Mask 與存下來的選取範圍),`false`:蓋在遮罩值高的地方。
    pub show_masked: bool,
    /// `GimpColorTag`(同 `LayerFlags::color_tag`)。
    pub color_tag: u8,
    pub lock_pixels: bool,
    pub lock_position: bool,
}

/// 貝茲筆劃的一個錨點與它的兩個控制柄(`GimpAnchor` 的 handle / anchor / handle 三元組),座標是影像座標。
/// 沒有控制柄(直線)時控制柄與錨點同位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathNode {
    pub pos: (f32, f32),
    pub handle_in: (f32, f32),
    pub handle_out: (f32, f32),
}

impl PathNode {
    /// 沒有控制柄的錨點。
    pub fn corner(pos: (f32, f32)) -> Self {
        PathNode { pos, handle_in: pos, handle_out: pos }
    }
}

/// 一條貝茲筆劃(`GimpBezierStroke`);`closed` 時最後一個錨點接回第一個。
#[derive(Clone, Debug, PartialEq)]
pub struct PathStroke {
    pub nodes: Vec<PathNode>,
    pub closed: bool,
}

/// 曲線攤平容差(像素);cairo 的預設值。
const FLATNESS: f32 = 0.1;

fn mid(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
}

/// 兩個控制點到弦的距離都在容差內就當直線。
fn flat_enough(p0: (f32, f32), c1: (f32, f32), c2: (f32, f32), p1: (f32, f32)) -> bool {
    let (dx, dy) = (p1.0 - p0.0, p1.1 - p0.1);
    let len = (dx * dx + dy * dy).sqrt();
    let d = |c: (f32, f32)| {
        if len < 1e-6 {
            ((c.0 - p0.0).powi(2) + (c.1 - p0.1).powi(2)).sqrt()
        } else {
            ((c.0 - p0.0) * dy - (c.1 - p0.1) * dx).abs() / len
        }
    };
    d(c1).max(d(c2)) <= FLATNESS
}

fn subdivide(p0: (f32, f32), c1: (f32, f32), c2: (f32, f32), p1: (f32, f32), depth: u32, out: &mut Vec<(f32, f32)>) {
    if depth == 0 || flat_enough(p0, c1, c2, p1) {
        out.push(p1);
        return;
    }
    let (a, b, c) = (mid(p0, c1), mid(c1, c2), mid(c2, p1));
    let (d, e) = (mid(a, b), mid(b, c));
    let m = mid(d, e);
    subdivide(p0, a, d, m, depth - 1, out);
    subdivide(m, e, c, p1, depth - 1, out);
}

impl PathStroke {
    /// 攤平成折線;封閉時最後一段接回第一個錨點(終點與起點重合,不重複列出)。
    pub fn flatten(&self) -> Vec<(f32, f32)> {
        let n = &self.nodes;
        let mut out = Vec::new();
        let Some(first) = n.first() else { return out };
        out.push(first.pos);
        for i in 0..n.len() - 1 + usize::from(self.closed && n.len() > 1) {
            let (a, b) = (n[i], n[(i + 1) % n.len()]);
            subdivide(a.pos, a.handle_out, b.handle_in, b.pos, 16, &mut out);
        }
        if self.closed && out.len() > 1 {
            out.pop();
        }
        out
    }
}

/// 一條路徑(`GimpPath`):若干筆劃。
#[derive(Clone, Debug, PartialEq)]
pub struct PathInfo {
    pub id: PathId,
    pub name: String,
    pub visible: bool,
    pub strokes: Vec<PathStroke>,
    /// `GimpColorTag`(同 `LayerFlags::color_tag`)。
    pub color_tag: u8,
    pub locks: PathLocks,
}

/// 路徑的鎖定(`GimpItem` 的 lock content / position / visibility)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PathLocks {
    pub strokes: bool,
    pub position: bool,
    pub visibility: bool,
}

/// 內容鎖(`locked`)以外的鎖定與色彩標籤(`GimpItem` / `GimpLayer`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayerFlags {
    pub lock_position: bool,
    /// 畫圖時保留 Alpha(`gimp_layer_get_active_mask` 拿掉 alpha 分量)。
    pub lock_alpha: bool,
    pub lock_visibility: bool,
    /// `GimpColorTag`:0 = 無,1 blue、2 green、3 yellow、4 orange、5 brown、6 red、7 violet、8 gray。
    pub color_tag: u8,
    /// Normal 圖層的合成模式是 clip-to-backdrop(只畫在下方已有像素的地方);其他模式本來就是。
    pub clip_to_backdrop: bool,
    /// 合成模式 clip-to-layer(圖層範圍之外的下方影像消失);和 `clip_to_backdrop` 一起開就是 intersection,
    /// 兩個都關是模式的預設(Normal 是 union,其他是 clip-to-backdrop);Normal 以外的模式要 union 看 [`Self::union`]。
    pub clip_to_layer: bool,
    /// 明確指定 union(`GIMP_LAYER_COMPOSITE_UNION`):Normal 本來就是,其他模式預設是 clip-to-backdrop。
    /// 上面兩個旗標任一開著時沒有作用。PSD 的圖層一律如此(`psd_to_gimp_blend_mode`)。
    pub union: bool,
    /// 這個圖層的混合 / 合成空間(`gimp_layer_set_blend_space` / `set_composite_space`);`None` 是 Auto(模式的預設)。
    /// 混合空間固定的模式(Normal、LCh、HSV、Luminance、Darken/Lighten only)忽略前者;改 alpha 的模式兩者都忽略。
    pub blend_space: Option<crate::BlendSpace>,
    pub composite_space: Option<crate::BlendSpace>,
    /// Photoshop 的混合範圍(blend if;GIMP 沒有)。
    pub blend_if: Option<BlendIf>,
    /// Photoshop 的淺挖空(GIMP 沒有):圖層形狀內先露回所在群組進入時的背景(根層是透明),值是圖層的填色不透明度,
    /// 只影響之後畫上去的像素。
    pub knockout: Option<u8>,
    /// 剪裁群組最底層的填色不透明度(Photoshop):只淡化底層自己的像素,剪裁上來的圖層照底層的原覆蓋率顯示。
    pub clip_fill: Option<u8>,
    /// 圖層遮罩先套用,效果堆疊依遮罩後的形狀計算(Photoshop 圖層樣式的預設;GIMP 沒有,預設關)。
    pub mask_before_effects: bool,
}

/// 依序是灰、紅、綠、藍四組;每組 8 個值:本圖層的黑色下限、上限、白色下限、上限,接著下方影像的同樣四個(sRGB 0..255)。
/// 範圍外的像素不顯示,下限與上限之間漸變;`[0, 0, 255, 255, 0, 0, 255, 255]` 是不限制。
pub type BlendIf = [[u8; 8]; 4];

#[derive(Clone, Debug, PartialEq)]
pub struct LayerInfo {
    pub id: LayerId,
    pub name: String,
    pub kind: LayerKind,
    pub visible: bool,
    pub locked: bool,
    pub flags: LayerFlags,
    pub opacity: f32,
    pub blend: BlendMode,
    /// 圖層左上角在文件中的位置。
    pub offset: Point,
    pub size: Size,
    /// 圖層有沒有 Alpha 色版(GIMP 的 `gimp_drawable_has_alpha`)。沒有時像素的 Alpha 一律是不透明,
    /// 清除與橡皮擦改用背景色,放大圖層時新增的區域也填背景色。
    pub has_alpha: bool,
    pub has_mask: bool,
    /// 遮罩的狀態(沒有遮罩時是預設值):顯示遮罩本身、編輯目標是遮罩、遮罩有作用(沒有被停用)。
    pub mask_show: bool,
    pub mask_edit: bool,
    pub mask_apply: bool,
    /// 遮罩跟著哪條路徑、羽化值(`Command::SetVectorMask`)。
    pub vector_mask: Option<(PathId, f32)>,
    pub effects: Vec<EffectInfo>,
    /// 浮動選取(附著在別的圖層上、尚未錨定)。
    pub floating: bool,
    /// 只有群組圖層有子層;由上到下排列。
    pub children: Vec<LayerInfo>,
    /// 文字圖層的內容(`kind == Text`);改過像素之後不再保證與畫面一致,下一次改文字會重畫。
    pub text: Option<std::sync::Arc<TextParams>>,
    /// 向量圖層的內容(`kind == Vector`)。
    pub vector: Option<std::sync::Arc<VectorParams>>,
    /// 連結圖層(GIMP 的 `GimpLinkLayer`)的來源檔。
    pub link: Option<LinkInfo>,
}

/// 影像的軟校樣設定(`simulation-icc-profile`、`image-simulation-intent`、`image-simulation-bpc`):
/// 預設沒有描述檔、相對比色、黑點補償**關**(`gimpimage.c` 的初始值)。
#[derive(Clone, Debug, PartialEq)]
#[derive(Default)]
pub struct Simulation {
    pub profile: Option<std::sync::Arc<Vec<u8>>>,
    pub intent: crate::command::RenderingIntent,
    pub black_point_compensation: bool,
}


#[derive(Clone, Debug, PartialEq)]
pub struct DocumentInfo {
    /// 索引色影像的色表;其他模式是 `None`。
    pub colormap: Option<Vec<[u8; 3]>>,
    pub id: DocId,
    pub name: String,
    pub size: Size,
    /// 圖層像素的儲存格式(各圖層可以不同時,這是文件預設)。
    pub format: PixelFormat,
    pub color_space: ColorSpace,
    /// 文件嵌入的 ICC 描述檔原始資料(開檔時讀到的,原樣寫回);`None` = 內建 sRGB(灰階文件為內建灰階),存檔不寫描述檔。
    /// 目前只保留、不做色彩轉換(見 `docs/gimp_new_file_phase3_design.md` 3c)。
    pub icc_profile: Option<std::sync::Arc<Vec<u8>>>,
    /// 有被「Use sRGB Profile」暫時收起的描述檔。
    pub has_hidden_profile: bool,
    /// 軟校樣設定(每張影像自己的)。
    pub simulation: Simulation,
    pub blend_space: BlendSpace,
    /// 頂層圖層,由上到下。
    pub layers: Vec<LayerInfo>,
    /// 自訂通道(Select > Save to Channel 存下來的選取範圍),依建立順序。
    pub channels: Vec<ChannelInfo>,
    /// 編輯目標是這個通道時(筆刷、填色畫在它上面);`None` = 編輯目標是圖層。
    pub active_channel: Option<ChannelId>,
    /// Quick Mask 開著(選取範圍暫時變成一個通道,用筆刷編輯)。
    pub quick_mask: bool,
    /// Quick Mask 標記的是被選取的區域(GIMP 的 `quick_mask_inverted`);預設標記被遮住(未選取)的區域。
    pub quick_mask_inverted: bool,
    /// 路徑,依建立順序;`active_path` 是目前的路徑(路徑工具編輯它)。
    pub paths: Vec<PathInfo>,
    pub active_path: Option<PathId>,
    /// 取樣點,依建立順序。
    pub sample_points: Vec<SamplePoint>,
    pub active_layer: Option<LayerId>,
    /// 選取範圍外框;`None` = 沒有選取。
    pub selection_bounds: Option<Rect>,
    /// 內容版本,每次提交(含 Undo/Redo)加一。用來判斷快取與非同步結果是否過期。
    pub revision: Revision,
    /// 目前所在的歷史狀態。回到同一狀態時相同。
    pub history: HistoryId,
    /// 最後一次成功存檔時的歷史狀態;從未存檔為 `None`。
    pub saved_history: Option<HistoryId>,
    /// 參考線(GIMP 把新的放在最前面;這裡依建立順序,新的在後)。
    pub guides: Vec<Guide>,
    pub grid: Grid,
    pub resolution: Resolution,
    /// 單位(`gimp_image_get_unit`):只影響輸入與顯示,尺寸一律以像素存。
    pub unit: Unit,
    /// 影像註解(`gimp-comment`)。
    pub comment: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Horizontal,
    Vertical,
}

/// 以 90° 為單位的旋轉(GIMP 的 `GimpRotationType`):順時針 90°、180°、逆時針 90°(= 順時針 270°)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Cw90,
    Half,
    Ccw90,
}

/// 影像的顯示 / 輸入單位(`GimpUnit`;XCF 的 `PROP_UNIT`):像素以外的單位靠解析度換算成像素。
/// 前五個是 GIMP 的內建單位(XCF 存單位編號);其餘是 GIMP 隨附 `etc/unitrc` 的使用者單位(XCF 以使用者單位定義存,
/// 見 [`Unit::user_definition`]),這裡直接支援。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    Pixel,
    #[default]
    Inch,
    Millimeter,
    Point,
    Pica,
    Centimeter,
    Meter,
    Foot,
    Yard,
    /// 排版點(`typogr. points`,72.27 點 = 1 英吋),不同於內建的點(72 點 = 1 英吋)。
    TypographicPoint,
    TypographicPica,
}

impl Unit {
    pub const ALL: [Unit; 11] = [
        Unit::Pixel,
        Unit::Inch,
        Unit::Centimeter,
        Unit::Millimeter,
        Unit::Point,
        Unit::Pica,
        Unit::Meter,
        Unit::Foot,
        Unit::Yard,
        Unit::TypographicPoint,
        Unit::TypographicPica,
    ];

    /// 非內建單位在 `etc/unitrc` 的定義:`(因數 = 一英吋是幾個單位, 位數, 識別名稱, 符號, 縮寫)`。內建單位回 `None`。
    pub fn user_definition(self) -> Option<(f32, u32, &'static str, &'static str, &'static str)> {
        Some(match self {
            Unit::Centimeter => (2.54, 2, "centimeters", "cm", "cm"),
            Unit::Meter => (0.0254, 4, "meters", "m", "m"),
            Unit::Foot => (1.0 / 12.0, 4, "feet", "'", "ft"),
            Unit::Yard => (1.0 / 36.0, 4, "yards", "yd", "yd"),
            Unit::TypographicPoint => (72.27, 0, "typogr. points", "tpt", "tpt"),
            Unit::TypographicPica => (6.0225, 1, "typogr. picas", "tpc", "tpc"),
            _ => return None,
        })
    }

    /// 一個單位是幾英吋(`gimp_unit_get_factor` 的倒數);像素沒有。
    pub fn inches(self) -> Option<f64> {
        match self {
            Unit::Pixel => None,
            Unit::Inch => Some(1.0),
            Unit::Millimeter => Some(1.0 / 25.4),
            Unit::Centimeter => Some(1.0 / 2.54),
            Unit::Point => Some(1.0 / 72.0),
            Unit::Pica => Some(1.0 / 6.0),
            Unit::Meter => Some(1.0 / 0.0254),
            Unit::Foot => Some(12.0),
            Unit::Yard => Some(36.0),
            Unit::TypographicPoint => Some(1.0 / 72.27),
            Unit::TypographicPica => Some(1.0 / 6.0225),
        }
    }

    pub fn abbreviation(self) -> &'static str {
        match self {
            Unit::Pixel => "px",
            Unit::Inch => "in",
            Unit::Millimeter => "mm",
            Unit::Centimeter => "cm",
            Unit::Point => "pt",
            Unit::Pica => "pc",
            Unit::Meter => "m",
            Unit::Foot => "ft",
            Unit::Yard => "yd",
            Unit::TypographicPoint => "tpt",
            Unit::TypographicPica => "tpc",
        }
    }

    /// 顯示的小數位數(`gimp_unit_get_digits`:像素 0、英吋 3、毫米 2、點與派卡 2;使用者單位取 `unitrc` 的位數)。
    pub fn digits(self) -> usize {
        match (self, self.user_definition()) {
            (_, Some((_, digits, ..))) => digits as usize,
            (Unit::Pixel, _) => 0,
            (Unit::Inch, _) => 3,
            _ => 2,
        }
    }

    /// 像素換成這個單位的長度,`ppi` 是該方向的解析度。
    pub fn from_pixels(self, pixels: f64, ppi: f64) -> f64 {
        match self.inches() {
            None => pixels,
            Some(inch) => pixels / ppi / inch,
        }
    }

    /// 這個單位的長度換成像素(不取整)。
    pub fn to_pixels(self, length: f64, ppi: f64) -> f64 {
        match self.inches() {
            None => length,
            Some(inch) => length * inch * ppi,
        }
    }
}

/// 影像解析度(每英吋像素數,X 與 Y 各自)。`GIMP_MIN_RESOLUTION` 到 `GIMP_MAX_RESOLUTION`。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resolution {
    pub x: f64,
    pub y: f64,
}

pub const MIN_RESOLUTION: f64 = 5e-3;
pub const MAX_RESOLUTION: f64 = 1_048_576.0;

impl Default for Resolution {
    /// `DEFAULT_RESOLUTION`(`gimptemplate.c`):300 ppi。
    fn default() -> Self {
        Self { x: 300.0, y: 300.0 }
    }
}

/// `GimpGridStyle`:格線的線型。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GridStyle {
    Intersections,
    Dots,
    OnOffDash,
    DoubleDash,
    #[default]
    Solid,
}

/// 影像的格線(`GimpGrid`,`gimpgrid.c`):間距與偏移都是影像像素。預設同 GIMP:實線、間距 10、偏移 0。
/// 沒有背景色與單位(GIMP 的單位只影響對話框的顯示,值以像素存)。間距 0 = 該方向沒有格線。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub style: GridStyle,
    pub xspacing: f64,
    pub yspacing: f64,
    pub xoffset: f64,
    pub yoffset: f64,
    /// 前景色(sRGB,`fgcolor`);預設黑。
    pub color: [u8; 3],
    /// 背景色(`bgcolor`,雙虛線的間隔);預設白。
    pub bgcolor: [u8; 3],
}

impl Default for Grid {
    fn default() -> Self {
        Self { style: GridStyle::Solid, xspacing: 10.0, yspacing: 10.0, xoffset: 0.0, yoffset: 0.0, color: [0; 3], bgcolor: [255; 3] }
    }
}

/// `GIMP_MAX_IMAGE_SIZE`:間距與偏移的上限。
pub const MAX_GRID: f64 = 524_288.0;

/// `GimpGuideStyle`:`Mirror` 是對稱繪畫的軸(「自訂」參考線,`gimp_guide_is_custom`):移動與移除不進 Undo。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuideStyle {
    Normal,
    Mirror,
}

/// 取樣點的顯示模式(`GimpColorPickMode`,檔案裡的編號就是列舉順序)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorPickMode {
    #[default]
    Pixel,
    RgbPercent,
    RgbU8,
    Grayscale,
    Hsv,
    Lch,
    Lab,
    Cmyk,
    Xyy,
    Yuv,
}

impl ColorPickMode {
    pub const ALL: [ColorPickMode; 10] = [Self::Pixel, Self::RgbPercent, Self::RgbU8, Self::Grayscale, Self::Hsv, Self::Lch, Self::Lab, Self::Cmyk, Self::Xyy, Self::Yuv];

    /// 檔案裡的編號;不認得的當 `Pixel`(`xcf_load_image_props` 的做法)。
    pub fn from_index(i: u32) -> Self {
        Self::ALL.get(i as usize).copied().unwrap_or_default()
    }

    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|m| *m == self).unwrap_or(0) as u32
    }
}

/// 取樣點(`GimpSamplePoint`):影像裡的一個像素位置,面板持續顯示它的顏色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SamplePoint {
    pub id: SamplePointId,
    pub x: i32,
    pub y: i32,
    pub pick_mode: ColorPickMode,
}

/// 參考線(`GimpGuide`):水平線的位置是 y、垂直線是 x,單位是影像像素(整數)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Guide {
    pub id: GuideId,
    pub orientation: Orientation,
    pub position: i32,
    pub style: GuideStyle,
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

/// 一支已登錄的筆刷:位圖筆刷(`.gbr` / `.gpb`)或生成式筆刷(`.vbr`,內建的預設圓形筆刷也是)。
#[derive(Clone, Debug, PartialEq)]
pub struct BrushInfo {
    pub name: String,
    /// 原生遮罩的尺寸。
    pub width: u32,
    pub height: u32,
    /// 筆刷自帶的間距(百分比;預設筆刷是 10)。
    pub spacing: u32,
    /// 有彩色像素圖(畫出來的顏色取自筆刷,不是前景色)。
    pub color: bool,
    pub generated: bool,
    /// 選這支筆刷時 GIMP 連結進繪畫選項的原生值(`gimp_paint_options_set_default_brush_*`):
    /// 大小、硬度、長寬比選項(-20..20)與角度(度);間距見 `spacing`。
    pub size: f32,
    pub hardness: f32,
    pub aspect_ratio: f32,
    pub angle: f32,
}
