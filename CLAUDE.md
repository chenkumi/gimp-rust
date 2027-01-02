# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## 專案目標

用 Rust 完整替代 GIMP(參考原始碼在 `D:\GitHub\gimp-master`,僅作行為與格式參考;GIMP 交給 GEGL 函式庫做的部分,例如濾鏡運算與縮圖,看 `D:\GitHub\gegl`(0.4,GNOME 官方),不要用舊版的 `D:\GitHub\GEGL-OpenCL`)。UI 框架已定案為 NSH(`D:\GitHub\nsh-main`)。GPUI(`D:\GitHub\gpui-main`)的原型**已凍結**(見下),比較結果見 `docs/prototype-results.md`。引擎只有 `gimp-engine-mem` 一個實作(記憶體內),群組 / 文字圖層、遮罩、效果堆疊、選取、路徑、XCF 與大部分工具、濾鏡都已支援;剩下的缺口見 `docs/menu-inventory.md`、`docs/tool-roadmap.md` 與 `docs/execution-plan.md`。

## 工作區結構(兩層 workspace)

- **根 workspace**(`Cargo.toml`,`members = ["crates/*"]`):`crates/proto-common`、`crates/gimp-engine`(介面)、`crates/gimp-engine-mem`(參考實作)、`crates/gimp-cli`(命令列前端)、`crates/app-core`(與 UI 框架無關的應用層)。
- **兩個原型是各自獨立的 workspace**(各有 `[workspace]` 與自己的 `Cargo.lock`/`target`,被根 workspace `exclude`),因為 GPUI 與 NSH 的依賴龐大且互相污染。它們以 path 依賴 `D:/GitHub/gpui-main`、`D:/GitHub/nsh-main` 與 `crates/proto-common`。在根目錄執行 `cargo build` **不會**建置原型,必須 `cd` 進原型目錄。

## 架構(需讀多個檔案才看得出的部分)

- **`gimp-engine` 是命令層(對應 GIMP 的 PDB),只有型別與 trait(介面草案 v2.1);唯一實作是 `gimp-engine-mem` 垂直切片:稀疏 256px 儲存分塊 + COW、以 `Arc<State>` 為單位的 Undo、引擎內維持 512px 顯示分塊合成快取(髒區域失效)。`ProcedureContext` 的 `progress`/`is_cancelled` 是 `+ Sync`,程序可在工作執行緒內使用。**關鍵規則**:所有修改都經引擎(`execute` / `submit` / `Transaction`);**每份文件單一寫入者**(第二個交易得 `DocumentBusy`,不阻塞),Drop 未提交的交易 = 回復;外掛只能透過分塊式 `ImageAccess` 讀寫像素;查詢回傳 O(1) 的 `Arc` 快照;所有可能過期的資料都帶 `Revision`;**交易中的即時預覽**走 `RenderRequest::include_pending` + `EngineEvent::PreviewChanged`(預覽只影響畫面,不影響 `document()`/Undo/dirty;提交時接手預覽快取)(事件、`RenderBatch`、命令結果);**「有未存檔修改」看 `HistoryId`、不看 `Revision`**(Undo 回存檔狀態要恢復乾淨);非破壞性編輯是圖層上的**有序效果堆疊**(對齊 GIMP 3 的 `GimpDrawableFilter`),不是通用運算圖。型別化 `Command` 與動態 `ProcedureCall` 走同一入口;內建濾鏡與外掛實作同一組 `Procedure`/`FileFormat`/`PluginHost` trait。設計、審查意見的處理對照與待決問題見 `docs/engine-api-draft.md`,審查原文在 `docs/engine-draft-review.md`。`crates/gimp-engine/tests/contracts.rs` 鎖住不靠實作也能檢查的契約(dirty 判斷、事件投遞策略、trait 的 object safety),改介面時它們會失敗,那是在提醒這是行為變更。
- **顯示管線是「分塊 + mip + 版本號」**:`proto-common::Pyramid` 以 512px 分塊儲存 BGRA、mip 鏈到 ≤512px,每個分塊有版本號,UI 只在版本變動時重新上傳。`gimp-engine::render` 沿用同一約定,但**公開 API 刻意不含固定分塊尺寸**(顯示分塊自帶 `tile_size`;儲存分塊尺寸由引擎經 `ImageAccess::tile_size()` 回報,不可假設)。原型是顯示端的先行驗證,**尚未驗證**「引擎事件 → render thread 拉分塊」整條管線與合成成本。
- **`proto-common` 與 UI 框架無關**:視口數學(`Viewport`)、金字塔(`Pyramid`,含模糊壓力負載)、決定性的自動化基準腳本(`Bench`,同一時間 t 永遠得到同一視口,所以兩個原型的數字可直接比較)。
- **`app-core` 是兩個 UI 前端共用的應用層**:`Session`(持有引擎與文件,把工具輸入(經 `ToolHost`)與 `Intent`(圖層、濾鏡、Undo、選單式選取)轉成引擎命令,事件經 `pump()` 進 `Model`)、`TileSource`/`TileWorker`(在**背景執行緒**拉顯示分塊;絕不可在繪製執行緒同步拉,實測會卡 300–450 ms)、`Scenario`(可重現的腳本情境)、`Metrics`(意圖到畫面延遲與分幀統計)。兩個前端只負責畫面與輸入;`cargo run --profile dist -p app-core --example headless` 是無 UI 基準,`--example live_stroke` 量串流筆劃(指標事件,交易開著、畫面走即時預覽)的延遲。結果見 `docs/prototype-results.md` 第二輪。
- **GPUI 原型已凍結**:`prototypes/gpui-canvas` 停在最初提交,不再維護,**不要求它能編譯新的 `app-core`**(舊的 `Tool` 列舉與筆劃 `Intent` 已移除,所以它現在編不過)。它只作為框架比較的紀錄;新功能與遷移只做 NSH。
- **兩個原型畫同一個東西、做法不同**(GPUI 部分為凍結前的狀態):`gpui-canvas` 在 UI 執行緒用 `paint_image` 經 GPUI 紋理圖集上傳(Windows 上沒有 `paint_surface`,那只在 macOS/iOS);`nsh-canvas` 把影像與 wgpu 渲染放在 NSH 的 render thread(`GpuRenderer`),UI 執行緒只把視口當 prop 傳過去。

