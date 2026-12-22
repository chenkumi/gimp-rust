# NSH 前端 UI 審查(依 `.claude/skills/nsh-design-guides`)

範圍:`prototypes/nsh-canvas`。這份是**靜態盤點**(讀程式碼與 `theme.rs`、`ui.rs`),不是視覺驗證——headless 測試看不到畫布與實際像素,
視覺項目要使用者目視。依專案原則「功能做完前不打磨版面與外觀」,這裡只記結果與建議,沒有改版。

## 1. 淺色主題

- **已支援,View > Theme 可在執行中切換(Light / Dark / Follow system)。** `theme.rs` 的顏色是函式(`BG()`、`TEXT()`…),各有深色與淺色兩組值;預設淺色,環境變數 `CANVAS_THEME=dark` 用深色
 ,畫布周圍底色與 NSH 自己的元件(選單、彈出視窗)一起跟著換。切換時整個視窗內容重建(顏色在建構時讀取,文件與設定不受影響);跟隨系統是每 3 秒讀一次 Windows 登錄的 `AppsUseLightTheme`(其他系統一律淺色)。淺色與深色的實際畫面都已目視檢查。
- 版面程式碼裡的原始十六進位值只有 `lib.rs` 的色票資料(Paint 風格的 20 色,屬資料不是主題);其餘顏色都走 `theme.rs`。
- 透明棋盤格在 `renderer.rs` 的圖塊著色器裡畫(GIMP 預設:Mid-tone checks 0.6 / 0.4、Medium = 8 螢幕像素、固定在畫面上),兩種主題同一組顏色;View > Transparency 可選類型(Light / Mid-tone / Dark / White only / Gray only / Black only)與大小(Small / Medium / Large),圖層縮圖也畫棋盤格;自訂色(`transparency-custom-color1/2`):View > Transparency > Custom checks… 開 Edit > Settings,填兩個十六進位色碼(沒有色盤)。GIMP 沒有「關閉棋盤格」的開關(用 White only 等類型代替)。

## 2. 動態(motion inventory)

- 目前**沒有任何動態**:對話框的 `ModalAnimation::None` 是明確關掉的;選單與按鈕狀態沒有轉場;沒有 spring、手勢釋放動畫。
- 狀態回饋只有 `control_look!`(`ui.rs`)的 hover 邊框、按下加深、鍵盤焦點邊框,瞬間切換。
- 建議(未做):只在「按下縮放 0.97」與選單彈出淡入加動態;畫布縮放與平移不要加(要即時跟手)。減少動態的設定需先有第一項動態才有意義。

## 3. 原生(`nsh_base`)元件盤點

已用:`progress`(狀態列的背景工作)、`tooltip`(工具列、顏色選取、平移、關閉、顯示/隱藏、選單與 Quick Mask 等圖示按鈕)、`resizable`(右側欄寬度 240–560 可拖曳,預設 320)、`button`、`toggle`、`radio` / `radio_group`、`select`、`menu` / `menu_item` / `menu_separator` / `submenu`、`tabs` / `tab`、`dialog`、
`slider`、`number_input`、`color_picker` / `color_area` / `color_slider` / `color_field`、`popover`、`scroll`。

可以套用但目前是自己組的:

| 元件 | 現況 | 套用後的好處 |
|---|---|---|
| `switch` / `checkbox` | 布林選項用 `toggle_chip`(像按鈕的開關) | 對話框裡的勾選項目語意更清楚;工具選項維持 chip 較緊湊,可不換 |
| `toolbar` | 左側工具列自己排 | 方向鍵在工具間移動(roving focus) |
| `status_line` | 狀態列自己排 | 與選單列同一套鍵盤與角色 |
| `tree` / `listbox` | 圖層、漸層列等用 `each` + 自己的列 | 鍵盤上下選取與多選語意 |
| `title_bar` | 使用系統標題列 | 與暗色主題一致、可併入選單列 |

## 4. 完成清單(Finishing checklist)中可由程式碼判斷的項目

- 圓角:全部來自 `RADIUS`(2);沒有其他圓角。**通過。**
- 間距:`PAD` / `GAP` / `SWATCH_GAP` / `MENU_PAD` 集中在 `theme.rs`。**通過**(個別元件專用常數除外,見專案 CLAUDE.md)。
- 欄位尺寸:`FIELD_H` / `FIELD_S` / `FIELD_L`,數字欄走 `number_field`。**通過。**
- 按鈕狀態:hover / 按下 / 焦點由 `control_look!` 統一。**通過**;停用狀態沒有獨立外觀(選單的 `NeedsDoc` 項目另計)。
- 無障礙名稱:用 `agent-desktop` 讀實際視窗的無障礙樹逐一核對過按鈕、滑桿、下拉、選單鈕:工具列按鈕(含群組的切換鈕,名稱隨群組目前的工具)、色票(十六進位色碼)、Alpha 滑桿、各個下拉都有名稱。群組切換鈕外 NSH 彈出視窗的觸發按鈕也已命名,工具列裡沒有沒名稱的按鈕了;還有 1 個滑桿沒名稱(來源待查)。右側欄的拖曳有 headless 測試(`tests/side_width.rs`)。
- 字級:全部沿用 NSH 預設,唯一指定字級的是尺規刻度(`text_xs` = 12pt),沒有低於 12pt 的文字。
- 淺色 / 深色平衡、最小視窗尺寸、較大文字尺寸、螢幕閱讀器:**未驗證**(需要實機目視)。
