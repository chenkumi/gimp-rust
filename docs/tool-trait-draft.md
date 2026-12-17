# Tool trait 草案(第二版)

**狀態:草案,尚未實作,等你確認。** 目標:把「按下、拖曳、放開要做什麼」從前端(NSH 的閉包、`Intent` 的 `Stroke*` / `Select*` 變體)搬進 `app-core`,讓前端只轉送指標與鍵盤事件、繪製工具回傳的覆蓋層。對應 `docs/tool-roadmap.md` 的選項 C。

## 第二版修訂摘要

第一版經過獨立審查(`docs/tool-trait-draft-review.md`),我逐項對照程式碼確認後採納。這一版的主要變動:

| 類別 | 變動 | 原因 |
|---|---|---|
| **錯誤** | 畫筆流程補上 `StrokeBegin` | 第一版直接送 `StrokeSegment`,引擎會回 `no stroke in progress`(`apply.rs:483`) |
| **錯誤** | `ToolEnv` 補 `doc`、`revision`、`selection_gen` | 第一版的工具組不出完整命令 |
| **錯誤** | 魔術棒選項補 `select_transparent`、`contiguous` | 第一版漏了,而 `contiguous` 正是「依顏色選取」的開關 |
| **補洞** | 新增〈Action 執行規則〉、〈交易所有權〉、〈執行策略〉、〈生命週期〉、〈通知〉 | 第一版只寫了成功路徑 |
| **補洞** | `PointerEvent` 加 `release`(Normal / Click / NoMotion / Cancel)、`click_count`、`screen_pos`;選項改用 `ToolOptionSpec`;鍵盤加 `consumed`;視圖與前景色動作 | 見各節 |
| **對齊 GIMP** | 生命週期用 GIMP 的 COMMIT / HALT 模型,工具自己宣告 `wants_click`、`dirty_mask`、`dirty_action`;「點擊」用 GIMP 的距離與時間規則 | 讀了 `tool_manager.c`、`gimptool.c` 與各工具的 `init`,見〈與 GIMP 的對照〉 |
| **修正** | 遷移計畫改為 9 階段並納入 `Scenario`;補驗收條件 | 第一版直接刪舊列舉會讓舊前端編不過(GPUI 後來凍結,見下) |
| **修正** | 「`ToolQuery` 是跨行程唯一障礙」改為「之一」 | 還有版本相容、序列化、權限、失效回復、高頻事件延遲 |

**刻意不做**:為 plugin、wasm、文字輸入(IME)、多指觸控、完整濾鏡預覽先建抽象。第一版要做到的是:現有五個工具完整遷移,再用檢色、放大鏡、依顏色選取三個新工具驗證「不改核心分派就能加工具」。

## 為什麼要有它(對照現況)

- 現在 NSH 的 `on_mouse_move` / `on_mouse_up` 裡有按工具分支的邏輯、執行緒區域狀態(`STROKING`、`SEL_DRAG`)、全域 `Rubber`。另一個前端要同樣的工具就得重寫(GPUI 原型已凍結,不再維護)。
- 「點一下沒反應」的 bug 出在**放開事件的處理藏在 UI 閉包裡,沒辦法測**。工具搬進 `app-core` 後,可以直接用事件序列測。
- 每個工具往 `Intent` 加變體;`Tool` 是封閉列舉。

## 設計原則

1. **事件、動作、覆蓋層、選項全是純資料**(可複製、日後可序列化)。工具不拿 `&Session`、不回傳閉包。
2. **工具是有狀態的事件處理器,不是「一次手勢」**:多邊形選取、漸層把手、變形格線都會跨多次手勢存活。
3. **交易、命令佇列、背景執行全部由 `Session` 持有與協調**。工具只「提出要求」,不持有交易,也不決定執行方式。
4. **工具不阻塞**:事件處理只改工具自己的狀態並回傳動作;所有改動文件的命令一律進依序佇列、在背景執行(見〈執行模型〉),UI 執行緒從不等引擎。
5. **失敗是一等公民**:每個動作都有定義好的失敗處理與通知,工具永遠知道自己的互動是否還活著。
6. 事件座標是**影像座標**(浮點),並帶螢幕座標與 `image_per_screen`,工具才能用螢幕像素判斷距離。

## 型別

### 工具資訊與特性

```rust
// app-core/src/tool/mod.rs

/// 穩定識別,仿程序命名:`命名空間:名稱`,例如 `gimp:rect-select`。取代封閉的 `Tool` 列舉。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ToolId(pub String);

pub struct ToolInfo {
    pub id: ToolId,
    pub label: String,              // English
    pub group: String,              // "Select", "Paint", "Transform", ... (GIMP's toolbox groups)
    pub icon: String,               // symbolic name, resolved by the front end
    pub shortcut: Option<Shortcut>, // GIMP's default; a chord, not a bare char
    pub options: Vec<ToolOptionSpec>,
    pub traits: ToolTraits,
}

/// 對應 GIMP 的 `GimpToolControl` 設定(`gimp_tool_control_set_*`)。**宣告式**:Session 依它做決定,
/// 工具不必在每個事件裡重複寫同樣的判斷。
pub struct ToolTraits {
    /// 放開時由 Session 判定是不是「點擊」(見〈點擊判定〉)。矩形選取與多邊形選取為 true。
    pub wants_click: bool,
    /// 拖曳中途按下 / 放開修飾鍵的語意。`Separate`:按下那一刻的修飾鍵決定選取模式(加 / 減 / 交集),
    /// 之後的修飾鍵另有用途(例如 Shift = 約束比例)。`Same`:同一組。矩形選取為 `Separate`。
    pub active_modifiers: ActiveModifiers,
    /// 座標精度:`Pixel`(取整到像素)、`PixelBorder`(取整到像素邊界,矩形選取)、`Subpixel`。
    pub precision: Precision,
    /// 文件的哪些部分變動時要通知這個工具、並自動執行什麼動作。對應 `dirty_mask` / `dirty_action`。
    pub on_dirty: Vec<(DirtyKind, ControlAction)>,
    /// 為 true 時,`on_dirty` 與切換圖層都不打擾它(對應 `preserve`,例如檢色、放大鏡)。
    pub preserve: bool,
}

pub enum DirtyKind { ImageSize, ImageStructure, Selection, ActiveLayer, LayerPixels, Path }
pub enum ControlAction { Commit, Halt }
```

### 輸入事件

```rust
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerPhase { Down, Move, Up, Cancel, Hover }

/// 放開時由 `Session` / `PointerSynth` 填入,對應 GIMP 的 `GimpButtonReleaseType`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseKind { Normal, Click, NoMotion, Cancel }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button { Primary, Secondary, Middle }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods { pub shift: bool, pub ctrl: bool, pub alt: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerSource { Mouse, Pen, Eraser, Touch }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerEvent {
    pub phase: PointerPhase,
    pub pos: (f32, f32),              // image coordinates
    pub screen_pos: (f32, f32),       // physical pixels, for drag-distance tests
    pub button: Option<Button>,       // None for Hover / Cancel
    pub click_count: u8,              // 1 single, 2 double ... (GIMP: GimpButtonPressType)
    pub release: Option<ReleaseKind>, // Some only when phase == Up
    pub mods: Mods,
    pub source: PointerSource,
    pub pressure: f32,                // 1.0 for a mouse
    pub tilt: (f32, f32),
    pub time_us: u64,                 // monotonic microseconds
    pub image_per_screen: f32,        // 1 / zoom
    pub coalesced: Vec<PointerSample>, // extra samples since the previous event (high-rate pens); may be empty
}

pub struct PointerSample { pub pos: (f32, f32), pub pressure: f32, pub tilt: (f32, f32), pub time_us: u64 }

pub enum Key { Escape, Enter, Backspace, Delete, Arrow(Dir), Char(char) }
pub struct KeyEvent { pub key: Key, pub mods: Mods, pub pressed: bool }
pub struct Shortcut { pub key: Key, pub mods: Mods }

/// 修飾鍵在拖曳**途中**改變(GIMP 的 `active_modifier_key`)。
pub struct ModifierChange { pub mods: Mods, pub changed: ModKey, pub pressed: bool }
```

