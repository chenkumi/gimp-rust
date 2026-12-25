# 執行計畫

各輪的「狀態」欄記的是**該輪結束時**的情況;之後補上的以後面各輪為準。目前仍缺的項目見最後的〈目前未完成〉。

每一項:先讀 GIMP 原始碼 → 實作 → 只跑受影響 crate 的測試 → NSH 建置 → 更新 `tool-roadmap.md` → 單獨 commit。不自動 push。

## 順序

小而獨立的先做,再做影響多工具的基礎功能,最大的放最後。

| 順序 | 項目 | 範圍 | 驗收 | 狀態 |
|---|---|---|---|---|
| 1 | 旋轉 / 翻轉工具多選 | 多個選取圖層一步完成 | app-core 測試 | 完成 |
| 2 | 仿製鏡射對稱 | 仿製 / 修復沿用畫筆的對稱設定 | 引擎測試 | 完成 |
| 3 | 繪圖模式 | 畫筆、鉛筆、噴槍、仿製、油漆桶、漸層;限引擎已有的混合模式,另加 Behind | 引擎像素測試 | 完成 |
| 4 | 筆刷動態 | 壓力、速度、傾斜 → 大小、不透明度等(照 `gimpdynamics*.c` 的預設) | 引擎測試;手感待手寫筆 | 完成(手感未驗證) |
| 5 | 墨水 | `gimpink.c`、`gimpink-blob.c` | 引擎測試;手感待手寫筆 | 完成(手感未驗證) |
| 6 | 使用者調色盤 | 新增、儲存(`.gpl`)、檢色加入調色盤 | app-core 測試 | 完成 |
| 7 | 貼上與移動選取內容 | 移動工具移動選取內容、貼上的剩餘缺項 | 引擎與 app-core 測試 | 完成 |
| 8 | 形狀工具 | `gimpshapetool.c` | app-core 測試 |完成 |
| 9 | 傾斜、透視、統一變形、手把 | 透視需引擎支援 3×3 矩陣 | 引擎與 app-core 測試 |完成(拖曳手感未驗證) |

## 驗證

- 每項:受影響 crate 的測試 + NSH 建置。不跑 NSH 無視窗測試。
- 每個階段(1–2、3–5、6–7、8–9)結束:啟動程式確認畫面。
- 滑鼠實測:只在使用者閒置時做;做不到的項目在回報裡列出。
- 手寫筆壓感與傾斜:需實體筆,留給使用者。

# 第二輪

流程同上:先讀 GIMP 原始碼 → 實作 → 只跑受影響 crate 的測試 → NSH 建置 → 更新 `tool-roadmap.md` → 單獨 commit。不自動 push。

## 順序

先做日常功能,再補小缺項,然後是共用矩形元件與變形,最後是大塊基礎。

| 順序 | 項目 | 範圍 | 驗收 | 狀態 |
|---|---|---|---|---|
| 1 | 影像縮放、圖層縮放 | `gimpimage-scale.c`、`gimp_item_scale`;內插沿用引擎現有的 | 引擎測試 | 完成(畫面未驗證) |
| 2 | 其餘圖層與繪圖模式 | `gimp-layer-modes.c` 與各模式公式;XCF 模式編號對應 | 引擎像素測試、XCF 往返 | 完成 |
| 3 | 調色盤刪除、改名、編輯顏色 | 只限使用者調色盤 | app-core 測試 | 完成(畫面未驗證) |
| 4 | 浮動選取外框與圖層操作限制 | `gimpimage.c` 的浮動限制 | 引擎與 app-core 測試 | 完成(畫面未驗證) |
| 5 | 塗抹、模糊銳利化、加深加亮的鏡射與動態 | 沿用畫筆的對稱與動態 | 引擎測試 | 完成(手感未驗證) |
| 6 | 矩形、橢圓選取放開後可調整 | `gimptoolrectangle.c` 的控制點,與裁切框共用 | app-core 測試 | 完成(手感未驗證) |
| 7 | 裁切:固定比例 / 大小、構圖參考線、Allow growing | `gimpcropoptions.c`、`gimptoolrectangle.c` | app-core 測試 | 完成(畫面未驗證) |
| 8 | 變形工具數值欄位、限制、共用待定變形 | `gimptransformgridtool.c` 與各工具 | app-core 測試 | 完成(手感未驗證) |
| 9 | 通用濾鏡表單 | 依 `ProcedureInfo` 參數規格產生,再批次補濾鏡 | 引擎與 app-core 測試 | 完成(畫面未驗證) |
| 10 | 非破壞性濾鏡(效果堆疊) | `AddEffect` 等五個命令、合成、XCF | 引擎測試 | 完成 |
| 11 | 智慧剪刀 | `gimpiscissorstool.c` | 引擎與 app-core 測試 | 完成(手感與畫面未驗證) |
| 12 | 文件更新 | `tool-roadmap.md` 過期描述 | 對照程式碼 | 完成 |

## 驗證

- 每項:受影響 crate 的測試 + NSH 建置。不跑 NSH 無視窗測試。
- 每個階段(1–2、3–5、6–8、9–11)結束:啟動程式確認畫面,只用不搶焦點的方式操作。
- 拖曳手感、手寫筆:留給使用者,回報裡列出。

# 第三輪

流程同上:先讀 GIMP / GEGL 原始碼 → 實作 → 只跑受影響 crate 的測試 → NSH 建置 → 更新 `tool-roadmap.md` → 單獨 commit。不自動 push。

## 順序

原清單的「圖層遮罩繪畫與快速遮罩」「描邊路徑」對照程式碼後確認早已完成(清單依過期文件列出),不在表內。先做檔案格式,再補完濾鏡堆疊並拿真的 GIMP 對照,之後是工具小項,最後是盤點與批次補濾鏡。大型移植(前景選取、籠形、N 點、無縫仿製、MyPaint)不在本輪。

| 順序 | 項目 | 範圍 | 驗收 | 狀態 |
|---|---|---|---|---|
| 1 | JPEG / WebP 開啟與匯出 | `file-jpeg`、`file-webp` 的匯出預設值 | 引擎往返測試 | 完成(匯出對話框未驗證) |
| 2 | 濾鏡堆疊:改參數、排序、Curves | `gimpdrawablefiltermanager` 類的操作 | 引擎與 app-core 測試 | 完成(清單按鈕未點過) |
| 3 | XCF 對照真的 GIMP | 本機 GIMP 3 批次模式讀我們存的檔 | GIMP 讀回的圖層、濾鏡、參考線與存出的一致 | 完成(部分濾鏡兩邊演算法有差,見 roadmap) |
| 4 | 工具 hover | 前端送移動事件;自由選取待定線段 | app-core 測試 | 完成(畫面未點過) |
| 5 | 智慧剪刀:工具內復原 / 重做、狀態列提示 | `gimpiscissorstool.c` | app-core 測試 | 完成 |
| 6 | 裁切收尾 | Selected layers only、Fill with、highlight 不透明度 | 引擎與 app-core 測試 | 完成(畫面未點過) |
| 7 | 漸層 | Shapeburst、抖色與超取樣、畫面上編輯色標 | 引擎與 app-core 測試 | 完成(畫面未點過) |
| 8 | 選單功能盤點 | `menus/*.ui` 對照現有功能,寫成文件 | 文件 | 完成(`menu-inventory.md`) |
| 9 | 更多 GEGL 濾鏡 | 表單補列舉與顏色參數,依盤點結果分批 | 引擎像素測試 |完成一批:Checkerboard、Shift、Antialias、Symmetric Nearest Neighbor、Semi-Flatten;其餘見 `menu-inventory.md`(畫面未點過) |
| 10 | 文件更新 | `tool-roadmap.md` 過期描述 | 對照程式碼 |完成 |

## 驗證

