# 選單功能盤點

依 `gimp-master` 的 `menus/image-menu.ui.in.in` 對照 NSH 前端的選單(2026-12-23;2026-12-25 對照現況更新)。用標籤比對後人工複核;只列**缺的**,名稱不同但功能已有的不列(例如 Raise / Lower layer、遮罩操作、Sharpen (Unsharp Mask)、Color to Grayscale、Clip RGB)。停靠面板另見下方〈面板盤點〉;Tools 選單等同工具列,缺的工具見 `tool-roadmap.md`;Debug、Help 不列。

「小」= 引擎已有對應能力,只差選單或少量程式。

| 選單 | 缺 | 備註 |
|---|---|---|
| File | Page Setup | GIMP 由 `plug-ins/print` 提供;Print… 已有(沒有版面分頁) |
| Filters | Script-Fu、Python-Fu 子選單與第三方外掛的項目 | 只有濾鏡外掛(見 `plugin-host-design.md`);腳本主控台與 GIMP 外掛相容未做 |
| Filters / Generic | — | GEGL Graph 只支援線性串接(見 `gegl_graph.rs` 檔頭) |

View 選單與 GIMP 的差異:視圖旋轉 / 翻轉時尺規不跟著轉,文字輸入框只移動位置、本身不旋轉;Padding Color 沒有顏色對話框,「Custom Color」改為取前景色;Fullscreen 只切換視窗模式,停靠面板維持原樣(GIMP 另有一組全螢幕顯示設定)。

具名緩衝區只活在本次執行(同 GIMP),管理在「Paste Named…」對話框與 Buffers 面板;Fill Selection Outline 直接用前景色,沒有填色對話框與圖樣;使用者範本只記尺寸、解析度、單位與像素型態,出現在 New Image 的「User」分類,尚無編輯 / 刪除範本的介面。

任意角度旋轉:影像走角度對話框(裁切方式固定為 Adjust、線性內插),圖層直接切到旋轉工具(同 GIMP);整張旋轉時文字圖層會先點陣化。Rasterize 只支援文字圖層與連結圖層,沒有 GIMP 3 的「還原為文字」。

第五輪濾鏡第一批(Kaleidoscope、Lens Distortion、Selective Gaussian Blur、Bloom、Supernova、Lens Flare)與 GEGL 的差異:Kaleidoscope 沒有 Expand 與「不裁到輸入大小」;Lens Distortion 沒有背景色(超出部分透明);Selective Gaussian 只以自己當比較依據;Supernova 的種子預設 0(GEGL 是隨機);Bloom 的高斯一律用截斷 FIR。

第五輪第二批(Wind、Oilify、Cartoon、Cubism、Solid Noise、Plasma、Perlin Noise、Bump Map、Displace、Variable Blur)的差異:雜訊與 Cubism 的種子預設 0(GEGL 是隨機),寬高固定用圖層大小;Cubism 背景固定透明;Oilify 不接逐點調整半徑 / 指數的 aux 圖;第二張輸入圖在對話框裡選圖層(預設目前圖層),沒有 GIMP 的影像來源挑選器;Variable Blur 半徑上限 200,σ ≥ 2 用三次方框近似;Displace 的 Loop 邊界是把取樣點折回圖內;Lens Blur 半徑上限 200,沒有「不裁到輸入大小」;Mosaic 的 Rough tile surface 亂數由種子決定。

第六輪濾鏡(Focus Blur、Deinterlace、Neon、Cell / Simplex Noise、Diffraction Patterns、Linear Sinusoid、Spiral)與 GEGL 的差異:種子預設 0(GEGL 隨機);寬高固定用圖層大小;Focus Blur 半徑上限 200,焦點只能用數值設定(沒有畫布上的控制)。
藝術類(Apply Canvas、Glass Tile、SLIC、Waterpixels):Glass Tile 把整層當一塊處理;Waterpixels 亂數種子固定、梯度前的高斯用截斷 FIR、平滑度上限 100。
扭曲與對應(Apply Lens、Engrave、Newsprint、Value Propagate、Fractal Trace、Illusion、Little Planet、Panorama Projection、Recursive Transform、Paper Tile)的差異:Apply Lens 背景固定透明;Fractal Trace 與兩個投影沒有縮小時的區域取樣,投影的寬高固定用圖層大小;Recursive Transform 只有一個矩陣,以縮放 / 旋轉 / 位移設定(GIMP 在畫布上拖四角、可多個矩陣),沒有 Fade color;Paper Tile 的種子預設 0。
通用類(Convolution Matrix、Distance Map、Normal Map):矩陣對話框沒有 GIMP 的旋轉 / 翻轉按鈕;選項超過 12 個的濾鏡對話框中段會捲動。
格線顏色只有前景色(GIMP 另有背景色,虛線的另一段固定白色),以四個預設色設定、沒有顏色對話框,畫面上半透明;Print Size 的 X / Y 解析度相等時連動,沒有連動開關。