**筆刷取樣的完整性**:`pressure`、`tilt`、`coalesced` 第一版就保留(原始取樣不丟)。現在的路徑(`samples()` 建 `StrokeSample`)把壓力固定為 1.0、傾斜為 0,**而且 `StrokeStabilizer` 只輸入座標與時間、只輸出座標**。要真的支援繪圖板,穩定器的輸入輸出要改成帶壓力與傾斜的取樣(輸出點的壓力用插值)。這個改動列入遷移階段 5,第一版事件型別先預留欄位,畫筆行為不變。

### 動作(輸出,純資料)

```rust
pub enum Action {
    /// 單一命令,一個 Undo 步驟。一律進文件的依序佇列(見〈執行模型〉),結果以 `ToolEvent` 回來。
    Execute(Command),
    /// 與 `Execute` 相同路徑,只是指定屬性列標籤(省略時取命令的 Undo 標籤)。
    Task { label: String, command: Command },

    /// 開啟一個交易(串流筆劃等多段命令的手勢)。同一時間最多一個。交易實體由 Session 持有。
    BeginTransaction { label: String },
    /// 在開啟的交易裡執行命令。**包含 `StrokeBegin` / `StrokeSegment` / `StrokeEnd`**。
    TxExecute(Command),
    CommitTransaction,
    AbortTransaction,

    SetForeground(Rgba),
    SetBackground(Rgba),
    View(ViewAction),
    Message(String),
}

pub enum ViewAction {
    ZoomAt { anchor: (f32, f32), factor: f32 },   // anchor in screen coordinates
    ZoomToRect(Rect),                             // image coordinates
    FitImage,
    PanBy { dx: f32, dy: f32 },                   // screen pixels
}
```

視圖操作由前端用現有 `proto-common::Viewport` 執行,**不進文件 Undo**。

### 覆蓋層

```rust
pub enum OverlayStyle { Rubber /* black/white dashes */, Guide, Handle }
pub enum OverlayShape {
    Polyline { points: Vec<(f32, f32)>, closed: bool },
    Rect { from: (f32, f32), to: (f32, f32) },
    Ellipse { from: (f32, f32), to: (f32, f32) },
    Handle { at: (f32, f32), kind: HandleKind },
    Crosshair { at: (f32, f32) },
}
pub struct Overlay { pub shapes: Vec<(OverlayStyle, OverlayShape)> }
```

覆蓋層是**前端繪製的疊加層**,不是文件內容;更新它**不得**使任何影像分塊失效(驗收條件)。

### 環境(唯讀快照,每個事件傳入)

```rust
pub struct ToolEnv<'a> {
    pub doc: DocId,
    pub revision: u64,             // 互動開始後若變動,工具要重新驗證自己的狀態
    pub doc_size: Size,
    pub active_layer: Option<LayerId>,
    pub layers: &'a [LayerRow],
    pub selection_bounds: Option<Rect>,
    pub selection_gen: u64,
    pub in_flight: usize,          // 此文件佇列中尚未完成的命令數;環境可能比剛送出的命令舊
    pub fg: Rgba,
    pub bg: Rgba,
    pub options: &'a ToolOptions,  // 這個工具的目前選項值
    pub query: &'a dyn ToolQuery,
}
```

定義的行為:
- **沒有作用中圖層**:需要圖層的工具(畫筆、魔術棒…)收到 `Down` 時回傳 `Message("No active layer")` 並不開始互動。
- **圖層鎖定**:引擎回 `Locked` 之類的錯誤,走〈Action 執行規則〉的失敗路徑;工具不預先判斷。
- **座標轉換**:工具一律用影像(文件)座標;引擎的圖層位移由引擎處理(魔術棒命令本來就吃文件座標)。
- **目標圖層固定**:畫筆在 `Down` 時就把 `active_layer` 與筆刷設定存成快照,整筆不變。

### 查詢

```rust
pub trait ToolQuery {
    /// `at`:文件座標;`merged`:取樣合成影像還是作用中圖層。範圍外回傳 `None`。
    /// 讀已提交的內容(不含未提交預覽),非預乘 RGBA,色彩空間為文件的色彩空間。
    /// **成本限制**:單點查詢;不得觸發整張合成。Hover 每次移動都可能呼叫,所以實作要用快取的分塊。
    fn sample_pixel(&self, at: (i32, i32), merged: bool) -> Option<Rgba>;
}
```

### 工具選項

引擎的 `ParamSpec` 只有 `Bool / Int / Float / String / Color / Rect`,**無法描述列舉**(例如穩定器的四種模式)。所以保留 `ParamSpec`,在 `app-core` 外包一層:

```rust
pub struct ToolOptionSpec {
    pub param: ParamSpec,        // name, label, type, default, range
    pub group: String,           // option-bar grouping
    pub widget: OptionWidget,
    pub scope: OptionScope,
}
pub enum OptionWidget { Auto, Slider, Checkbox, Choice(Vec<OptionChoice>), ColorPicker, ResourcePicker }
pub struct OptionChoice { pub value: Value, pub label: String }

pub enum OptionScope {
    Session,        // foreground / background color
    PerTool,        // kept per tool for the session (default)
    Shared(String), // shared by tools naming the same key (e.g. brush size across paint tools)
    Snapshot,       // taken at Down for the whole interaction (never changes mid-stroke)
}
```

`ToolOptions` 是 `name → Value` 的對照,預設值**對齊 GIMP 的工具選項預設**(動工前讀對應原始碼)。同一次 Session 內切換工具保留各工具選項;跨 Session 持久化延後。

## trait

```rust
pub trait Tool: Send {
    fn info(&self) -> &ToolInfo;

    fn activate(&mut self, env: &ToolEnv) -> ToolOutput { ToolOutput::none() }
    /// GIMP 的 `control(action)`。`Commit` = 套用進行中的操作;`Halt` = 放棄並回到初始狀態。
    /// 回傳後工具必須沒有進行中的互動。**不可拒絕。**
    fn control(&mut self, action: ControlAction, reason: ControlReason, env: &ToolEnv) -> ToolOutput;

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput;
    fn modifiers_changed(&mut self, c: &ModifierChange, env: &ToolEnv) -> ToolOutput { ToolOutput::none() }
    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput { ToolOutput::none() }
    fn option_changed(&mut self, name: &str, value: &Value, env: &ToolEnv) -> ToolOutput { ToolOutput::none() }

    /// Session 通知的結果與環境變動(見〈通知〉)。
    fn event(&mut self, e: &ToolEvent, env: &ToolEnv) -> ToolOutput { ToolOutput::none() }

    /// 工具內部的 Undo / Redo(例如多邊形選取退一個頂點)。回傳 `true` = 已處理,Session 不再執行文件的 Undo。
    fn undo(&mut self, _env: &ToolEnv) -> Option<ToolOutput> { None }
    fn redo(&mut self, _env: &ToolEnv) -> Option<ToolOutput> { None }

    /// 是否有進行中的互動(僅供 UI 顯示與測試,**不**用來拒絕切換工具)。
    fn busy(&self) -> bool { false }
}

pub struct ToolOutput {
    pub actions: Vec<Action>,
    pub overlay: Option<Overlay>,   // Some = replace; None = unchanged
    pub cursor: Option<CursorHint>,
    pub consumed: bool,             // key / modifier events: true = handled, do not route further
}

pub enum ControlReason { Escape, PointerLost, FocusLost, ToolChanged, DocumentSaving, DocumentClosed, Dirty(DirtyKind), ExecutionFailed }
```