- 每項:受影響 crate 的測試 + NSH 建置。不跑整個專案的測試。
- 每個階段(1、2–3、4–7、8–9)結束:啟動程式確認畫面,只用不搶焦點的方式;只停自己啟動的行程。
- 新的選單與對話框在需要時用 NSH 無視窗測試確認(只跑改到的測試檔)。
- 拖曳手感、手寫筆:留給使用者,回報裡列出。

# 第四輪

項目來自 `menu-inventory.md` 與前三輪未做的畫面檢查。順序:先小型選單缺口,再功能與濾鏡,最後大型移植;畫面檢查放最後,一次涵蓋前面所有項目。

| 序 | 項目 | 內容 | 驗證 | 狀態 |
|---|---|---|---|---|
| 1 | 圖層與選取選單 | New from Visible、選取上 / 下 / 頂 / 底圖層、Offset、Crop Layers to Content、Copy and Float | 引擎或 app-core 測試 | 完成(Offset 原本就有) |
| 2 | 檔案、編輯、檢視選單 | Save a Copy、Revert、Overwrite、Copy Visible、貼上為浮動選取、縮放比例清單、Center Image | app-core 與無視窗測試 |完成(縮放清單、貼上為浮動選取原本就有;Paste Into Selection 未做) |
| 3 | 濾鏡重複套用 | Repeat Last、Re-Show Last、Reset all Filters | app-core 與無視窗測試 |完成(只記最後一個;Reset all 沒有確認詢問) |
| 4 | 影像功能 | Crop to Content、Canvas Size 的圖層範圍與填色、Image Properties、Configure Grid | 引擎與無視窗測試 |完成(Configure Grid 原本就有;畫面未點過) |
| 5 | 下一批濾鏡 | Difference of Gaussians、Image Gradient、Tile Seamless、Bayer Matrix、Sinus、Maze、Softglow、Photocopy | 引擎像素測試 |完成(Maze 沒有 Prim;畫面未點過) |
| 6 | 介面功能 | Open Recent、Preferences、Keyboard Shortcuts(範圍動工時依 GIMP 原始碼定) | app-core 與無視窗測試 |完成 Open Recent 與快速鍵清單(唯讀);Preferences 未做:目前沒有設定以外的偏好項目 |
| 7 | 大型移植:3D 變形 | 選它是因為能沿用現有的 3×3 透視變形(`gimptransform3dtool.c`) | 引擎與 app-core 測試 |完成(拖曳手感與畫面未驗證) |
| 8 | 畫面檢查 | 啟動程式檢查第三、四輪的功能,修掉發現的問題;使用者不在用電腦時才操作 | 畫面 |未做(當時使用者正在使用電腦);第六輪第 13 項補做 |

規則同第三輪:只跑改到部分的測試與 NSH 建置;每項各自 commit;不自動 push;只關閉自己啟動的程式。

# 第五輪

項目為第四輪與效能檢查後剩下的全部缺口。流程同前:先讀 GIMP / GEGL 原始碼 → 實作 → 只跑改到部分的測試 → NSH dev 建置 → 更新 `tool-roadmap.md` / `menu-inventory.md` → 單獨 commit。不自動 push。

## 順序

先做日常操作常碰到的缺口,再補濾鏡,最後是大型工具與格式。大型工具依共用的演算法相鄰排列:透視仿製 → 無縫仿製(沿用修復的解算)、前景選取 → 繪畫選取、N 點變形 → 籠形變形。Indexed 與高位元精度會動到儲存與合成,放最後,避免中途影響其他項目。

| 序 | 項目 | 內容 | 驗證 | 狀態 |
|---|---|---|---|---|
| 1 | 小型選單缺口 | Paste Into Selection、Revert Zoom、Fill Window、Resize Layers to Selection | 引擎與 app-core 測試 | 完成 |
| 2 | 檢視功能 | Show Layer / Canvas Boundary、Padding Color、Fullscreen、視圖旋轉與翻轉 | 座標換算單元測試、無視窗測試 | 完成(畫面待目視) |
| 3 | 檔案與編輯功能 | 具名緩衝區、Fill Selection Outline、Create Template、Show in File Manager | app-core 與無視窗測試 | 完成(畫面待目視) |
| 4 | 圖層與影像能力 | 任意角度旋轉、Rasterize、多圖層遮罩操作 | 引擎測試 | 完成(畫面待目視) |
| 5 | 濾鏡:模糊、扭曲、光影 | Lens / Selective Gaussian / Variable Blur、Lens Distortion、Kaleidoscope、Mosaic、Wind、Bloom、Lens Flare、Supernova | 引擎像素測試、`examples/perf.rs` 量耗時 | 完成(畫面待目視) |
| 6 | 濾鏡:藝術、雜訊、對應 | Oilify、Cartoon、Cubism、Perlin / Plasma / Solid Noise、Bump Map、Displace | 同上 | 完成(畫面待目視) |
| 7 | 透視仿製 | `gimpperspectiveclonetool.c` | 引擎與 app-core 測試 | 完成(畫面待目視;透視框只能拖四角) |
| 8 | 無縫仿製 | `gimpseamlessclonetool.c` | 同上 | 完成(畫面待目視;網格改 8 px 方格內插) |
| 9 | 前景選取、繪畫選取 | `gimpforegroundselecttool.c`、`gimppaintselecttool.c` | 同上 | 前景選取完成(global matting,GIMP 預設的 Levin 未移植;畫面待目視)。繪畫選取不做:GIMP 的 Playground 實驗工具,依賴 GEGL workshop 與外部 maxflow |
| 10 | N 點變形、籠形變形 | `gimpnpointdeformationtool.c`、`gimpcagetool.c` | 同上 | 完成。N 點變形:控制點一次拖一個;籠形:頂點一次拖一個,閉合後不增減 |
| 11 | MyPaint 畫筆 | `gimpmybrushtool.c`;動工時先決定移植或綁定 libmypaint | 同上 | 完成。決定移植:libmypaint(ISC)的動態引擎 + GIMP 自己的 surface。內建 6 支自訂筆刷;mypaint-brushes 的 `.myb` 放到 `%APPDATA%/gimp-rust/mypaint-brushes` 才會出現。沒有對稱繪畫 |
| 12 | Indexed 模式、32 位元整數與 64 位元浮點 | 儲存、合成、轉換、XCF | 引擎測試、XCF 往返 | 完成(畫面待目視)。U32 / F64 以 f32 儲存(超過 24 位元有效位數的部分不保留)。Indexed:像素仍以 RGBA8 儲存,每次編輯後對回色表、Alpha 二值化;灰階走 RGB 量化;濾鏡不停用(結果對回色表);PNG 匯出仍是 RGBA |

## 驗證

- 每項:受影響 crate 的測試 + NSH dev 建置。不跑整個專案的測試。release 建置(開 LTO 後約 24 分鐘)只在請使用者試用時做。
- 新濾鏡用分塊平行執行,並加入效能量測。
- 畫面檢查:每完成一段(1–4、5–6、7–8、9–12)列出檢查項目請使用者試用;使用者不在用電腦時才自行操作。只關閉自己啟動的程式。
- 拖曳手感、手寫筆:留給使用者。

# 第六輪

項目為畫面檢查後列出的全部缺口(A–E)。流程同前:先讀 GIMP / GEGL 原始碼 → 實作 → 只跑改到部分的測試 → NSH dev 建置 → 更新 `tool-roadmap.md` / `menu-inventory.md` → 單獨 commit。不自動 push,不跑整個專案的測試。

## 順序

先做日常使用就會碰到的,再補濾鏡與選單,改版放在功能之後(版面要容納的項目那時才確定),畫面檢查最後一次做完。

