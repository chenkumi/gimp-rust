//! 設計變數:顏色與尺寸集中在這裡,版面程式碼不直接寫數值。
//! 配色對應 `docs/ui-candidates/a-desktop.png`(炭黑底、電藍選取、直角)。

/// 視窗與畫布周圍的底色。
pub const BG: u32 = 0x1b1e23;
/// 選單列、屬性列、工具列、右側面板。
pub const PANEL: u32 = 0x23272d;
/// 按鈕與欄位的底色。
pub const BTN: u32 = 0x303640;
/// 選取狀態。
pub const BTN_ON: u32 = 0x1f6fe5;
pub const TEXT: u32 = 0xe7e9ec;
/// 次要文字與停用的圖示。
pub const MUTED: u32 = 0x9ba3ae;
pub const BORDER: u32 = 0x3d444f;

pub const MENU_H: f32 = 40.0;
pub const TAB_H: f32 = 36.0;
pub const BAR_H: f32 = 48.0;
pub const STATUS_H: f32 = 32.0;
pub const RAIL_W: f32 = 56.0;
pub const SIDE_W: f32 = 320.0;
/// 工具列與屬性列上的圖示按鈕邊長。
pub const HIT: f32 = 40.0;
pub const ICON: f32 = 22.0;
