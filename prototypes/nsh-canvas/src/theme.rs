//! 設計變數:顏色與尺寸集中在這裡,版面程式碼不直接寫數值。
//! 配色對應 `docs/ui-candidates/a-desktop.png`(炭黑底、電藍選取、直角)。

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// 布景:淺色、深色,或跟隨系統。預設淺色;環境變數 `CANVAS_THEME=dark` / `system` 改變啟動時的選擇,View > Theme 可在執行中切換。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeMode {
    Light,
    Dark,
    System,
    /// GIMP 的 Gray 配色:底色介於深淺之間,文字同深色。
    Gray,
}

static MODE: AtomicU8 = AtomicU8::new(u8::MAX);
static SYSTEM_LIGHT: AtomicBool = AtomicBool::new(true);

pub fn mode() -> ThemeMode {
    match MODE.load(Ordering::Relaxed) {
        0 => ThemeMode::Light,
        1 => ThemeMode::Dark,
        2 => ThemeMode::System,
        3 => ThemeMode::Gray,
        _ => {
            let m = match std::env::var("CANVAS_THEME").unwrap_or_default().to_ascii_lowercase().as_str() {
                "dark" => ThemeMode::Dark,
                "system" => ThemeMode::System,
                _ => ThemeMode::Light,
            };
            set_mode(m);
            m
        }
    }
}

pub fn set_mode(m: ThemeMode) {
    MODE.store(m as u8, Ordering::Relaxed);
    if m == ThemeMode::System {
        SYSTEM_LIGHT.store(system_is_light(), Ordering::Relaxed);
    }
}

/// 跟隨系統時,把系統目前的明暗記下來;回傳有沒有變。
pub fn refresh_system() -> bool {
    let now = system_is_light();
    SYSTEM_LIGHT.swap(now, Ordering::Relaxed) != now && mode() == ThemeMode::System
}

pub fn is_light() -> bool {
    match mode() {
        ThemeMode::Light => true,
        ThemeMode::Dark | ThemeMode::Gray => false,
        ThemeMode::System => SYSTEM_LIGHT.load(Ordering::Relaxed),
    }
}

/// 系統的應用程式布景(Windows:`AppsUseLightTheme`;讀不到或其他系統一律當淺色)。
fn system_is_light() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("reg")
            .args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "/v", "AppsUseLightTheme"])
            .creation_flags(0x0800_0000)
            .output();
        if let Ok(o) = out {
            // 輸出的最後一欄是 `0x0`(深色)或 `0x1`(淺色)。
            let s = String::from_utf8_lossy(&o.stdout);
            if let Some(v) = s.split_whitespace().last() {
                return v != "0x0";
            }
        }
    }
    true
}

fn pick(dark: u32, light: u32) -> u32 {
    if is_light() {
        return light;
    }
    // Gray:深色配色的底色與邊框(近似灰的暗色)提亮;亮色的文字與彩色(選取藍)不動。
    let [_, r, g, b] = dark.to_be_bytes();
    if mode() == ThemeMode::Gray && g < 0x80 && r.max(g).max(b) - r.min(g).min(b) < 0x30 {
        let lift = |shift: u32| ((dark >> shift & 255) + 0x2a).min(255) << shift;
        return lift(16) | lift(8) | lift(0);
    }
    dark
}

/// 視窗與畫布周圍的底色。
pub fn BG() -> u32 {
    pick(0x1b1e23, 0xe9ebee)
}
/// 選單列、屬性列、工具列、右側面板。
pub fn PANEL() -> u32 {
    pick(0x23272d, 0xf6f7f9)
}
/// 按鈕與欄位的底色。
pub fn BTN() -> u32 {
    pick(0x303640, 0xe3e6ea)
}
/// A menu entry or title under the pointer.
pub fn HOVER() -> u32 {
    pick(0x3b4350, 0xd5d9df)
}
/// 選取狀態。
pub fn BTN_ON() -> u32 {
    pick(0x1f6fe5, 0x1f6fe5)
}
/// 清單中選取列的底色(淡,縮圖的 `BTN_ON` 外框才看得出來)。
pub fn SELECTED() -> u32 {
    pick(0x2b3f5c, 0xd6e6fb)
}
/// 按下去的瞬間(比 `HOVER` 更深,選取與未選取的控制項共用)。
pub fn PRESSED() -> u32 {
    pick(0x161a20, 0xc4c9d1)
}
/// 按鈕類控制項 hover 時的邊框(比鍵盤焦點的 `TEXT` 暗,兩者分得出來)。
pub fn HOVER_EDGE() -> u32 {
    pick(0x6b7482, 0x8d96a3)
}
/// 選取色上的文字,以及滑桿與色彩拉把的白色。
pub fn ON_ACCENT() -> u32 {
    pick(0xffffff, 0xffffff)
}
pub fn TEXT() -> u32 {
    pick(0xe7e9ec, 0x1d2127)
}
/// 次要文字與停用的圖示。
pub fn MUTED() -> u32 {
    // Gray 的底色較亮,次要文字跟著提亮才看得清楚。
    if mode() == ThemeMode::Gray { 0xc3c9d2 } else { pick(0x9ba3ae, 0x5d6672) }
}
pub fn BORDER() -> u32 {
    pick(0x3d444f, 0xc8cdd5)
}
/// `gimp_get_color_tag_color` (gimpwidgets-utils.c): tags 1..=8.
pub fn color_tag(tag: u8) -> u32 {
    [0, 0x54669f, 0x6f8f30, 0xd2b62d, 0xd97a26, 0x573519, 0xaa2a2f, 0x6342ae, 0x575757][tag.min(8) as usize]
}
/// The Histogram's colour channels.
pub fn CH_RED() -> u32 {
    pick(0xe5534b, 0xc9372f)
}
pub fn CH_GREEN() -> u32 {
    pick(0x57ab5a, 0x2f7d33)
}
pub fn CH_BLUE() -> u32 {
    pick(0x539bf5, 0x2c6fcb)
}