| 序 | 項目 | 內容 | 驗證 | 狀態 |
|---|---|---|---|---|
| 1 | 開啟 / 新增不卡畫面 | File > Open、New、Revert 移到背景工作並顯示標籤 | app-core 與無視窗測試 | 完成(New 原本就在背景;Open、Open Recent、Revert 改為背景,沒有百分比與取消) |
| 2 | 圖層縮圖反映濾鏡 | 有非破壞性濾鏡時縮圖用套用後的像素 | 引擎或 app-core 測試 | 完成 |
| 3 | 濾鏡對話框不擋預覽 | 先確認 NSH 對話框能否移動或靠邊 | 無視窗測試、畫面 | 完成(有即時預覽的對話框改靠右上;不能拖曳;畫面待目視) |
| 4 | N 點變形格線密度 | 照 `gimpnpointdeformationtool.c` 的顯示預設對齊 | app-core 測試 | 不改:GIMP 預設即 `square-size` 20、顯示完整格線,現況已一致(可用 Density 或 Mesh visible 調整) |
| 5 | 濾鏡:簡單類 | Focus Blur、Deinterlace、Neon、Cell / Simplex Noise、Diffraction、Sinusoid、Spiral | 引擎像素測試、`examples/perf.rs` | 完成(畫面待目視;4000×3000:Diffraction 約 13 s、Focus Blur 約 9 s、Neon 約 3 s,其餘 < 0.6 s) |
| 6 | 濾鏡:藝術類 | Apply Canvas、Glass Tile、SLIC、Waterpixels | 同上 | 完成(畫面待目視;4000×3000:Waterpixels 約 5–11 s、SLIC 約 2 s) |
| 7 | 濾鏡:扭曲與對應 | Apply Lens、Engrave、Newsprint、Value Propagate、Fractal Trace、Illusion、Little Planet、Panorama、Recursive Transform、Paper Tile | 同上 | 完成(畫面待目視;4000×3000:Recursive Transform 約 2.2 s,其餘 0.3–1.7 s;Recursive Transform 只有單一矩陣) |
| 8 | 濾鏡:通用類 | Convolution Matrix、Distance Map、Normal Map(GEGL Graph 需要通用運算圖,不做) | 同上 | 完成(畫面待目視;4000×3000 約 0.7–1 s;GEGL Graph 未做:需要通用運算圖) |
| 9 | 小型選單缺口 | Colors > Histogram 對話框、Print Size、格線顏色、自訂視圖旋轉角度、Show Sample Points | app-core 與無視窗測試 | 完成(畫面待目視) |
| 10 | 非破壞性濾鏡補齊 | 濾鏡遮罩、不透明度、混合模式(含 XCF) | 引擎測試、XCF 往返 | 完成 |
| 11 | Preferences 與快速鍵重新綁定 | 範圍依 GIMP 原始碼定,只放本專案有作用的項目 | app-core 與無視窗測試 | 完成 |
| 12 | UI 統一改版 | 依 `ui-audit.md`、`nsh-design-guides` 出草稿,**使用者選定後**才實作 | 畫面 | 草案完成(`ui-drafts.md`),待選 |
| 13 | 畫面檢查 | 本輪項目,加上 Foreground Select、Indexed XCF 重開、Seamless / Perspective Clone 套用 | 前景操作,**先取得使用者同意** | 完成,修掉的問題見下 |

## 驗證

- 每項:受影響 crate 的測試 + NSH dev 建置;新濾鏡加入效能量測。
- 畫面:過程中只用無視窗測試與不搶焦點的方式;需要滑鼠的檢查集中在第 13 項。
- 只關閉自己啟動的程式。

### 第 11 項:快速鍵與 Preferences 的範圍

- Edit > Keyboard Shortcuts:點一個動作再按新按鍵;Esc 放棄、Backspace / Delete 清掉(同 `gimpactioneditor` 的行為);按鍵已屬其他動作時移給新動作(GIMP 會先詢問,這裡直接移);「Reset all」回預設。可綁定的是:Undo、Redo、Invert selection、Toggle Quick Mask、Swap / Default colors 與所有工具。選單裡其他項目、`Enter` / `Esc` / 方向鍵、Text 工具的樣式鍵不能改。
- Edit > Preferences:布景、透明格樣式、格子大小、自訂格色。只放目前有作用、且 GIMP 也記住的項目;View 選單的同名項目只改這一次,Preferences 的才存檔。
- 存放:`%APPDATA%\gimp-rust\preferences`,`名稱=值` 一行一項(`app-core/src/prefs.rs`)。

### 第 13 項:畫面檢查結果(2026-12-24)

修掉的問題:復原濾鏡後畫布不重畫;濾鏡帶混合模式時後面的濾鏡(含對話框預覽)找不到圖層;格線顏色沒有傳到畫布,白色另有編碼精度問題;新建 / 開啟文件後尺規用英寸;深色布景下濾鏡名稱看不見。

未逐一目視:第 7、8 項新增的濾鏡(除 Convolution Matrix 對話框)、View 的旋轉角度欄位與 Show Sample Points。

觀察到、未改:開著 Histogram 時右側欄把圖層的濾鏡清單擠掉。

## 第七輪

順序:先收尾小項,再功能缺口與效能,版面改版放在功能之後(改版才不用重做),畫面檢查最後一次涵蓋。每項一個提交,只跑改到的測試,不 push。動 GIMP / GEGL 的功能前先讀原始碼。

| 序 | 項目 | 內容 | 驗證 | 狀態 |
|---|---|---|---|---|
| 1 | 過期的 `colors` 測試 | 選單項目改成開對話框後的新流程 | 該測試 | 完成 |
| 2 | Histogram 擠掉濾鏡清單 | 右側欄高度分配 | 無視窗測試 | 完成 |
| 3 | View 選單缺口 | Dot for Dot、Show All、貼齊路徑 / 邊界 / 等距、Display Filters | app-core 與無視窗測試 | 完成:貼齊路徑 / 邊界、Dot for Dot、Display Filters。未做:Show All(合成只算畫布範圍)、等距吸附(GIMP 只用在矩形吸附,本專案沒有) |
| 4 | File 選單缺口 | Open Location、Open as Link Layer、Copy Image Location(依賴引擎沒有的模型時,先記錄做得到的範圍) | 同上 | 完成:Open Location、Copy Image Location。未做:Open as Link Layer(引擎沒有連結圖層) |
| 5 | 非破壞性濾鏡 | 遮罩顯示與編輯、沒有選項的濾鏡可保持可編輯、群組圖層 | 引擎測試、XCF 往返 | 完成:群組圖層的濾鏡(含 XCF)。遮罩編輯與無選項濾鏡經查 GIMP 本來就沒有,不做 |
| 6 | 前景選取 | Levin 演算法(GIMP 預設)、套用前的遮罩預覽 | 引擎與 app-core 測試 | 完成:Levin 引擎(預設,可選 Global)。未做:套用前的遮罩預覽(需要背景預覽與畫布疊圖) |
| 7 | 慢濾鏡加速 | Diffraction、Focus Blur、Waterpixels;輸出不變 | 既有測試、perf 前後比較 | 完成(4000×3000,輸出逐位元相同):Diffraction 9.2 → 1.05 秒、Focus Blur 7.8 → 4.3 秒、Waterpixels 3.1 → 1.7 秒 |
| 8 | GEGL Graph | 依 `operations/common/gegl.c` 的字串語法串接本專案已有的濾鏡(線性鏈;不做通用運算圖,不支援的語法明確報錯) | 引擎測試 | 完成:線性串接本專案已有的濾鏡(可非破壞性、可存 XCF);分支、列舉名稱、顏色字串不支援,會報錯 |
| 9 | 版面統一改版 | `ui-drafts.md` 全部採建議案(1A–6A) | 無視窗測試 | 完成:標題一律 TEXT、寬度兩種、底部按鈕取消在左並用動詞、對話框布林改核取方塊;工具列原本就是 toolbar(草案誤記);相關 UI 測試通過,外觀未目視 |
| 10 | 畫面檢查 | 本輪項目,加上上一輪未目視的濾鏡、旋轉角度欄位、Show Sample Points | 桌面操作,**動手前先取得使用者同意** | 完成:Open Location、Copy Image Location、Dot for Dot、Display Filters、GEGL Graph、群組濾鏡、前景選取、New / Print Size / Curves / 任意旋轉對話框、吸附路徑與邊界框、Show Sample Points、15 個濾鏡(先前那批與加速的三個)正常;修了引擎錯誤訊息被開檔提示蓋住、對話框關閉後快捷鍵失效、群組仍顯示 Merge filters。右欄面板多開時圖層清單被擠掉,已改為下方面板在剩餘空間捲動 |
| — | 手寫筆筆尾橡皮擦 | 需要實體筆,由使用者驗證 | | 待使用者 |