## Session 的規則

### 執行模型:單一依序佇列,一律背景

**所有會改動文件的操作,一律提交到該文件的依序佇列,由專屬的執行者執行緒執行;UI 執行緒從不等引擎命令。** 沒有「同步」與「背景」兩條路,也沒有成本估計或預算門檻。

為什麼不分兩條路(經過):第一版曾想依命令成本(估計值與約 8 ms 預算)決定同步或背景,但(1)成本隨機器、影像大小、內容而變,我的量測拿到別台機器就不準;(2)同一個操作時快時慢,會落在門檻兩側,兩條路的結果送達方式不同(回傳值 vs 事件),工具得處理兩種情況;(3)「一次一個背景任務,第二個被拒絕」讓行為依賴計時。一律背景把這三個問題一次拿掉。

**什麼進佇列、什麼不進**

| 進佇列(依序執行) | 不進佇列(UI 執行緒立即處理) |
|---|---|
| `Execute`、`Begin / TxExecute / Commit / AbortTransaction` | 工具自己的狀態與 `Overlay` 更新 |
| Undo / Redo、圖層面板的意圖、濾鏡按鈕 | 游標、視圖動作(`View`) |
| 選取命令(含魔術棒)、`SetForeground / Background` 之外的所有文件編輯 | 前景 / 背景色、工具選項(屬於 `Session` 狀態,不是文件) |

**語意保證(與計時無關)**
1. **同一份文件的所有編輯依提交順序執行**,結果也依此順序反映。使用者點完選取立刻按 Ctrl+Z,Undo 一定排在選取之後。
2. **不拒絕**:取代現有的 `a task is already running`。連續點兩次橢圓選取,兩次都執行。
3. **每個命令只有一種結果送達方式**:`ToolEvent::CommandFinished` / `ActionFailed`(見〈通知〉)。
4. 每個命令屬於一次**互動**(`InteractionId`,見〈通知〉),失敗時只丟棄**同一次互動**尚未執行的命令,不影響別的互動。

**執行者的細節**
- 每份文件一個執行者(引擎本來就是每份文件單一寫入者,佇列放在它前面)。`Box<dyn Transaction>` 是 `Send`,由執行者持有。
- **合併**:佇列中同一次互動、相鄰的 `TxExecute(StrokeSegment)` 併成一批再執行。這是限流機制:同步時 UI 執行緒被拖慢會自然限流,非同步時沒有它,引擎跟不上就會讓筆劃越畫越落後。
- **積壓上限**:佇列深度超過上限(例如 256)時,`Session` 在屬性列顯示忙碌狀態;串流筆劃以合併為主,不丟棄取樣。
- **標籤**:命令開始執行超過約 100 ms 仍未完成,屬性列才顯示標籤(例如 `Magic wand`)。這個延遲**只影響標籤是否出現,不影響執行路徑**,所以浮動也無妨。標籤文字取自命令的 Undo 標籤(`label_of`)。
- **在途數量**:`ToolEnv::in_flight` 告訴工具還有幾個命令在佇列裡,工具讀到的 `revision`、`selection_bounds` 可能比剛送出的命令舊。
- **取輪廓**(`selection_outline`)也不在渲染執行緒計算:`SelectionChanged` 之後由執行者之外的唯讀工作準備並快取,渲染器只讀已發布的快照(目前渲染器在第一幀同步取,約 0.2 s 的停頓,列入遷移階段 6)。
- **取消**:`Escape` 或使用者取消時,執行者對進行中的命令呼叫引擎的取消(`TaskHandle::cancel`)。**能不能真的中斷取決於演算法是否檢查取消旗標**;魔術棒目前不檢查,所以取消只能丟棄結果,不能提早結束計算(列為待補)。

**測試用的「立即執行」執行者**:同一份佇列語意,但在提交處就地執行完。因為語意由「依序佇列」保證,而不是由時間保證,所以同一組測試在立即執行者與執行緒執行者上結果必須相同。

### Action 執行規則

`ToolOutput::actions` 依序**提交**(不是依序等待結果)。命令在執行者上執行,失敗時:

1. 執行者放棄**同一次互動**佇列中尚未執行的命令(包含已入佇列的 `Move`)。
2. 若有開啟的交易,執行者中止它(Drop = 引擎回復,並送 `PreviewChanged` 讓畫面回到已提交內容)。
3. 結果回到 UI 執行緒(事件消化時),`Session` 對工具呼叫 `event(ActionFailed)`,再呼叫 `control(Halt, ExecutionFailed)`,並顯示錯誤訊息。
4. 失敗之後、通知到達之前,工具可能又送出同一次互動的動作;`Session` 依 `InteractionId` 檢查並**直接丟棄**。

| 情況 | 行為 |
|---|---|
| `BeginTransaction` 失敗(例如 `DocumentBusy`、無作用中圖層) | 上述 1–4;後續同互動的 `TxExecute` 全部丟棄 |
| `TxExecute` 失敗(例如圖層鎖定) | 上述 1–4 |
| `CommitTransaction` 失敗 | 清交易、顯示錯誤、`event(ActionFailed)`、重設工具 |
| `Execute` 失敗 | 與其他失敗相同:丟棄同互動後續命令、`event(ActionFailed)`、`control(Halt, ExecutionFailed)`(階段 3 實作時統一,不讓工具自行決定) |
| 沒有開啟的交易卻收到 `TxExecute` / `CommitTransaction` / `AbortTransaction` | 視為工具實作錯誤:忽略、記錄警告(debug build 直接 panic,讓測試抓到) |
| 已有交易又收到 `BeginTransaction` | 拒絕新的,視同 `BeginTransaction` 失敗 |
| 工具 panic | `Session` 以 `catch_unwind` 接住,丟棄該互動的佇列命令與交易、清覆蓋層、重設為該工具的初始狀態,顯示錯誤 |

引擎本身的規則不變:交易內命令失敗**不會**自動中止交易(`transaction.rs`),所以上表由 `Session` / 執行者負責,工具不必處理。

### 交易所有權

交易實體(`Box<dyn Transaction>`)**只由執行者持有**(取代現在的 `OpenStroke`),工具只提出 `Begin / TxExecute / Commit / Abort`。同一時間最多一個。交易開啟期間,其他編輯命令在佇列裡**排隊等待**(不再回 `DocumentBusy` 給使用者;引擎仍保證單一寫入者,執行者依序執行所以不會碰到)。互動結束時(提交、中止、`control(Halt)`)執行者保證回收交易,即使工具忘了。

