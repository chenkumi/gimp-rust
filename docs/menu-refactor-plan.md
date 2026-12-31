# 選單列重構計畫

狀態:五個階段已實作(2026-12-31)。版面尚未目視確認;系統選單列與 `mod+` 快捷鍵未做。

與下文草案的差異:Fill selection outline 維持子選單;`Other…` 類的項目叫 Custom Zoom… / Rotation Angle… / Filter Settings…;搬動項目的快捷鍵由 `shortcuts.rs` 的 `MOVED_ITEMS` 在啟動時搬到新路徑;對話框是 `options.rs`(`options(標題, 項目)`),「現況」一節描述的是重構前。

## 現況

定義在 `prototypes/nsh-canvas/src/menus.rs`、`layers.rs`、`filter_entries.rs`、`view.rs`。

| 問題 | 例子 |
|---|---|
| 第一層過長 | Image 約 56 項;Layer、View 各約 45 項 |
| 選單內放數值欄位(`Entry::Field`) | Image 的畫布尺寸、參考線、格線;Select 的 Radius;Layer 的位移與邊界大小 |
| 子選單當表單用(先選參數,再按最下面的執行項) | Stroke Selection、Scale image、濾鏡的 Spyrogimp、Page curl、Add Border |
| 重複 | Layer 選單有整套位移項目,`offset_dialog` 已有相同功能;`Select previous / next layer` 在第一層與 Stack 各一份 |

數值欄位在另外兩個地方本來就用不了:畫布右鍵選單(`image_popup`)與命令搜尋會略過它們。macOS 系統選單列也放不了輸入框,所以這次重構是改用系統選單列的前提。

## 原則

1. 選單只放**命令、勾選、單選**。不放任何輸入框。
2. 需要參數的功能只佔一列「名稱…」,參數與執行鈕放在對話框。這也是 GIMP 的做法。
3. 子選單只用來分類,最多兩層。
4. 第一層以 25 列左右為上限。
5. 分類與命名照 GIMP 的 `menus/image-menu.ui.in.in`;GIMP 沒有的分組在下面標明。

## 重組後的結構

`…` 表示開對話框,`▸` 表示子選單,`|` 是分隔線。

### Image(約 56 → 24)

Duplicate | Mode▸ · Precision▸ · Encoding▸ · Color Management▸ | Transform▸ · Canvas Size… · Fit canvas to layers · Fit canvas to selection · Print Size… · Scale Image… | Crop to selection · Crop to content · Zealous crop | Merge visible layers… · Flatten image · Align visible layers… | Guides▸ · Configure Grid… | Image Properties… · Metadata▸

- **Canvas Size…**:寬、高、單位、鎖定比例、偏移、置中、要一起調整的圖層、填色、調整文字圖層。取代 11 列。
- **Guides▸**:New Guide… · New Guide (by Percent)… · New guides from rule▸ · Guides from selection · Slice using guides · Remove all guides。
- **Configure Grid…**:間距、偏移、線型、前景色與背景色。取代 12 列。
- **Color Management▸**:現在散在最下面的 5 個描述檔項目。

### Layer(約 45 → 25)

New layer · New layer… · New from visible · New layer group · New adjustment layer▸ · Duplicate layer · Delete layer | Merge down · Merge layer group · Rasterize · Revert Rasterize · Reload linked layer | Stack▸ · Mask▸ · Transparency▸ · Transform▸ · Attributes▸ · Layer Sets▸ · Text▸ | Layer boundary size… · Layer to image size · Resize layers to selection · Crop to content · Scale layer…

- **Stack▸**:含上一層 / 下一層 / 最上 / 最下(刪掉第一層的重複項)。
- **Transform▸**:加入 `Offset…`;`offset_dialog` 補上「寬高各一半」三個按鈕後,刪掉選單裡的 9 列。
- **Attributes▸**(本專案分組):位置…、Lock and color tag▸、Composite mode▸、Blend space▸、Composite space▸。
- **Text▸**(本專案分組):Text to Path、Text along Path。

### View(約 45 → 15,分組是本專案的做法,GIMP 是攤平的)

Zoom▸ · Flip and Rotate▸ · Show▸ · Snap▸ · Color Management▸ · Display Filters▸ | Shrink wrap · Dot for dot · Fullscreen | Padding Color▸ · Theme▸ · Transparency▸

- **Zoom▸** 收入現在第一層的放大、縮小、符合視窗等 7 項,百分比欄位改為 `Other…`。
- **Show▸** 收所有 Show 與 Shade 勾選項;**Snap▸** 收 8 個吸附項。
- 旋轉角度改為 `Other rotation angle…`;Display Filters 的三個數值改到 `Filter Settings…`。

### Edit(約 28 → 20)

Undo · Redo · Strong Undo · Strong Redo · Clear Undo History… | Cut · Copy · Copy Visible · Paste · Paste In Place · Paste as▸ · Buffer▸ | Clear · Fill▸ · Stroke Selection… · Fill Path · Stroke Path… | Keyboard Shortcuts… · Customize Toolbox… · Settings… · Preferences…

- **Paste as▸**:貼成新圖層、新影像、筆刷、圖樣,以及兩個 Paste Into Selection。
- Stroke 兩項共用一個對話框。

### Select(約 26 → 20)

All · None · Invert · Float▸ | Feather… · Sharpen · Shrink… · Grow… · Border… · Remove holes · Rounded Rectangle… · Distort… | Fill selection outline… · Stroke selection with last values | Toggle Quick Mask · Quick Mask Marks▸ · Save to Channel | To Path · To Path Options… · From Path

- 四個對話框各自帶半徑,取代共用的 `Radius` 欄位;Border 的樣式與 Edge lock 一起放進對話框。

### File(小改)

`Screenshot…`、`Contact Sheet▸` 收進 `Create▸`;`Better XCF Compression` 移到 Preferences。其餘不動。

### Colors / Filters / Window / Help

分類不動。只把「子選單當表單」的濾鏡改為一列「名稱…」(`filter_entries.rs` 的 `menu_number` / `menu_toggle` 使用處)。

## 實作

- **對話框**:沿用現有的 `form_dialog`(`files.rs`,支援數字、開關、清單、按鈕組)。不足的欄位型態(單位、顏色)才擴充;Canvas Size 需要連動欄位,單獨寫。
- **記住上次數值**:沿用現有的 draft 與 `color_value`,對話框開啟時帶入。
- **GIMP 對齊**:每個對話框動手前先讀對應的 GIMP 原始碼,確認預設值與範圍。
- **快捷鍵相容**:綁定以選單路徑當識別碼(`menu:Image/...`)。搬動的項目要有一份舊路徑 → 新路徑的對照表,否則使用者自訂的快捷鍵會失效;`MENU_KEYS` 同步更新。
- **收尾**:沒有使用處後刪掉 `Entry::Field`,防止欄位再被加回選單。

## 分階段

每階段可單獨提交與檢查。

1. **Image**:Canvas Size、Guides、Grid、Scale Image。最長、效益最大。
2. **Layer**:Offset、邊界大小、縮放、位置與分組。
3. **Select、Edit**:半徑類、Stroke。
4. **View**:分組與三個數值對話框。
5. **Colors / Filters**:表單型濾鏡;最後刪除 `Entry::Field`。

系統選單列、`mod+` 快捷鍵在第 5 階段之後做。

## 不在這次範圍

選單的外觀樣式、工具列與停駐面板、新增功能。