## 第八輪

順序:先收掉小缺口,再做最不確定的輸出比對,接著效能與功能,最大的連結圖層放在後面,畫面檢查最後一次涵蓋。每項一個提交,只跑改到的測試,不 push。動 GIMP / GEGL 的功能前先讀原始碼。

| 序 | 項目 | 內容 | 驗證 | 狀態 |
|---|---|---|---|---|
| 1 | 介面與文件小項 | New Image 對話框加標題;濾鏡清單名稱欄加寬,不斷行;`CLAUDE.md` 的專案現況改為目前實況 | 無視窗測試;文件對照程式 | 完成 |
| 2 | 濾鏡與 GIMP 比對:工具 | 用本機 `gimp-console`(3.2,不開視窗)與本專案對同一張測試圖、同一組參數輸出 PNG,逐像素比較;報告每個濾鏡的最大差與相異像素比例 | 以恆等與反相確認兩邊色彩管理一致(差為 0),比較才有意義 | 完成:235 組;不套濾鏡時最大差 1,81 組一致(最大差 ≤1),43 組被 GIMP 丟掉(XCF 對照表缺第五、六輪濾鏡) |
| 3 | 濾鏡比對:執行與修正 | 兩邊都有的濾鏡全部跑預設值與一組非預設值。可修的移植錯誤就修;原因是取整、浮點或已記錄的差異就寫進 `docs/filter-compare.md` | 修正處加引擎測試 | 部分完成:228 組中 162 組一致;修了 XCF 對照、雜訊亂數、正弦、梯度、掃描範圍。未查清的見 `filter-compare.md` |
| 4 | 大圖效能 | 4000×3000、多圖層:濾鏡預覽、前景選取、群組濾鏡、筆刷。以 app-core 量「操作到畫面」時間,超過 1 秒又沒有進度標籤的要處理;輸出不變 | 修改前後數字;既有測試逐位元相同 | 完成(量測):4000×3000 的濾鏡預覽 0.4–5.3 秒,期間都有進度(標籤改為濾鏡名稱);前景選取(Levin,大橢圓)41 秒、有進度。未加速:要把共軛梯度換成 GEGL 那樣的直接解或多重網格,結果數值會略有不同 |
| 5 | 前景選取遮罩預覽 | 依 `gimpforegroundselecttool.c`:筆劃後在背景算摳圖,遮罩以色彩疊在畫布上,Enter 才套用 | 引擎與 app-core 測試 |完成:第一次 Enter 在背景算遮罩並以 Quick Mask 疊色預覽,補筆畫 / Undo 會重算,第二次 Enter 套用;未對齊:顏色為紅(GIMP 藍)、沒有灰階預覽模式;補筆畫 / Undo / Esc 會中斷算到一半的舊計算(放開筆畫時) |
| 6 | View > Show All | 依 `gimpdisplayshell` 的 show-all:顯示畫布外的圖層內容 | 引擎與 app-core 測試 |完成:View > Show all(畫到可見圖層的範圍,畫布邊界畫線);未做:padding 顏色選項、通道 / Quick Mask 覆蓋色、尚未套用的變形預覽、捲動範圍跟著擴大 |
| 7 | 等距吸附 | 依 `gimpimage-snap.c` 的 equidistance 與 View 選單的預設值 | app-core 測試 |完成:矩形吸附(移動圖層與選取)與 View > Snap to equidistance;路徑只看中心點、不畫吸附提示線、其他工具沒有矩形吸附 |
| 8 | File > Open as Link Layer | 依 `gimplinklayer.c` / `gimplink.c`:圖層記來源檔,重新讀取、轉為一般圖層、XCF 存讀。先列出做得到的範圍,做不到的(例如監看檔案變更、向量重新取樣)記在檔頭與文件 | 引擎測試、XCF 往返、用 GIMP 開啟我們存的檔 |完成:匯入、重新載入(Layer > Reload linked layer)、Rasterize 解除、XCF 存取(無視窗 GIMP 3.2.8 認得)。未做:監看來源檔自動更新、縮放 / 旋轉後依變換重算(重新載入回到原尺寸)、手繪後凍結 / 還原 |
| 9 | 畫面檢查 | 第 1、5–8 項的畫面 | 桌面操作,**動手前先取得使用者同意** | 完成:修了移動工具在選取清除後殘留選取框 |
| 10 | 既有的測試失敗 | `text`、`toolbar_theme`(介面)與 `resources` 的兩個調色盤測試(共用全域目錄而互相干擾);第 1 項跑相關測試時發現,修改前就失敗 | 該三個測試檔 | 完成:都是測試本身的問題(時序、View 選單高過測試視窗、共用目錄) |
| — | 手寫筆筆尾橡皮擦、版面與手感 | 需要使用者實際操作 | | 待使用者 |

## 第九輪

順序:先做會影響輸出正確性的(Levin、濾鏡比對),再做小修正與既有功能缺口,接著工具缺口,效能放最後(是否值得做取決於第 1 項),畫面檢查一次涵蓋全部。每項一個提交,只跑改到的測試,不 push。動 GIMP / GEGL 的功能前先讀原始碼;做不到的部分記在檔頭與文件。

