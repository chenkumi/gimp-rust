# 引擎介面草案 v2.1(`crates/gimp-engine`)

`gimp-engine` 只有型別與 trait,用來把「前端、核心、外掛」之間的契約講清楚。
`crates/gimp-engine-mem` 是**記憶體內參考實作(垂直切片)**,`crates/gimp-cli` 是它的命令列前端;兩者的存在是為了驗證本介面(結果見文末〈垂直切片驗證結果〉)。
`cargo test --workspace` 通過:契約 5 項、切片 17 項、proto-common 8 項。

**v2.1 相對 v2 只有一處介面變動**(切片驗證時發現):`ProcedureContext::progress` 與 `is_cancelled` 加上 `Sync` 界限,程序才能在工作執行緒內回報進度、檢查取消。

v2 吸收了 [`engine-draft-review.md`](engine-draft-review.md) 的審查意見。判準只有一條:**會變成 breaking change 的 API 形狀,現在就改;純內部實作,不凍結。**

## 一張圖

```
前端:gimp-ui(NSH/GPUI) · gimp-cli · 腳本 · 外掛
        │ execute / submit / transaction              ▲ subscribe() → EngineEvent
        ▼                                             │
   Engine ── 分派 → 交易(每文件單一寫入者)→ Undo(HistoryId)→ 事件(帶 Revision)
        │
        ├─ ProcedureRegistry   內建濾鏡 + 外掛註冊的程序
        ├─ FileFormat 們        xcf / png / jpeg …(各自宣告 FormatCapabilities)
        ├─ PluginHost 們        wasm / process
        └─ render_tiles(known) → RenderBatch{revision, tiles, unchanged}
```

## 檔案對照

| 檔案 | 內容 |
|---|---|
| `engine.rs` | `trait Engine`:`execute`(阻塞捷徑)、`submit`(非阻塞)、`transaction`、Undo、查詢、`render_tiles`、`subscribe`、探索、ICC、崩潰復原 |
| `transaction.rs` | `trait Transaction`:`execute` / `commit` / `rollback`,Drop = 回復 |
| `task.rs` | `TaskHandle`、`TaskState` |
| `command.rs` | `Command`、`ProcedureCall`、`Value`;新增效果堆疊、匯入匯出、遮罩命令 |
| `model.rs` | `DocumentInfo`、`LayerInfo`(含 `effects`)、`is_dirty()`;唯讀 O(1) 快照 |
| `color.rs` | `PixelFormat{model, precision, alpha}`、`ColorSpace{primaries, transfer}`、`BlendSpace` |
| `event.rs` | `EngineEvent`(帶 `Revision`)、`Delivery` 背壓策略、`Resync` |
| `render.rs` | `RenderRequest`、`RenderBatch`、`TilePixels::{Cpu, Gpu}`;**沒有**固定分塊尺寸 |
| `undo.rs` | `UndoState`、`HistoryStep` |
| `extension.rs` | `Procedure`(含 `required_input_region`)、分塊式 `ImageAccess`、`FileFormat`、`FormatCapabilities`、`LoadedImage` 圖層樹、`PluginHost` |
| `config.rs` | `EngineConfig`:記憶體預算、換出目錄、自動儲存 |
| `ids.rs` | ID、`Revision`、`HistoryId` |

## 七條規則

1. **所有修改都經過引擎**(`execute` / `submit` / `Transaction::execute`)。
2. **每份文件單一寫入者**:同時只能有一個交易,第二個得到 `DocumentBusy`(不阻塞)。讀取永遠看到最後提交的狀態。
3. **外掛只透過 `ImageAccess` 讀寫像素**,以分塊為單位;沒寫過的分塊讀回 `None`(稀疏)。
4. **查詢回傳 O(1) 快照**。實作建議用持久化資料結構或 `ArcSwap`,不可每次複製圖層樹。
5. **所有「可能過期」的資料都帶 `Revision`**:事件、渲染批次、命令結果。
6. **「有未存檔修改」看 `HistoryId`,不看 `Revision`**:存檔 → 畫一筆 → Undo,`is_dirty()` 恢復 false。
7. **API 不洩漏儲存細節,也不依賴 UI、wgpu 或非同步執行環境。**

## v2 相對於 v1 的變更(對應審查報告)

| 審查項目 | v2 的處理 |
|---|---|
| P0-3 交易一致性 | `begin/end_transaction` 改為 `Transaction` 物件;單一寫入者;Drop 回復;`DocumentBusy` / `Conflict` 錯誤 |
| P0-4 Undo 與 dirty | 新增 `Revision`、`HistoryId`;`DocumentInfo` 以 `saved_history` 判斷 `is_dirty()`;歷史面板可 `goto_history` |
| P0-5 色彩管理 | `PixelFormat` 拆成模型 / 精度 / alpha;新增 `ColorSpace`、`BlendSpace`(混合空間是文件屬性,影響與 GIMP 一致性);`register_icc_profile`;渲染可指定輸出色彩空間 |
| P0-2 像素儲存(API 部分) | `ImageAccess` 改為分塊存取(`read_tile` / `write_tile`,稀疏 = `None`),`tile_size()` 由引擎回報;`PixelBuffer` 降級為交換格式。**Tile Store、COW、LRU、換出是內部實作,不在 API 內** |
| P0-1 非破壞性運算 | **不採通用運算圖**,改為圖層上的**有序效果堆疊**(`LayerInfo::effects`、`AddEffect`/`SetEffect`/`MergeEffects`);`Procedure::required_input_region` 讓分塊運算與局部失效成立 |
| P1-6 長時間任務 | 新增 `submit() -> TaskHandle`;`TaskId` 在提交時配發;`TaskState` 含 Queued / Cancelling / Committing |
| P1-7 事件與渲染一致性 | 事件帶 `revision`;`render_tiles(request, known)` 回傳 `RenderBatch{revision, tiles, unchanged}`;事件佇列有界,依 `Delivery` 合併 / 保證送達,落後時發 `Resync` |
| P1-8 檔案模型 | 拆 `OpenDocument`/`SaveDocument`/`ExportImage`/`ImportLayers`;`FormatCapabilities`、`check_export` 預告遺失;`LoadedImage` 保留圖層樹、遮罩、效果、通道、中繼資料與未知區塊(`ExtraBlock`) |
| 我自己發現的 | 去掉公開常數 `TILE_SIZE`(顯示分塊自帶 `tile_size`);`TilePixels::Gpu` 讓日後 GPU 合成不必讀回 CPU,公開 API 仍不依賴 wgpu |
| 其他 | `ProcedureVersion`(名稱與版本分離)、`ResourceLimits`(外掛資源限制)、崩潰復原與自動儲存 API、`EngineConfig` 記憶體預算 |