## 原始碼配置

- **引擎命令的套用**:`gimp-engine-mem/src/apply.rs` 只做共通檢查與分派,各領域在 `apply/{layers,channels,vector,geometry,paint,stroke,image,effects}.rs`。新增 `Command` 時加在對應檔案,並在 `apply_inner` 的分派樣式列出。
- **`Intent` 的處理**:`Session::dispatch` 依領域分到 `app-core/src/dispatch/`,每個子函式結尾自己 `refresh()`(提早 `return` 就不刷新)。
- **NSH 前端**:`lib.rs` 只留 App、啟動與共用狀態,畫面依功能分檔(`input.rs` 指標與鍵盤、`docks.rs` 停駐面板、`adjust.rs` 調整對話框、`menus.rs` 選單列…,每檔第一行說明內容)。子模組用 `use super::*;`,跨檔項目標 `pub(super)`。
- **Lint**:`cargo clippy --all-targets` 應為零警告(根工作區與 `nsh-canvas` 各跑一次)。刻意允許的規則與理由寫在 `Cargo.toml` 的 lints 區塊。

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
cargo run --profile dist -p gimp-cli -- bench    # 引擎基準:合成、快取、模糊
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
cargo build --release                                     # 開發:不做 LTO、增量編譯
cargo build --profile dist                                # 最終發佈與效能基準:lto = "fat",改一行也要重做約十分鐘
$env:CANVAS_BENCH = 1; .\target\dist\nsh-canvas.exe    # 結果寫 bench-nsh.txt;CANVAS_SIZE=WxH 可改影像大小
```

用 `Start-Process` 啟動原型時,`-ArgumentList` 不可為空(給 `--` 即可)。基準結束後程式自己退出。

## 注意事項

- **移植 GIMP 的功能時,必須先讀 GIMP 原始碼(`D:\GitHub\gimp-master`),與原始功能做功能對齊,不可只憑印象實作。** 動手前找出對應的函式與預設選項值,逐項確認:演算法、數值定義(門檻單位、色彩空間、取整)、邊界與特殊情況(透明、alpha、空結果)、工具選項的預設值。無法對齊的部分(例如尚未支援的選項)要在程式註解與 `docs/` 明寫,不要默默用自己的簡化版取代。原始碼是 GPL-3.0-or-later,逐步移植的函式屬於衍生著作,檔頭要註明來源檔案與函式名稱。測試要鎖住從原始碼讀出的具體行為(例如「差等於門檻才選」、「對稱像素的結果嚴格相同」),不要只驗證「大致合理」。

- **程式執行時訊息一律用英文**(錯誤、CLI 輸出、Undo 標籤、程序/選單/參數標籤、測試斷言),為了國際化;註解與 `docs/` 仍用繁體中文。

- **工具的指標輸入一律走 NSH 的觸控事件**(`on_touch`,滑鼠也會以觸控事件回報):有真正的按下、移動、放開與取消,右鍵拖曳(平移)不會產生觸控事件。前端只把事件轉成 `RawPointer` 交給 `Session::pointer_down / moved / up / lost`,點擊判定與事件順序由 `app-core` 的 `PointerSynth` 處理,工具不必自己補。滑鼠事件只用於平移與日後的 Hover;**不要用滑鼠事件做工具輸入**(NSH 的滑鼠事件沒有可靠的「按下」,單純點擊只有一次 `on_mouse_up`)。見 `prototypes/nsh-canvas/src/input.rs` 的 `tool_touch`。

- **耗時的操作走背景工作並立刻顯示標籤**:UI 執行緒不做可能超過約 100 ms 的事。用 `Session::start_task`(內部是 `engine.submit`),它會馬上把 `Model.task` 設成帶標籤的進度,屬性列就會顯示「名稱 百分比」;引擎的狀態事件沒有標籤,標籤由 `Shared::task_label` 補上。同時只允許一個背景工作,第二個會得到 `a task is already running`。

- **用 PowerShell 改含中文的檔案時,不要用預設編碼讀寫**(`Get-Content`/`Set-Content` 會把 UTF-8 弄壞並吞換行)。用 Edit 工具,或 `[IO.File]::ReadAllText(path, [Text.Encoding]::UTF8)` 搭配無 BOM 的 UTF-8 寫回。
- GPUI 要求最新 stable Rust(其 `rust-toolchain.toml` 指定 1.100.0),已安裝 1.100.1。NSH 的 wgpu 是 30 版,API 以其 `nsh-gpu` 重新匯出的 `wgpu` 為準。
- 原型輸出的 `bench-*.txt`、`out.txt`、`err.txt` 已在 `.gitignore`。

## NSH 前端的版面原則(`prototypes/nsh-canvas`,草稿見 `docs/uiv2.png`、`docs/color_picker.png`)

- **右側面板與停駐面板照 `docs/panel-ui-guideline.md`**(尺寸、排列順序、元件選用);下列條目在面板內與它衝突時以該文件為準。
- **整體版面**:上方選單列;中間由左到右是工具列、文件區(分頁、尺規、畫布)、右側面板;最下方狀態列。右側上半是**工具面板**,下半是圖層面板。沒有獨立的屬性列。
- **工具面板隨目前工具切換,不是固定內容**:要顏色的工具(筆刷、鉛筆、油漆桶、吸色)有 `Color` 與 `Settings` 兩個分頁,其餘工具只顯示設定、不顯示分頁列。判斷在 `uses_color()`,新增用顏色的工具時要加進去。
- **`Settings` 分頁**:最上面是工具名稱,同組有多個工具時它就是切換組內工具的下拉選單(工具列按鈕代表一組,顯示該組最近用的工具);其下各選項由上而下排,控制項依參數型態選:範圍數值用滑桿加輸入框(`value_field`)、列舉用按鈕組或下拉、數字用輸入框、布林用開關按鈕。選項從 `app-core` 的選項規格與 GIMP 的工具選項而來,不在前端另編一份。
- **透明度跟顏色一起**:`Color` 分頁含 Alpha(`Model.foreground_alpha` / `background_alpha`),繪製時引擎把顏色的 Alpha 乘進去;用顏色的工具因此**不顯示 Opacity 選項**(與 GIMP 不同,GIMP 的筆刷不透明度是獨立的工具選項);沒有顏色的橡皮擦保留 Opacity。
- **色票**:2 行 × 每行 10 格(依側欄寬度決定,不是 11);每格是不同的常用色。
- **狀態列**放:背景工作進度與訊息(含 Cancel)、游標在影像上的座標、縮放比例,也可以放控制項(例如軟打樣切換鈕)。
- **尺規**單位沿用文件的單位(Edit > Settings > Layout:px / in / cm / mm / pt / pc),不另設全域單位;換算靠文件解析度。
- **控制項用 `nsh-ui`,外觀以它的原始主題為準**(明暗跟隨 App;Gray 視同深色;只覆寫 `kit::apply_tokens` 裡的少數 token)。按鈕、勾選、下拉、欄位、提示的顏色、圓角、內距與狀態外觀都由元件決定,呼叫處不另寫樣式;包裝集中在 `kit.rs` / `ui.rs`。面板用 `Size::Sm`(28),對話框用預設尺寸(32)。替換進度見 `docs/nsh-ui-migration-plan.md`,尚未換掉的自製控制項維持舊外觀。
- **欄位寬度**只有短欄(56,短數字)與寬欄(72,座標、尺寸)兩種;尺寸欄要能輸入算式,用文字欄不用 `NumberInput`。
- **間距**:區塊(面板、列、對話框)內部 padding 一律 16(`PAD`),元件與元件之間 gap 一律 8(`GAP`),用 `.p(px(PAD))`、`.gap(px(GAP))`,不用 `gap_1`/`p_2` 這類檔位。按鈕、輸入欄位自己的內距不在此列。選單彈出視窗是例外,內距 4(`MENU_PAD`)。色票格整個算一個元件(與鄰近元件 `GAP`),格內色票之間是 4(`SWATCH_GAP`)。滑桿的拉把會超出軌道半個圓,所以滑桿左右各留 6 px(拉把半徑)邊距,否則拉把會貼住旁邊的輸入欄位。
- **自己畫的部分**(面板底色、畫布周圍、選色器、尺規、圖層樹等)的顏色與尺寸集中在 `theme.rs`,版面程式碼不直接寫數值(尺規厚度等僅用於單一元件的常數除外)。

## Reference

GIMP Source Code: "D:\GitHub\gimp-master"
GIMP GEGL Source Code: "D:\GitHub\gegl"
NSH Source Code: "D:\GitHub\nsh-main"

## Computer Use

Use `agent-desktop` to see and operate desktop apps. Before the first use, run

`agent-desktop skills get desktop` and `agent-desktop skills get platform`, and follow them.