| 序 | 項目 | 內容 | 驗證 | 狀態 |
|---|---|---|---|---|
| 1 | Levin 的色彩轉換 | 依 `gimpforegroundselecttool.c`、`gimpchannel-select.c`、`matting-levin.c` 追三分圖與輸出的格式轉換,有出入就對齊 | 無視窗 GIMP 確認遮罩格式與 babl 轉換值;引擎測試 | 完成:輸出端 GIMP 不做轉換(一致);輸入端未知值原為 0.502,改為 GIMP 送進 GEGL 的 0.7366。另發現共軛梯度在病態處停在起始值,併入第 9 項 |
| 2 | 濾鏡比對收尾 | `filter-compare.md` 未查清的項目逐一查原因;可修的修,其餘記原因 | 重跑比對工具;修正處加引擎測試 | 完成:一致的組數 162 → 179;其餘記在 `filter-compare.md`,仍有未查明的 |
| 3 | 無障礙名稱與狀態 | New Image 的 Width / Height 名稱;選單勾選狀態可被輔助工具讀到(若 NSH 元件做不到就記錄) | 無視窗測試 | 完成:New Image 的 Width / Height 與數值欄有名稱;選單勾選項目 NSH 本來就以 UIA TogglePattern 提供狀態,第 10 項畫面檢查時確認 |
| 4 | View > Show All 缺口 | 捲動範圍隨可見圖層擴大;尚未套用的變形預覽畫到畫布外 | 引擎與 app-core 測試 | 完成:尚未套用的變形預覽畫到畫布外(顯示範圍隨預覽擴大,最多影像大小的兩倍)。捲動範圍:畫布沒有捲動列、平移本來就不設限,沒有要改的 |
| 5 | 連結圖層缺口 | 依 `gimplinklayer.c` / `gimplink.c`:來源檔變動時自動更新;縮放 / 旋轉後重新載入保留變換 | 引擎測試、XCF 往返 | 完成:來源檔寫入後自動重新載入(定時查修改時間);縮放、旋轉、翻轉、變形記成矩陣,重新載入與 XCF 存取後保留(GIMP 3.2.8 認得)。未做:自動更新不進復原記錄(這裡是一般步驟)、有選取時的變形不記矩陣、開啟 XCF 時不立刻依來源重算 |
| 6 | 吸附缺口 | 依 `gimpimage-snap.c`、各工具的 snap 設定:其他工具的矩形吸附、吸附提示線 | app-core 測試 | 完成:裁切框、矩形 / 橢圓選取的調整框、變形控制點與旋轉軸照 GIMP 的吸附位移。提示線:GIMP 本身不畫,不做 |
| 7 | 工具小缺口 | 色階自動與吸管、檢色資訊 LCh / LAB / CMYK、噴槍筆刷動態(先對照程式,已有的不做) | 引擎與 app-core 測試 | 完成:檢色資訊加上 LAB / LCh / CMYK(照 babl 無描述檔的換算,不套影像與 CMYK 描述檔)。色階自動與吸管本來就有;GIMP 內建的動態沒有一組接噴槍的流量或速率,不做 |
| 8 | 繪圖模式 | Dissolve、Color erase、Erase、Merge、Split,公式照 `app/operations/layer-modes` | 引擎測試、XCF 往返、與 GIMP 比對 | 完成:圖層模式與繪圖模式(筆刷、墨水、油漆桶、漸層、浮動選取)都可用。與 GIMP 3.2.8 比對:alpha 相同(Color erase 差 1),不透明像素差 ≤1,Dissolve 的亂數逐點相同 |
| 9 | 前景選取多重網格 | 同一方程式,改用多重網格預條件;目標是大圖明顯變快且誤差不增加 | 對嚴格收斂解比誤差與時間;既有測試 | 完成,做法改為「由粗到細給起點」:多重網格預條件實測比原本慢(2000×1500:7.1 秒對 3.4 秒),因為細層本來就只要幾次迭代,瓶頸是最粗層從 0.5 起算。最粗層改用縮小影像的解當起點,建矩陣與卷積平行化。4000×3000 合成圖 13.4 → 4.0 秒、10.8 → 3.8 秒;對嚴格收斂解,紋理圖誤差超過 1 階的像素 1.18% → 0.015%,平坦圖 0.002% → 0.007% |
| 10 | 畫面檢查 | 本輪有畫面變化的項目 | 桌面操作,**動手前先取得使用者同意** | 背景操作部分完成:五種圖層模式、New Image 寬高名稱、選單勾選狀態、Show All 變形預覽、連結圖層自動重新載入並保留縮放都正常;修了工具數值欄與圖層不透明度沒有名稱。實際拖曳部分(前景模式)也完成:裁切與變形控制點吸附開關對照有差異、檢色資訊 LAB/LCh/CMYK 顯示正常、4000×3000 前景選取 Enter 到預覽 4.0 秒 |
| — | 手寫筆筆尾橡皮擦、版面與手感 | 需要使用者實際操作 | | 待使用者 |


## 第十輪

順序:先把路線圖改正確,再做檔案格式(由小到大,PSD 最後),接著濾鏡比對,然後工具缺口,效能基準放在功能之後,畫面檢查一次涵蓋全部。每項一個提交,只跑改到的測試,不 push。動 GIMP / GEGL 的功能前先讀原始碼;做不到的部分記在檔頭與文件。

| 序 | 項目 | 內容 | 驗證 | 狀態 |
|---|---|---|---|---|
| 1 | 文件整理 | `tool-roadmap.md` 對照程式,改掉已完成卻寫缺的內容 | 逐項在程式裡找到依據 | 完成 |
| 2 | BMP | 依 `plug-ins/file-bmp`:讀(1/4/8/16/24/32 位元、RLE、由下往上)、寫(預設值照 GIMP) | 引擎測試、與 GIMP 互讀 | 完成:8 種 GIMP 匯出的檔案雙向比對差 0。未做:OS/2 Huffman、64 位元浮點、匯出選項 |
| 3 | TIFF | 依 `plug-ins/file-tiff`:8/16 位元、灰階 / RGB / Alpha、多頁開成多圖層、常見壓縮、ICC、解析度 | 同上 | 完成:8 種(含 LZW、deflate、PackBits、灰階、索引色、16 位元、多圖層)與 GIMP 3.2.8 比對差 ≤1。自己解析格式(`tiff` 套件不支援索引色與灰階加 alpha)。未做:BigTIFF、浮點、CMYK、JPEG / 傳真壓縮、匯出選項 |
| 4 | GIF | 依 `file-gif-load.c`、`file-gif-export.c`:讀(多格開成多圖層、透明)、寫(索引色) | 同上 | 完成:靜態、透明、交錯、動畫與 GIMP 3.2.8 像素一致,圖層名稱相同。未做:匯出動畫與交錯、註解 |
| 5 | PSD | 依 `plug-ins/file-psd`:先讀(圖層、群組、混合模式、遮罩、不透明度),再寫;範圍與做不到的記在檔頭 | 引擎測試、與 GIMP 互讀 | 完成:讀寫;8 / 16 位元、灰階、索引色、群組、遮罩、混合模式與 GIMP 3.2.8 互讀,像素差 0。未做:PSB、CMYK、剪裁群組、圖層效果與文字;16 位元檔的群組攤開(引擎群組只支援 8 位元) |
| 6 | 濾鏡比對收尾 | `filter-compare.md` 未查清的項目 | 重跑比對工具;修正處加引擎測試 | 部分完成:重跑比對;Noise Reduction 改為照 GEGL 就地更新;Whirl Pinch 查出是取樣器缺縮小濾波。其餘(Perlin、Waterpixels、Fractal Trace、Newsprint 非預設、各類取樣邊界差)維持 `filter-compare.md` 的未查清清單 |
| 7 | 選取與填色缺口 | 矩形選取的位置 / 大小欄位、構圖參考線、自動縮小;油漆桶即時預覽與 Ctrl 取色 | app-core 測試 |完成:矩形 / 橢圓選取的高亮、構圖參考線、可輸入的 X / Y / 寬 / 高、Auto shrink;油漆桶按下即預覽、拖曳加填、放開成一步,Ctrl 吸色。畫面待第 11 項檢查 |
| 8 | 漸層編輯 | 依 GIMP 色標對話框:顏色、位置、混合曲線;存成自訂漸層 | app-core 與無視窗測試 | 完成:色標 / 中點可輸入位置,端點與色標可套前景色,中點可改混合函數與著色類型,「Save gradient」存成使用者漸層 Custom(`.ggr`)。未做:兩側不同色、顏色類型(前景 / 背景參照)、漸層編輯自己的 Undo |
| 9 | 筆刷進階 | 自訂與編輯筆刷動態、mandala / tiling 對稱、筆刷編輯器 | 引擎與 app-core 測試 | 完成:Mandala 與 Tiling 對稱;自訂筆刷動態(大小 / 不透明度 / 角度 × 壓力 / 速度 / 方向 / 傾斜 / 淡出,直線曲線);筆刷編輯器(新增與修改產生式筆刷,存 `.vbr`)。未做:動態的曲線編輯與其他輸出 / 輸入;墨水工具沒有新的對稱;其他已開啟的文件要重開才看得到新筆刷 |
| 10 | 發佈版建置與效能基準 | `--profile dist` 建置,跑 `headless`、`live_stroke` 與畫面基準,和 `prototype-results.md` 比 | 數字寫進文件 | 完成:數字寫在 `prototype-results.md`。幀率約 60;本輪沒有變慢,但筆劃與模糊比早期紀錄慢,原因未查 |
| 11 | 畫面檢查 | 本輪有畫面變化的項目 | 桌面操作,**動手前先取得使用者同意** | 完成:以桌面操作看過矩形選取、油漆桶拖曳、漸層色標、筆刷編輯器、Mandala / Tiling、自訂動態,修了 5 個問題(對稱滑桿上限、下拉選單名稱、改選項後高亮 / 參考線不立刻重畫、混色按鈕不換行而被裁掉、欄位未取位數)。未檢查:油漆桶 Ctrl 吸色(工具無法按住修飾鍵)。已知未修:開關按鈕多縮排 8 px |
| — | 手寫筆筆尾橡皮擦、版面與手感 | 需要使用者實際操作 | | 待使用者 |