## 刻意**沒**採納或延後的

- **通用運算圖(DAG)**:GIMP 3 自己的非破壞性模型是每圖層一串濾鏡(原始碼:`app/core/gimpdrawablefilter.c`、`gimpdrawablefilterundo.c`),要與 XCF 與 GIMP 行為相容,效果堆疊就夠。堆疊之上日後若要擴成圖,是加法,不是 breaking change。
- **TileStore / COW / Undo 分塊共享 / 磁碟換出 / 壓縮**:方向都對,但屬於內部實作。API 只保留接縫(分塊存取、`Revision`、`EngineConfig`)。
- **CPU / GPU 後端抽象、即時預覽**:`required_input_region`、`TilePixels::Gpu` 已預留位置,細節等有實作與基準再定。
- ~~**選取遮罩獨立模型**~~ **已實作**(見〈選取〉):遮罩是獨立的稀疏模型;魔術棒最後做成內建命令,不是程序(它需要隨機存取像素,`sample_merged` 還要整張合成影像)。
- **文件完整性驗證(循環圖層檢查)**:屬於命令驗證的內部邏輯。

## 仍待決定

1. **介面是否需要 `async` 版本**:目前 `submit` + 事件 + 阻塞 `execute`,不綁定任何 runtime。若 NSH 的執行緒模型需要 `Future`,在前端 crate 內包一層即可,不應改引擎。
2. **顯示的 GPU 路徑**:`TilePixels::Gpu` 以 `Arc<dyn Any>` 表示,是否足夠安全?或改成可選 feature 的具體型別?需等 NSH 渲染器與引擎實際整合時驗證(NSH 的 GPU view 把 `wgpu::Device` 交給渲染器,引擎的 GPU 後端想共用就得注入同一個 device)。
3. ~~**合成快取的歸屬**~~ **已回答**:切片採「引擎內維持快取、以髒區域失效、分塊帶版本號」,量測可行(暖快取 0.03 ms,模糊後只重算 6/192 分塊,12 ms)。仍未驗證的是「render thread 實際拉取」那一段(軌道 B)。
4. **儲存分塊尺寸**:切片暫用 256(顯示分塊 512)。尚未與 128 / 512 比較,**未決**。
5. **ImageAccess 跨行程的成本**:外掛是獨立行程或 WASM 時,分塊資料要共享記憶體還是複製,等外掛宿主設計時決定。
6. **通道、路徑、文字圖層**的完整模型(選取已完成,見〈選取〉;選取修改如羽化/擴張/收縮與圖層遮罩尚未做),`LayerKind` 與 `LoadedContent` 目前只涵蓋 Raster / Group / Text。
7. **多前端同時下命令**時的排序規則:v2 已定「單一寫入者 + `DocumentBusy`」,但是否需要排隊而非立即失敗,視實際使用再調。
8. ~~**交易中的即時預覽**~~ **已解決**(見〈即時預覽〉)。
9. **縮圖(mip)合成策略**:見上,需以基準比較「由圖層 mip 合成」與「增量更新被改動分塊的 mip」。
10. **筆劃穩定器(補點/平滑)做成可替換的 plugin**:第一版已完成(trait + 四種內建模式),見〈筆劃穩定器〉;尚未接 `PluginHost`。

## 即時預覽(待決第 8 項的解法)

筆刷拖曳時要看到尚未提交的筆劃。採用「`render_tiles` 帶旗標」而不是「每段各自提交」,因為後者會污染 Undo 歷史、讓「有未存檔修改」在拖曳中途就變動,而且放棄一筆(Esc)無法回復。

**介面(v2.2)**
- `RenderRequest::include_pending: bool`:`true` 時畫面包含該文件**開啟中交易**的未提交修改;沒有交易或交易還沒改過東西時等同已提交的畫面。`RenderBatch::pending` 標明這批是否為預覽,`revision` 仍是最後一次提交的版本(預覽沒有自己的版本號)。
- `EngineEvent::PreviewChanged { doc, region }`:交易每次 `execute` 之後送出(`CoalescePerDoc`,範圍取聯集);交易被放棄時再送一次,範圍是它動過的全部區域,前端重拉才會回到已提交的內容。**提交時不另送**,提交本身的 `PixelsChanged` 就夠了。
- 預覽只影響畫面:`document()`、Undo 狀態、`is_dirty` 都只反映已提交的內容(`preview_shows_an_open_stroke_only_when_asked_and_leaves_the_document_untouched`)。