pub const MENU_H: f32 = 36.0;
pub const TAB_H: f32 = 36.0;
pub const STATUS_H: f32 = 32.0;
pub const RAIL_W: f32 = 56.0;
pub const SIDE_W: f32 = 320.0;
/// 右側欄可拖曳的寬度範圍。
pub const SIDE_MIN_W: f32 = 240.0;
pub const SIDE_MAX_W: f32 = 560.0;
/// 工具列與屬性列上的圖示按鈕邊長。
pub const HIT: f32 = 40.0;
pub const ICON: f32 = 22.0;
/// 對話框寬度只有兩種:一般,以及內容需要橫向空間的寬版(色彩曲線、新影像)。
pub const DIALOG_W: f32 = 420.0;
pub const DIALOG_WIDE: f32 = 560.0;
/// 核取方塊的邊長。
pub const CHECK: f32 = 18.0;
/// 輸入欄位標準:高度、短欄(短數字)與寬欄(座標、尺寸)的寬度;底色 `BTN`、1 px `BORDER` 邊框、橫向 `px_2`。
/// 畫布捲軸的寬度。
pub const SCROLLBAR: f32 = 12.0;
pub const FIELD_H: f32 = 32.0;
pub const FIELD_S: f32 = 56.0;
pub const FIELD_L: f32 = 72.0;
/// 選項很多的濾鏡對話框,中段最多這麼高,超過就捲動。
pub const DIALOG_BODY_MAX: f32 = 520.0;
/// 偏好設定:左側分頁清單的寬度,以及清單與內容區的高度(14 個分頁各 `FIELD_H`)。
pub const PREFS_NAV_W: f32 = 168.0;
pub const PREFS_H: f32 = 14.0 * FIELD_H;
/// 偏好設定裡欄位左側標籤的寬度。
pub const PREF_LABEL_W: f32 = 240.0;
/// 版面間距:區塊內部 padding 16、元件之間 gap 8(輸入欄位、按鈕自己的 padding 不在此列)。
pub const PAD: f32 = 16.0;
pub const GAP: f32 = 8.0;

// 右側面板(`docs/panel-ui-guideline.md`);對話框仍用上面的尺寸。
pub const PANEL_PAD: f32 = 12.0;
pub const PANEL_GAP: f32 = 8.0;
pub const PANEL_GROUP_GAP: f32 = 12.0;
pub const PANEL_TIGHT: f32 = 4.0;
/// 自成一行的標題與下方控制項之間。
pub const PANEL_TITLE_GAP: f32 = 4.0;
pub const PANEL_H: f32 = 28.0;
/// 單一字母的標題欄(色彩數值的 R、G、B)。
pub const PANEL_LETTER_W: f32 = 12.0;
/// 滑桿加數值框的最小寬度,放不下就換行。
pub const PANEL_CONTROLS_MIN: f32 = 160.0;
/// 分段按鈕裡超過這個寬度的名稱算長名稱。
pub const PANEL_SEGMENT_LONG: f32 = 60.0;
/// 合成模式下拉的最小寬度,放不下時不透明度換到下一行。
pub const BLEND_MIN_W: f32 = 96.0;
/// 標題欄寬:中文 / 英文介面。
pub const PANEL_LABEL_W: f32 = 44.0;
pub const PANEL_LABEL_W_LATIN: f32 = 64.0;
pub const STEP_W: f32 = 22.0;
/// 數值框寬,單位畫在框內。
pub const PANEL_NUM_W: f32 = 60.0;
/// 核取方塊兩欄時每格的最小寬度。
pub const PANEL_CHECK_W: f32 = 120.0;
/// 預覽格(筆刷)的邊長。
pub const PANEL_TILE: f32 = 44.0;
/// 對話框標題的字級。
pub const TITLE_SIZE: f32 = 16.0;
/// 色票格內,色票與色票的距離(整個色票格算一個元件,與鄰近元件仍是 `GAP`)。
pub const SWATCH_GAP: f32 = 4.0;
/// 選單彈出視窗的內距(不用區塊的 `PAD`)。
pub const MENU_PAD: f32 = 4.0;

/// 按鈕類控制項(文字鈕、選項鈕、圖示鈕、工具列鈕)共用的圓角與文字鈕內距;狀態外觀在 `lib.rs` 的 `control_look!`。
pub const RADIUS: f32 = 2.0;
pub const CTL_PX: f32 = 10.0;
pub const CTL_PY: f32 = 4.0;
/// 選單項目的內距。
pub const MENU_ITEM_PX: f32 = 12.0;
pub const MENU_ITEM_PY: f32 = 6.0;

/// 分頁選中時底線的粗細。
pub const UNDERLINE: f32 = 2.0;

/// 動態的時長(毫秒):控制項狀態顏色的漸變。畫面其餘部分刻意不加動態(影像編輯器的畫布與面板要立即回應)。
pub const MOTION_FAST: f32 = 120.0;
/// 圖層列高、樹狀每層縮排。
/// 「符合視窗」時影像四周的留邊。
pub const FIT_MARGIN: f32 = 16.0;
pub const LAYER_ROW_H: f32 = 44.0;
pub const TREE_INDENT: f32 = 16.0;
/// 圖層與遮罩縮圖、工具與圖層面板之間的分隔條高。
pub const THUMB: f32 = 32.0;
pub const SPLIT_H: f32 = 9.0;
