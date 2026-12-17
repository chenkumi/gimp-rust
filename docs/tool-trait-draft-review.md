# Tool trait 草案審查與建議

**結論：建議採用目前的架構方向，但需要補充部分設計後再開始實作。**

我認為將工具的互動邏輯集中到 `app-core`，透過 `Tool`、`Action`、`ToolEnv`、`Overlay` 分離工具、引擎與 UI，是符合目前專案需求的設計，也值得作為長期架構。

不過，這份草案目前對「工具如何正常運作」描述得相當完整，對「工具執行失敗、被中斷、與其他操作同時發生時如何處理」則有明顯缺口。另外有幾處與現有引擎實作不一致。

本次分析依據實際程式碼、引擎 API 草案、工具 roadmap、兩個前端原型，以及本機 GIMP 原始碼。

---

## 一、整體評估


| 評估項目      | 評價     | 說明                            |
| --------- | ------ | ----------------------------- |
| 前端與工具解耦   | 🟢 良好  | 符合 GPUI、NSH 共用需求              |
| 工具擴充性     | 🟢 良好  | `ToolId` 與 trait 比封閉列舉更適合長期發展 |
| 可測試性      | 🟢 良好  | 可直接測試事件序列與輸出                  |
| Undo 與交易  | 🔴 需補充 | 缺少錯誤處理與交易所有權規則                |
| 工具生命週期    | 🔴 需補充 | 切換、中斷、文件變動的行為尚未定義             |
| 輸入事件      | 🟡 需補充 | 雙擊、修飾鍵變化、取樣時間等                |
| 工具選項      | 🟡 需補充 | 現有 `ParamSpec` 無法完整描述工具選項     |
| 效能        | 🔴 需補充 | 部分同步操作已超過 UI 時間預算             |
| 後續工具支援    | 🟡 需補充 | 缺少視圖操作、暫時預覽與環境變動通知            |
| Plugin 擴充 | 🟡 可延後 | 方向可行，但跨行程仍有其他問題               |
| 遷移計畫      | 🟡 需修正 | 遺漏 GPUI 部分既有依賴                |


---

# 二、P0 — 建議實作前必須補充

以下問題會直接影響第一版遷移的正確性。

## 1. 補齊交易執行規範與錯誤處理

這是目前最大的缺口。

草案第 177 行描述畫筆流程為：

```
Down
  → BeginTransaction
  → StrokeSegment

```

但目前引擎要求先執行 `StrokeBegin`。

參考：