**實作(`gimp-engine-mem`)**
- 交易每次 `execute` 後(不論成敗,因為失敗的命令可能已改了一部分)把工作狀態以 `Arc` 快照發布到文件的 `preview` 槽;快照與工作副本共享分塊(COW),下一段筆劃只複製被碰到的分塊。
- 預覽用**自己的顯示快取**:第一次被要求時才從已提交的快取複製(分塊與前綴以 `Arc` 共享,所以很便宜),之後每段只讓被改的區域失效。**版本號改為全域遞增**,預覽與已提交兩邊各自重算的分塊不會撞號;內容相同的分塊版本相同,所以前端在兩種畫面之間切換不會重傳沒變的分塊。
- **提交時直接接手預覽快取**:使用者剛看過的分塊不必重算,版本號也不變,前端不會重傳(`commit_adopts_the_preview_tiles_without_recomputing_or_resending`)。放棄交易時預覽槽被清空並通知前端。
- 鎖的順序一律 `preview → cache → core`(提交、預覽渲染、`stats` 都遵守)。

**基準**(`bench-view`,4K 視窗、6000×4000、10 層;`docs/bench-view-d7-live-preview.txt`):

| 縮放 | 預覽第一段 | 之後每段(送出到畫面就緒) | 提交 + 重新取畫面 |
|---|---|---|---|
| fit | 5.1 ms | 2.0 ms | 0.4 ms + 0.0 ms(0 分塊重算) |
| 50% | 6.9 ms | 3.7 ms | 0.6 ms + 0.0 ms |
| 100% | 4.8 ms | 1.7 ms | 0.3 ms + 0.0 ms |

每段筆劃(4 個取樣點)的引擎端 `execute` 約 0.4 ms,加上只重算被碰到的 1–2 個顯示分塊;都遠低於一幀 16 ms。第一段較慢是因為要建立預覽快取(複製已提交快取的索引)。

**限制與未驗證**
- 預覽目前只涵蓋「文件內容的變動」。長時間濾鏡(`submit`)仍是任務,完成才提交,沒有逐步預覽(濾鏡預覽屬於 `GimpDrawableFilter` 的非破壞性模型,之後與效果堆疊一起做)。
- 每段發布一次 `State` 快照:`HashMap` 複製的成本與圖層數×分塊數成正比;10 層 3840 個儲存分塊的文件上量到的 `execute` 約 0.4 ms,更大的文件(幾十層、上萬分塊)未量測。
- 前端的串流筆劃已接上 `app-core`(`Intent::StrokeStart/Move/End/Cancel`,`Session` 持有開啟中的交易)與 NSH 原型(左鍵拖曳即時顯示、放開提交一個 Undo 步驟);GPUI 原型仍是放開時整筆提交。**筆刷手感(實際拖曳的流暢度、筆壓)還沒有人工評估**,下面只有無 UI 的延遲數字。
- 單一寫入者的規則不變:預覽期間其他命令仍得到 `DocumentBusy`。
**前端串流筆劃的延遲**(`cargo run --profile dist -p app-core --example live_stroke`,8000×6000、視窗 1280×800 fit、240 次指標移動、約 120 Hz;量測「送出移動 → 背景 `TileWorker` 交出含該次移動的畫面」,不含 GPU 上傳與呈現):

| 指標 | 數值 |
|---|---|
| 引擎 `execute` 每次移動 | p50 0.71 ms、p99 1.32 ms |
| 移動 → 畫面可用 | p50 7.3 ms、p99 16.4 ms、最大 20.5 ms |
| 每幀變動分塊 | 平均 1.1 個 |
| 放開(`StrokeEnd` + 提交) | 8.0 ms |

- 延遲的大宗不是引擎:`TileWorker` 每 4 ms 才醒來拉一次(引擎事件不會喚醒它),平均白等約 2 ms,最壞 4 ms。可改成事件喚醒(`PreviewChanged`/`PixelsChanged` 通知工作執行緒),未做。
- 放開的 8 ms 比 `bench-view` 的 0.4 ms 高:推測是提交時要取得 `preview` 鎖,而工作執行緒正好持有它在渲染預覽(鎖競爭,不是提交本身的成本);未用計時拆開驗證。
- 其餘的意圖在筆劃進行中會得到 `DocumentBusy`(單一寫入者),NSH 顯示在訊息列。取消(`Intent::StrokeCancel`)已實作並丟棄交易,但 NSH 尚未綁 Esc 鍵。
## 筆劃穩定器

滑鼠一個事件只有一個位置,快速拖曳時取樣點相隔很遠,直線相連會有折角。補點能改善外觀,但**補不回遺失的資料**。

**經過與結論(NSH 滑鼠手測)**
- 事件 → 引擎 → 畫面的延遲:`TileWorker` 改為由 `Session` 的活動通知喚醒後,無 UI 的「移動 → 畫面可用」從 p50 7.3 / p99 16.4 ms 降到 p50 4.2 / p99 6.7 ms。
- 第一版平滑(終點切線取前一段方向)讓每段成為 S 形,曲率逐點翻轉,線條鋸齒化;模擬(間隔 40 px 的量化波浪線)曲率翻轉 29 次,原始折線只有 2 次。
- 第二版(`app_core::Smoother`:終點切線 = 本段方向再朝前轉半個轉角;短於 16 螢幕像素的線段維持直線)抖動大幅下降,但仍有微小抖動。判斷主因是輸入本身只有這些點(整數像素量化與事件稀疏)。
- **決定:預設保持原始取樣點**(`SMOOTH_STROKES = false`,直線相連)。`Smoother` 與其測試保留。