**階段 3 實作補充**(`tool/executor.rs`、`tool/host.rs`)
- 互動由 `ToolHost` 管理:第一個需要執行者的動作時開始,工具回到閒置(`busy() == false` 且指標未按住)時結束,結束訊息排在該互動的命令之後。
- 開著的交易屬於一個互動;**其他互動的編輯命令與 Undo 被延後**(依序保留),交易關閉後才依序執行。互動結束時若交易還開著,執行者回復它(工具忘了也不會卡住文件)。
- 被合併的 `StrokeSegment` 沒有各自的完成通知;`in_flight` 仍會正確歸零。
- 失敗只通知「仍是目前互動」的工具;互動已結束(例如魔術棒按下後馬上閒置)的失敗只顯示訊息。
- 失敗後使用者仍按住滑鼠:`PointerSynth::abandon` 讓剩下的移動與放開不再送給任何工具,也不送 `Cancel`(工具已被 `Halt`)。

**階段 4 實作補充**(`tool/options.rs`、`tool/host.rs`、`tool/builtin/options.rs`)
- 選項範圍:`PerTool` 與 `Snapshot` 存在各工具自己的值表;`Shared(key)` 以 `(key, 名稱)` 存一份,所有宣告同一個 key 的工具讀到同一個值,**第一個宣告該 key 的工具決定起始值**;`Snapshot` 在按下當下凍結,互動結束前工具讀到的都是凍結值,且不會收到 `option_changed`(選項列仍顯示即時值)。`Session` 範圍保留給前景 / 背景色,走專用 API,不經 `set_option`。
- `set_option` 依規格驗證:型別必須相符、數值夾進範圍、`Choice` 只接受選項內的值;未知名稱與無作用中工具回錯誤。
- 前景 / 背景色預設黑 / 白(`gimpcontext.c`:`gegl_color_new ("black"/"white")`);`swap_colors`(X)與 `reset_colors`(D)。
- 內建選項規格與預設值(讀 `gimppaintoptions.c`、`gimpregionselectoptions.c`):筆刷大小 20(範圍 1–10000,`GIMP_BRUSH_MAX_SIZE`)、間距 0.1(0.01–50);魔術棒 threshold 15(0–255)、select-transparent 開、sample-merged 關、diagonal 關、antialias 開、contiguous 開;**依顏色選取沒有連通性選項**(永遠選所有相近像素)。測試鎖住這些值。
- **刻意未對齊**:筆刷硬度 / 長寬比 / 角度 / 動態 / 抖動 / 淡出(引擎筆刷尚無對應參數)、繪圖不透明度與模式、魔術棒的 `select-criterion`(我們只比合成色)。GIMP 的「平滑筆劃」預設關,我們的穩定器預設 `Smooth`(此前使用者決定的,見 commit a9595bc)。
- 筆刷大小目前是**各工具一份**(GIMP 的筆刷尺寸在各工具選項裡),`Shared` 機制就緒但內建工具暫不使用。

**階段 5 實作補充**(`tool/builtin/paint.rs`、`Session` 整合)
- 畫筆與橡皮擦是同一個 `PaintTool`(`gimp:paintbrush`、`gimp:eraser`);按下 = `BeginTransaction` + `StrokeBegin` + 第一點,移動 = 一個 `StrokeSegment`(含平台合併的 `coalesced` 取樣,依序全部進穩定器),放開 = 穩定器收尾 + `StrokeEnd` + `CommitTransaction`。
- **放開事件的位置不是新取樣**:穩定器的 `finish` 本來就停在最後位置,再餵一次會讓單擊畫兩個點(遷移時一個測試抓到)。
- 穩定器本身沒改(仍只處理位置):壓力、傾斜、時間在穩定器輸出的點之間,由前一個原始取樣線性插值到目前這個,最後一個點帶目前取樣的原值。
- 顏色用前景色(`env.fg`),大小與間距讀選項,穩定器為 `Snapshot`;硬度固定 0.8。
- `Session` 持有 `ToolHost`(鎖順序:host 先於 model);`pointer_down/moved/up/lost`、`tool_key` 是前端入口;`pump()` 把執行者的完成結果送回工具,錯誤變成 `Model.message`。選取工具仍走舊 `Intent`,`Session` 此時 host 沒有工具。
- 快捷鍵取自 GIMP 原始碼:P 畫筆(`gimppaintbrushtool.c`)、Shift+E 橡皮擦(`gimperasertool.c`)、R / E / U 選取(階段 6 才遷移)、X 交換色、D 預設色(`context-actions.c`)。
- NSH:畫筆與橡皮擦改走 `on_touch`(滑鼠也是觸控事件),滑鼠事件只剩選取工具;鍵盤處理掛在畫布與根視圖兩處(焦點位置不確定),以事件時間戳去重。**實測可用:拖曳中按快捷鍵切換工具,那一筆會被捨棄,Undo 不會多出一步。**
- 量測見 `docs/tool-baseline.md`〈階段 5〉。

**階段 6 實作補充**(`tool/builtin/select.rs`、`Session` 整合)
- 三個工具:`gimp:rect-select`(R)、`gimp:ellipse-select`(E)、`gimp:fuzzy-select`(U)。矩形與橢圓共用 `ShapeSelectTool`;魔術棒的六個選項(threshold、antialias、select transparent、sample merged、diagonal、contiguous)出現在屬性列(`Model::tool_options`、`Session::set_tool_option`)。
- 對齊 GIMP(`gimprectangleselecttool.c`、`gimpselectiontool.c`):按下時的修飾鍵決定運算(Shift 加、Ctrl 減、兩者交集);`PIXEL_BORDER` 把四角四捨五入到最近的像素邊界(舊做法是向外取整,所以結果可能少 1 像素);單擊或拖出 0×0 是「點擊」:Replace / Intersect 清除選取,Add / Subtract 不動;點在選取範圍內部不動。
- **未對齊**:放開後沒有可編輯的矩形、不能拖曳調魔術棒門檻、沒有圓角 / 固定尺寸 / 羽化;「點在選取內部」以選取外框近似(GIMP 取遮罩不透明度)。
- 工具宣告 `on_dirty`(ImageSize / Selection → Commit),但 `Session` 目前只在「選取改變」時呼叫 `document_changed(Selection)`,其他種類尚未接。
- 魔術棒走執行者(`Action::Task`),屬性列只顯示名稱(執行者不回報進度,`TaskView.fraction < 0`);Cancel 按鈕暫時對它無效。
- 取輪廓移到背景:`Session::selection_outline_ready()` 不在呼叫端計算,算好前回傳上一份(或空),算好後呼叫喚醒回呼。舊的同步 `selection_outline()` 保留給測試與無畫面程式。

**選取結果的「無縫交棒」(實測踩到的順序問題)**
- 放開後虛線框(overlay)**不清除**,直到 `Session` 收到引擎的 `SelectionChanged`、**且新輪廓已算好**,才對工具呼叫 `document_changed(Selection)`,工具收到 `control(Commit)` 才清掉虛線框。只看「指令完成」不夠:指令完成時引擎事件可能還沒消化,畫面仍是上一個選取的輪廓,會閃一下舊的。
- 選取被清空時立刻把輪廓快取換成空的,否則下一次選取在輪廓算好前會先畫出已被清除的舊輪廓。
- 渲染端:虛線框與行進虛線用同一個相位(一起行進)、矩形的頂點順序與方向跟輪廓一致(左上角起、先往下)、四角先取整到像素邊界,交棒時才會對得上。
- 前端每一幀都同步虛線框(結果回來沒有任何指標事件)。
- 橢圓:拖曳中是平滑曲線,完成後是遮罩邊界的階梯線,形狀有細微差異(GIMP 也一樣);如果要完全重合,需要拖曳時就畫階梯線(未做)。

