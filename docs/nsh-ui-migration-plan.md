# 前端控制項改用 nsh-ui 的替換計畫

狀態:階段 0、2、3 完成(分支 `nsh-ui`);階段 1 取消,決定採用 nsh-ui 原始樣式(2027-01-01)。盤點基準:nsh-ui 0.2.0(`D:\GitHub\nsh-ui` 的 `e09d48a`)、NSH 0.11.1、`master` 的 `51c9c92`。

## 原則

- **換 helper 的內部,不換呼叫處。** 前端控制項幾乎都經過少數幾個函式(`chip`、`check_box`、`number_field`、`placed_overlay`…),改函式內部就能一次換掉所有畫面。簽章對不上時才動呼叫處。
- **樣式採用 nsh-ui 原始主題**,不覆寫 token;明暗跟隨 App 的色彩模式(Gray 視同深色)。版面間距仍是 8 / 16。尚未換掉的自製控制項會和它不一致(圓角、主色、欄位底色),直到各階段換完。macOS 外觀之後用另一份主題做。
- **每一階段可單獨合併:** clippy 零警告、受影響的 UI 測試通過、目視確認。

## 可取代的元件

| 前端寫法(約略呼叫數) | 位置 | nsh-ui 元件 |
|---|---|---|
| `chip` / `primary_chip`(115)、`flat_button`(36)、`icon_button`(3) | `ui.rs`、`layers.rs` | `Button` |
| `toggle_chip`、`icon_toggle`(7) | `ui.rs`、`panel.rs` | `Toggle` |
| `radio_row` + `radio_chip`(33) | `ui.rs` | `ToggleGroup`(按鈕組外觀)或 `RadioGroup` |
| `check_box`(27) | `ui.rs` | `Checkbox` |
| `native_select`、`select_trigger`、`dropdown_row`(33) | `widgets.rs`、`new_image.rs`、`panel.rs` | `Select`;清單很長的(字型)用 `Combobox` |
| `number_field`、`named_number_field`、`stepper`(23) | `widgets.rs`、`panel.rs` | `NumberInput` |
| `comment_input`、`text_field`(20) | `new_image.rs`、`editors.rs` | `Input` / `Textarea` |
| `form_row`(26) | `new_image.rs` | `Field` |
| `hint`(25) | `ui.rs` | `Tooltip` |
| `placed_overlay` 一族、`closable_heading`、`dialog_buttons`(約 44 個對話框) | `image_dialogs.rs`、`ui.rs` | `Dialog`、`AlertDialog`(放棄未存檔內容的確認) |
| `value_field`、`slider_row`(19) | `widgets.rs`、`panel.rs` | `Slider` + `NumberInput` |
| `popup`(5) | `widgets.rs` | `Popover` |
| 分頁(文件、偏好設定、顏色 / 設定) | `tabs.rs` 等 | `Tabs` |
| 搜尋命令對話框 | `new_image.rs` | `Command` |
| `dropdown_with` + `menu_rows`、圖層右鍵選單 | `widgets.rs` | `DropdownMenu`、`ContextMenu` |
| 圖層樹 | `layers.rs` | `Tree` |

**繼續自己寫**(nsh-ui 沒有對應):選色器(色域、色條、色票)、工具列、尺規、畫布與捲軸、曲線編輯器、壓力曲線。視窗內的選單列也沒有對應;macOS 應改用系統選單列(`set_application_menu`),不靠 nsh-ui。

## 替換順序

| 階段 | 內容 | 完成條件 / 要確認的事 |
|---|---|---|
| 0. 接上 | 加相依 `nsh-ui = "0.2"`;用 `[patch.crates-io]` 把 `nsh-core`、`nsh-base` 指到 `../../../nsh-main` | `cargo tree -d` 只有一份 `nsh-core`;能編譯;記下建置時間與執行檔大小的變化 |
| ~~1. 主題~~ | 取消:用原始樣式 | — |
| 2. 試做(完成) | 只換「New Image」一個對話框(下拉、數值欄、勾選、按鈕都有) | 已目視比較,決定繼續。尺寸欄用 `Input`,因為 `NumberInput` 不能輸入算式 |
| 3. 按鈕 | `Button`、`Toggle`、`Tooltip` | 完成。元件不接受 `.tooltip()`,圖示按鈕要包一層 view;停用的圖示按鈕改為按不下去。`control!` 自製觸發鈕與單選鈕留到階段 4 |
| 4. 表單 | `Checkbox`、`ToggleGroup`、`Select`、`NumberInput`、`Input`、`Field` | 數值欄打字時不失焦;下拉在 macOS 會蓋在按鈕上,測試選取器可能要改 |
| 5. 對話框外框 | `Dialog`、`AlertDialog` | 濾鏡預覽的靠邊對話框要能操作畫布;`X` 與 `Esc` 同一動作;`?` 說明鈕位置 |
| 6. 個別元件 | `Slider`、`Popover`、`Tabs`、`Command` | 滑桿拖曳只套用最新值、窄面板不爆版;文件分頁保留關閉鈕與拖曳排序 |
| 7. 選單與樹 | `DropdownMenu`、`ContextMenu`、`Tree` | 風險最高,最後做。面板彈出視窗仍有內嵌欄位(`Entry::Field`);圖層樹有縮圖、眼睛、濾鏡子列與拖放,做不到就保留自製 |

3、4、5 是主要收益;6、7 逐項評估,不合適就不換。

## 風險

- nsh-ui 仍是 pre-alpha,元件 API 與外觀可能再改;版本鎖在 `0.2`。
- 元件的 role / label 可能和現在不同,依賴它們的 UI 測試要跟著改。
- 0.2.0 對應 NSH 0.11.x;NSH 升到下一條版本線時要一起升。
- macOS 端需要在 Mac 上另外確認,本主機只驗證 Windows。