**第一版(已完成)**:`app-core::stabilizer`,trait `StrokeStabilizer`(`begin` → `push` → `finish`,不預看),內建 `Raw`、`Curve`(`CurveFill`,只補長線段)、`Smooth`(`OneEuro`,在螢幕像素上低通)、`SmoothCurve`(`Chain`);NSH 屬性列可切換,下一筆生效。
- `-Trace` 實測三筆:慢筆相鄰事件隔 1.4 點(量化雜訊)、快甩隔 43 到 115 點(約 120 Hz 硬體上限,無丟點)、正常 5 點;事件到上傳 p50 約 5 ms、p95 約 15 到 20 ms。結論:不需要平台層取回合併點,抖動靠濾波、稜角靠補曲線,兩者要的方向相反,所以用速度自適應的 One Euro。
- 模擬(1.4 px 慢筆、40 px/8 ms 快甩):`Smooth` 慢筆粗糙度 132.6 → 36.8 rad,快甩偏離真實路徑 1.7 px。人工手測:**`Smooth` 慢筆順很多**。
- 參數:`OneEuro::new(1.5, 0.03)`(最小截止頻率 Hz、速度係數);手測:`Smooth+Curve` 比單純 `Curve` 好,但與 `Smooth` 看不出明顯差異,所以**預設為 `Smooth`**。

**未來做成 plugin 的方向**
- 介面:一個有狀態的 trait,輸入原始取樣(位置、壓力、時間),輸出要交給引擎的取樣,筆劃結束時可 flush。內建的直通、`Smoother` 與日後更好的演算法都實作同一個 trait,使用者在工具選項選用。
- 位置:放在引擎之外、`app-core` 把 `StrokeMove` 轉成引擎命令之前;引擎仍只收取樣序列,不需修改。註冊與探索走 `PluginHost`,與 `Procedure`/`FileFormat` 一致。GIMP 的穩定/平滑筆劃同樣是輸入端處理。
- **限制**:引擎的筆刷是破壞性的,畫上去的點收不回。不預看的演算法可直接接上;需要預看的(Catmull-Rom 加尾端修正、有延遲的穩定器)要讓尾端那一小段可反覆重畫。即時預覽機制原則上做得到,但需另外設計(尾端保留在預覽層、確定後才寫入),與穩定器介面本身無關。
- 真正的密集取樣要靠平台層(Windows 的 `GetMouseMovePointsEx`,或 NSH 平台層提供滑鼠的合併取樣);NSH 目前只有觸控/手寫筆事件帶 `coalesced`,滑鼠事件沒有。`.\dev.ps1 -Trace` 可量實際事件頻率與取樣間距。

## 選取

**模型(`gimp-engine-mem::selection`)**
- 單通道 8 位元遮罩,**文件座標**(與圖層位移無關),稀疏分塊(沿用儲存分塊尺寸 256,`MaskTile::Solid(v)` 只存一個位元組,`Data` 才存像素),COW。沒有分塊的地方一律是 `outside`(0 或 255),所以全選與反選不必配置整張遮罩。
- `State.selection: Option<Arc<Selection>>`:`None` = 沒有選取 = 寫入不受限,同時也是「空遮罩」的唯一表示(結果為空一律正規化成 `None`,與 GIMP 一致)。Undo 快照以 `Arc` 共享,不複製遮罩;選取變動本身是一個 Undo 步驟,`Select` 在沒有選取又得到空結果時不產生歷史步驟。
- `Command::Select { doc, op, shape }`,`op` = Replace / Add / Subtract / Intersect,`shape` = All / None / Invert / Rect / Ellipse `{ rect, antialias }` / FromLayerAlpha / Wand `{ layer, at, options }`。`SelectionChanged { revision }` 事件在提交與 Undo/Redo 時送出;`DocumentInfo::selection_bounds` 是外框。
- **選取限制所有寫入**:筆刷的筆尖覆蓋率乘上遮罩、`Fill`、`WorkImage::write_tile/write_region`(濾鏡與外掛的輸出)都用遮罩混合(預乘空間內插;全 0 跳過、全 255 走快速路徑);`run_procedure` 的處理範圍取選取外框,輸出再經遮罩混合,所以**選取外的像素不會被改動**(模糊會讀到選取外的鄰近像素當輸入,但不會寫回去;整合測試 `a_blur_does_not_leak_outside_the_selection`)。
- **魔術棒做成內建命令而不是 `Procedure`**(修正〈刻意沒採納〉那一條的暫定想法):它需要隨機存取任意像素並回傳遮罩,程序介面只有分塊讀寫與像素輸出;`sample_merged` 還要讀整張合成影像。

**與 GIMP 對齊(原始碼:`D:\GitHub\gimp-master`;這些函式是逐步移植,屬 GPL-3.0-or-later 衍生著作,檔頭已註明來源,專案尚未宣告授權)**