- command.rs:226 (crates/gimp-engine/src/[command.rs](http://command.rs)#L226)
- apply.rs:481 (crates/gimp-engine-mem/src/[apply.rs](http://apply.rs)#L481)
- app-core/lib.rs:615 (crates/app-core/src/[lib.rs](http://lib.rs)#L615)

直接執行 `StrokeSegment` 會得到 `no stroke in progress`。

正確流程應為：

```
Down
  ├─ BeginTransaction
  ├─ TxExecute(StrokeBegin)
  └─ TxExecute(StrokeSegment)

Move
  └─ TxExecute(StrokeSegment)

Up
  ├─ TxExecute(StrokeSegment)  // 如有收尾點
  ├─ TxExecute(StrokeEnd)
  └─ CommitTransaction

Cancel / Escape
  └─ AbortTransaction

```

### 更重要的問題是執行失敗

目前 `ToolOutput` 回傳 `Vec<Action>`，但沒有定義其中一個 Action 失敗時的行為。

例如：

```
BeginTransaction           成功
TxExecute(StrokeBegin)     失敗，圖層已鎖定
TxExecute(StrokeSegment)   ?
CommitTransaction          ?

```

[transaction.rs](http://transaction.rs) (crates/gimp-engine/src/[transaction.rs](http://transaction.rs)) 已明確規定，交易內的命令失敗不會自動中止交易。

因此建議在草案新增 **Action 執行規則**。


| 情況                       | 建議行為              |
| ------------------------ | ----------------- |
| BeginTransaction 失敗      | 停止執行後續 Action     |
| TxExecute 失敗             | 中止交易、清除預覽、重置工具    |
| Commit 失敗                | 清除互動狀態並顯示錯誤       |
| Task 提交失敗                | 回報錯誤，恢復可操作狀態      |
| 沒有交易卻收到 TxExecute        | 視為工具實作錯誤          |
| 已有交易又要求 BeginTransaction | 拒絕新交易             |
| 工具異常結束                   | Session 負責回收未完成交易 |


**交易實體應完全由 Session 持有。** 工具只負責提出開始、執行、提交與中止的要求。

---

## 2. 補充 Tool 與 Session 的雙向通知

目前草案的資料流基本上是單向的。

```
PointerEvent → Tool → ToolOutput → Session → Engine

```

但工具也需要知道執行結果。

例如：

- 筆刷開始失敗，工具仍以為自己正在畫圖。
- 魔術棒背景工作失敗。
- 使用者在多邊形選取途中刪除圖層。
- 使用者 Undo 後，目前的變形把手已失效。

建議加入一個統一的通知入口。

```
pub enum ToolEvent {
    Cancelled(CancelReason),
    ActionFailed {
        message: String,
    },
    TaskFinished {
        id: TaskId,
        state: TaskState,
    },
    DocumentChanged,
    ActiveLayerChanged,
    SelectionChanged,
}

```

```
pub trait Tool: Send {
    // 保留原有方法

    fn event(
        &mut self,
        event: &ToolEvent,
        env: &ToolEnv,
    ) -> ToolOutput {
        ToolOutput::none()
    }
}

```

不需要現在一次實作所有事件，但應先確立通知機制，並規定背景工作的結果只能送回對應的工具互動，避免舊工作完成時干擾已切換的新工具。

---

## 3. 明確定義工具生命週期

草案目前的 `busy()` 有兩個問題。

- `busy() == true` 時，前端是否可以切換工具？
- `deactivate()` 到底應該提交還是取消？

建議將生命週期決策集中於 `Session`，避免 GPUI 與 NSH 各自決定。

### 建議新增中斷原因

```
pub enum CancelReason {
    Escape,
    PointerLost,
    FocusLost,
    ToolChanged,
    DocumentChanged,
    LayerChanged,
    UndoRedo,
    ExecutionFailed,
}

```

並定義預設行為。


| 發生事件   | 畫筆       | 矩形選取    | 多邊形選取      |
| ------ | -------- | ------- | ---------- |
| Escape | 回復交易     | 清除預覽    | 丟棄頂點       |
| 指標捕捉遺失 | 回復交易     | 清除預覽    | 取消目前拖曳     |
| 切換工具   | 提交有效筆劃   | 取消未完成拖曳 | 依工具規則結束    |
| 切換圖層   | 先結束互動    | 清除預覽    | 重新驗證狀態     |
| Undo   | 先取消未完成互動 | 清除預覽    | 優先處理工具內部操作 |
| 執行失敗   | 回復交易     | 清除預覽    | 恢復可操作狀態    |


以上是建議預設值，具體工具仍應依 GIMP 原始行為確認。

我也查了本機 GIMP 原始碼：

- tool_manager.c:696 (D:/GitHub/gimp-master/app/tools/tool_manager.c:696)
- tool_manager.c:1039 (D:/GitHub/gimp-master/app/tools/tool_manager.c:1039)

GIMP 確實分別使用 `GIMP_TOOL_ACTION_COMMIT` 與 `GIMP_TOOL_ACTION_HALT`，依情境處理工具結束。

因此草案待決第 5 項，我建議採用**允許切換工具，由 Session 協調結束既有互動**的方向，並區分提交與中止。

---

## 4. ToolEnv 缺少必要的文件資訊

目前定義：

```
pub struct ToolEnv<'a> {
    pub doc_size: Size,
    pub active_layer: Option<LayerId>,
    // ...
}

```

但現有 `Command` 需要 `DocId`，工具依草案無法直接建立完整命令。

建議至少補上：

```
pub struct ToolEnv<'a> {
    pub doc: DocId,
    pub revision: u64,
    pub doc_size: Size,

    pub active_layer: Option<LayerId>,
    pub layers: &'a [LayerRow],

    pub selection_bounds: Option<Rect>,
    pub selection_gen: u64,

    pub fg: Rgba,
    pub bg: Rgba,

    pub options: &'a ToolOptions,
    pub query: &'a dyn ToolQuery,
}

```

其中 `revision` 很重要，可以讓跨多次手勢存活的工具判斷原始文件是否已經改變。

另外建議定義：

- 沒有作用中圖層時的行為。
- 圖層鎖定時的行為。
- 影像座標與圖層局部座標的轉換責任。
- 工具互動開始後是否固定目標圖層。

畫筆應在 Down 時固定目標圖層及筆刷設定，避免一筆畫到不同圖層。

---

## 5. 修正同步操作的效能假設

草案原則第 4 項要求工具數毫秒內回傳，但矩形與橢圓目前都安排使用同步 `Execute`。

根據專案自己的 [engine-api-draft.md](http://engine-api-draft.md) (docs/[engine-api-draft.md](http://engine-api-draft.md)#L193) 量測，8000 × 6000 影像的結果如下。


| 操作       | 選取計算   | 取得輪廓   |
| -------- | ------: | ------: |
| 矩形       | 3.9 ms | 14 ms  |
| 橢圓       | 48 ms  | 35 ms  |
| 魔術棒，透明背景 | 900 ms | 210 ms |
| 魔術棒，筆劃   | 430 ms | 210 ms |
| 反選       | 44 ms  | 210 ms |


這是既有文件的量測結果，本次沒有重新執行 benchmark。

60 FPS 每幀只有約 16.7 ms，橢圓選取的計算時間就已經超過兩幀。

### 建議分類


| 操作        | 建議執行方式      |
| --------- | ----------- |
| 畫筆串流      | Transaction |
| 覆蓋層更新     | 同步          |
| 取消選取      | 同步          |
| 小範圍矩形     | 同步          |
| 大範圍矩形、橢圓  | 背景 Task     |
| 魔術棒、依顏色選取 | 背景 Task     |
| 反選、大型遮罩運算 | 背景 Task     |
| 複雜選取輪廓    | 背景計算與快取     |


建議讓 Session 統一決定可變成本命令的執行策略，避免每個工具自行維護影像大小門檻。

現有 NSH renderer.rs:364 (prototypes/nsh-canvas/src/[renderer.rs](http://renderer.rs)#L364) 也會直接取得選取輪廓，即使工具計算已移到背景，仍需留意渲染執行緒可能被昂貴的輪廓計算阻塞。

---

# 三、P1 — 建議第一版同步補充

## 6. 完善 PointerEvent

目前的輸入事件已足以支援基本畫筆與選取，但有幾項具體缺口。


| 缺少項目          | 用途                   |
| ------------- | -------------------- |
| `click_count` | 多邊形選取雙擊閉合            |
| `screen_pos`  | 正確計算螢幕拖曳距離           |
| 無按鍵狀態         | Hover 不應被迫指定 Primary |
| 修飾鍵變化事件       | 拖曳中按下 Shift、Ctrl、Alt |
| 指標來源          | 滑鼠、繪圖筆、橡皮擦端          |
| 批次取樣          | 保留高頻繪圖輸入             |
| 高精度時間         | 穩定器與長時間工作            |


建議方向：

```
pub struct PointerEvent {
    pub phase: PointerPhase,
    pub pos: (f32, f32),
    pub screen_pos: (f32, f32),

    pub button: Option<Button>,
    pub click_count: u8,
    pub mods: Mods,

    pub pressure: f32,
    pub tilt: (f32, f32),

    pub time_us: u64,
    pub image_per_screen: f32,
}

```

### 特別注意筆刷取樣

目前 [stabilizer.rs](http://stabilizer.rs) (crates/app-core/src/[stabilizer.rs](http://stabilizer.rs)) 的穩定器處理的是座標與時間，輸出只有座標。

而 app-core/lib.rs:309 (crates/app-core/src/[lib.rs](http://lib.rs)#L309) 建立 `StrokeSample` 時，壓力固定為 `1.0`，傾斜固定為零。

因此草案即使增加了 pressure、tilt，也還需要定義這些資料如何經過穩定器與插值流程，才能真正支援繪圖板。

建議第一版至少保留原始取樣資訊。

---

## 7. PointerSynth 需要明確的狀態轉移規則

將 NSH 特殊行為集中到 `PointerSynth` 是正確的決定。

但目前單一 `down: bool` 不足以完整區分取消、失焦與延遲放開事件。

建議至少定義以下測試案例。


| 原始事件             | 預期工具事件             |
| ---------------- | ------------------ |
| 只有左鍵 Up          | Down → Up          |
| 第一次按住移動          | Down               |
| 持續按住移動           | Move               |
| 正常放開             | Up                 |
| 拖曳中失去捕捉          | Cancel             |
| Cancel 後收到原本的 Up | 忽略該次 Up            |
| 右鍵放開             | 無                  |
| 右鍵平移             | 無                  |
| 拖曳中切換工具          | 結束舊互動，不讓新工具收到殘留 Up |


最後兩種中斷情境尤其容易產生「切換工具後莫名多畫一點」的問題。NSH 若無法辨識某些殘留事件，也應在草案寫明限制與處理策略。

另外，目前 NSH lib.rs:206 (prototypes/nsh-canvas/src/[lib.rs](http://lib.rs)#L206) 的 3 像素判斷使用的是：

```
(dx.abs() + dy.abs()) * zoom >= 3.0

```

這是曼哈頓距離。草案應明確記錄距離定義與等於門檻時的行為，避免遷移後產生細微差異。

---

## 8. ToolOptions 不能只依賴目前的 ParamSpec

現有 extension.rs:21 (crates/gimp-engine/src/[extension.rs](http://extension.rs)#L21) 支援：

```
pub enum ParamType {
    Bool,
    Int,
    Float,
    String,
    Color,
    Rect,
}

```

但現有穩定器就有四種選項：

```
Raw
Curve
Smooth
SmoothCurve

```

目前的 `ParamSpec` 無法完整告訴前端有哪些合法列舉值、顯示名稱及順序。

未來還有：

- 筆刷混合模式
- 選取模式
- 插值方式
- 漸層類型
- 筆刷資源
- 圖樣資源

建議保留引擎 `ParamSpec`，在 `app-core` 增加工具專用描述。

```
pub struct ToolOptionSpec {
    pub param: ParamSpec,
    pub group: String,
    pub widget: OptionWidget,
}

pub enum OptionWidget {
    Auto,
    Slider,
    Checkbox,
    Choice(Vec<OptionChoice>),
    ColorPicker,
    ResourcePicker,
}

```

並且定義選項的作用範圍。


| 選項      | 作用範圍       |
| ------- | ---------- |
| 前景色、背景色 | Session 共用 |
| 畫筆大小    | 依工具保存或明確共用 |
| 穩定器     | 依工具保存      |
| 魔術棒門檻   | 依工具保存      |
| 本次筆劃的設定 | Down 時建立快照 |


跨 Session 持久化可以延後，但同一次 Session 內切換工具應保留選項。

### 魔術棒還有兩項遺漏

目前 WandOptions (crates/gimp-engine/src/[command.rs](http://command.rs)#L115) 已經支援六項設定。


| 選項                  | 預設值   | 草案有提及 |
| ------------------- | -----: | ----- |
| threshold           | 15    | ✅     |
| antialias           | true  | ✅     |
| select\_transparent | true  | ❌     |
| diagonal            | false | ✅     |
| contiguous          | true  | ❌     |
| sample\_merged      | false | ✅     |


尤其 `contiguous = false` 已可支援 roadmap 第一批的「依顏色選取」。

建議魔術棒與依顏色選取共用同一個實作，使用不同 `ToolId` 與預設設定。

---

## 9. 增加視圖操作 Action

目前 roadmap 第一批就包含放大鏡，但草案沒有提供工具控制視圖的途徑。

建議新增：

```
pub enum ViewAction {
    ZoomAt {
        anchor: (f32, f32),
        factor: f32,
    },
    ZoomToRect(Rect),
    FitImage,
    PanBy {
        dx: f32,
        dy: f32,
    },
}

```

```
pub enum Action {
    // 既有項目
    View(ViewAction),
    SetForeground(Rgba),
    SetBackground(Rgba),
}

```

由前端接收視圖操作，使用現有 `proto-common::Viewport` 執行。

這樣就能維持責任分工。

- Tool 決定使用者想做什麼。
- Session 負責路由。
- 前端管理實際視口。
- Engine 維持文件編輯職責。

視圖縮放與平移不進入文件 Undo。

---

## 10. 鍵盤事件需要 consumed 機制

草案建議全域快捷鍵優先處理，我建議調整。

例如：

- 多邊形選取時按 Backspace，應刪除上一個頂點。
- 變形時按 Enter，應提交變形。
- 進行中的工具按 Escape，應取消操作。
- 未來文字工具需要接收一般字元。

建議 `ToolOutput` 增加：

```
pub struct ToolOutput {
    pub actions: Vec<Action>,
    pub overlay: Option<Overlay>,
    pub cursor: Option<CursorHint>,
    pub consumed: bool,
}

```

事件路由順序建議為：

```
有焦點的 UI 輸入元件
        ↓
目前工具的互動快捷鍵
        ↓
全域快捷鍵
        ↓
未處理事件

```

應另外定義不可被工具攔截的應用程式快捷鍵。

`ToolInfo.shortcut: Option<char>` 也建議改為 `Option<Shortcut>`，以便表達 Shift、Ctrl 等組合鍵。

---

# 四、P2 — 建議預留設計，暫時不實作

## 11. 即時預覽需要獨立的生命週期

我同意草案目前不急著實作漸層、變形與濾鏡預覽。

但建議文件先區分三種顯示需求。


| 類型                  | 用途          | 實作方式   |
| ------------------- | ----------- | ------ |
| Overlay             | 選取框、控制點、輔助線 | 前端繪製   |
| Transaction Preview | 畫筆即時結果      | 現有交易預覽 |
| Operation Preview   | 漸層、變形、濾鏡    | 未來預覽機制 |


未來 Operation Preview 至少需要：

```
BeginPreview
UpdatePreview
CommitPreview
CancelPreview

```

單一 `Preview { command }` 無法充分表達更新、替換與取消的語意。

例如拖曳旋轉把手 100 次，每一次都應從原始影像重新計算，避免累積 100 次重採樣造成畫質損失。

目前只需在草案記錄這項需求。

---

## 12. ToolQuery 建議保留同步介面

草案待決第 1 項，我支持目前的同步 `ToolQuery`。

但應明確定義：

- 取樣使用文件座標。
- 取樣作用中圖層或合成影像。
- 超出影像範圍的行為。
- 是否包含未提交預覽。
- 回傳色彩空間。
- 查詢的成本限制。

尤其需要避免 Hover 每移動一次，就同步計算整張合成影像。

另外，草案提到 `ToolQuery` 是跨行程的唯一障礙，這個描述建議修正。

未來 Plugin 還需要處理：

- API 版本相容性。
- 命令與資料序列化。
- 文件及圖層存取權限。
- 外掛失效時的交易回復。
- 高頻事件合併與延遲。
- 背景工作與回覆的識別。

這些都可以延後。第一版維持內建 Rust trait 即可。

---

## 13. 補充執行緒與鎖定規則

目前 `Session` 已經是 `Arc<Shared>`，內部有多個 Mutex，並有背景 `TileWorker`。

建議草案明定：

1. 同一個 Tool instance 的事件依序處理。
2. 渲染執行緒只能讀取已發布的 Overlay 快照。
3. 執行工具回呼時，不持有可能被 `ToolQuery` 再次取得的鎖。
4. 執行引擎命令時避免長時間持有 Model 鎖。
5. 背景工作完成通知透過 Session 路由。
6. 工具不得直接操作渲染資源。

這一節不需要很多程式碼，但可以降低日後出現死鎖與重入問題的機率。

---

# 五、對現有八個待決項目的建議


| 待決項目      | 我的建議                           |
| --------- | ------------------------------ |
| 1. 查詢模型   | 採用同步 `ToolQuery`，限制查詢成本        |
| 2. 預覽型動作  | 暫不實作，先記錄完整生命週期                 |
| 3. 前景／背景色 | 第一版同步加入 Session                |
| 4. 鍵盤路由   | 工具互動優先，加入 consumed             |
| 5. 工具切換   | Session 統一協調，區分 Commit 與 Halt  |
| 6. 選項持久化  | 第一版支援 Session 內保存，跨 Session 延後 |
| 7. 觸控／多指  | 延後多指支援，預留輸入來源                  |
| 8. 覆蓋層縮放  | 採用草案方案，補充共用的控制點尺寸規範            |


---

# 六、建議的最終架構

```
This Mermaid diagram exceeds the terminal renderer's size limits.
flowchart TD
    A[NSH] --> C[Input Adapter]
    B[GPUI] --> C

    C --> D[Session]
    D --> E[Tool Registry]
    D --> F[Active Tool]

    G[ToolEnv / ToolQuery] --> F
    F --> H[ToolOutput]

    H --> I[Action Executor]
    H --> J[Overlay Store]
    H --> K[Cursor / View Actions]

    I --> L[Transaction]
    I --> M[Background Task]
    I --> N[Execute Command]

    L --> O[GIMP Engine]
    M --> O
    N --> O

    O --> P[Engine Events]
    P --> D

    J --> Q[Renderer]
    K --> R[Frontend]
    O --> Q

```

這個架構仍然保留原草案的核心設計，只增加必要的執行結果回饋與責任分工。

建議 `app-core` 的檔案結構也一併規劃。

```
crates/app-core/src/
├── lib.rs
├── stabilizer.rs
├── ants.rs
└── tool/
    ├── mod.rs
    ├── event.rs
    ├── action.rs
    ├── env.rs
    ├── overlay.rs
    ├── options.rs
    ├── registry.rs
    ├── pointer_synth.rs
    ├── executor.rs
    └── builtin/
        ├── mod.rs
        ├── paint.rs
        ├── rect_select.rs
        ├── fuzzy_select.rs
        ├── color_picker.rs
        └── magnify.rs

```

不建議將所有工具與執行邏輯集中在單一 [`tool.rs`](http://tool.rs)。依照目前 roadmap 的工具數量，後續維護成本會快速增加。

---

# 七、遷移計畫需要修正

原草案將主要前端遷移放在 NSH，但 GPUI 也依賴舊介面。

目前實際存在：

- GPUI main.rs:218 (prototypes/gpui-canvas/src/[main.rs](http://main.rs)#L218) 使用 `SetBrushSize`。
- GPUI main.rs:234 (prototypes/gpui-canvas/src/[main.rs](http://main.rs)#L234) 使用 `Tool::Brush`、`Tool::Eraser`。
- GPUI main.rs:328 (prototypes/gpui-canvas/src/[main.rs](http://main.rs)#L328) 使用 `Intent::Stroke`。
- Scenario (crates/app-core/src/[lib.rs](http://lib.rs)#L948) 使用舊的整筆筆劃 Intent。
- [selection.rs](http://selection.rs) (crates/app-core/tests/[selection.rs](http://selection.rs)) 使用既有選取 Intent。

直接按照原草案第 5 步刪除舊列舉，GPUI 將無法編譯。

### 建議調整為以下順序


| 階段  | 工作                                 |
| --- | ---------------------------------- |
| 1   | 補齊草案、建立既有行為與效能基準                   |
| 2   | 實作 Tool 基礎型別、Registry、PointerSynth |
| 3   | 實作 Action Executor、交易回復、生命週期       |
| 4   | 加入前景背景色、工具選項                       |
| 5   | 遷移畫筆、橡皮擦、live\_stroke              |
| 6   | 遷移矩形、橢圓、魔術棒與選取測試                   |
| 7   | 遷移 NSH、GPUI、Scenario               |
| 8   | 移除舊 Tool 列舉及過時 Intent              |
| 9   | 用檢色與放大鏡驗證架構擴充性                     |


由於兩個原型是獨立 workspace，驗證不能只有 `cargo test --workspace`。

還需要分別執行兩個原型的 `cargo check`，並依各自環境執行格式檢查與必要的實際操作測試。

---

# 八、建議新增驗收條件

草案目前有遷移步驟，但建議再補一節可驗證的完成條件。

### 正確性

- \[ \] 畫筆單擊可產生一個筆點。
- \[ \] 一次完整筆劃只產生一個 Undo。
- \[ \] Escape 取消筆劃不留下 Undo。
- \[ \] 鎖定圖層繪圖失敗後，文件仍可正常操作。
- \[ \] 放開事件沒有 Move 時，魔術棒仍可運作。
- \[ \] 右鍵平移不會觸發工具。
- \[ \] 切換工具不會殘留交易或 Overlay。
- \[ \] Shift、Ctrl、Shift+Ctrl 選取模式維持現有行為。
- \[ \] 連續提交背景工作不會覆蓋原工作狀態。
- \[ \] 工具切換後保留選項。

### 效能

- \[ \] `live_stroke` 使用相同條件比較遷移前後 p50、p99。
- \[ \] 分別記錄引擎執行時間與 Move 到 Frame 可用時間。
- \[ \] 大型橢圓選取不阻塞 UI。
- \[ \] Overlay 更新不要求重新計算影像 Tile。
- \[ \] Hover 不會觸發全畫布合成。
- \[ \] 背景工作提交後立即顯示工作標籤。

### 架構

- \[ \] NSH、GPUI 均可編譯。
- \[ \] 工具不依賴特定 UI 框架。
- \[ \] 新增一般工具不需要增加專屬 Intent。
- \[ \] 工具事件序列可以無 UI 測試。

---

# 九、我的最終建議

如果由我決定這份草案的下一版，我會優先增加以下八個章節。


| 優先順序 | 新增章節                 |
| ---- | -------------------- |
| P0   | Action 執行順序與失敗處理     |
| P0   | 工具生命週期與取消規則          |
| P0   | Session 與 Tool 的通知機制 |
| P0   | ToolEnv、文件版本與交易所有權   |
| P0   | 同步與背景工作的效能規範         |
| P1   | 工具選項與設定保存            |
| P1   | 輸入事件、鍵盤路由與視圖操作       |
| P1   | 遷移驗收標準與回歸測試          |


**目前不建議為了未來的 Plugin、WASM、文字輸入、多指觸控或完整濾鏡預覽，提前建立大量抽象。**

第一版最值得達成的目標，是讓現有五個工具完整遷移，再使用檢色、放大鏡及依顏色選取三個新工具驗證擴充性。如果這三個工具都能在不修改核心事件分派架構的情況下加入，就能對這份設計建立更充分的信心。

本次僅進行設計與原始碼審查，未修改草案或程式碼，也未重新執行測試及效能量測。