Display Filters 是 View 下的子選單,一次只能套一個(GIMP 可疊多個),沒有 ACES 曲線與 Clip Warning。Dot for Dot 以 96 ppi 當螢幕解析度,只看影像的水平解析度。Open Location 下載用系統的 curl,存到暫存資料夾再開啟。

# 面板盤點

2026-12-25。GIMP 端依 `app/dialogs/dialogs.c` 的可停靠面板註冊與 `menus/*-menu.ui` 的動作;本專案端讀 `prototypes/nsh-canvas/src/lib.rs` 的各 `*_section` / `*_panel` 與 `app-core`。用程式碼比對,沒有逐一在畫面上操作;只列缺的,功能在別處有(例如選單列)的不算缺。

已有的面板:Toolbox、工具選項(含 Color 分頁與對稱設定)、Layers(含濾鏡清單)、Channels、Paths(後兩者在有項目時出現)、Selection Editor、Brushes、Colormap、Gradients、Palettes、Patterns、Fonts、Dynamics、MyPaint Brushes、Images、Navigation、Pointer、Sample Points、Histogram、Undo History。

## 圖層、通道、路徑

| 面板 | 缺 | 備註 |
|---|---|---|
| Layers | Normal 以外的模式明確指定 Union | 改名、四種鎖定、色彩標籤、拖曳排序已做(第十一輪);右鍵選單、依名稱選取(第二十輪);合成模式 Auto / Clip to backdrop / Clip to layer / Intersection;Blend space 與 Composite space(Auto / RGB (linear) / RGB (perceptual),沒有 GIMP 的 from color profile 與 LAB,改 alpha 的模式忽略) |
| Channels | - | 新增、排序、分量開關已做(第十二輪);色彩標籤(第二十輪) |
| Paths | - | 色彩標籤(第二十輪)、新增、排序、合併、複製貼上、SVG 匯入匯出、轉向量圖層(路徑工具的按鈕)已做 |

## 資源與其他

| 面板 | 缺 | 備註 |
|---|---|---|
| Brushes | - | 面板(第十三輪):縮圖、新增、複製、刪除、匯入 |
| Patterns | - | 面板:匯入、複製、改名、刪除使用者的 `.pat` |
| Palettes | - | 匯入、複製、欄數、顏色名稱、排序(`palette-sort.py` 的 All;沒有 Lab / LCh、切片與分區)已做 |
| Dynamics / MyPaint Brushes | - | 動態:New(存目前的 Custom 設定)、Duplicate、Delete、Refresh,讀寫 `.gdyn`(沒有滾輪與旋轉輸入、沒有改名)。MyPaint 筆刷:Refresh,以及刪除使用者資料夾裡的那支(GIMP 的 MyPaint 筆刷資料沒有新增與存檔)。選取時目前工具沒有該選項就先切到畫筆 / MyPaint 筆刷(GIMP 記在共用的 context) |
| Undo History | - | 步驟縮圖在該步驟是目前狀態時產生;面板關著時做的步驟沒有縮圖(GIMP 一律產生)。清除歷史在 Edit 選單 |
| Color | - | RGB / LCh / HSV / CMYK 滑桿與顏色歷史已做;CMYK 不用描述檔,沒有超出色域的標示 |
| Dashboard / Device Status | Dashboard 的快取、置換檔群組;Device Status 的各裝置獨立設定 | 本專案沒有分塊快取上限與置換檔;工具與顏色由所有裝置共用,只列最後使用的裝置 |