# 第十一輪以後:補完缺口

目標是補完〈目前未完成〉。一輪做一個範圍,驗證通過才進下一輪。每項一個提交,只跑改到的測試,不 push。動 GIMP / GEGL 的功能前先讀原始碼;做不到的記在檔頭與文件。需要實體手寫筆的項目留給使用者。

| 輪 | 範圍 |
|---|---|
| 11 | 圖層面板:改名、四種鎖定、拖曳排序與移入移出群組、色彩標籤;清除復原歷史;開關按鈕縮排 |
| 12 | 通道與路徑:新增、排序、顏色分量開關、SVG 匯入 / 匯出、複製貼上、合併可見路徑 |
| 13 | 資源與面板:筆刷面板、漸層 / 圖樣 / 調色盤管理、使用者 `.pat`、Colormap、取樣點讀值 |
| 14 | 繪圖:動態曲線與其他輸出 / 輸入、反轉、對稱(墨水、MyPaint)、線稿填色、漸層色標、舊版圖層模式 |
| 15 | 選取與變形缺口、向量圖層 |
| 16 | 調整與色彩介面 |
| 17 | 檔案格式 |
| 18 | 其他介面(自動儲存、分頁、範本、新增影像) |
| 19 | 濾鏡差異與效能調查 |

## 第十一輪:圖層面板

| 序 | 項目 | 驗證 | 狀態 |
|---|---|---|---|
| 1 | 圖層改名 | app-core 測試、畫面 | 完成:名稱重複時依 GIMP 加「 #n」 |
| 2 | 鎖定:內容、位置、透明度、顯示(含 XCF) | 引擎測試、XCF 往返、畫面 | 完成 |
| 3 | 拖曳排序、移入移出群組 | app-core 測試、畫面 | 完成:實際拖曳看過移入群組與同層排序 |
| 4 | 色彩標籤(含 XCF) | 引擎測試、畫面 | 完成 |
| 5 | 清除復原歷史;工具面板開關按鈕縮排 | 引擎測試、畫面 | 完成 |

## 第十二輪:通道與路徑

| 序 | 項目 | 驗證 | 狀態 |
|---|---|---|---|
| 1 | 通道與路徑:新增、上移下移、合併可見路徑 | 引擎測試、畫面 | 完成 |
| 2 | 路徑:SVG 匯入 / 匯出、複製 / 貼上 | 往返測試、畫面 | 完成:經系統剪貼簿;檔案對話框的匯入匯出未在畫面上操作。圓弧轉曲線的控制點可能與 GIMP 略有差異 |
| 3 | R / G / B / A 顯示與編輯開關 | 引擎測試、畫面 | 完成 |

色彩標籤(通道、路徑)未做;路徑轉向量圖層併入第十五輪。

## 第十三輪:資源與面板

| 序 | 項目 | 驗證 | 狀態 |
|---|---|---|---|
| 1 | 漸層、調色盤、圖樣的匯入、複製、改名、刪除;讀取使用者的 `.pat` | app-core 測試、畫面 | 完成:檔案對話框未在畫面上操作。圖樣沒有複製與改名 |
| 2 | 筆刷面板:縮圖、新增、複製、刪除、匯入 | app-core 測試、畫面 | 完成:只有產生式筆刷能複製(同 GIMP);沒有「重新整理」 |
| 3 | Colormap 面板:改色、加色、刪除未使用的色 | 引擎測試、畫面 | 完成:像素存顏色而非索引,重複的色分不出來;不能重排 |
| 4 | 指標與取樣點讀值:LCh、LAB、CMYK、xyY、Yu'v' | app-core 測試 | 完成:照 babl 無描述檔的換算,不套影像與 CMYK 描述檔 |

## 第十四輪:繪圖缺口

| 序 | 項目 | 驗證 | 狀態 |
|---|---|---|---|
| 1 | 舊版(legacy)圖層模式 19 種,XCF 存讀 | 引擎測試、XCF 往返、畫面 | 完成:沒有與 GIMP 逐點比對;繪圖模式不提供;Normal (legacy) 與 Color erase (legacy) 仍當成新模式讀入;圖層不透明度小於 100% 且下方半透明時,`min(下方, 圖層)` 以圖層的結果 alpha 近似 |
| 2 | 鎖定到視圖的筆刷跟著旋轉 / 翻轉(反轉)、墨水與 MyPaint 的對稱 | 引擎與 app-core 測試、畫面 | 完成:墨水 Mandala 有畫面驗證;MyPaint 對稱只搬位置(同 GIMP);視圖翻轉下的筆刷未在畫面上驗證 |
| 3 | 筆刷動態:曲線編輯、其他輸出(硬度、流量、速率、間距、長寬比、顏色、力道、抖動)與輸入(滾輪、隨機) | 引擎測試、畫面 | 部分完成:輸出加硬度、長寬比、間距、流量、速率,輸入加隨機,每個輸出 × 輸入一條 5 點曲線(文字欄輸入百分比,沒有圖形曲線)。未做:顏色(需要漸層跟著筆劃)、力道、抖動(沒有抖動選項)、滾輪與旋轉輸入(指標事件沒有資料)、噴槍的速率 |
| 4 | 油漆桶線稿填色 | 引擎測試 | 完成:填色時才計算(不在背景預先算);沒有「填色顏色當線稿」與描邊;沒有與 GIMP 逐點比對 |
| 5 | 漸層色標兩側異色、顏色類型、編輯 Undo | app-core 測試 | 完成:固定色只能取自前景色;拖端點不進編輯 Undo |

# 目前未完成

整理自以上各輪、`tool-roadmap.md`、`menu-inventory.md` 與 `filter-compare.md`(第十輪之後)。細節以各文件為準。

**需要使用者實際操作**
- 手寫筆:筆尾橡皮擦、壓感與傾斜的手感。
- 版面與拖曳手感。
- 油漆桶的 Ctrl 吸色、漸層端點色標與「Stop color from FG」(第十輪畫面檢查沒做到)。

**已知問題**
- 濾鏡與 GIMP 仍不一致的部分(`filter-compare.md`)。

**卡在缺少驗證手段**
- PSD 的文字圖層與圖層樣式(GIMP 讀得到,陰影等轉成濾鏡):需要 Photoshop 產生的樣本檔,GIMP 寫不出這兩種區段。
- 輸入法組字文字直接排進文字內(GIMP 的做法;目前浮在插入點上):需要用真實輸入法驗證,改錯會讓中文輸入壞掉。

**需要先決定要不要做**
- 多視窗(GIMP 的非單一視窗模式):會改變已定案的版面。

**效益低,未做**
- TIFF 含 alpha 的 JPEG(需要四分量的 JPEG 編解碼,現有套件沒有);各格式其餘的匯出選項(PNG 的交錯與壓縮等級等)。
- 各工具列在 `tool-roadmap.md` 的小項目。
- 面板盤點的面板都有了;個別面板缺的按鈕見 `menu-inventory.md`。
- 不做:繪畫選取(GIMP 的實驗工具)、任意運算圖的 GEGL Graph。

## 第十五輪:選取、變形、文字、向量

