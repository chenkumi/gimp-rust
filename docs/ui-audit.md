# NSH 前端 UI 審查(依 `.claude/skills/nsh-design-guides`)

範圍:`prototypes/nsh-canvas`。這份是**靜態盤點**(讀程式碼與 `theme.rs`、`ui.rs`),不是視覺驗證——headless 測試看不到畫布與實際像素,
視覺項目要使用者目視。依專案原則「功能做完前不打磨版面與外觀」,這裡只記結果與建議,沒有改版。

## 1. 淺色主題

- **不支援。** `theme.rs` 的顏色是 `pub const` 的十六進位常數(單一暗色調色盤),沒有 token 切換機制,也沒有跟隨系統外觀。
- 版面程式碼裡的原始十六進位值只有 `lib.rs` 的色票資料(Paint 風格的 20 色,屬資料不是主題);其餘顏色都走 `theme.rs`。
- 要支援淺色:把 `theme.rs` 的常數改成依外觀取值的函式(或 NSH 的 `theme` token),`rgb(BG)` 這類呼叫處不用動語意,只要改取值來源。
  `renderer.rs` 的畫布底色與棋盤格也要跟著換。尚未做。

## 2. 動態(motion inventory)

- 目前**沒有任何動態**:對話框的 `ModalAnimation::None` 是明確關掉的;選單與按鈕狀態沒有轉場;沒有 spring、手勢釋放動畫。
- 狀態回饋只有 `control_look!`(`ui.rs`)的 hover 邊框、按下加深、鍵盤焦點邊框,瞬間切換。
- 建議(未做):只在「按下縮放 0.97」與選單彈出淡入加動態;畫布縮放與平移不要加(要即時跟手)。減少動態的設定需先有第一項動態才有意義。

## 3. 原生(`nsh_base`)元件盤點

已用:`button`、`toggle`、`radio` / `radio_group`、`select`、`menu` / `menu_item` / `menu_separator` / `submenu`、`tabs` / `tab`、`dialog`、
`slider`、`number_input`、`color_picker` / `color_area` / `color_slider` / `color_field`、`popover`、`scroll`。

可以套用但目前是自己組的:

| 元件 | 現況 | 套用後的好處 |
|---|---|---|
| `progress` | 狀態列的背景工作進度自己畫 | 進度條角色與數值給輔助技術 |
| `tooltip` | 圖示按鈕只有 `accessibility_label`,沒有提示文字 | 工具列、圖示按鈕可看到名稱與快捷鍵 |
| `switch` / `checkbox` | 布林選項用 `toggle_chip`(像按鈕的開關) | 對話框裡的勾選項目語意更清楚;工具選項維持 chip 較緊湊,可不換 |
| `resizable` / `split_view` | 右側面板固定 `SIDE_W` = 320 | 面板寬度可拖曳調整 |
| `toolbar` | 左側工具列自己排 | 方向鍵在工具間移動(roving focus) |
| `status_line` | 狀態列自己排 | 與選單列同一套鍵盤與角色 |
| `tree` / `listbox` | 圖層、漸層列等用 `each` + 自己的列 | 鍵盤上下選取與多選語意 |
| `title_bar` | 使用系統標題列 | 與暗色主題一致、可併入選單列 |

## 4. 完成清單(Finishing checklist)中可由程式碼判斷的項目

- 圓角:全部來自 `RADIUS`(2);沒有其他圓角。**通過。**
- 間距:`PAD` / `GAP` / `SWATCH_GAP` / `MENU_PAD` 集中在 `theme.rs`。**通過**(個別元件專用常數除外,見專案 CLAUDE.md)。
- 欄位尺寸:`FIELD_H` / `FIELD_S` / `FIELD_L`,數字欄走 `number_field`。**通過。**
- 按鈕狀態:hover / 按下 / 焦點由 `control_look!` 統一。**通過**;停用狀態沒有獨立外觀(選單的 `NeedsDoc` 項目另計)。
- 圖示按鈕的無障礙名稱:`accessibility_label` 出現 16 處;沒有逐一核對是否每個圖示鈕都有,**未驗證**。
- 字級:沿用 NSH 預設,沒有逐一檢查是否低於 12pt。**未驗證。**
- 淺色 / 深色平衡、最小視窗尺寸、較大文字尺寸、螢幕閱讀器:**未驗證**(需要實機目視)。
