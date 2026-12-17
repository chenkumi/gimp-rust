# 引擎介面草案 — 架構審查

我閱讀了 [engine-api-draft.md](http://engine-api-draft.md) (./docs/[engine-api-draft.md](http://engine-api-draft.md))，並逐一檢視 `crates/gimp-engine/src/` 的實際 Rust 介面。

如果以**完整替代 GIMP，並且支撐未來十年以上的功能演進**為目標，我認為目前的架構方向值得保留，但有幾個核心設計需要在正式實作前調整。

我最關心的是影像資料模型、交易一致性、非破壞性編輯，以及大規模運算的能力。這些地方一旦建立大量實作，日後修改的成本會非常高。

---

## 一、整體評價

以下是我對目前草案設計成熟度的主觀評估，並非實測結果。


| 設計項目         | 評分   | 評價              |
| ------------ | ----: | --------------- |
| UI 與引擎解耦     | 9/10 | 方向正確            |
| Command 命令架構 | 9/10 | 值得保留            |
| Rust 型別設計    | 8/10 | 清楚且具擴充性         |
| 外掛架構         | 7/10 | 基礎良好，執行契約仍需補強   |
| 分塊渲染         | 8/10 | 已有原型驗證          |
| 多執行緒設計       | 5/10 | 缺乏明確的一致性規則      |
| Undo / Redo  | 5/10 | 交易生命週期尚未完整      |
| 像素儲存         | 4/10 | 大型影像處理能力不足      |
| 色彩管理         | 4/10 | 尚未建立完整色彩模型      |
| 非破壞性編輯       | 3/10 | 缺少運算圖設計         |
| GPU 運算擴充     | 4/10 | 目前主要考慮顯示端       |
| 檔案格式相容性      | 4/10 | 文件模型不足以完整保存複雜內容 |


**整體評價：7/10，適合作為第一版架構草案，尚不適合凍結為長期穩定 API。**

---

# 二、我認為做得非常好的地方

## 1. 引擎獨立於 UI 框架

這是目前最重要且正確的決策。

```
       Desktop UI
           │
CLI ─── Engine ─── Scripts
           │
        Plugins

```

即使未來 NSH 或 GPUI 出現技術限制，引擎仍然可以繼續使用。

這也讓以下能力自然具備發展空間：

- 無頭模式（Headless）
- 批次影像處理
- 自動化測試
- Python / Lua 腳本
- AI Agent 操作
- MCP 整合
- 遠端影像處理服務

**建議將 UI 框架無關性列為永久架構原則。**

核心引擎的公開介面也應避免直接依賴 NSH、GPUI、wgpu 或特定非同步執行環境。

## 2. 統一 Command 入口

[command.rs](http://command.rs) (./crates/gimp-engine/src/[command.rs](http://command.rs)) 中的設計值得保留。

```
engine.execute(Command::AddLayer { ... })?;

engine.execute(Command::Fill { ... })?;

engine.execute(Command::ApplyFilter { ... })?;

```

統一命令入口讓引擎能集中管理：

- Undo / Redo
- 參數驗證
- 操作權限
- 事件通知
- 操作紀錄
- 巨集錄製
- 自動化測試
- 操作重播

尤其是同時保留型別化 `Command` 與動態 `ProcedureCall`，兼顧 Rust 編譯期檢查與外掛擴充能力。

這部分不需要大幅重寫。

## 3. 唯讀快照

[model.rs](http://model.rs) (./crates/gimp-engine/src/[model.rs](http://model.rs)) 的設計：

```
pub type DocumentSnapshot = Arc<DocumentInfo>;

```

非常適合桌面影像編輯軟體。

UI 可以持有某個時間點的文件資訊，避免長時間持有引擎內部的鎖。

但要注意，`Arc` 本身只提供共享所有權，並不保證建立或取得快照時不會阻塞。實作階段仍須控制快照建立成本，並避免每次筆刷取樣都複製完整圖層樹。

## 4. 分塊版本號及事件驅動渲染

這是目前專案最有價值的技術驗證之一。

```
修改影像
    ↓
標記受影響區域
    ↓
更新分塊版本
    ↓
發送變更事件
    ↓
UI 取得變動分塊
    ↓
更新 GPU 紋理

```

原型已證明這個方向在大型影像顯示上具有可行性。

建議保留這套基本機制。

---

# 三、正式實作前，我認為必須解決的八個問題

## 🔴 P0-1：缺少非破壞性影像運算架構

這是我認為目前最大的架構風險。

目前的設計主要圍繞：

```
Command::ApplyFilter {
    doc,
    layer,
    filter,
    region,
}

```

以及：

```
ImageAccess::read()
ImageAccess::write()

```

這很自然地導向直接修改像素的破壞性編輯模式。

假設使用者執行以下操作：

```
原始影像
  ↓
高斯模糊 5px
  ↓
亮度調整
  ↓
色彩曲線
  ↓
銳化

```

之後使用者想將第一個高斯模糊調整成 10px。

如果沒有保留各階段的運算關係，就必須依賴歷史紀錄、原始副本或重新執行後續操作。

### 我的建議：導入影像運算圖（Operation Graph）

```
             Raster Source
                   │
            Gaussian Blur
              radius = 5
                   │
              Brightness
                   │
                Curves
                   │
                Sharpen
                   │
                Output

```

當參數改變時，只讓受影響的下游運算與快取失效。

概念介面可以是：

```
pub trait ImageOperation: Send + Sync {
    fn required_input_region(
        &self,
        output: Rect,
    ) -> Rect;

    fn process(
        &self,
        context: &mut OperationContext<'_>,
    ) -> Result<()>;
}

```

其中 `required_input_region` 很重要。例如高斯模糊計算一個分塊時，需要讀取相鄰分塊的像素，否則分塊交界可能出現接縫。

這個方向可以逐步支援：

- 非破壞性濾鏡
- 調整圖層
- 即時濾鏡預覽
- 延遲運算
- 局部重新計算
- CPU / GPU 運算切換
- 運算結果快取

**不需要在第一版完成整套運算圖，但現在就應該保留其架構位置。**

---

## 🔴 P0-2：像素儲存模型需要重新設計

目前 [extension.rs](http://extension.rs) (./crates/gimp-engine/src/[extension.rs](http://extension.rs))：

```
pub struct PixelBuffer {
    pub size: Size,
    pub format: PixelFormat,
    pub data: Vec<u8>,
}

```

作為外部資料交換格式，這個設計合理。

如果把它當成核心影像儲存模型，長期會遇到嚴重的記憶體問題。

### 實際記憶體需求

以目前原型的 8000 × 6000 影像為例：


| 格式       | 單一圖層    | 20 個完整圖層  |
| -------- | -------: | ---------: |
| RGBA8    | 183 MiB | 3.58 GiB  |
| RGBA16   | 366 MiB | 7.15 GiB  |
| RGBA F32 | 732 MiB | 14.31 GiB |


以上尚未計入：

- Undo 歷史
- 合成結果
- Mipmap
- GPU 紋理
- 濾鏡暫存
- 選取遮罩
- 圖層遮罩

### 我的建議：以 Tile 為核心儲存單位

```
Document
 └── Layer
      └── TileStore
           ├── Tile (0,0)
           ├── Tile (1,0)
           ├── Tile (2,0)
           └── ...

```

概念設計：

```
pub struct TileStore {
    tiles: HashMap<TileKey, Arc<Tile>>,
}

pub struct Tile {
    format: PixelFormat,
    version: u64,
    data: TileData,
}

```

搭配：

- Copy-on-Write
- Sparse Storage
- Memory Budget
- LRU Cache
- Disk Swap
- Tile Compression

例如一個完全透明的新圖層，即使尺寸是 30000 × 30000，也可以只建立圖層描述資訊，等實際寫入時再配置分塊。

### 特別注意：儲存分塊與顯示分塊應分開

目前 `TILE_SIZE = 512` 已有顯示端的原型經驗。

但不同用途可能適合不同大小。


| 用途     | 建議初始測試尺寸              |
| ------ | --------------------- |
| 核心像素儲存 | 128 × 128 / 256 × 256 |
| GPU 顯示 | 512 × 512             |
| 筆刷局部修改 | 64 × 64 / 128 × 128   |
| 濾鏡運算   | 依演算法決定                |


這些尺寸需要透過 benchmark 決定。不要讓 512px 成為整個引擎不可改變的限制。

---

## 🔴 P0-3：交易機制存在多執行緒一致性風險

目前 [engine.rs](http://engine.rs) (./crates/gimp-engine/src/[engine.rs](http://engine.rs))：

```
fn begin_transaction(
    &self,
    doc: DocId,
    label: &str,
) -> Result<()>;

fn end_transaction(
    &self,
    doc: DocId,
) -> Result<()>;

```

同時：

```
pub trait Engine: Send + Sync

```

這兩者搭配時，存在一個尚未解決的問題。

假設兩個執行緒同時操作同一份文件：

```
時間    UI 執行緒             腳本執行緒

 T1     begin_transaction
 T2     StrokeBegin
 T3                          AddLayer
 T4     StrokeSegment
 T5                          Fill
 T6     StrokeEnd
 T7     end_transaction

```

按照目前的介面說明，腳本的操作可能被合併到使用者的筆劃 Undo 中。

當使用者按下 Ctrl+Z，可能連腳本建立的圖層也一起消失。

另一個問題是：

```
engine.begin_transaction(doc, "畫筆")?;

engine.execute(command_a)?;
engine.execute(command_b)?; // 如果此處失敗

engine.end_transaction(doc)?;

```

一旦中途發生錯誤，交易可能永遠沒有結束。

### 我的建議：明確的交易所有權與 RAII

```
let mut tx = engine.transaction(doc, "畫筆")?;

tx.execute(command_a)?;
tx.execute(command_b)?;

tx.commit()?;

```

交易物件應具備：

- 唯一 `TransactionId`
- 明確的文件所有權
- `commit()`
- `rollback()`
- 未提交時 Drop 自動中止
- 明確的衝突處理規則

同一文件第一版可以採用：

> 單一寫入者，多個快照讀取者。

不同文件允許並行修改，同一文件的寫入依序提交。長時間濾鏡運算則可以在不可變快照上平行執行，提交時檢查版本是否仍然有效。

---

## 🔴 P0-4：Undo 必須建立在完整的資料版本模型上

目前 [undo.rs](http://undo.rs) (./crates/gimp-engine/src/[undo.rs](http://undo.rs)) 只定義了 UI 可見的狀態，這個邊界很好。

但內部實作方案應該盡早確立。

我不建議主要依賴以下兩種方式：

- 每次操作保存完整圖層副本
- 每次操作只保存反向命令

完整副本耗用大量記憶體，反向命令則很難精確還原模糊、縮放、色彩轉換及外掛產生的結果。

### 建議使用分塊版本共享

```
修改前

Layer ── A ── B ── C ── D

修改 B 後

舊版本 ── A ── B  ── C ── D
           │          │    │
新版本 ── A ── B' ── C ── D

```

只有修改過的分塊需要額外配置。

```
pub struct TileChange {
    pub key: TileKey,
    pub before: Option<Arc<Tile>>,
    pub after: Option<Arc<Tile>>,
}

```

同時保存圖層結構、屬性、遮罩及運算圖等非像素變更。

還需要明確區分三種概念：


| 概念             | 用途            |
| -------------- | ------------- |
| `Revision`     | 單調遞增，判斷資料是否過期 |
| `HistoryId`    | 識別目前所在的歷史狀態   |
| `SavedStateId` | 識別最後成功儲存的歷史狀態 |


假設使用者儲存文件後畫了一筆，再 Undo 回儲存狀態，`dirty` 應該能恢復為 `false`，即使 `revision` 已經增加。

這是單靠目前的 `revision` 很難正確處理的情境。

---

## 🔴 P0-5：色彩管理需要提前定義

目前 [model.rs](http://model.rs) (./crates/gimp-engine/src/[model.rs](http://model.rs))：

```
pub enum PixelFormat {
    Gray8,
    Rgba8,
    Rgba16,
    RgbaF32,
}

```

以及：

```
pub color_profile: Option<String>

```

對於原型而言足夠，但距離專業影像編輯軟體仍有很大差距。

以下概念應該分開：


| 概念          | 例子                        |
| ----------- | ------------------------- |
| 色彩模型        | RGB、Gray、CMYK             |
| 通道精度        | U8、U16、F16、F32            |
| 色彩空間        | sRGB、Display P3、Adobe RGB |
| 傳遞函數        | Linear、sRGB、PQ、HLG        |
| Alpha 表示    | Straight、Premultiplied    |
| ICC Profile | 實際描述檔資料或識別碼               |


概念設計：

```
pub struct PixelFormat {
    pub model: ColorModel,
    pub precision: Precision,
    pub alpha: AlphaMode,
}

pub struct ColorSpace {
    pub profile: ProfileId,
    pub transfer: TransferFunction,
}

```

目前 [render.rs](http://render.rs) (./crates/gimp-engine/src/[render.rs](http://render.rs)) 固定輸出：

```
pub bgra: Arc<[u8]>

```

其規格為 sRGB BGRA8、預乘 Alpha。

建議第一版繼續使用它作為顯示輸出，同時讓核心運算保留更高精度及原始色彩資訊。

```
原始影像色彩空間
        ↓
指定的運算與混合色彩空間
        ↓
高精度圖層合成
        ↓
顯示色彩轉換
        ↓
BGRA8 / RGBA16F
        ↓
螢幕

```

應特別定義混合模式的運算空間。線性光與非線性編碼下進行混合，結果可能不同，這會直接影響與 GIMP 的行為相容性。

---

## 🟠 P1-6：長時間任務與取消介面需要調整

目前：

```
fn execute(
    &self,
    command: Command,
) -> Result<CommandOutcome>;

fn cancel(&self, task: TaskId);

```

問題在於 `execute()` 是阻塞式呼叫，而 `TaskId` 目前只能經由 `Progress` 事件取得。

這會產生幾個問題：

- 第一個進度事件發出前，呼叫者無法可靠取消。
- 同時執行多個相同濾鏡時，難以辨識任務來源。
- 尚未明確定義排隊中、執行中與提交中的取消行為。
- 長時間任務失敗時，缺少完整的生命週期通知。

### 建議同時提供同步與任務介面

```
pub trait Engine: Send + Sync {
    fn execute(
        &self,
        command: Command,
    ) -> Result<CommandOutcome>;

    fn submit(
        &self,
        command: Command,
    ) -> Result<TaskHandle>;
}

```

```
let task = engine.submit(command)?;

let id = task.id();

task.cancel();

let result = task.wait();

```

任務狀態可以明確定義為：

```
pub enum TaskState {
    Queued,
    Running,
    Cancelling,
    Committing,
    Completed,
    Cancelled,
    Failed,
}

```

UI 可以使用 `submit()`，CLI 可以使用 `execute()`。

引擎內部可以自行選擇執行緒池、Rayon 或其他排程器，不需要讓 UI 框架決定引擎的執行模型。

---

## 🟠 P1-7：事件與渲染版本存在一致性缺口

目前：

```
PixelsChanged {
    doc: DocId,
    region: Rect,
}

```

這個事件缺少文件版本。

以及：

```
fn tile_versions(...);

fn render_tiles(...);

```

兩次呼叫之間，文件可能已再次被修改。

此外，`RenderRequest` 只有矩形範圍，尚未提供直接指定一組離散變動分塊的介面。

### 建議將版本資訊貫穿整個渲染流程

```
PixelsChanged {
    doc: DocId,
    revision: Revision,
    region: Rect,
}

```

```
pub struct RenderBatch {
    pub revision: Revision,
    pub tiles: Vec<RenderedTile>,
}

```

並增加：

```
fn render_changed_tiles(
    &self,
    request: &RenderRequest,
    known: &[TileVersion],
) -> Result<RenderBatch>;

```

引擎在一致的快照上判斷版本並取得分塊，UI 也能辨識過期的非同步渲染結果。

另外，現在使用的是：

```
std::sync::mpsc::Receiver<EngineEvent>

```

需要注意事件佇列的容量及背壓策略。

高頻筆刷可能每秒產生大量事件，建議根據類型採用不同策略。


| 事件               | 建議策略      |
| ---------------- | --------- |
| PixelsChanged    | 合併髒區域     |
| Progress         | 保留最新進度    |
| StructureChanged | 合併並保留最新版本 |
| DocumentClosed   | 保證送達      |
| TaskFailed       | 保證送達      |
| UndoChanged      | 合併通知      |


若訂閱者落後太多，應提供重新同步機制，避免事件佇列無限制成長。

---

## 🟠 P1-8：檔案格式模型無法完整保存複雜文件

目前 [extension.rs](http://extension.rs) (./crates/gimp-engine/src/[extension.rs](http://extension.rs))：

```
pub struct LoadedLayer {
    pub name: String,
    pub offset: (i32, i32),
    pub pixels: PixelBuffer,
    pub visible: bool,
    pub opacity: f32,
}

```

這個模型尚未表達：

- 圖層群組
- 混合模式
- 圖層遮罩
- 文字圖層內容
- 向量路徑
- 選取與通道
- 非破壞性濾鏡
- 文件中繼資料
- ICC 描述檔內容
- 未知格式擴充資料

即使 XCF 解析器正確讀取上述資訊，也沒有完整的介面可以傳給引擎。

### 建議區分三種檔案操作


| 操作          | 責任          |
| ----------- | ----------- |
| Open / Save | 完整保存可編輯文件   |
| Import      | 將外部格式轉入內部模型 |
| Export      | 輸出指定格式的影像結果 |


例如：

```
Command::SaveDocument { ... }

Command::ExportImage { ... }

Command::ImportLayers { ... }

```

同時提供格式能力描述：

```
pub struct FormatCapabilities {
    pub layers: bool,
    pub masks: bool,
    pub groups: bool,
    pub text: bool,
    pub high_precision: bool,
    pub color_profiles: bool,
    pub animation: bool,
}

```

當目標格式無法保留部分內容時，引擎應該能在寫入前回報可能遺失的資訊。

這對完整替代 GIMP 的目標非常重要。

---

# 四、我建議的長期引擎架構

目前的 `gimp-engine` 已經是很好的公開 API 起點。建議未來逐步演進為以下架構。

```
┌──────────────────────────────────────────────┐
│              Application Layer               │
│     Desktop UI / CLI / Scripts / MCP         │
└──────────────────────┬───────────────────────┘
                       │
┌──────────────────────▼───────────────────────┐
│                Engine API                    │
│ Command / Query / Event / Task / Transaction │
└──────────────────────┬───────────────────────┘
                       │
┌──────────────────────▼───────────────────────┐
│                 Engine Core                  │
│ Document / Layer / Selection / History       │
│ Validation / Scheduling / Revision          │
└──────────┬───────────┬───────────┬───────────┘
           │           │           │
     ┌─────▼────┐ ┌────▼─────┐ ┌───▼──────────┐
     │Operation │ │ Extension│ │ File Format  │
     │  Graph   │ │ Registry │ │ XCF/PNG/...  │
     └─────┬────┘ └────┬─────┘ └───┬──────────┘
           │           │           │
┌──────────▼───────────▼───────────▼───────────┐
│               Image Processing               │
│ Filter / Brush / Transform / Composite       │
│ Color Management / Sampling / Mask           │
└──────────┬───────────────────────┬───────────┘
           │                       │
     ┌─────▼──────┐         ┌──────▼──────┐
     │ CPU Backend│         │ GPU Backend │
     │ SIMD/Rayon │         │    wgpu     │
     └─────┬──────┘         └──────┬──────┘
           │                       │
┌──────────▼───────────────────────▼───────────┐
│                Tile Storage                  │
│ COW / Sparse / Cache / Memory Budget / Swap │
└──────────────────────────────────────────────┘

```

### 建議的 Crate 劃分


| Crate            | 責任              |
| ---------------- | --------------- |
| `gimp-engine`    | 公開 API、命令、事件、型別 |
| `gimp-core`      | 文件狀態、命令分派、交易與歷史 |
| `gimp-tiles`     | 像素分塊、記憶體及快取     |
| `gimp-graph`     | 非破壞性運算圖         |
| `gimp-color`     | 色彩管理及格式轉換       |
| `gimp-composite` | 圖層混合、合成與遮罩      |
| `gimp-filters`   | 內建影像處理演算法       |
| `gimp-brush`     | 筆刷與繪圖引擎         |
| `gimp-gpu`       | GPU 運算後端        |
| `gimp-formats`   | 檔案格式支援          |
| `gimp-plugin`    | 外掛探索、執行及通訊      |
| `gimp-cli`       | 命令列             |
| `gimp-ui`        | 桌面應用程式          |


這是長期的責任劃分。現階段不建議一次建立全部 crate，應先以模組實作，待依賴關係與邊界穩定後再拆分。

---

# 五、針對草案原有八個待決問題的建議


| 待決問題        | 我的建議                                    | 優先級 |
| ----------- | --------------------------------------- | --- |
| 同步 vs 非同步   | 同時提供 `execute` 和 `submit`，保持 runtime 獨立 | P1  |
| 像素儲存格式      | Tile Store + Copy-on-Write + 分塊存取       | P0  |
| 色彩管理        | 分離像素格式、色彩空間、精度及 Alpha                   | P0  |
| 圖層種類        | v1 實作 Raster、Group，預留非破壞性運算             | P0  |
| 選取遮罩        | 建立獨立 Mask 模型，複雜選取透過程序產生                 | P1  |
| Undo 粒度與記憶體 | 分塊版本共享 + 結構變更紀錄 + 記憶體預算                 | P0  |
| 多執行緒語意      | 每文件單一寫入者、快照讀取、明確交易所有權                   | P0  |
| 程序名稱與版本     | 分離穩定 Procedure ID 與 API Version         | P2  |


程序版本部分，我建議：

```
pub struct ProcedureId {
    pub namespace: String,
    pub name: String,
}

pub struct ProcedureVersion {
    pub major: u16,
    pub minor: u16,
}

```

讓程序識別碼、介面相容版本和外掛自身版本可以獨立演進。

---

# 六、草案目前還缺少的能力

除了文件提出的八個問題，我認為還有以下項目應納入長期規劃。


| 能力              | 重要性 | 原因              |
| --------------- | --- | --------------- |
| 非破壞性運算圖         | 極高  | 決定未來編輯模型        |
| 記憶體預算管理         | 極高  | 大型影像穩定性         |
| 自動儲存與崩潰復原       | 極高  | 保護使用者工作成果       |
| CPU / GPU 後端抽象  | 高   | 避免運算架構被硬體綁定     |
| 濾鏡即時預覽          | 高   | 互動式編輯體驗         |
| 文件完整性驗證         | 高   | 避免損壞文件或循環圖層     |
| Golden Image 測試 | 高   | 驗證與 GIMP 的輸出相容性 |
| 外掛資源限制          | 高   | 防止外掛拖垮主程式       |
| 操作錄製與重播         | 中   | 自動化及問題重現        |
| 文件模型版本遷移        | 中   | 長期格式相容性         |


其中我特別建議儘早建立 **Golden Image 測試系統**。

既然本機已有 `D:\GitHub\gimp-master`，可以將原版 GIMP 作為行為驗證的參考來源。

```
相同輸入影像
       │
   ┌───┴───────────┐
   ▼               ▼
原版 GIMP       Rust Engine
   │               │
   ▼               ▼
參考結果         實際結果
   │               │
   └───────┬───────┘
           ▼
      Pixel Diff
      誤差分析

```

不同演算法可以分別設定驗收標準，例如整數像素操作要求完全一致，浮點運算則使用經過驗證的誤差容許範圍。

這能讓專案逐步建立可量化的功能相容性。

---

# 七、我建議的實作順序

我會稍微調整原草案建議的下一步。

原草案希望先建立 `gimp-engine-mem`，驗證基本操作。這個方向合理，但我建議最小引擎從一開始就使用分塊儲存，降低未來重新設計的成本。

## Phase 1 — 核心資料基礎

- PixelFormat 與 ColorSpace
- TileStore
- Sparse Tile
- Copy-on-Write
- Revision
- Transaction
- Undo / Redo

**驗收目標：** 能在大型透明圖層上局部修改，記憶體配置與修改範圍成比例，並且精確復原。

## Phase 2 — 最小可用引擎

- NewDocument
- AddLayer / RemoveLayer
- Fill
- SetLayer
- Layer Composite
- Selection Mask
- Render Tiles
- CLI

**驗收目標：** 不依賴 GUI，即可完成多圖層建立、編輯、合成與復原。

## Phase 3 — 影像運算架構驗證

- Operation Graph
- Gaussian Blur
- Brightness / Contrast
- 非破壞性濾鏡
- 局部快取失效
- Task Cancellation

**驗收目標：** 修改濾鏡參數後可以重新產生正確結果，取消操作不留下部分修改。

## Phase 4 — 實際桌面編輯器

- NSH / GPUI 選型驗證
- 圖層面板
- 工具箱
- 屬性欄
- 畫布整合
- 筆刷輸入
- PNG / JPEG

**驗收目標：** 使用者可以開啟圖片、繪圖、調整圖層、套用濾鏡、復原及匯出。

## Phase 5 — 專業能力與相容性

- XCF
- 進階色彩管理
- GPU 運算
- 外掛宿主
- 文字與向量
- 自動儲存
- 大型文件最佳化

---

# 八、最終結論

如果我是這個專案的技術架構負責人，我會做出以下決策。

### 保留

- `Engine` 公開介面
- 統一 Command 架構
- Procedure 擴充機制
- 唯讀 DocumentSnapshot
- 事件驅動 UI
- 分塊版本渲染
- UI 框架獨立性

### 優先重新設計

- 像素儲存模型
- 交易與並行一致性
- Undo / Redo 資料基礎
- 色彩管理
- 非破壞性運算架構
- 文件格式保存模型

### 暫緩決定

- 最終 UI 框架
- 外掛執行環境
- GPU 運算後端細節
- 全部圖層種類
- 完整的 Crate 拆分

---

**我最重要的建議是，將這個專案定位為「以 Rust 建立現代化影像處理引擎，並在其上實作完整的 GIMP 替代軟體」。**

目前的 `gimp-engine` 已經建立了不錯的命令與應用程式介面。接下來最值得投入的工作，是建立能夠支撐整個產品生命週期的影像資料與運算架構。

尤其是以下四項：

1. **Tile-based Storage — 分塊儲存**
2. **Copy-on-Write — 寫入時複製**
3. **Transactional Editing — 交易式編輯**
4. **Non-destructive Operation Graph — 非破壞性運算圖**

這四項將直接影響未來的效能、穩定性、擴充性及專業影像編輯能力。

本次為靜態架構審查，尚未執行效能測試或逐項比對原版 GIMP 原始碼，亦未修改任何專案檔案。