# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## 專案目標

用 Rust 完整替代 GIMP(參考原始碼在 `D:\GitHub\gimp-master`,僅作行為與格式參考)。UI 框架已定案為 NSH(`D:\GitHub\nsh-main`)。GPUI(`D:\GitHub\gpui-main`)的原型**已凍結**(見下),比較結果見 `docs/prototype-results.md`。目前處於「介面草案 v2.1 + 記憶體內參考引擎(垂直切片)+ 畫布原型」階段;引擎只有 `gimp-engine-mem` 這個切片,不支援群組/文字圖層、遮罩、效果堆疊、選取、XCF。

## 工作區結構(兩層 workspace)

- **根 workspace**(`Cargo.toml`,`members = ["crates/*"]`):`crates/proto-common`、`crates/gimp-engine`(介面)、`crates/gimp-engine-mem`(參考實作)、`crates/gimp-cli`(命令列前端)、`crates/app-core`(與 UI 框架無關的應用層)。
- **兩個原型是各自獨立的 workspace**(各有 `[workspace]` 與自己的 `Cargo.lock`/`target`,被根 workspace `exclude`),因為 GPUI 與 NSH 的依賴龐大且互相污染。它們以 path 依賴 `D:/GitHub/gpui-main`、`D:/GitHub/nsh-main` 與 `crates/proto-common`。在根目錄執行 `cargo build` **不會**建置原型,必須 `cd` 進原型目錄。

## 架構(需讀多個檔案才看得出的部分)

- **`gimp-engine` 是命令層(對應 GIMP 的 PDB),只有型別與 trait(介面草案 v2.1);唯一實作是 `gimp-engine-mem` 垂直切片:稀疏 256px 儲存分塊 + COW、以 `Arc<State>` 為單位的 Undo、引擎內維持 512px 顯示分塊合成快取(髒區域失效)。`ProcedureContext` 的 `progress`/`is_cancelled` 是 `+ Sync`,程序可在工作執行緒內使用。**關鍵規則**:所有修改都經引擎(`execute` / `submit` / `Transaction`);**每份文件單一寫入者**(第二個交易得 `DocumentBusy`,不阻塞),Drop 未提交的交易 = 回復;外掛只能透過分塊式 `ImageAccess` 讀寫像素;查詢回傳 O(1) 的 `Arc` 快照;所有可能過期的資料都帶 `Revision`;**交易中的即時預覽**走 `RenderRequest::include_pending` + `EngineEvent::PreviewChanged`(預覽只影響畫面,不影響 `document()`/Undo/dirty;提交時接手預覽快取)(事件、`RenderBatch`、命令結果);**「有未存檔修改」看 `HistoryId`、不看 `Revision`**(Undo 回存檔狀態要恢復乾淨);非破壞性編輯是圖層上的**有序效果堆疊**(對齊 GIMP 3 的 `GimpDrawableFilter`),不是通用運算圖。型別化 `Command` 與動態 `ProcedureCall` 走同一入口;內建濾鏡與外掛實作同一組 `Procedure`/`FileFormat`/`PluginHost` trait。設計、審查意見的處理對照與待決問題見 `docs/engine-api-draft.md`,審查原文在 `docs/engine-draft-review.md`。`crates/gimp-engine/tests/contracts.rs` 鎖住不靠實作也能檢查的契約(dirty 判斷、事件投遞策略、trait 的 object safety),改介面時它們會失敗,那是在提醒這是行為變更。
- **顯示管線是「分塊 + mip + 版本號」**:`proto-common::Pyramid` 以 512px 分塊儲存 BGRA、mip 鏈到 ≤512px,每個分塊有版本號,UI 只在版本變動時重新上傳。`gimp-engine::render` 沿用同一約定,但**公開 API 刻意不含固定分塊尺寸**(顯示分塊自帶 `tile_size`;儲存分塊尺寸由引擎經 `ImageAccess::tile_size()` 回報,不可假設)。原型是顯示端的先行驗證,**尚未驗證**「引擎事件 → render thread 拉分塊」整條管線與合成成本。
- **`proto-common` 與 UI 框架無關**:視口數學(`Viewport`)、金字塔(`Pyramid`,含模糊壓力負載)、決定性的自動化基準腳本(`Bench`,同一時間 t 永遠得到同一視口,所以兩個原型的數字可直接比較)。
- **`app-core` 是兩個 UI 前端共用的應用層**:`Session`(持有引擎與文件,把 `Intent` 轉成引擎命令,事件經 `pump()` 進 `Model`)、`TileSource`/`TileWorker`(在**背景執行緒**拉顯示分塊;絕不可在繪製執行緒同步拉,實測會卡 300–450 ms)、`Scenario`(可重現的腳本情境)、`Metrics`(意圖到畫面延遲與分幀統計)。兩個前端只負責畫面與輸入;`cargo run --release -p app-core --example headless` 是無 UI 基準,`--example live_stroke` 量串流筆劃(`Intent::StrokeStart/Move/End/Cancel`,交易開著、畫面走即時預覽)的延遲。結果見 `docs/prototype-results.md` 第二輪。
- **GPUI 原型已凍結**:`prototypes/gpui-canvas` 停在最初提交,不再維護,**不要求它能編譯新的 `app-core`**(`Tool` 列舉與 `Intent` 一旦移除它就會編不過)。它只作為框架比較的紀錄;新功能與遷移只做 NSH。
- **兩個原型畫同一個東西、做法不同**(GPUI 部分為凍結前的狀態):`gpui-canvas` 在 UI 執行緒用 `paint_image` 經 GPUI 紋理圖集上傳(Windows 上沒有 `paint_surface`,那只在 macOS/iOS);`nsh-canvas` 把影像與 wgpu 渲染放在 NSH 的 render thread(`GpuRenderer`),UI 執行緒只把視口當 prop 傳過去。

