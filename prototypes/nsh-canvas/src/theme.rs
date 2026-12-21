//! 設計變數:顏色與尺寸集中在這裡,版面程式碼不直接寫數值。
//! 配色對應 `docs/ui-candidates/a-desktop.png`(炭黑底、電藍選取、直角)。

/// 視窗與畫布周圍的底色。
pub const BG: u32 = 0x1b1e23;
/// 選單列、屬性列、工具列、右側面板。
pub const PANEL: u32 = 0x23272d;
/// 按鈕與欄位的底色。
pub const BTN: u32 = 0x303640;
/// A menu entry or title under the pointer.
pub const HOVER: u32 = 0x3b4350;
/// 選取狀態。
pub const BTN_ON: u32 = 0x1f6fe5;
pub const TEXT: u32 = 0xe7e9ec;
/// 次要文字與停用的圖示。
pub const MUTED: u32 = 0x9ba3ae;
pub const BORDER: u32 = 0x3d444f;
/// The Histogram's colour channels.
pub const CH_RED: u32 = 0xe5534b;
pub const CH_GREEN: u32 = 0x57ab5a;
pub const CH_BLUE: u32 = 0x539bf5;

pub const MENU_H: f32 = 36.0;
pub const TAB_H: f32 = 36.0;
pub const STATUS_H: f32 = 32.0;
pub const RAIL_W: f32 = 56.0;
pub const SIDE_W: f32 = 320.0;
/// 工具列與屬性列上的圖示按鈕邊長。
pub const HIT: f32 = 40.0;
pub const ICON: f32 = 22.0;
/// 輸入欄位標準:高度、短欄(短數字)與寬欄(座標、尺寸)的寬度;底色 `BTN`、1 px `BORDER` 邊框、橫向 `px_2`。
pub const FIELD_H: f32 = 32.0;
pub const FIELD_S: f32 = 56.0;
pub const FIELD_L: f32 = 72.0;
/// 版面間距:區塊內部 padding 16、元件之間 gap 8(輸入欄位、按鈕自己的 padding 不在此列)。
pub const PAD: f32 = 16.0;
pub const GAP: f32 = 8.0;
/// 色票格內,色票與色票的距離(整個色票格算一個元件,與鄰近元件仍是 `GAP`)。
pub const SWATCH_GAP: f32 = 4.0;
/// 選單彈出視窗的內距(不用區塊的 `PAD`)。
pub const MENU_PAD: f32 = 4.0;

/// 分頁選中時底線的粗細。
pub const UNDERLINE: f32 = 2.0;