**階段 7 實作補充**(`Session`、`Scenario`、NSH)
- `Session::tools()` / `set_tool(&ToolId)`;`Model` 多了 `tool_id` 與 `has_brush`。NSH 的工具箱與快捷鍵由登錄表產生(順序與名稱照 `ToolInfo`),筆刷控制項只在作用中工具有筆刷時顯示,改值走 `set_tool_option`,大小範圍改為選項規格的 1–10000(舊介面夾在 2–400)。
- `Scenario` 的筆劃改用指標事件(畫筆、大小 24、穩定器 `Raw`,與舊腳本的取樣相同;顏色改為前景色)。
- Undo / Redo(`ToolHost::undo / redo`,工具有先處理權)與選取按鈕 All / None / Invert(`ToolHost::edit`)已排進執行者佇列。圖層面板與濾鏡按鈕仍直接呼叫引擎。

**階段 8 實作補充**
- 移除 `Tool` 列舉、`Model::tool`,以及 `Intent` 的 `Stroke*`、`SelectRect / Ellipse / Wand`、`SetTool`、`SetBrushSize`、`SetStabilizer`。保留的 `Intent` 只剩與工具無關的(圖層、濾鏡、Undo / Redo、All / None / Invert)。
- 範例 `queue_probe` 刪除、`live_stroke` 拿掉 `--legacy`;`CLAUDE.md` 的 NSH 點擊規則改為「工具輸入一律走觸控事件」。

**階段 9 實作補充**(`tool/builtin/color_picker.rs`、`magnify.rs`、`select.rs`、`sample.rs`)
- 新增 `gimp:by-color-select`(Shift+O)、`gimp:color-picker`(O)、`gimp:zoom`(Z)。工具箱與快捷鍵**沒有改任何前端程式**就出現(登錄表產生);執行者、`PointerSynth`、`ToolHost` 的分派也沒改。
- **驗收「不修改核心分派」:分派本身沒改,但以下共用介面是第一次有工具用到,必須補齊**:`ToolQuery::sample_pixel` 加 `radius` 並實作(原本是空的);`ViewAction` 改用影像座標並加 `apply`,前端接上;選項列支援 `Choice`;前景 / 背景色顯示;引擎加 `MemEngine::read_layer`,非連續的魔術棒 Undo 標籤改為 `Select by Color`。
- 未對齊:檢色的資訊視窗與「加入調色盤」;放大鏡的自動調整視窗,且縮放上下限沿用檢視的 0.02–64;合成取樣來自 8 位元預乘分塊,近乎透明處精度較低。

### 為什麼不依成本分流(已否決的做法)

| 做法 | 否決原因 |
|---|---|
| 事先依命令種類與影像大小估計成本,超過 8 ms 走背景 | 成本隨機器與內容而變,估計表只代表我的機器;估錯會卡住視窗或多餘地顯示標籤 |
| 提交後最多等預算時間,沒做完才轉背景 | 不需要估計,但仍有兩種結果送達方式,且同一操作會時而落在門檻兩側 |
| **一律背景(採用)** | 單一路徑、語意與計時無關;代價是佇列、合併、非同步失敗通知,以及畫筆多一次執行緒交接(**待量測**,見遷移階段 1、5) |

若階段 5 的量測顯示畫筆經佇列後延遲退步,退路是「依命令**種類**(不是依成本)讓串流交易內的筆劃命令在 UI 執行緒直接執行」。這是靜態分類、不依賴計時,但會留下兩條路,所以要先量測再決定。

### 生命週期:COMMIT 與 HALT(對照 GIMP)

GIMP 的工具有兩種結束方式(`GimpToolAction`):`COMMIT`(套用進行中的操作)與 `HALT`(放棄),另有 `PAUSE` / `RESUME`(暫停重繪,在我們的架構不需要)。規則:

