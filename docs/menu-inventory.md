# 選單功能盤點

依 `gimp-master` 的 `menus/image-menu.ui.in.in` 對照 NSH 前端的選單(2026-12-23;2026-12-25 對照現況更新)。用標籤比對後人工複核;只列**缺的**,名稱不同但功能已有的不列(例如 Raise / Lower layer、遮罩操作、Sharpen (Unsharp Mask)、Color to Grayscale、Clip RGB)。停靠面板另見下方〈面板盤點〉;Tools 選單等同工具列,缺的工具見 `tool-roadmap.md`;Debug、Help 不列。

「小」= 引擎已有對應能力,只差選單或少量程式。

| 選單 | 缺 | 備註 |
|---|---|---|
| Filters / Generic | — | GEGL Graph 只支援線性串接(見 `gegl_graph.rs` 檔頭) |

View 選單與 GIMP 的差異:視圖旋轉 / 翻轉時尺規不跟著轉,文字輸入框只移動位置、本身不旋轉;Padding Color 沒有顏色對話框,「Custom Color」改為取前景色;Fullscreen 只切換視窗模式,停靠面板維持原樣(GIMP 另有一組全螢幕顯示設定)。

具名緩衝區只活在本次執行(同 GIMP),管理在「Paste Named…」對話框(GIMP 是 Buffers 停靠面板);Fill Selection Outline 直接用前景色,沒有填色對話框與圖樣;使用者範本只記尺寸、解析度、單位與像素型態,出現在 New Image 的「User」分類,尚無編輯 / 刪除範本的介面。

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

已有的面板:Toolbox、工具選項(含 Color 分頁與對稱設定)、Layers(含濾鏡清單)、Channels、Paths(後兩者在有項目時出現)、Selection Editor、Gradients、Palettes、Patterns、Fonts、Images、Navigation、Pointer、Sample Points、Histogram、Undo History。

## 圖層、通道、路徑

| 面板 | 缺 | 備註 |
|---|---|---|
| Layers | **改圖層名稱** | 引擎的 `LayerPatch` 有 `name`,介面沒有入口 |
| Layers | **鎖定 / 解鎖** | 引擎有 `locked`(XCF 會讀寫),介面沒有開關:開到鎖定圖層的 XCF 無法解鎖。透明度鎖與位置鎖引擎也沒有 |
| Layers | **拖曳排序、把圖層移入或移出群組** | Raise / Lower / to top / to bottom 只在同一層內移動;新增圖層可以加進作用中的群組 |
| Layers | 色彩標籤、右鍵選單、圖層清單搜尋、混合色彩空間與合成模式選項 | |
| Channels | 新增空白通道、調整順序、色彩標籤、顏色分量(R / G / B / A)的顯示與編輯開關 | 通道目前由 Selection 的「Save to Channel」產生 |
| Paths | 新增空白路徑、調整順序、合併可見路徑、複製 / 貼上、SVG 匯入 / 匯出、色彩標籤、轉向量圖層 | |

## 資源與其他

| 面板 | 缺 | 備註 |
|---|---|---|
| Brushes | 整個面板(縮圖、複製、刪除、重新整理) | 目前只在工具選項有名稱清單與產生式筆刷編輯器 |
| Gradients | 新增、複製、刪除、改名、匯入 | 編輯在漸層工具上做;使用者 `.ggr` 會讀入 |
| Patterns | 使用者圖樣檔(`.pat`)、複製 / 刪除 | 只有內建圖樣 |
| Palettes | 匯入、複製、欄數、顏色名稱、排序 | |
| Undo History | 清除歷史、步驟縮圖 | |
| Sample Points / Pointer | LAB / LCh / CMYK 讀值;Pointer 只有座標與 RGB | 檢色工具有 LAB / LCh / CMYK |
| Color | RGB / HSV / CMYK 滑桿、顏色歷史 | |
| 沒有的面板 | Colormap(Indexed 色表)、Tool Presets、Dynamics 與 MyPaint 筆刷面板、Templates、Buffers、Document History、Error Console、Dashboard、Device Status | 範本在 New Image、具名緩衝區在「Paste Named…」、最近檔案在 Open Recent |