| 序 | 項目 | 驗證 | 狀態 |
|---|---|---|---|
| 1 | 選取工具拖曳中切換從中心展開與固定比例(Ctrl / Shift) | app-core 測試 | 完成:按鍵狀態隨下一次指標移動生效 |
| 2 | 裁切參考線 Number of lines / Line spacing、自動縮小 | app-core 測試、畫面 | 完成:「Line spacing」在 GIMP 的矩形上什麼都不畫,不提供 |
| 3 | 3D 變形的限制軸與旋轉順序 | app-core 測試 | 完成:沒有區域座標系與軸心選擇;畫面未驗證 |
| 4 | 移動路徑 | app-core 測試、畫面 | 完成:只移動目前路徑(不能點選其他路徑、方向鍵不移動路徑) |
| 5 | 向量圖層(含路徑轉向量圖層) | 引擎測試、XCF、畫面 | 完成:純色填色 / 描邊、跟著路徑重畫、移動圖層移動路徑、XCF 存讀;沒有圖樣、端點 / 轉角 / 虛線的介面,繪製時直接點陣化,沒和 GIMP 互開驗證 |
| 6 | 直排文字 | 引擎測試、畫面 | 完成:GIMP 的四種直排方向、固定框、游標與 XCF `base-direction`;方向鍵左右仍是前後字,沒和 GIMP 比對像素 |

## 第十六輪:調整與色彩介面

| 序 | 項目 | 驗證 | 狀態 |
|---|---|---|---|
| 1 | 顏色歷史(跨重啟保留) | app-core 測試、畫面 | 完成:面板顯示最近 10 色(GIMP 顯示 12) |
| 2 | R、G、B 滑桿 | 畫面 | 完成:只有 0–255,沒有百分比與 LCh 切換 |
| 3 | 色階在直方圖上拖曳把手、亮度對比在影像上拖曳 | app-core 測試、畫面 | 完成:影像拖曳要先按「Drag on image」(對話框是模態的,GIMP 可直接拖) |

## 第十七輪:檔案格式

| 序 | 項目 | 驗證 | 狀態 |
|---|---|---|---|
| 1 | GIF 匯出動畫(延遲、處置、重播次數) | 引擎測試、headless UI 測試 | 完成:不寫交錯與註解;超出畫布直接裁掉 |
| 2 | 匯出選項對話框(JPEG / WebP 品質、WebP 無損、GIF 動畫、TIFF 壓縮) | headless UI 測試(只走過 GIF 這條) | 完成:只有這幾項,JPEG 的漸進 / 取樣等仍用預設 |
| 3 | TIFF 壓縮匯出(LZW、Pack Bits、Deflate) | 引擎測試 | 完成 |
| 4 | PSD:讀取 PSB 與 CMYK | 引擎測試(手組檔案) | 完成:沒有用 Photoshop 或 GIMP 產生的檔案比對;不寫 PSB、CMYK |
| 5 | TIFF:讀取 BigTIFF 與 CMYK | 引擎測試(手組檔案) | 完成:沒有用其他軟體產生的檔案比對 |

## 第十八輪:其他介面

| 序 | 項目 | 驗證 | 狀態 |
|---|---|---|---|
| 1 | 分頁拖曳排序、每份影像記住自己的視圖 | 畫面 | 完成 |
| 2 | 使用者範本刪除 | app-core 測試、畫面 | 完成:編輯 = 刪掉後由影像再建;範本清單原本要重開程式才更新,一併修正 |
| 3 | 新增影像的圖樣填入 | 畫面 | 完成 |
| 4 | 影像的自動儲存 | 讀 GIMP 原始碼 | 不做:GIMP 只自動儲存設定檔(`gimp_rc_set_autosave`),沒有影像自動儲存,從缺口移除 |

## 第二十輪:面板缺口