| 事件 | 動作 | GIMP 來源 |
|---|---|---|
| 使用者切換工具 | 先對舊工具 `Commit`,再 `Halt`(重設);新工具 `activate` | `tool_manager_active_tool_deactivated`(註解:「commit the old tool's operation before creating the new tool」)與 `tool_manager_select_tool`(`HALT`) |
| 存檔 / 匯出 | `Commit`(除非 `preserve`) | `tool_manager_image_saving` |
| 文件變動且命中 `on_dirty` | 執行該工具宣告的動作 | `tool_manager_image_clean_dirty`;矩形選取宣告 `dirty_mask = IMAGE_SIZE \| SELECTION`、`dirty_action = COMMIT` |
| Escape / 指標遺失 / 失焦 | `Halt` | 各工具的 `key_press` / `button_release(CANCEL)` |
| 關閉文件 | `Halt` | — |
| 執行失敗 | `Halt` | 本專案新增 |
| 切換圖層 | 對宣告 `on_dirty` 含 `ActiveLayer` 的工具執行宣告的動作;變形類工具重新啟用 | `tool_manager_selected_drawables_changed` |
| Undo / Redo | 先問工具(`Tool::undo`),工具未處理才執行文件 Undo | `tool_manager_can_undo_active` / `tool_manager_undo_active`(只確認存在,內容尚未細讀) |

**因此 `busy()` 不阻擋切換工具**:Session 一律先 `Commit` 後 `Halt`,與 GIMP 一致。對畫筆這類互動只存在於按住期間的工具,`Commit` / `Halt` 的差別只在「按住期間被切走」(極少):`Commit` 提交已畫的筆劃,`Halt` 之後就沒有東西可回收。

預設行為(工具可覆寫,但要依 GIMP 該工具的原始行為確認):

| 事件 | 畫筆 | 矩形 / 橢圓選取 | 多邊形選取 |
|---|---|---|---|
| Escape | 中止交易 | 清覆蓋層 | 丟棄頂點 |
| 指標遺失 | 中止交易 | 取消這次拖曳 | 取消目前拖曳 |
| 切換工具 | 提交已畫的筆劃 | 提交進行中的選取框 | 閉合並套用(依 GIMP 確認) |
| 選取變動(`Selection`) | 不處理 | 提交(GIMP 宣告 COMMIT) | 提交 |

### 通知(Session → Tool)

```rust
pub enum ToolEvent {
    ActionFailed { message: String },
    CommandFinished { id: CommandId },               // 只送給發出該命令的那次互動
    DocumentChanged,       // revision 變了(Undo、其他前端)
    ActiveLayerChanged,
    SelectionChanged,
}
```

**結果只能送回發出它的互動**:`Session` 為每次互動配一個 `InteractionId`,命令完成或失敗時若編號已過期(工具切換、互動已結束),結果丟棄,不得干擾新的工具。命令依序排隊,不再拒絕(取代現有的 `a task is already running`)。`ToolEnv::in_flight` 讓工具知道還有幾個命令在途。

### 鍵盤路由

`key` 回傳 `ToolOutput::consumed`。路由順序:

1. 有焦點的 UI 輸入元件(文字框等)。
2. **目前工具**(Escape、Enter、Backspace、方向鍵……互動中的快捷鍵)。
3. 全域快捷鍵(工具切換、Undo、存檔)。
4. 未處理。

應用程式層級有一組**不可被工具攔截**的快捷鍵(存檔、結束、開啟檔案)。GIMP 的 `tool_manager_key_press_active` 同樣回傳 `gboolean`(是否處理)。`ToolInfo.shortcut` 是 `Shortcut`(按鍵 + 修飾鍵),不是單一字元。

### 執行緒與鎖

1. 同一個 `Tool` 實例的事件**依序處理**(單一執行緒呼叫,事件佇列保序)。
2. 渲染執行緒**只讀已發布的 `Overlay` 快照**(`Arc`,更新時整份取代),不碰工具。
3. 呼叫工具回呼時,`Session` **不持有**可能被 `ToolQuery` 再取得的鎖(`model`、`task` 等);先複製快照再呼叫。
4. 執行引擎命令時避免長時間持有 `Model` 鎖。
5. 命令完成與失敗通知一律經 `Session` 依 `InteractionId` 路由,不由引擎事件直接送到工具。
6. 工具不得操作渲染資源。

## 輸入來源與執行緒(NSH)

依 `nsh-main` 原始碼與 `docs/dev/architecture.md`(**文件與程式碼閱讀所得,Windows 實際行為尚未驗證**):

| 執行緒 | 負責 | 被我們卡住的後果 |
|---|---|---|
| 平台主執行緒 | Windows 訊息迴圈、原生視圖 | 不受影響(「從不等 JS」),視窗不會被判定無回應 |
| **引擎執行緒** | JS、元件 commit 與排版、**所有事件處理函式**(含工具的 `pointer()`) | 後續 commit、排版、屬性列更新、新事件全部延後(事件不遺失,佇列無界) |
| 渲染執行緒 | wgpu 繪圖 | 不受影響 |

所以「UI 執行緒」在本專案指**引擎執行緒**。這強化了一律背景的決定,並加上三條規則:
1. **`Tool::pointer()` 與其他回呼本身必須很快**:只改工具自己的狀態、產生動作,不做影像運算。
2. **`ToolQuery::sample_pixel` 也跑在這條執行緒**(Hover 每次移動都可能呼叫),所以成本限制是必要的:單點、讀快取分塊、不觸發合成。
3. `Session` 的鎖不得被長操作持有,否則渲染執行緒讀 `Model` 也會卡。

**滑鼠與繪圖板走不同的事件路徑**:
- `MouseMove`:引擎**每個視圖只保留最新一筆,每 8 ms 才送一次**(`MOUSE_MOVE_INTERVAL`,`nsh-engine/src/lib.rs:5951`)。快速筆劃的中間點會被丟掉。
- `Touch`:`TouchPoint` 帶 `pressure`、`tilt_x/y`、`eraser`、`barrel`、`pointer_type` 與 **`coalesced`**(平台在一幀內合併的歷史取樣,對應 DOM `getCoalescedEvents()`)。我們的 `PointerEvent` 欄位與它一一對應。

規則:**畫筆與橡皮擦使用觸控事件路徑**,`coalesced` 取樣全部依序送進筆劃(一個取樣一個 `StrokeSegment` 點,時間用 `CoalescedSample::timestamp`),不得只取最後一點。選取與其他工具可繼續用滑鼠路徑。

**已驗證(2026-12-17,Windows,滑鼠;沒有繪圖板,筆的欄位未驗證)**:在 `nsh-canvas` 掛 `on_touch` 記錄,結果:
- **單擊(不移動)**:`Start`(pressure 0.50)→ `End`(pressure 0.00),座標相同。**有真正的按下事件。**
- **左鍵拖曳**:`Start` → 每約 8 ms 一個 `Move`(與滑鼠移動同頻率)→ `End`。`Start` 帶修飾鍵(`modifiers.shift / ctrl`)。
- **右鍵拖曳(平移)**:**完全沒有觸控事件**,所以不會誤觸發工具。
- 指標類型為 `Mouse`,`pressure` 固定 0.50,`coalesced` 為空(滑鼠沒有合併取樣);`pointer_type`、`pressure`、`tilt`、`coalesced`、`eraser`、`barrel` 在筆上的實際值**待有繪圖板時驗證**。
- 尚未驗證:觸控 `Move` 是否也被引擎合併成每幀一筆(8 ms 間隔與滑鼠相同,無法分辨);平台因系統忙碌合併時 `coalesced` 是否真的帶歷史點。

結論:**工具一律走觸控事件路徑**(不只畫筆):有完整的 Down / Move / Up / Cancel,不需要「補 Down」。這取代 `CLAUDE.md` 的「NSH 點一下不會有拖曳事件」規則(階段 8 改寫)。

## 點擊判定與 `PointerSynth`

### 點擊判定(對齊 GIMP)

GIMP 在 `gimp_tool_button_release` 判定放開的種類(`gimptool.c`):

- 放開時另一個滑鼠鍵(按鍵 3)仍按著 → `Cancel`。
- 工具 `wants_click`:放開時(**只在放開時檢查**,途中離開圓圈再回來仍算)在 **GTK 的雙擊時間**內、且離按下點的螢幕距離不超過 **GTK 雙擊距離**(平方距離比較,歐氏;兩者都是「超過才離開」,等於仍算點擊)→ `Click`;此時**座標改成按下點**,並在有過移動時先補一次回到按下點的 `Move`。否則若整段沒有任何移動事件 → `NoMotion`。
- 其餘 → `Normal`。**`Click` 與 `NoMotion` 只對 `wants_click` 的工具判定,不要求點擊的工具(畫筆、魔術棒)永遠收到 `Normal`**,即使沒有移動。(階段 2 實作時重讀 `gimptool.c` 確認,第一版草案這裡寫得不精確。)

我們目前的「位移加總 ≥ 3 螢幕像素(曼哈頓距離)才算拖曳」**與 GIMP 不同**。遷移時改為:`Session` / `PointerSynth` 依 `ToolTraits::wants_click` 計算 `ReleaseKind`,門檻取**平台的雙擊時間與距離設定**(Windows:`GetDoubleClickTime`、`SM_CXDOUBLECLK`),取不到時退回 GTK 預設(400 ms、5 px;此為 GTK 文件的預設值,**未在 GIMP 原始碼中驗證**)。距離定義:歐氏、螢幕像素、`> 門檻` 才算離開(等於門檻仍是點擊)。

### `PointerSynth`

NSH 的**滑鼠事件**沒有可靠的按下事件(`on_mouse_move` 只在「按住並移動」時帶 `pressed_button`,沒動的點擊只有一次 `on_mouse_up`,見 `CLAUDE.md`);但**觸控事件有完整的 Start / Move / End / Cancel**(見上一節的驗證)。所以 NSH 端改走觸控事件,`PointerSynth` 退化為**事件轉譯與點擊判定**:把 `TouchEvent` 轉成 `PointerEvent`、依 `wants_click` 計算 `ReleaseKind`、處理工具切換時的殘留 `End`。滑鼠路徑只留給 `Hover`(沒按住時的移動)。把差異收進 `app-core` 一個可測的型別:

```rust
pub struct PointerSynth { /* 狀態:Idle | Pressed { button, start, time, moved } | Cancelled */ }
impl PointerSynth {
    pub fn pressed_move(&mut self, raw: RawPointer) -> Vec<PointerEvent>;
    pub fn released(&mut self, raw: RawPointer, button: Button) -> Vec<PointerEvent>;
    pub fn hover(&mut self, raw: RawPointer) -> Vec<PointerEvent>;
    pub fn lost(&mut self) -> Vec<PointerEvent>;          // capture lost, focus lost
    pub fn tool_changed(&mut self);                       // swallow the stale Up of the old interaction
}
```

右鍵(平移)與滾輪(縮放)是**視圖**操作,前端先判斷,只把工具該收的事件轉給 `Session::pointer`。有真正按下事件的前端可以不經滑鼠路徑轉接;NSH 走觸控事件。

**狀態轉移與必備測試**(每列一個單元測試):

| 原始事件序列 | 預期工具事件 |
|---|---|
| 只有左鍵 Up | `Down`、`Up(Click)` |
| 第一次按住移動(滑鼠路徑) | `Down`(位置取這次移動,真正的按下點已不可知) |
| 持續按住移動 | `Move` |
| 正常放開(有移動、超過距離) | `Up(Normal)` |
| 放開時仍在雙擊距離與時間內 | `Up(Click)`,座標改為按下點 |
| 按住途中失去捕捉 / 失焦 | `Cancel` |
| `Cancel` 之後才到的 Up | 忽略 |
| 右鍵放開 / 右鍵平移 | 無 |
| 拖曳中切換工具 | 舊工具收到 `Cancel`;新工具**不收**殘留的 Up |
| 雙擊(兩次按下間隔 < 雙擊時間、距離內) | 第二次 `Down` 的 `click_count = 2` |

拖曳中切換工具時,舊工具收到 `Cancel`,`PointerSynth` 吞掉接著到來的 `End`(這是它還需要狀態的主要原因)。

## 現有工具怎麼改寫

| 工具 | 狀態 | 事件處理 | 備註 |
|---|---|---|---|
| 畫筆 / 橡皮擦 | 目標圖層與筆刷快照、穩定器、`last_time` | `Down`:`BeginTransaction("Paint Stroke")` → `TxExecute(StrokeBegin)` → `TxExecute(StrokeSegment[第一點])`;`Move`:穩定器輸出 → `TxExecute(StrokeSegment)`;`Up`:收尾點 `TxExecute(StrokeSegment)` → `TxExecute(StrokeEnd)` → `CommitTransaction`;`Cancel` / Escape:`AbortTransaction` | 穩定器是畫筆的選項(`stabilizer`,`PerTool`),不再是全域 `Model.stabilizer`;一個實作兩個 `ToolId`(橡皮擦只是 `erase`);預設 `Snapshot` 範圍的選項在 `Down` 時固定 |
| 矩形 / 橢圓選取 | 起點、`op`(`Down` 時的 Shift / Ctrl)、拖曳框 | `Down` 記起點與 `op`;`Move` 更新 `Overlay::Rect / Ellipse`;`Up(Click)` → `Execute(Select None)`;`Up(Normal)` → `Execute(Select …)`(一律經佇列) | `wants_click`、`active_modifiers = Separate`、`on_dirty = [(Selection, Commit), (ImageSize, Commit)]`、`precision = PixelBorder` |
| 魔術棒 / 依顏色選取 | 起點、`op` | `Up`(含「只有 `Down` + `Up`」):`Task { "Magic wand", Select Wand … }`(與 `Execute` 同一條佇列路徑,只指定標籤) | **同一個實作、兩個 `ToolId`**,後者預設 `contiguous = false`。選項六項全列:`threshold`(15)、`antialias`(開)、`select_transparent`(開)、`diagonal`(關)、`contiguous`(開;依顏色選取為關)、`sample_merged`(關) |

## 多步工具能不能用這個介面(思考實驗)

- **多邊形選取**:`Down` 加頂點、`Hover` 更新到游標的橡皮線、`Up(Click)` 加點、雙擊或 `Enter` 閉合 → `Select`、Escape `Halt`、`Backspace` / 工具內 `undo` 退一個頂點。`wants_click`、`busy()` 為真。✔
- **漸層**:`Down` → 拖曳 → `Up` 後把手留在 `Overlay` 上,可再拖,`Enter` `Commit`。需要「操作預覽」(下節)。⚠ 預留。
- **變形(旋轉、縮放)**:同上;提交時 `Execute(Transform …)`。⚠ 預留。
- **檢色**:`Down` / `Move` 呼叫 `env.query.sample_pixel`,結果用 `Action::SetForeground`;`preserve = true`。✔
- **放大鏡**:拖曳框 → `Up` 送 `Action::View(ZoomToRect)`,點擊送 `ZoomAt`。✔
- **文字**:需要 IME 與組字,`KeyEvent::Char` 不夠。❌ 不處理。

## 預覽的三種需求(只記錄,不實作)

| 類型 | 用途 | 機制 |
|---|---|---|
| Overlay | 選取框、控制點、輔助線 | 前端繪製,`ToolOutput::overlay` |
| Transaction Preview | 畫筆即時結果 | 現有的交易預覽(`include_pending`) |
| Operation Preview | 漸層、變形、濾鏡 | **未來**:至少需要 `BeginPreview` / `UpdatePreview` / `CommitPreview` / `CancelPreview`。單一 `Preview { command }` 不夠:拖曳旋轉把手 100 次,每次都應從**原始影像**重算,不能累積 100 次重採樣 |

`Action` 先不加預覽項目,等效果堆疊(`GimpDrawableFilter` 式非破壞性)有了再補,trait 不需因此改變。

## 日後做成 plugin / 獨立行程時

- 事件、動作、覆蓋層、選項都是純資料,宿主只要把 `PointerEvent` / `KeyEvent` 送出去、收回 `ToolOutput`。
- **`ToolQuery`(同步讀像素)是障礙之一,不是唯一**。其餘還有:API 版本相容、命令與資料的序列化、文件與圖層的存取權限、外掛失效時的交易回復、高頻事件合併與延遲、背景工作與回覆的識別。
- 第一版維持**內建 Rust trait**,不做序列化、不做 `PluginHost` 實作。
- **未驗證**:拖曳筆劃每秒約 120 個事件,跨行程傳遞與回覆的延遲是否仍在 16 ms 內,沒量過。畫筆這類高頻工具很可能應該永遠內建,即使介面允許外部工具。

## 檔案結構

不把所有工具與執行邏輯塞進單一檔案:

```
crates/app-core/src/
├── lib.rs                  # Session、Model、Intent(只留與工具無關的)
├── stabilizer.rs
├── ants.rs
└── tool/
    ├── mod.rs              # Tool trait、ToolInfo、ToolTraits
    ├── event.rs            # PointerEvent、KeyEvent、ToolEvent、ReleaseKind
    ├── action.rs           # Action、ViewAction
    ├── env.rs              # ToolEnv、ToolQuery
    ├── overlay.rs          # Overlay
    ├── options.rs          # ToolOptionSpec、ToolOptions
    ├── registry.rs         # 登錄表(GIMP 工具箱順序)
    ├── pointer_synth.rs    # PointerSynth + 測試表
    ├── executor.rs         # 依序佇列與執行者、合併、Action 失敗規則、交易所有權
    └── builtin/
        ├── mod.rs
        ├── paint.rs        # 畫筆、橡皮擦
        ├── rect_select.rs  # 矩形、橢圓
        ├── fuzzy_select.rs # 魔術棒、依顏色選取
        ├── color_picker.rs # (驗證用)
        └── magnify.rs      # (驗證用)
```

## 遷移步驟

原型是**獨立 workspace**,`cargo test --workspace` 看不到它們。**每一階段都要**另外在 `prototypes/nsh-canvas` 跑 `cargo check`(環境見 `CLAUDE.md`),必要時實際操作一次。**GPUI 原型已凍結**(2026-12-17 決定,UI 框架定案為 NSH):不再檢查、不再遷移,階段 8 移除舊型別後它會編不過,這是預期的。

| 階段 | 工作 | 驗證 |
|---|---|---|
| 1 | 補齊草案(本文件)、**建立既有行為與效能基準**(`live_stroke` 的 p50 / p99:現在 4.2 / 6.7 ms;選取各操作耗時;**另量「多一次執行緒交接」的延遲增量**) | 基準數字存檔 |
| 2 | 新增 `tool/` 型別、登錄表、`PointerSynth` 與它的測試表。`Session` 能跑工具,舊 `Intent` 仍在 | `PointerSynth` 測試全過 |
| 3 | `executor`:每文件依序佇列與執行者(含立即執行版)、`StrokeSegment` 合併與積壓上限、非同步失敗規則、交易所有權、`control` / 生命週期、通知 | 失敗路徑測試(鎖定圖層、重複 `Begin`、工具 panic、失敗後丟棄同互動命令);同組測試在立即與執行緒執行者上結果相同;Undo 排在先前命令之後 |
| 4 | 前景 / 背景色(`Session` 狀態 + `Action`)、工具選項(`ToolOptionSpec`、範圍) | 選項在切換工具後保留 |
| 5 | 遷移畫筆、橡皮擦、`live_stroke`;穩定器改為帶壓力 / 傾斜的取樣 | **與階段 1 同條件比較 p50 / p99,不得退步**,並量測積壓深度與合併效果;若退步,啟用〈為什麼不依成本分流〉的退路;一筆只產生一個 Undo |
| 6 | 遷移矩形、橢圓、魔術棒與選取測試;輪廓改為背景準備;魔術棒六項選項 | 大橢圓不阻塞 UI;`Click` 判定與 GIMP 一致 |
| 7 | 遷移 NSH、`Scenario`(用 `Session::pointer` 驅動) | NSH `cargo check` 通過並實際操作 |
| 8 | 移除舊 `Tool` 列舉與過時 `Intent` 變體;`CLAUDE.md` 的 NSH 點擊規則改為指向 `PointerSynth` | 全部編譯、測試 |
| 9 | 用**檢色、放大鏡、依顏色選取**三個新工具驗證擴充性 | 三個工具都**不修改核心分派**就能加入 |

## 驗收條件

**正確性**
- [ ] 畫筆單擊產生一個筆點。
- [ ] 一次完整筆劃只產生一個 Undo。
- [ ] Escape 中止筆劃,不留下 Undo。
- [ ] 鎖定圖層上繪圖失敗後,文件仍可正常操作(交易已回收)。
- [ ] 放開事件前沒有 Move 時,魔術棒仍可運作。
- [ ] 右鍵平移不會觸發工具。
- [ ] 切換工具不殘留交易或覆蓋層。
- [ ] Shift、Ctrl、Shift+Ctrl 選取模式維持現有行為。
- [ ] 命令依提交順序執行:選取後立即 Undo,Undo 作用在該選取上;連續兩次橢圓選取都執行,不被拒絕。
- [ ] 同一組測試在立即執行者與執行緒執行者上結果相同(語意與計時無關)。
- [ ] 失敗後同互動尚未執行的命令被丟棄;過期的結果不影響新工具。
- [ ] 切換工具後保留各工具的選項。

**效能**
- [ ] `live_stroke` 以相同條件比較遷移前後 p50、p99,不退步。
- [ ] 分別記錄引擎執行時間與「移動 → 畫面可用」時間。
- [ ] 大橢圓選取不阻塞 UI。
- [ ] 覆蓋層更新不使影像分塊失效。
- [ ] Hover 不觸發整張合成。
- [ ] 命令執行超過約 100 ms 才顯示屬性列標籤;執行路徑不因此改變。
- [ ] 筆劃積壓時佇列有上限,合併後取樣不遺失。

**架構**
- [ ] NSH 能編譯並實際操作過(GPUI 已凍結,不在範圍內)。
- [ ] 工具不依賴特定 UI 框架。
- [ ] 新增一般工具不需要增加專屬 `Intent`。
- [ ] 工具事件序列可以無 UI 測試。

## 與 GIMP 的對照與尚未驗證的事項

**已讀並採用的 GIMP 行為**(`D:\GitHub\gimp-master\app\tools`):
- `GimpToolAction` 的 `COMMIT` / `HALT`(`PAUSE` / `RESUME` 不採用);切換工具、存檔、文件變動各自對應的動作(`tool_manager.c`)。
- 工具宣告的特性:`wants_click`、`active_modifiers`、`precision`、`dirty_mask`、`dirty_action`、`preserve`(`gimp_tool_control_set_*`,見 `gimprectangleselecttool.c`、`gimppolygonselecttool.c`)。
- 放開的種類 `CANCEL / CLICK / NO_MOTION / NORMAL` 與點擊的距離、時間判定(`gimptool.c`)。
- 雙擊以 `press_type` 傳入(`GIMP_BUTTON_PRESS_NORMAL / DOUBLE / TRIPLE`)。
- 鍵盤事件回傳是否已處理(`tool_manager_key_press_active`)。

**目前實作與 GIMP 的已知差異(遷移時一併對齊)**
- 「點擊 vs 拖曳」:我們是 3 螢幕像素曼哈頓距離、無時間條件;GIMP 是雙擊距離 / 時間內的歐氏距離。
- 放開時另一個滑鼠鍵按著 → 取消(GIMP):我們沒有。
- 矩形選取的角點取整:我們是向外取整(`floor` / `ceil`);GIMP 的工具宣告 `precision = PIXEL_BORDER`,**取整方式尚未讀其原始碼(`gimptoolrectangle.c`)確認**,動工時先讀。

**尚未讀、動工前要讀**
- `tool_manager_active_tool_deactivated` 與 `tool_manager_select_tool` 在切換工具時的**實際呼叫順序**(我只讀了註解與兩處的動作類型)。
- `tool_manager_undo_active` 的細節。
- 各工具 `control` 的 `COMMIT` / `HALT` 實際行為(裁切、變形、多邊形選取)。

## 待決

1. **`ToolQuery` 同步 vs 資料化**:建議第一版同步,只有檢色與 Hover 預覽用。
2. **操作預覽**:先不加,但生命週期已記錄。
3. **前景 / 背景色**:放在 `Session`,第一版同步加入(階段 4);GIMP 的語意要先讀。
4. **標籤延遲與積壓上限**:標籤約 100 ms 後出現、佇列深度上限 256,兩個數字待量測後定;它們只影響顯示與限流,不影響語意。
10. ~~Windows 上滑鼠是否產生觸控 Start 階段~~ 已驗證:有(見〈輸入來源與執行緒〉)。仍待驗證:筆的壓力、傾斜、橡皮擦、`coalesced`(需要繪圖板),以及觸控 `Move` 是否被引擎合併。
9. **魔術棒等長計算不可取消**:取消只能丟棄結果;要真的中斷需演算法定期檢查取消旗標。
5. **工具選項持久化**:第一版只在同一次 Session 內保存;跨 Session 與「工具預設集」(`gimptooloptions`)延後。
6. **觸控 / 多指**:`PointerEvent` 有 `source` 但沒有指標 ID,多指延後。
7. **覆蓋層的控制點大小**:由渲染器以螢幕像素決定;工具命中測試的半徑由 `image_per_screen` 換算,需要一份共用的尺寸規範。
8. **雙擊判定的來源**:平台設定的取得方式(Windows API vs NSH 是否提供)。