## 指令(PowerShell)

`cargo` 不在預設 PATH,且 C 槽空間很小(約 6 GB),**工具鏈與快取刻意放 D 槽**。每個 session 先設:

```powershell
$env:Path += ";$env:USERPROFILE\.cargo\bin"
$env:CARGO_HOME = "D:\cargo-home"
```

根 workspace:

```powershell
cargo test -p proto-common                       # 全部測試
cargo test -p proto-common blur_bumps_versions   # 單一測試(名稱子字串)
cargo check -p gimp-engine
cargo test --workspace                           # 契約 + 引擎切片(tests/slice.rs)+ proto-common
cargo run --release -p gimp-cli -- bench         # 引擎基準:合成、快取、模糊
cargo run --release -p gimp-cli -- blur in.png out.png --radius 8
```

GPUI 原型(`prototypes/gpui-canvas`,已凍結,指令僅供重現當時的比較):

```powershell
cargo build --release
.\target\release\gpui-canvas.exe --bench         # 自動化基準,約 12 秒,結果寫 bench-gpui.txt
$env:CANVAS_BASELINE = 1                         # 不畫分塊,量框架自己的幀節奏
```

NSH 原型(`prototypes/nsh-canvas`)額外需要 LLVM(QuickJS 綁定要 libclang):

```powershell
$env:Path += ";D:\LLVM\bin"; $env:LIBCLANG_PATH = "D:\LLVM\bin"; $env:RUST_MIN_STACK = "268435456"
cargo build --release
$env:CANVAS_BENCH = 1; .\target\release\nsh-canvas.exe    # 結果寫 bench-nsh.txt;CANVAS_SIZE=WxH 可改影像大小
```

用 `Start-Process` 啟動原型時,`-ArgumentList` 不可為空(給 `--` 即可)。基準結束後程式自己退出。

## 注意事項

- **移植 GIMP 的功能時,必須先讀 GIMP 原始碼(`D:\GitHub\gimp-master`),與原始功能做功能對齊,不可只憑印象實作。** 動手前找出對應的函式與預設選項值,逐項確認:演算法、數值定義(門檻單位、色彩空間、取整)、邊界與特殊情況(透明、alpha、空結果)、工具選項的預設值。無法對齊的部分(例如尚未支援的選項)要在程式註解與 `docs/` 明寫,不要默默用自己的簡化版取代。原始碼是 GPL-3.0-or-later,逐步移植的函式屬於衍生著作,檔頭要註明來源檔案與函式名稱。測試要鎖住從原始碼讀出的具體行為(例如「差等於門檻才選」、「對稱像素的結果嚴格相同」),不要只驗證「大致合理」。

- **程式執行時訊息一律用英文**(錯誤、CLI 輸出、Undo 標籤、程序/選單/參數標籤、測試斷言),為了國際化;註解與 `docs/` 仍用繁體中文。

- **NSH 的「點一下」不會產生拖曳事件**:`on_mouse_move` 只在按住且移動時才帶 `pressed_button`,而且沒有可靠的「按下」事件。滑鼠沒動的單純點擊,只會收到一次 `on_mouse_up`。所以需要「點擊」語意的工具(魔術棒、點一下取消選取)必須在 `on_mouse_up` 處理:先看有沒有拖曳起點(移動事件記下的),**沒有就把放開的位置當作起點與終點**,並用 `e.button == Some(MouseButton::Left)` 排除右鍵放開(右鍵是平移),修飾鍵(Shift/Ctrl)也從放開事件讀。需要拖曳的工具(矩形、橢圓、筆刷)照舊在移動事件裡開始。實作見 `prototypes/nsh-canvas/src/lib.rs` 的 `finish_selection`。若只在移動事件裡記起點,點擊會悄悄沒有任何反應(沒有錯誤、沒有訊息)。

- **耗時的操作走背景工作並立刻顯示標籤**:UI 執行緒不做可能超過約 100 ms 的事。用 `Session::start_task`(內部是 `engine.submit`),它會馬上把 `Model.task` 設成帶標籤的進度,屬性列就會顯示「名稱 百分比」;引擎的狀態事件沒有標籤,標籤由 `Shared::task_label` 補上。同時只允許一個背景工作,第二個會得到 `a task is already running`。

- **用 PowerShell 改含中文的檔案時,不要用預設編碼讀寫**(`Get-Content`/`Set-Content` 會把 UTF-8 弄壞並吞換行)。用 Edit 工具,或 `[IO.File]::ReadAllText(path, [Text.Encoding]::UTF8)` 搭配無 BOM 的 UTF-8 寫回。
- GPUI 要求最新 stable Rust(其 `rust-toolchain.toml` 指定 1.100.0),已安裝 1.100.1。NSH 的 wgpu 是 30 版,API 以其 `nsh-gpu` 重新匯出的 `wgpu` 為準。
- 原型輸出的 `bench-*.txt`、`out.txt`、`err.txt` 已在 `.gitignore`。