| 序 | 項目 | 驗證 | 狀態 |
|---|---|---|---|
| 1 | 圖層列右鍵選單(同 Layer 選單) | headless 測試、畫面 | 完成 |
| 2 | 依名稱選取圖層(GIMP 的項目搜尋,純文字比對) | app-core 測試(對話框畫面未看) | 完成:只有純文字比對,沒有 glob / regexp 與「連結圖層集合」;不比對重音字母的 ASCII 拼法 |
| 3 | 複製單一圖層後副本成為作用中 | app-core 測試 | 完成(實測右鍵選單時發現) |
| 4 | 圖樣的複製與改名;調色盤的欄數與顏色名稱 | app-core 測試、畫面(調色盤;圖樣區段未看) | 完成:排序在 GIMP 是 Script-Fu「Sort Palette」,歸外掛,不做 |
| 5 | 通道與路徑的色彩標籤(XCF 存讀) | XCF 往返測試、畫面(通道) | 完成 |
| 6 | 筆刷面板的 Refresh(重讀筆刷資料夾,移除檔案已不在的筆刷) | 只有編譯,沒有測試與畫面檢查 | 完成 |
| 7 | 影像註解(XCF 的 `gimp-comment`):新增影像與影像屬性的欄位 | XCF 往返與復原測試、畫面(影像屬性) | 完成:單行輸入(GIMP 是多行);匯出的 PNG / JPEG 不帶註解 |
| 8 | Tool Presets 面板:儲存目前工具、選項、筆刷、圖樣、漸層,按名稱套用、刪除 | 存檔格式測試、畫面 | 完成:存自己的文字檔(不讀寫 `.gtp`);沒有改名、沒有逐項勾選套用哪些、沒有內建預設 |
| 9 | 動態的顏色、力道、抖動輸出;筆刷工具的 Force、Apply jitter、Jitter amount;Tool Presets 補存 Incremental、Lock to view、穩定器 | 引擎像素測試、畫面(選項) | 完成:抖動的亂數由位置決定(GIMP 用 `g_random`);顏色取目前漸層,不理會漸層工具的反向與重複;實際下筆未在畫面上看 |
| 10 | 變形工具的 Clipping:Adjust、Clip、Crop to result、Crop with aspect(移植 `gimp-transform-resize.c`) | 與 GIMP 原始 C 編譯後的輸出比對十組矩形、畫面(選項) | 完成:拖曳中的預覽一律是 Adjust;Straighten 仍固定 Adjust;實際套用的像素未在畫面上看 |
| 11 | Clone / Heal / 塗抹 / 模糊 / 加深的抖動與力道(`gimppaintoptions-gui.c`:筆刷工具都有;鉛筆沒有力道) | 引擎測試、畫面(選項) | 完成:實際筆劃未在畫面上試 |
| 12 | 統一變形的「Scale around pivot」(`frompivot-scale`) | 單元測試 | 完成:未在畫面上拖曳 |
| 13 | TIFF 的浮點(16 / 32 / 64 位元,預測子 2、3)與 32 位元整數讀寫 | 單元測試;與 GIMP 3.2.8 雙向比對 f32 / half / u32 | 完成:灰階浮點在記憶體裡是 RGBA;64 位元與預測子 3 只有單元測試 / 未與 GIMP 比 |
| 14 | 圖層群組支援 16 位元整數文件;PSD 讀 16 位元檔保留群組 | 引擎測試(群組、PSD 來回) | 完成:浮點與線性儲存文件仍不支援群組;未在畫面上看 |
| 15 | 匯出 PSB | 引擎測試;GIMP 3.2.8 開啟 8 / 16 位元含群組的檔案 | 完成:超過 30000 像素的影像沒有實際試;匯出對話框的篩選項只編譯 |
| 16 | 筆刷動態的圖形曲線編輯(任意控制點、角點) | 引擎與文字格式測試;畫面拖曳控制點後關閉再開 | 完成:引擎存 33 點取樣(GIMP 是 256 點);用拖過的曲線下筆沒有在畫面上看 |
| 17 | Dynamics 與 MyPaint Brushes 面板 | 畫面:選取、切換工具、高亮 | 完成:只有清單選取,沒有新增 / 複製 / 刪除 |
| 18 | 3D 變形的區域座標系與軸心 | app-core 測試;畫面旋轉、換軸心、區域平移 | 完成:軸心只有九個位置;區域座標系的旋轉與 Alt 鍵沒有在畫面上試 |
| 19 | TIFF:讀 JPEG 與傳真壓縮(G3 一維、G4);寫 JPEG 與 BigTIFF | 引擎測試;GIMP 3.2.8 雙向 | 完成:JPEG 只寫 8 位元無 alpha;超過 4 GiB 的檔案沒有實際寫過;匯出對話框只編譯 |
| 20 | JPEG 匯出選項 Progressive、Optimize、Subsampling | 引擎測試(檔頭標記) | 完成:沒有 smoothing、restart、DCT、算術編碼、CMYK;匯出對話框只編譯 |
| 21 | 濾鏡比對:Median Blur、Deinterlace 對齊;Paper Tile 查明原因 | GIMP 3.2.8 逐像素比對(181 / 227 一致) | 完成 |
| 22 | 圖層合成模式 clip-to-backdrop(*Layer > Clip to backdrop*)與 PSD 剪裁群組 | 引擎測試、畫面檢查、GIMP 3.2.8 開我們寫的 XCF / PSD | 完成:沒有 union / clip-to-layer / intersection;PSD 多個連續剪裁圖層的匯出沒有和 Photoshop 比對 |
| 23 | 濾鏡比對:Perlin Noise、Newsprint、Fractal Trace、Whirl Pinch、全景投影、Waterpixels | GIMP 3.2.8 逐像素比對(181 → 187 / 227 一致,見 `filter-compare.md`) | 完成 |
| 24 | Document History 與 Buffers 面板 | 畫面:清單、貼成新圖層、刪除 | 完成:只顯示檔名,沒有縮圖與單項移除;「Clear history」沒有按 |
| 25 | Templates 面板(使用者範本與內建範本,按下開 New Image 並帶入) | 畫面:內建範本帶入對話框 | 完成:使用者範本列沒有在畫面上試;面板內不能刪除範本(在 New Image 的清單刪) |
| 26 | Error Console 面板 | 畫面:三則狀態訊息、清單 | 完成:只記狀態列出現過的訊息,沒有嚴重度圖示與另存 |
| 27 | PSD / PSB 匯出 CMYK;CMYK 讀取改照 babl(線性光) | 引擎往返測試;GIMP 3.2.8 開 8 / 16 位元檔 | 完成:只有無描述檔的簡式;匯出對話框只編譯;沒和 Photoshop 比對 |
| 28 | TIFF 匯出 CMYK(8 / 16 位元) | 引擎往返測試;GIMP 3.2.8 開檔 | 完成:只有簡式;JPEG 壓縮不支援 CMYK;匯出對話框只編譯 |
| 29 | 形狀工具的新圖層改為向量圖層 | 引擎與 app-core 測試;畫面畫矩形、Undo | 完成:顏色仍用前景 / 背景色 |
| 30 | 形狀工具的端點、轉角、斜接上限、虛線樣式 | app-core 測試;畫面畫長虛線矩形 | 完成:沒有圖樣、自訂虛線、虛線位移 |
| 31 | 油漆桶線稿填色的手動封口(填色顏色當線稿) | 引擎測試;畫面看選項 | 完成:沒有與 GIMP 逐點比對;畫面沒有實際填色 |
| 32 | 魔術棒 / 油漆桶的相連區域搜尋加速 | 選取測試;dist 建置量測 | 完成:整片同色 4000×4000 由 1.2 s 降到 0.46 s(2000×2000:0.30 → 0.11 s);仍超過 100 ms,且沒有量雜訊照片 |
| 33 | Dashboard 與 Device Status 面板 | 畫面:數值與畫一筆後的裝置、工具 | 完成:記憶體、CPU 只支援 Windows |
| 34 | TIFF 黑白索引色寫成 1 位元,CCITT Group 4 壓縮 | 引擎往返測試;GIMP 3.2.8 開檔 | 完成:沒有 Group 3 匯出(`fax` 套件沒有編碼器);匯出對話框只編譯 |
| 35 | TIFF 讀取 Modified Huffman、二維 Group 3;修正一維 Group 3 讀錯像素 | 單元測試;libtiff(Pillow)產生的 10 個檔案逐像素比對 | 完成 |
| 36 | TIFF 匯出 CCITT Group 3;IFD 欄位依標籤排序 | 單元測試;libtiff(Pillow)讀回四種壓縮零差異 | 完成:匯出對話框只編譯 |
| 37 | Color 面板的 HSV、CMYK 滑桿 | 換算單元測試;畫面切換三組滑桿 | 完成:LCh 於第 41 項補上;CMYK 是沒有描述檔的簡式 |
| 38 | PNG 讀寫解析度與影像註解,索引色寫成索引色,無 alpha 不寫 alpha | 單元測試;Pillow 與 GIMP 3.2.8 讀回 | 完成:沒有單位的 pHYs(只有長寬比)忽略 |
| 39 | JPEG 讀寫影像註解(COM 區段) | 單元測試;GIMP 3.2.8 讀回 | 完成 |
| 40 | 色盤排序 | 單元測試;畫面依色相排序內建色盤(先複製) | 完成:只有 All 模式,次要鍵固定為 Saturation |
| 41 | Color 面板的 LCh 滑桿 | 換算單元測試(含紅色的 D50 值) | 完成:畫面只編譯(與其他三組同一套版面) |
| 42 | 圖層合成模式 Clip to layer、Intersection(含 XCF 讀寫) | 單元測試;XCF 給 GIMP 3.2.8 合併後逐像素比對(Normal、Multiply,差 ≤1) | 完成:穿透群組與改 alpha 的模式不支援這兩種 |
| 43 | 漸層色標的固定色可輸入十六進位 | 解析單元測試 | 完成:欄位只編譯 |
| 44 | Offset 的「By width/2, height/2」三個按鈕(`gimpoffsettool.c`) | 畫面:繞回偏移後筆點移動寬高的一半 | 完成 |
| 45 | TIFF 讀取舊式 JPEG(壓縮 6,整張一個串流) | 自製 RGB、灰階檔案,與 libtiff 逐像素相同 | 完成:分條各自帶表格的寫法不讀 |
| 46 | Undo History 步驟縮圖 | 畫面:兩筆後三列各有不同縮圖 | 完成:面板關著時做的步驟沒有縮圖 |
| 47 | Dynamics 的 New / Duplicate / Delete / Refresh,讀寫 `.gdyn` | 單元測試;讀 GIMP 附的 7 個檔;GIMP 3.2.8 載入寫出的檔;畫面新增、套用、刪除 | 完成:沒有改名與匯入按鈕 |
| 48 | MyPaint Brushes 的 Refresh 與 Delete | 單元測試;畫面放入檔案後重新整理、選取、刪除 | 完成:GIMP 沒有新增與複製 |
| 49 | 每個圖層的 Blend space / Composite space,XCF 讀寫 | 單元測試(GIMP 3.2.8 的值,8 位元與浮點);六組 XCF 和 GIMP 相差 ≤1,我方另存後 GIMP 合併結果相同 | 完成:沒有 from color profile 與 LAB;16 位元 / 浮點檔裡單一圖層指定感知式現在可以開 |
| 50 | Canvas Size 的寬高鎖 | 畫面:勾選後改寬,高度依比例變動 | 完成 |
| 51 | 舊版模式 Dodge / Divide / Burn 的 0/0 修正 | 單元測試(GIMP 量到的值);19 個舊版模式 × 1024 個隨機像素與 GIMP 3.2.8 比對(預乘值相差 ≤1),修正前 Divide、Burn 有 168 個像素不符 | 完成;路線圖「缺舊版模式」是過時記載,已更正 |
| 52 | 漸層工具:拖端點可 Undo / Redo | 單元測試;畫面拖端點後 Undo | 完成 |