| 項目 | GIMP 來源 | 對齊的行為 |
|---|---|---|
| 橢圓選取 | `app/gegl/gimp-gegl-mask-combine.cc` 的 `gimp_gegl_mask_combine_ellipse_rect` | 有號距離近似(`ellipse_distance`)、列內分段、角落與中線像素修正;`rx = w/2`、`ry = h/2`;非抗鋸齒時以像素中心判斷。結果左右、上下嚴格對稱。抗鋸齒預設開。 |
| 魔術棒顏色差 | `app/core/gimppickable-contiguous-region.cc` 的 `pixel_difference` | 非預乘、非線性的 R'G'B'(儲存值 / 255);取 **RGB 三通道最大差,不含 alpha**;候選像素完全透明則永不選;起點完全透明且「選透明區域」開啟時改為只比 alpha。 |
| 魔術棒抗鋸齒 | 同上 | 差異在門檻內全選,到 1.5 倍門檻線性降到 0(`aa = 1.5 - max/threshold`,`< 0.5` 時乘 2);門檻為 0 時不生效;關閉時 `max > threshold` 為 0。 |
| 魔術棒範圍 | 同上 `find_contiguous_region` / `..._by_color` | 相連模式:四鄰接(可選八鄰接),遮罩值 = 差異值,種子差異為 0 則無選取;不相連模式(依顏色選取):門檻加 `1e-6`(issue #1554)。`threshold` 以 0–255 輸入、除以 255 比較,預設 **15**。 |
| 工具選項預設 | `gimpregionselectoptions.c`、`gimpselectionoptions.c`、`gimpcoreconfig.c` | `antialias` 開、`feather` 關、`select-transparent` 開、`sample-merged` 關、`diagonal-neighbors` 關。 |
| 組合 | `gimp_gegl_mask_combine_buffer` | 加 = 相加截斷、減 = 相減截斷、交集 = 取小(對半透明邊緣,與機率式聯集 `a+b-ab` 的結果不同;第一版我憑印象寫成後者,已改正)。 |
| 虛線框邊界 | `app/core/gimpboundary.c` 的 `gimp_boundary_find` / `gimp_boundary_sort` | 門檻 `GIMP_BOUNDARY_HALF_WAY = 0.5`(8 位元即 ≥ 128 算選中);線段沿像素邊緣,串成封閉迴圈;對角相接的像素各自成圈。 |
| 修飾鍵 | 工具行為 | Shift = 加、Ctrl = 減、兩者 = 交集;矩形/橢圓點一下不拖 = 取消選取。 |

**尚未對齊(刻意不默默簡化)**
- 魔術棒只實作 `Composite` 比對準則;HSV、LCH、單一通道(R/G/B/Alpha)尚未做。
- 羽化(`feather`)、擴張/收縮、柔化、圓角矩形工具選項(幾何已在 `Selection::ellipse_rect`,尚無對外形狀)、依顏色選取工具本身(引擎已支援 `contiguous: false`,UI 尚未提供)。
- 輪廓沒有做 `gimp_boundary_simplify`(有損;GIMP 的顯示層也沒用它)與 `segs_in`;只輸出合併共線頂點後的像素邊緣。
- `ellipse_distance` 在點恰好落在橢圓上時 GIMP 會除以 0,這裡直接回傳距離 0。
- 魔術棒的 UI 選項(門檻、抗鋸齒、八鄰接、取樣合併)還沒接;前端固定用預設值。GIMP 的「按住拖曳調門檻」未做。
- 計算不能取消(`Selection::wand` 沒有檢查 `is_cancelled`)。
- 與 GIMP 逐像素 golden 比對:本機沒有 GIMP,只以原始碼推導的具體數值(邊界值、對稱、面積、漸層值)做單元測試。

**輪廓查詢(虛線框)**
- `Engine::selection_outline(doc) -> SelectionOutline { revision, loops }`:`loops` 是封閉折線的轉角頂點(格點、文件座標、首尾不重複),**選中區域在行進方向的左手邊**(y 向下),所以外圈與洞繞向相反。文件範圍外視為未選中。`revision` 與選取狀態在同一把鎖下取得,可與 `SelectionChanged` 比對判斷過期。
- 成本與邊界長度成正比:兩個隱含分塊之間必無邊,所以只掃有配置的分塊;單一值分塊只看四周一圈像素;有資料的分塊內部鄰居直接讀陣列,只有分塊邊緣才查表(這個優化把 8000×6000 的 10 萬頂點輪廓從 2.04 s 降到 0.21 s)。

**前端(`app-core` + NSH)**
- `app-core`:`Tool::{RectSelect, EllipseSelect, Wand}`、`Intent::{SelectRect, SelectEllipse, SelectWand, SelectAll, SelectNone, SelectInvert}`;`Model.selection_bounds` 與 `selection_gen`(每次 `SelectionChanged` 加一),`Session::selection_outline()` 依 `selection_gen` 快取。**魔術棒走背景工作**(`Session::start_task`),點下去屬性列立刻顯示「Magic wand」,完成才消失;同時只允許一個背景工作。
- 虛線幾何放在 `app_core::ants`(與 UI 框架無關):黑白交替、每段 4 實體像素、相位隨時間前進;縮小時先把距離小於 1.5 像素的點抽稀(成本跟畫面像素數有關,不跟頂點數有關),距離用 f64 累加,有頂點數上限。NSH 的渲染執行緒用一條額外的 wgpu 管線把它畫在分塊之上,橡皮筋(拖曳中的矩形/橢圓)用同一套幾何。
- **NSH 的「點一下」不會產生拖曳事件**,魔術棒與「點一下取消選取」必須在 `on_mouse_up` 處理(見 `CLAUDE.md`)。

**量測(release,8000×6000 文件,引擎端單執行緒)**

| 操作 | 選取計算 | 取輪廓 | 輪廓頂點 |
|---|---|---|---|
| 矩形 | 3.9 ms | 14 ms | 4 |
| 橢圓(5500×4000) | 48 ms | 35 ms | 10,796 |
| 魔術棒,點在透明背景(選中約 4800 萬像素) | 0.90 s | 0.21 s | 99,630 |
| 魔術棒,點在筆劃上 | 0.43 s | 0.21 s | 117,484 |
| 反選 | 44 ms | 0.21 s | 117,488 |
| 全選 | 0.15 ms | 7 ms | 4 |

每幀虛線計算(11 萬頂點輪廓、三種縮放取最壞):1.9 ms。魔術棒最慢的一步是洪水填充(每像素的差異平均算 3、4 次,可改成只算一次;抗鋸齒漸層尾端的像素遮罩值會變成 1 而非 0),目前未優化。**實際拖曳 / 點擊的手感已由使用者在 NSH 驗證可用;虛線框在不同縮放與高 DPI 下的外觀未做完整評估。**

## 用法示意

```rust
// CLI / 腳本:阻塞的單一命令
let out = engine.execute(Command::OpenDocument { path: "a.xcf".into() })?;
let doc = out.created_docs[0];

// UI:非阻塞,可取消
let task = engine.submit(Command::ApplyFilter { doc, layer, filter: blur, region: None })?;
let id = task.id();            // 立刻可用 → 取消按鈕不必等事件
// ...UI 收到 EngineEvent::TaskChanged 更新進度;使用者按取消:
engine.cancel(id);

// 一筆劃 = 一個 Undo 步驟;中途 `?` 提早返回會自動回復,不會卡住文件
let mut tx = engine.transaction(doc, "畫筆")?;
tx.execute(Command::StrokeBegin { doc, layer, brush })?;
tx.execute(Command::StrokeSegment { doc, samples })?;
tx.execute(Command::StrokeEnd { doc })?;
tx.commit()?;

// 非破壞性濾鏡:之後還能改參數
let out = engine.execute(Command::AddEffect { doc, layer, filter: blur, at: None })?;
engine.execute(Command::SetEffect {
    doc, layer, effect: out.created_effects[0],
    args: Some(vec![("radius".into(), 10.0.into())]), enabled: None,
})?;

// UI 重繪:事件帶 revision,過期的非同步結果直接丟掉
let events = engine.subscribe(SubscribeOptions::default());
let batch = engine.render_tiles(&req, &known_versions)?;
if batch.revision < latest_seen_revision { /* 過期,丟棄 */ }
```

## 垂直切片驗證結果(`gimp-engine-mem`)

**用真實實作證實的契約**(對應 `crates/gimp-engine-mem/tests/slice.rs`):

| 契約 | 結果 |
|---|---|
| 單一寫入者:第二個交易立即得 `DocumentBusy`,不阻塞;隱含單命令交易也被擋 | 通過 |
| Drop 未提交交易 = 回復,讀者從未看到中間狀態,歷史不增加 | 通過 |
| 多命令交易 = 一個 Undo 步驟 | 通過 |
| Undo/Redo 逐位元還原;Undo 後新命令丟棄 redo 分支 | 通過 |
| dirty 看 `HistoryId`:Undo 後 `Revision` 增加、`history` 回到起點 | 通過 |
| 稀疏儲存:8192×8192 空白文件 0 分塊,一筆短線只配置 1~4 分塊 | 通過 |
| 分塊式濾鏡在儲存分塊交界無接縫(`required_input_region` 足以支撐) | 通過 |
| 模糊的變異數增量 = 解析值 12、能量守恆 | 通過 |
| `ApplyFilter` 與 `Call` 兩條入口像素一致 | 通過 |
| 取消中的任務不留下修改,寫入權釋放 | 通過 |
| 事件佇列有界,落後訂閱者收到 `Resync` | 通過 |
| `render_tiles`:版本比對只重送變動分塊;mip 由下層平均而來 | 通過 |
| PNG 載入 → 匯出位元組決定性;`check_export` 預告圖層將被合併 | 通過 |

**效能**(8000×6000、2 圖層、release,`gimp-cli bench`):冷合成全圖 ≈265 ms;暖快取 0.03 ms;區域模糊 1200×800 ≈22 ms;模糊後重新合成 ≈12 ms;整層模糊 ≈1.06 s(多執行緒)。

**驗證揭露的介面問題**:`progress` / `is_cancelled` 缺 `Sync`,程序無法在工作執行緒使用。修正前整層模糊 4.0 s(單執行緒),修正後 1.06 s。已改入 v2.1。

**接上 UI 後的發現**(`crates/app-core` + 兩個前端,詳見 [`prototype-results.md`](prototype-results.md) 第二輪):

- **縮圖層級的合成成本是目前最大的延遲**。`render_tiles` 要產生 level ≥1 的分塊,必須先合成**全部**第 0 層分塊再 2×2 平均。8000×6000 在 fit 檢視下,任何影響全圖的操作(切換可見性、不透明度、Undo)要約 **400 ms** 才能完成重新合成;無 UI 的基準與兩個 UI 前端量到的數字相同(270–600 ms),所以這是引擎的成本,與 UI 框架無關。待改:顯示 mip 直接由圖層的 mip 合成,或只重算被改動分塊的 mip。
- **`render_tiles` 是同步且可能很慢的呼叫**。在繪製執行緒呼叫會造成 300–450 ms 的停頓(閒置 p99 444 ms)。介面本身不需要改(已是 `&self`、可跨執行緒),但**契約要寫明:前端必須在背景執行緒拉取**。`app-core::TileWorker` 是參考做法:單一請求槽(只保留最新視口)、只在有新分塊或 (level, revision) 改變時回傳、消費端逐出紋理時呼叫 `forget` 讓引擎重送。
- **事件與拉取的順序不保證**:引擎先釋放鎖、後發事件,所以某次 `render_tiles` 可能在對應的 `PixelsChanged` 被取出之前就已看到新 `Revision`。前端**不可**用「收到事件才開始算延遲/重繪」當唯一依據;以 `RenderBatch.revision` 為準(此即 v2 規則「過期資料都帶 Revision」的實際用法)。
- **`Intent → Command` 的對應很薄**:`app-core::Session::dispatch` 約 150 行即可把 12 種 UI 意圖轉成 `Command`/`submit`/`transaction`,Undo 標籤、`can_undo/can_redo`、任務進度都直接來自 `undo_state` 與 `TaskChanged` 事件,沒有需要補的查詢 API。
- **筆劃目前只能在放開時整筆提交**:UI 端若要即時預覽,需要在 `Transaction` 未提交時讓呼叫端看到「這個交易的暫時結果」(例如 `render_tiles` 接受交易的疊加層),v2 沒有這個機制。**待決(新增第 8 項)**。

**合成成本優化(4K 檢視、6000×4000、10 層全配置、3 層 Multiply;`gimp-cli bench-view`,原始數字在 `docs/bench-view-*.txt`)**:

| 階段 | fit 切換最上層 | 50% | 100% | 小筆劃就緒 |
|---|---|---|---|---|
| 基線(f32 逐像素) | 322 ms | 410 | 159 | 24 |
| D1 Normal 整數無分支 + AVX2 偵測 | 218 | 277 | 120 | 22 |
| D2 其他六種模式改無除法的預乘 f32 核心 | 147 | 176 | 74 | 8 |
| D3 前綴快取 | 49 | 106 | 27 | 3 |
| D4 量測後修掉序列瓶頸(見下) | 24 | 31 | 13 | 3 |
| **D5 常駐執行緒池 + 暫存緩衝** | **13** | **19** | **7** | **2** |

- **方案 A(每層 mip)單獨不夠**:4K 的 fit 縮放是 0.54,用的是第 0 層,mip 完全幫不上;就連 100% 也要 159 ms。成本是「每層 × 每像素」,所以先降單層成本(D)與重算的層數(前綴快取)。
- **D1 的教訓**:改成整數但保留資料相依的分支,只快 1.5 倍;改成無分支算式(`d255(src·sa) + d255(dst·(255−sa))` 在 sa=0/255 天然正確)並讓編譯器向量化,單分塊 15.3 → 4.3 ms。
- **前綴快取不是「上下各一份」**:上方圖層的混合取決於背景,獨立合成會算錯。快取的是同一個迴圈做到第 `k` 層的累加狀態,對任何混合模式都精確。有效性由**圖層世代號**(每次 `layer_mut` 換新值,複製保留)判斷,不靠髒區域,所以 Undo/Redo 也能命中。快照放在上次被改動的圖層之前,連續編輯同一層只需重疊它與其上的層。
- **正確性**:`prefix_cache_is_bit_identical_to_full_recompute` 以同一份腳本(改上/中/下層、筆劃、Undo/Redo、刪除、搬移、改混合模式)在有/無快取的兩個引擎上逐步比對,畫面必須逐位元相同;`prefix_cache_cuts_layer_blends_for_edits_near_the_top` 鎖住混合次數。
- **代價與上限**:每個已合成的分塊多存一份 1 MiB 前綴(6000×4000 的 fit 檢視約 96 MiB)。前綴快取有位元組上限(預設 256 MiB,`MemEngine::set_prefix_budget` 可改),超過時依 LRU 逐出最久沒用的分塊前綴;被逐出的分塊下次編輯會從第 0 層重疊一次,結果不變(`prefix_cache_respects_its_memory_budget_and_stays_correct` 以兩個預算只容得下 2 個前綴的情境對照無快取引擎)。**顯示分塊快取也有上限**(預設 512 MiB,`set_tile_budget`):每次 `render_tiles` 結束時依 LRU 逐出最久沒用、且不屬於本次請求的分塊,所以單次請求比上限大時會暫時超標但回傳完整。被逐出的分塊再被要求時會重算並得到**新版本號**,前端即使帶著舊版本號也會重新收到像素,不會誤判為未變(`display_tile_cache_respects_its_budget_and_evicted_tiles_come_back_correct`)。
- **量測 mip 那一段(`bench-view --profile`,原始數字 `docs/bench-view-d4-profile.txt` 與 `d5-mip-parallel.txt`)**:先前的推測(mip 平均加記憶體複製)只對一半。50% 縮放 128 ms 的實際分布:第 0 層合成牆鐘約 23 ms,**把結果存進快取的序列迴圈約 37 ms**(每個分塊把 1 MiB 的 `Vec` 複製成 `Arc<[u8]>`,單執行緒),**mip 迴圈約 72 ms**(單執行緒、逐像素的閉包取值,其中 2×2 平均約 29 ms、把 4 個子分塊複製進 2×2 畫布約 30 ms)。三個都是**序列**而不是運算量問題。修法:合成最後一趟把 RGBA→BGRA 交換與複製合併,直接寫進 `Arc<[u8]>`;mip 分塊改成同層級多執行緒平行(`ensure_mips`),且直接由 4 個子分塊平均,不經過 2×2 畫布。結果 50% 106 → 31 ms、fit 49 → 24 ms、100% 28 → 13 ms;`mip_levels_match_box_downsample_of_level0` 仍通過,所以輸出沒變。
- **D5 常駐執行緒池**(`docs/bench-view-d6-pool.txt`):先前每次渲染都用 `thread::scope` 開新執行緒,所以累加器的 1 MiB 暫存緩衝每次都是新配置記憶體(分頁錯誤)。改用專屬的 rayon 池(不用全域池,避免和 UI 框架互搶)並在每個執行緒保留暫存緩衝後,累加器初始化的執行緒總耗時 76 → 22 ms,fit 切換最上層 24 → 13 ms、50% 31 → 19 ms、100% 13 → 7 ms。`bench` 的 8000×6000 兩層文件模糊後重新合成 12 → 2 ms。累計比基線快約 25 倍(fit 322 → 13 ms),已進入 16 ms 預算內。
- **剩下的成本**:改**中間**圖層(不透明度、混合模式)仍要疊其上一半的層(fit 約 68 ms);新分塊的輸出緩衝(每個 1 MiB)仍是新配置。全圖冷合成約 113 ms。要再降需要:每圖層快取多個快照位置、或 GPU 合成(方案 C)。

**GPU 合成效益驗證(`prototypes/gpu-composite`,wgpu 30 compute shader,RTX A2000 12GB / Vulkan,同一份文件:6000×4000、10 層全配置、每 3 層一層 Multiply)**:

| 場景(就緒 ms) | CPU D5(`bench-view`) | GPU |
|---|---|---|
| fit 視圖(3840×2160)切換最上層 | 13 | **3.8** |
| fit 視圖改**中間**圖層不透明度 | 68 | **3.8** |
| 全解析度全圖重新合成 | 約 113(冷) | **7.6** |
| 小筆劃(上傳 256×256 一個儲存分塊 + 重新合成) | 2 | 3.8 |
| 30 層,fit 視圖任何編輯 | 未量測 | 11.3 |
| 初次上傳 10 層(915 MiB) | — | 205–464 ms(2–4 GiB/s) |
| 結果回讀到 CPU(3840×2160) | — | 11 ms |

- **正確性**:GPU 全解析度結果與 CPU 引擎逐位元相同(最大差 0 級,0.0000% 的位元組不同)。作法是在 shader 內複製 CPU 的整數 Normal 公式與預乘 f32 混合核心,並在每層之後量化成 8 位元。純色與逐像素雜訊內容的耗時相同(3.76 vs 3.74 ms),所以純色沒有讓 GPU 偷跑。
- **GPU 的成本與編輯位置無關**,約 0.38 ms/層(fit 視圖)。CPU 靠前綴快取讓「改最上層」很便宜,但改中間或下方圖層仍要疊上半部,所以 GPU 的優勢在**改非最上層**時最大(68 → 3.8 ms,約 18 倍);改最上層只有約 3.5 倍。
- **代價**:(1) 所有圖層常駐 VRAM(10 層 915 MiB、30 層 2.7 GiB;12 GB 的卡沒問題,整合式 GPU 與大文件需要分頁/逐出策略);(2) 初次載入要上傳,約 0.2–0.5 s;(3) 結果若要回到 CPU(匯出、非 GPU 前端)要多 11 ms,所以只在前端能直接使用 GPU 紋理時才划算(NSH 的 render thread 就是這種);(4) 必須保留 CPU 路徑(無 GPU、遠端、測試)並維持兩份混合核心一致。
- **這次量測沒涵蓋的**:fit 視圖用最近鄰取樣,CPU 路徑則是 mip 平均,縮小時 GPU 會有鋸齒;要等價就需要每層 mip(額外記憶體與上傳)或 shader 內多點取樣(耗時約成倍,未量測)。只量了這一張 GPU、純 compute 路徑;其他廠牌/整合式 GPU 的數字未知。筆劃只量了上傳一個分塊,沒有量真實的筆刷光柵化(仍在 CPU 引擎內)。
- **決定(使用者確認):GPU 合成是選用功能,預設關閉。** 理由:不是所有工作環境都有足夠的顯存,預設開啟會造成相容性問題。落實的約束:(1) 預設走 CPU 路徑,GPU 只在使用者或設定明確啟用、且 `attach_gpu` 注入成功時才用;(2) 啟用後任何失敗(找不到 adapter、裝置遺失、配置顯存失敗、超過顯存上限)都**自動退回 CPU**,不報錯中斷編輯,並以事件通知前端;(3) 要有可設定的 **VRAM 預算**,超過時依 LRU 把圖層逐出 GPU(圖層常駐是這次量測的主要成本,見上);(4) CPU 路徑是行為基準與測試基準,GPU 後端以「與 CPU 逐位元相同」(本次原型已達成)作為契約測試,GPU 後端放獨立 crate,不進 `gimp-engine` 介面的必要部分;(5) 非 GPU 前端(匯出、CLI、遠端)永遠只用 CPU。
- **判斷**:CPU 路徑已把最常見的編輯(最上層、筆劃)壓進 16 ms;GPU 的主要價值是「圖層多、改中間圖層、全圖操作」時仍維持 4–11 ms,並把 CPU 讓給其他工作。建議當**可選的加速後端**(獨立 crate、透過 `attach_gpu` 注入、CPU 路徑保留),而不是取代 CPU 路徑。
**尚未驗證 / 切片未實作**:與 GIMP 逐像素 golden 比對(本機未安裝 GIMP,改以解析式數學參照代替);群組與文字圖層、圖層遮罩、效果堆疊、選取的羽化與擴張/收縮、XCF、色彩轉換、GPU、崩潰復原、`ImageAccess` 跨行程成本、儲存分塊尺寸比較、顯示快取的記憶體上限與逐出。

## 下一步

1. ~~垂直切片~~ 已完成(見上)。後續:補效果堆疊與遮罩(驗證 `EffectInfo` 與 `required_input_region` 在串接濾鏡時的行為)、儲存分塊尺寸基準。
2. ~~UI 路線驗證(軌道 B)~~ 已完成(`crates/app-core`、`prototypes/gpui-canvas`、`prototypes/nsh-canvas`;結果見 `prototype-results.md` 第二輪)。壓感、手感、停靠版面仍需人工驗證。
3. **修縮圖合成成本**(第 9 項待決):這是目前使用者最能感受到的延遲。
4. ~~交易中的即時預覽~~ 已完成(引擎端與基準)。後續:前端的串流筆劃(按下開交易、移動送 `StrokeSegment`、放開 `commit`),才能評估筆刷手感;`Session` 目前仍是放開時整筆提交。
5. 補齊切片未實作的部分(效果堆疊、圖層遮罩、選取的羽化與擴張/收縮、群組/文字圖層),並把 `docs` 的 golden 比對補上(需要有 GIMP 的環境)。
