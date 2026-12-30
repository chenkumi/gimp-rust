# 移植待辦清單

2026-12-26 建立,2026-12-30 依程式碼核對勾選狀態。對照 `D:\GitHub\gimp-master`(濾鏡參數對照 `D:\GitHub\gegl`)整理。已有功能與 GIMP 的行為差異見 `menu-inventory.md`。

- 共 445 項:P1 36、P2 160、P3 249。多數是一行一項,少數把同類合併。
- 優先度:**P1** 日常一定會碰到;**P2** 常用;**P3** 少用或工作量大效益低。優先度是判斷,不是量測。
- 規模:**S** 小(接線或單一功能)、**M** 中、**L** 大(需要新基礎)。同樣是判斷。
- 第 13、14 節的項目已抽查程式碼,過期的已移除;其中濾鏡像素差異、部分 PSD 與行為手感項目只有註解或文件為據,動工前仍要確認。
- 清單完整性只驗證到「GIMP 原始碼裡列得出來的項目」(選單、動作、工具選項、外掛註冊、設定)。行為與像素是否一致沒有全面比對;工具的逐項行為缺口另見 `tool-roadmap.md` 各列的「缺 / 未對齊」,摘要在第 14 節。
- 沒有比對到的:各工具的演算法行為(沿用 `tool-roadmap.md`)、濾鏡輸出像素(見 `filter-compare.md`)、需要實機 GIMP 並排操作才看得出的手感差異。


## 1. 鍵盤快速鍵

選單動作都可在快速鍵對話框綁定;下列是比照 GIMP 預設鍵的項目。

- [x] 把選單動作納入可綁定清單(其餘各項的前提)(P1・M)
- [x] 檔案:Ctrl+N / O / S / Shift+S / E / Shift+E / Q / W / Shift+W、Ctrl+Alt+O(P1・S)
- [x] 剪貼簿:Ctrl+X / C / V、Ctrl+Alt+V(原地貼上)、Delete(清除)(P1・S)
- [x] 選取:Ctrl+A、Ctrl+Shift+A、Ctrl+Shift+L(Float)、Shift+V(路徑轉選取)(P1・S)
- [x] 填色:Ctrl+, / . / ;(前景、背景、圖樣)(P1・S)
- [x] 檢視:+ / -、1–5 與 Shift+2–5(縮放)、Shift+J、Ctrl+Shift+J(P1・S)
- [x] 筆刷大小 [ ] { }、\\(預設大小);不透明度 < > 與 Ctrl+< >(P1・S)
- [x] 圖層:Ctrl+Shift+N、Ctrl+Shift+D、Home / End、PageUp / PageDown(P2・S)
- [x] 影像與濾鏡:Ctrl+D、Ctrl+M、Alt+Enter、Ctrl+F、Ctrl+Shift+F、Ctrl+Shift+O(P2・S)
- [x] 檢視開關:Ctrl+T、Ctrl+Shift+T、Ctrl+Shift+R、Ctrl+J、`、!(P2・S) — Ctrl+J 未綁:尚無 Shrink Wrap
- [x] 其他:Shift+X(上一個工具)、9 / 0(色票前後色)、Ctrl+L / B / G、Ctrl+Shift+B / P(P2・S)
- [x] 逐一核對各工具快速鍵與 GIMP 一致(P2・S)
- [x] Tab(隱藏面板)、Ctrl+Tab 切換圖層的浮層、下一張 / 上一張影像(P2・S)
- [x] 文字:Ctrl+方向鍵逐詞移動、逐詞刪除(P2・S)
- [x] 只供快速鍵使用的動作:工具大小 / 不透明度 / 角度等的增減、筆刷 / 圖樣 / 漸層的前後切換、圖層不透明度與模式、色票前後色、捲動畫布(P3・M) — 大小以外的增減、資源前後切換、圖層不透明度與模式、背景色票、捲動畫布;預設沒有按鍵,在快速鍵對話框綁定

## 2. 畫布操作

- [x] 中鍵拖曳平移(P1・S) — 2026-12-27 實機驗證:以視窗訊息操作實際程式
- [x] 空白鍵平移(P1・S) — 2026-12-27 實機驗證:以視窗訊息操作實際程式
- [x] 從檔案總管拖檔案進視窗開啟(NSH 有 `FileDrop`,`nsh.json` 要宣告 `fileTypes`)(P1・S)
- [x] 畫布右鍵選單(目前右鍵只用來平移)(P2・S) — 2026-12-27 實機驗證:以視窗訊息操作實際程式
- [x] Ctrl+中鍵(或 Ctrl+空白)拖曳縮放(P2・S) — 2026-12-27 實機驗證:以視窗訊息操作實際程式
- [x] Shift+中鍵拖曳旋轉視圖(P2・S) — 2026-12-27 實機驗證:以視窗訊息操作實際程式
- [x] Alt+中鍵點選圖層(P2・S) — 2026-12-27 實機驗證:以視窗訊息操作實際程式
- [x] 滑鼠修飾鍵加滾輪 / 拖曳調整筆刷大小(P2・S) — 2026-12-27 實機驗證:以視窗訊息操作實際程式
- [x] 把顏色或圖樣拖到畫布上填色(P2・S)
- [x] 把圖層、通道、路徑、暫存區或其他程式的影像 / SVG 拖到畫布上(P2・M)
- [x] 滑鼠修飾鍵調整工具不透明度、分段旋轉視圖(P3・S) — Alt+滾輪調不透明度;Ctrl+Shift+中鍵拖曳以 15° 分段旋轉(2026-12-30 核對)

## 3. 濾鏡與操作(外掛 / 腳本)

- [x] Despeckle(P1・S)
- [x] Gradient Map(P1・S)
- [x] Palette Map(P1・S)
- [x] Zealous Crop(P1・S)
- [x] Align Visible Layers(P1・S)
- [x] Add Border(P1・S)
- [x] Reverse Layer Order(P1・S)

**小型濾鏡**

- [x] Destripe(P2・S)
- [x] NL Filter(P2・S)
- [x] Hot(P2・S)
- [x] Border Average(P2・S)
- [x] Add Bevel(P2・S)
- [x] Round Corners(P2・S)
- [x] Rounded Rectangle(選取)(P2・S)
- [x] New Guides from Rule(P2・S)
- [x] Slice Using Guides(P2・S)
- [x] Tileable Blur(P2・S)
- [x] Fuzzy Border(P2・S)
- [x] Difference Clouds(P2・S)
- [x] Grid (legacy)(P2・S) — 即 3-21 的 `gegl:grid`(2026-12-30 核對)
- [x] Grid(Filters > Render > Pattern,gegl:grid)(P2・S)

**中型**

- [x] Wavelet Decompose(P2・M)
- [x] Decompose(P2・M)
- [x] Compose / Recompose(P2・M)
- [x] Sample Colorize(P2・M)(樣本限目前圖層的上下層或目前漸層;對話框沒有預覽與色階滑桿)
- [x] Retinex(P2・M)
- [x] Smooth Palette(P2・M)
- [x] Rearrange Colormap(P2・M)(依色相/飽和度/明度排序與反轉;拖曳任意排序未做)
- [x] Set Colormap(P2・M)
- [x] Old Photo(P2・M)
- [x] Lighting Effects(P2・M)(一盞燈;環境貼圖、超取樣、互動預覽未做)
- [x] Small Tiles(P2・M)
- [x] Jigsaw(P2・M)
- [x] Blinds(P2・M)

**動畫**

- [x] Playback(動畫播放)(P2・M)
- [x] Unoptimize(P2・M)
- [x] Optimize (Difference)(P2・M)
- [x] Optimize (for GIF)(P2・M)
- [x] Find Backdrop(P2・M)
- [x] Remove Backdrop(P2・M)
- [ ] Blend(P2・M)
- [ ] Burn-In(P2・M)
- [ ] Rippling(P2・M)
- [ ] Spinning Globe(P2・M)

**少用**

- [ ] Coffee Stain(P3・M)
- [ ] Stencil Carve(P3・M)
- [ ] Stencil Chrome(P3・M)
- [ ] Xach-Effect(P3・M)
- [ ] Slide(P3・M)
- [ ] Filmstrip(P3・M)
- [ ] Fog(P3・M)
- [ ] Line Nova(P3・M)
- [ ] Circuit(P3・M)
- [ ] Lava(P3・M)
- [ ] Clothify(GIMP 另有 Clothify v2、Clothify v3 兩支腳本)(P3・M)
- [ ] Weave(P3・M)
- [x] Curve Bend(P3・M) — Filters › Distorts;每條曲線只有左中右三點,沒有手繪曲線與圖形編輯器
- [x] Pagecurl(P3・M) — Filters › Distorts › Page curl
- [x] Sparkle(P3・M) — 沒有預覽圖示;亂數用 seed
- [x] Depth Merge(P3・M) — Filters › Combine
- [x] Map Object(P3・M) — Filters › Map;沒有超取樣抗鋸齒、互動預覽,結果寫回圖層
- [x] Van Gogh (LIC)(P3・M) — 沒指定效果圖時用目標圖層
- [x] Contact Sheet(P3・M) — File > Contact Sheet(五種紙張,版面照 contactsheet.scm);字型只能選家族、沒有粗斜體,檔案依名稱排序
- [x] Render Font Map(P3・M) — 字型面板的 Render font map;篩選是子字串(GIMP 是 regexp)
- [x] Custom Gradient(P3・M) — 漸層面板的 Custom gradient image
- [x] CML Explorer(P3・M) — Filters › Render;參數用子選單,沒有參數檔存讀、函數圖與預覽;亂數不同
- [x] Qbist(P3・M) — 圖樣用 seed 換;九宮格變化與 .qbe 存讀沒做
- [x] Sphere Designer(P3・M) — Filters › Render;3 層材質、固定場景,沒有影像/反射/折射/透明/煙霧材質、霧、漸層、設定檔與預覽
- [x] Spyrogimp(P3・M) — Filters › Render;只有齒輪記法,固定齒輪沒有齒條/外框/選取,只用鉛筆描

**大型**

- [x] GIMPressionist(P3・L) — Filters › Artistic;6 支灰階筆刷與 5 種紙張,沒有流動/手動方向、陰影、彩色筆刷、預設組與預覽
- [x] Flame(P3・L) — Filters › Render;只有 0–6 號變形,色表用目前漸層,沒有編輯/突變介面與參數檔
- [x] Fractal Explorer(P3・L) — Filters › Render;沒有參數檔與預覽介面
- [x] IFS Fractal(P3・L) — Filters › Render;沒有拖曳編輯器,最多 4 個元素用數字調整,只有簡單上色
- [x] Gfig(P3・L) — Filters › Render › Gfig…:九種物件的互動編輯器(建立、選取、拖控制點與整個物件、刪除、排序、吸附格線、開檔 / 存檔、畫到新圖層);沒有筆刷 / 圖樣 / 漸層樣式與極座標格線
- [x] Gradient Flare(P3・L) — Filters › Light and Shadow;只能選 GIMP 隨附的 7 個光暈,沒有編輯器與超取樣
- [x] Tile(Filters > Map)(P2・S)
- [x] 濾鏡預設組(儲存、載入、匯入、匯出設定)(P2・M)
- [x] 濾鏡對話框的分割預覽(Split view)(P2・M)
- [x] 濾鏡對話框的混合選項(P2・M)
- [x] 最近使用的濾鏡清單(目前只記最後一個)(P3・S)
- [x] 色階與曲線互轉(Edit these settings as…)(P3・S)
- [x] 曲線類型切換(P3・S) — 曲線對話框的 Freehand 切換(2026-12-30 核對)

**其他功能**

- [x] Paste as New Brush(P2・S)
- [x] Paste as New Pattern(P2・S)
- [x] Screenshot(P2・M)(整個螢幕與前景視窗、延遲;區域選取與游標未做;僅 Windows)
- [x] Edit Metadata / View Metadata(P2・M)(檢視 Exif/XMP/IPTC;編輯只含標題、作者、描述、關鍵字、版權(寫入 XMP))
- [x] Palette to Gradient、Palette to Repeating Gradient、Offset Palette(P3・S) — 色盤面板的按鈕
- [x] 匯出:Save Gradient as CSS、Export Histogram、Krita palette、Colored HTML text(P3・S) — 直方圖用預設值(bucket 0.01、百分比、作用中圖層);彩色 HTML 是匯出格式 .xhtml,不分出獨立 CSS 檔;KPL 沒有註解與唯讀選項
- [ ] 產生筆刷腳本:Elliptical、Elliptical, Feathered、Rectangular、Rectangular, Feathered(P3・S)
- [ ] Units 編輯器(P3・S)
- [x] Image Map(P3・L) — Filters › Web › Image Map…:矩形 / 圓 / 多邊形的區域編輯器(拖曳、移動、控制點、排序、網址與地圖資訊、從路徑匯入、CSIM / CERN / NCSA 讀寫);沒有參考線產生器與 JavaScript 欄位
- [ ] Scanner/Camera(TWAIN、WIA、Linux 掃描器)(P3・L)
- [ ] Send by Email(P3・S)
- [ ] Drop Shadow (legacy)(腳本版,另建陰影圖層;現有的是 Drop Shadow 濾鏡)(P3・S)
- [ ] Plug-In Browser、Procedure Browser(隨外掛系統)(P3・M)
- [ ] Script-Fu 的 Refresh Scripts、Start Server(隨 Script-Fu)(P3・M)

## 4. 濾鏡缺的參數

以引擎回報的參數比對同名 GEGL 運算;以顏色分量或圖層尺寸取代的不列。

- [x] Unsharp Mask:threshold(P2・S)
- [x] Pixelize:形狀、長寬比例、背景色(P2・S)
- [x] Lens Distortion:背景色(P2・S)
- [x] Maze:演算法(Prim)(P2・S)
- [x] Apply Lens、Cubism:背景色(P3・S)
- [x] Recursive Transform:多個矩陣、fade color(P3・S) — 最多 3 個矩陣(GEGL 10 個),以縮放 / 旋轉 / 位移表示
- [x] Variable Blur:levels、gamma(P3・S) — 加了 levels、gamma(0 = 自動,預設行為不變);GEGL 正式版不顯示這兩項,屬額外選項
- [x] Focus Blur:blur levels、gamma(P3・S) — 加了 blur-levels、blur-gamma(0 = 自動,預設行為不變);GEGL 正式版不顯示這兩項,屬額外選項
- [x] Perlin Noise:z offset(P3・S)
- [x] Color to Grayscale、Stress:rgamma(P3・S) — 加了 rgamma 參數與欄位;與 GEGL 相同,`process` 不使用它,改了結果不變
- [x] Plasma、Solid Noise、Sinus、Spiral、Diffraction、Panorama:自訂寬高(目前固定圖層大小)(P3・S) — Plasma 在 GEGL 沒有寬高屬性
- [ ] Checkerboard:輸出格式(P3・S) — 不做:濾鏡結果會轉回圖層格式,看不出差別
- [x] Gaussian Blur:X / Y 個別大小、filter、abyss policy、clip extent(P2・S)
- [x] Median Blur:high precision(P3・S)

## 5. 匯出與匯入

- [x] PNG:匯出對話框目前沒有任何選項(交錯、壓縮等級、像素格式、保留透明像素顏色)(P1・S)
- [x] 所有格式:是否帶註解、色彩描述檔、縮圖(P1・S)(註解與描述檔已做;縮圖未做:要改寫 EXIF 的 IFD1)
- [x] JPEG 匯入:EXIF 方向先詢問(目前一律套用)(P1・S)
- [x] PNG:解析度、時間、背景色、偏移、最佳化調色盤(P2・S)(oFFs 不寫:匯出的是合併結果,偏移恆為 0)
- [x] JPEG:smoothing、baseline、restart、DCT、算術編碼、CMYK、沿用原圖品質、預覽(P2・S)(smoothing、restart、CMYK 已做;DCT 方法、算術編碼是 libjpeg 才有,輸出一律 baseline 量化表;沿用原圖品質與預覽未做)
- [x] GIF:迴圈次數、註解開關與內容(P2・S)
- [x] TIFF:儲存圖層、裁切圖層、保留透明像素顏色、保留空白(P2・S)
- [x] PNG 匯入:套用偏移的詢問(P2・S)
- [x] TIFF 匯入:選頁(P2・S)
- [x] WebP:動畫匯出與讀取、alpha 品質、preset、sharp YUV、keyframe、檔案大小最小化(P2・M)
- [x] PSD 匯出:剪裁路徑、duotone(P3・S) — 路徑讀寫、剪裁路徑保留(匯出選項 clipping-path)、雙色調原樣寫回;沒有匯出對話框,雙色調沒有樣本可測
- [x] 開啟帶描述檔的影像時詢問保留或轉換(P2・S)
- [x] 記住上次的匯出格式與選項(P2・S)
- [x] 匯入時自動加 Alpha、提升精度、抖色的設定(P2・S)
- [x] 副檔名不符時的提示(P2・S)(儲存 / 匯出的檔名與對話框用途不符時提示;「與所選檔案類型不符」不適用——系統對話框不回報選了哪個類型)
- [x] SVG 路徑匯入選項(合併、縮放)與只匯出作用中路徑(P2・S)
- [x] 調色盤匯入:從影像、選取像素、漸層取色;ACT / ACO / ACB / ASE / CSS / PAL / SBZ 格式(P2・M)
- [ ] 相機 RAW 匯入(GIMP 交給外部程式)(P3・M)
- [x] XCF 儲存的壓縮與相容性選項(P3・M) — File > Better XCF Compression(預設開);版本相容性選項 GIMP 3 存檔對話框沒有
- [x] XCF:浮動選取存成浮動選取(目前存成一般圖層)、濾鏡的 clip / region(P3・M) — 浮動選取原本就照浮動選取存;濾鏡可超出圖層範圍(clip),XCF 讀寫 PROP_FILTER_CLIP / REGION
- [ ] TIFF 匯出:GeoTIFF 資訊、Photoshop 資源(P3・S)

## 6. 新檔案格式


**簡單且常用**

- [x] ICO(P1・S)
- [x] TGA(P1・S)
- [x] QOI(P1・S)
- [x] PNM(PBM / PGM / PPM / PAM)(P1・S)
- [x] SVG 匯入(點陣化)(P1・M)(SVG 影像匯出未做)
- [x] PDF 匯入(P1・M)(開成多張影像、解析度與密碼欄位的介面未做)
- [x] PDF 匯出(含多頁)(P2・M)(向量化、保留文字、多影像未做)
- [x] OpenEXR(P2・M)(亮度色度、深度、chromaticities 未做)
- [x] HEIF / AVIF(P2・M)(HEIC 只在 Windows、經系統的 HEVC 擴充功能;AVIF 為純 Rust;無損、高位元深度、中繼資料未做)
- [x] JPEG XL(P2・M)(匯出只有無損 8-bit)
- [x] JPEG 2000(P2・M)(只匯入,同 GIMP;8-bit)
- [x] DDS(P2・M)(匯出未做 BC7、RXGB、YCoCg、立方體 / 陣列;匯入未做立體與浮點格式)
- [x] PCX 與多頁 DCX(P2・M)
- [x] XCF 壓縮檔(.xcf.gz 等)(P2・M)

**少用或舊格式**

- [x] APNG(P3・S) — 讀取(每格一個圖層);GIMP 沒有 APNG 匯出
- [ ] MNG(P3・S)
- [ ] MPO(P3・S)
- [x] ICNS(P3・S) — 讀寫 ICNS(`icns_format.rs`),以 GIMP 3.2 匯出檔與 GIMP 讀回驗證像素一致;PNG 內的描述檔不讀寫
- [x] Windows 游標(CUR / ANI)(P3・S) — 熱點記在圖層名稱的 hot:x,y
- [ ] XPM(P3・S)
- [ ] XBM(P3・S)
- [ ] XWD(P3・S)
- [ ] X11 游標(XMC)(P3・S)
- [ ] SGI(P3・S)
- [x] FITS(P3・S) — 讀寫 FITS(`fits_format.rs`);依 GIMP 以最小 / 最大值正規化,彩色匯出寫出全部列(GIMP 少最後一列);未定義像素固定換黑、不讀壓縮 FITS
- [x] DICOM(P3・S) — 讀寫 DICOM(`dicom_format.rs`),GIMP 讀回像素一致;一律開成 8 位元、只靠副檔名辨識、原檔其他元素不保留
- [ ] PSP(P3・S)
- [ ] SunRaster(P3・S)
- [ ] PostScript / EPS(P3・S)
- [ ] WMF(P3・S)
- [ ] Cineon / DPX(P3・S)
- [ ] FLI(P3・S)
- [ ] IFF(P3・S)
- [ ] PIX(P3・S)
- [ ] PVR(P3・S)
- [ ] TIM(P3・S)
- [ ] CEL(P3・S)
- [ ] CALS(P3・S)
- [ ] WBMP(P3・S)
- [ ] Farbfeld(P3・S)
- [ ] MacPaint(P3・S)
- [ ] PAA(P3・S)
- [ ] Dr. Halo(P3・S)
- [ ] Seattle Filmworks(P3・S)
- [x] Raw data(P3・S) — 8 / 16 位元灰階與 RGB(A);32 位元、565、低位元灰階、索引色、分面排列不支援
- [ ] HTML table(P3・S)
- [ ] C source / header(P3・S)
- [ ] ASCII art(P3・S)
- [ ] G3 傳真(P3・S)
- [ ] Windows 捷徑 / .desktop(P3・S)
- [x] GIMP 筆刷與圖樣的匯出(.gbr / .gih / .pat)(P3・S) — 檔案 > 匯出 支援三種;GIH 固定一層一格、一維、random;名稱與間距用預設值
- [x] OpenRaster(.ora)匯入與匯出(P2・M)
- [x] PFM(P3・S)
- [ ] Krita(.kra)匯入(P3・S)
- [ ] HRZ、OTB(P3・S)

## 7. 主選單指令

- [x] Image:Mode > Grayscale(引擎沒有轉灰階指令)(P1・M)
- [x] Image:Precision 轉換(8 / 16 / 32 位元整數、16 / 32 / 64 位元浮點;引擎沒有指令,只能在新增影像時指定)(P1・M)
- [x] Image:Encoding 轉換(線性 / 非線性 / 感知)(P1・M)

- [x] View:自訂縮放倍率(P1・S)
- [x] View:輸入任意角度旋轉視圖(P1・S)
- [x] Edit:Paste as Single Layer(含原地)(P2・S) (剪貼簿本來就只有一層,Edit > Paste 即是)
- [x] Image:Save Color Profile to File(P2・S)
- [x] Image:Use sRGB Profile(P2・S)
- [x] Layer:Revert Rasterize(P2・S) (只在本次開啟期間有效,XCF 不記)
- [x] View:Show Menubar、Show Scrollbars(P2・S)
- [x] View:色彩管理開關(P2・S)
- [x] Help:About(P2・S)
- [x] 快速遮罩:顏色與不透明度(P2・S)
- [x] View:Shrink Wrap(P3・S) — View › Shrink Wrap:視窗改成貼合目前縮放的影像(最大化 / 全螢幕時不動)
- [x] Help:指令搜尋(P3・S) — Help › Search and run a command(按鍵 /)
- [x] Help:Tip、Welcome、線上連結(P3・S) — Help 選單:Tip of the Day、Welcome、User Manual(GIMP 線上手冊)、GIMP Website;提示是本程式自己寫的
- [ ] Edit:Input Devices Editor(P3・M)
- [ ] Edit:Manage Extensions(P3・M)
- [x] File:關閉分頁的詢問加上「儲存」(Save and Close)(P2・S)
- [x] Image:建立後更換 Soft-proof Profile(目前只能在新增影像時選)(P2・S) — View › Soft-proof profile…(2026-12-30 核對)
- [x] Filters:Perspective(透視陰影腳本)(P2・S)
- [x] Windows:Tabs Position(P3・S) — 文件分頁可放上或下;左右沒做(分頁列只有橫向)
- [x] Colormap:重排時交換顏色(P3・S) — 路徑鎖定只在本次工作階段,不寫入 XCF

## 8. 工具選項

- [x] 繪畫:筆刷大小、長寬比、角度、間距、硬度的個別連結開關(P2・S)
- [x] 繪畫:Expand layers 與遮罩填色(P2・S)
- [x] 繪畫:Fade length(P2・S)
- [x] 繪畫:Enable dynamics 開關(P2・S)
- [x] 文字:Hinting、Language、Indentation(P2・S)
- [x] 文字:Box(動態 / 固定)切換(P2・S)
- [x] 漸層:Instant mode、Modify active gradient(P2・S)
- [x] 變形:Show image preview、Image opacity、Composited preview(P2・S)
- [x] Warp:Real-time preview(P2・S)(開啟時每個中間狀態都算出預覽;仍在背景執行緒,不像 GIMP 擋住輸入)
- [x] 前景選取:Preview mode、Preview color(P2・S)
- [x] 翻轉:Flip type(P2・S) — 翻轉工具的 Direction(2026-12-30 核對)
- [ ] 文字:Use editor window、Show on-canvas editor(P3・S)
- [x] 濾鏡:On-canvas controls(P3・S) — 暈影與直線動態模糊可在影像上拖曳(簡化版)
- [ ] 繪畫選取工具(已決定不做)(P3・S)
- [x] 繪畫工具:Shift+點擊畫直線(Ctrl 限制角度)(P1・S)
- [x] 繪畫工具:按住 Ctrl 吸色(P1・S)
- [x] 移動:點哪個圖層移哪個的選項(核對與 GIMP 預設一致)(P2・S)
- [x] 變形:方向(Backward / Corrective)與重新調整(Readjust)(P2・S) (Readjust 只做 Rotate)
- [x] 繪畫:重設為筆刷原生值的按鈕、淡出的重複與反向(P2・S)
- [x] N 點變形:Deformation mode、權重選項(P3・S) — N 點變形的 As similar as possible、MLS weights(2026-12-30 核對)
- [x] 無縫仿製:Refinement scale(P3・S) — Seamless Clone 改用受限 Delaunay 細分(spade),工具選項 max-refine-scale 0–50,預設 5
- [x] 模糊選取 / 依顏色選取:Draw mask(P3・S)
- [x] 路徑:Auto-connect on click、即時填色與描邊(P3・S) — 即時填色與描邊原本就有(路徑改動後向量圖層重畫),本次補 Auto-connect on click 開關
- [x] Fill / Stroke Path 對話框:圖樣、Emulate brush dynamics(P3・S) — 描邊選單的 Emulate brush dynamics;斜坡依長度(每 1 像素取點),GIMP 依點的序號(2026-12-30)
- [x] 前景選取:matting 的層數與迭代次數(P3・S)
- [x] 對齊:路徑作為目標(P3・S) — 14-05 已讓對齊工具點選路徑並一起對齊、分散(GIMP 的 Selected paths),沒有另外的啟用開關
- [x] 繪畫:Hard edge(P2・S)
- [x] 鉛筆、噴槍、橡皮擦:Force;橡皮擦、噴槍:Apply jitter(P3・S) — 鉛筆沒有 Force(GIMP 也沒有),抖動原本就有
- [x] 繪畫:動態的漸層取色(重複方式、混色空間)(P3・S) — 反向與混色空間;gradient-repeat GIMP 取色時沒有使用
- [x] 裁切:Highlight 開關(P3・S)
- [x] 翻轉:Clipping(P3・S)
- [x] 變形:預覽的構圖參考線(P3・S) — 沿用矩形工具的構圖線種類,沒有 Line spacing
- [x] 放大鏡:預設方向(放大 / 縮小)(P3・S) — 放大鏡的 Direction(2026-12-30 核對)
- [x] 文字:字級單位、外框寬度單位(P3・S) — 單位 px / pt / mm / in,只換欄位顯示與輸入;沒有百分比單位
- [x] 油漆桶:線稿的來源選擇(P3・S)
- [x] 漸層:Shapeburst 距離度量(曼哈頓、棋盤;目前只有歐氏)(P3・S)
- [x] 油漆桶:Stroke borders 可選描邊工具(目前固定鉛筆)(P3・S) — 鉛筆或畫筆;GIMP 還能選其他繪畫工具
- [x] 3D 變形:Unified interaction 開關(P3・S) — 預設開(GIMP 預設關),維持原本的操作
- [x] 放大鏡:Auto-resize window(P3・S) — Preferences › Display「Resize window on zoom」

## 9. 對話框與面板

- [x] Scale Image:解析度、單位、百分比(P2・S)
- [x] Canvas Size:單位(P2・S)
- [x] Image Properties:色彩空間、精度、描述檔、檔案大小、復原步數(P2・S)
- [x] Layers:合成模式加「Union」(P2・S)
- [x] 顏色選擇器:色輪、Watercolor(P2・S)
- [x] 使用者範本的編輯與複製(P2・S)
- [x] 格線顏色對話框與背景色(P3・S) — Configure Grid 的顏色多了 Custom…
- [x] Padding Color 顏色對話框(P3・S) — Padding Color 多了 Custom…
- [x] Display Filters:ACES RRT、Clip Warning、可疊多個(P3・S) — Clip Warning 完成(View > Clip warning,浮點影像重新合成後檢查超出 0–1 的值);ACES RRT 與可疊多個原已完成
- [x] Dashboard:快取與置換檔群組;Device Status:各裝置獨立設定(P3・S) — Dashboard 加顯示快取、合成快取、儲存分塊;裝置各自的工具狀態原本就有(沒有置換檔,所以沒有 swap 群組)
- [x] 新增圖層對話框(名稱、模式、不透明度、填色、大小)(P1・S)
- [x] 合併可見圖層的選項(合併範圍、丟棄隱藏圖層、只在群組內)(P2・S)
- [x] Canvas Size:調整文字圖層、填色(P2・S)
- [x] Add Layer Mask:完成後直接編輯遮罩(P2・S) — 新建遮罩後編輯目標即為遮罩(2026-12-30 核對)
- [x] 對話框記住上次輸入的值(逐一核對)(P2・S)
- [x] Indexed 轉換:調色盤類型、移除重複色、文字圖層抖色(P2・S)
- [x] 精度轉換的抖色選項(P2・S) — 降到 8 位元時詢問圖層與文字圖層的抖色;通道與遮罩本來就是 8 位元(2026-12-30)
- [x] 漸層編輯:翻轉、複製、分割、均分、混合端點、HSV 著色(P2・M)
- [x] 通道:鎖定像素與位置(P2・M)
- [x] 通道與遮罩的變形(目前不支援)(P2・M)
- [x] 圖層的項目集合與文字 / 萬用字元 / 正規式搜尋(核對現有的依名稱選取)(P2・M)(`glob:` / `regex:` 前綴;集合只在本次開啟期間,XCF 不記)
- [x] 工具分組與順序自訂(P2・M)
- [x] 工具列的前景 / 背景色塊(P2・M)
- [x] 調色盤合併(P3・S)
- [x] 依色表顏色建立選取(P3・S) — 即 9-43 的「依此色選取」(2026-12-30 核對)
- [x] 重設工具選項(單一與全部)(P3・S) — 設定分頁底部的 Reset / Reset all
- [x] 路徑:反轉筆劃、移動起點(P3・S)
- [x] 漸層另存 POV-Ray、調色盤 / 筆刷 / 圖樣以影像開啟(P3・S) — 漸層另存 POV-Ray、筆刷與圖樣以影像開啟;GIMP 的調色盤沒有這個動作(2026-12-30)
- [x] 錯誤主控台存檔(P3・S) — 即 9-46(2026-12-30 核對)
- [ ] Documents 面板的重建縮圖與移除失效項目(P3・S) — 移除與清除失效項目已做(9-45);重建縮圖不做:這裡的開檔紀錄不存縮圖(2026-12-30 決定)
- [x] 面板拖曳重新排列(P3・S) — 下方面板拖曳標頭重排,跨次保存
- [x] 數值欄位接受算式與單位(P3・S) — 新影像、新圖層、偏移、列印尺寸與表單對話框的欄位接受 + - * / 括號與 px/in/mm/cm/pt/pc;其他數值欄位仍只收數字;這些欄位沒有上下鍵微調
- [x] 儀表板的記錄功能(P3・S) — 儀表板的 Record…:每秒一列 CSV(簡化版,不是 GIMP 的 XML)(2026-12-30)
- [x] 狀態列的軟打樣按鈕、視窗標題格式(P3・S) — 視窗標題格式原已完成;狀態列加了 Soft-proof 切換鈕(使用者同意放寬版面原則,CLAUDE.md 已改);GIMP 按鈕的右鍵彈出設定未做,描述檔與色域警告在 View 選單
- [x] 資源面板:Copy Location、Show in File Manager、Refresh(圖樣、漸層、調色盤)、Open as Image(P3・S) — 漸層、調色盤、圖樣、筆刷都有 Copy location 與 Show in File Manager(2026-12-30)
- [x] 工具預設的複製、編輯、重新整理;範本面板的操作按鈕;暫存區的原地貼上與貼入選取(P3・S) — 由 9-41、9-06、9-42 完成(2026-12-30 核對)
- [x] 通道與路徑清單的首尾 / 前後選取、移到最上 / 最下(P3・S)

**面板與清單的其他動作(已逐項回程式碼確認缺少)**

- [x] 資源面板(筆刷、圖樣、漸層、調色盤、動態、工具預設):Copy Location、Open as Image、重新整理圖樣 / 漸層 / 調色盤(P3・S) — 圖樣有 Open as Image;筆刷沒有「Copy location」
- [x] 漸層面板:新增漸層、另存 POV-Ray(P3・S)
- [x] 漸層編輯:鄰段與端點顏色的載入 / 儲存、再置中與重新分佈(P3・S) — Recenter midpoints、端點顏色的載入與儲存(10 個儲存格只在本次執行保留,同 GIMP)(2026-12-30)
- [x] 工具預設:編輯、複製、重新整理、以目前設定覆寫(P3・S)
- [x] 暫存區:貼成新影像、原地貼上、貼入選取(含原地)、原地貼成新圖層(P3・S)
- [x] Colormap:從背景色新增、依此色選取(P3・S)
- [x] 調色盤:從背景色新增顏色(P3・S)
- [x] Document History:移除單筆、清除失效項目、重建縮圖(P3・S) — 沒有「重建縮圖」(這裡不存縮圖)
- [x] Error Console:存檔、依嚴重度篩選(P3・S) — 依嚴重度篩選 = 只看錯誤
- [x] Fonts:重新掃描(P3・S)
- [x] Layers:圖層屬性對話框、攤平檢視下的上 / 下一層(P3・S) — 圖層位置子選單與上一個 / 下一個圖層;其他屬性原本就在選單
- [x] Edit:Strong Undo / Redo、浮動貼入選取的原地版本(P3・S)
- [x] Select:以上次設定填色 / 描邊選取範圍(P3・S)
- [x] 文字:Open text file(P3・S)
- [x] 圖層清單:Shift+點眼睛只顯示該層(鎖定欄同理)(P2・S)
- [x] 直方圖:Linear / Perceptual 切換(P3・S)
- [x] 文字:任意字級、字距與基線樣式(目前只有大一級 / 小一級)(P2・M)
- [x] 路徑:鎖定筆劃、位置與可見性(P3・S)
- [x] 直方圖:唯一顏色數(P3・S)
- [x] 選取工具:Alt 拖曳移動選取框、Ctrl+Alt 移動像素、Shift+Alt 複製像素(P2・S)
- [x] Color to Alpha:從影像點選透明 / 不透明門檻(P2・S)(2026-12-27 以無視窗測試 `canvas_pick` 驗證畫布點選;螢幕關閉,未實機目視)
- [x] 濾鏡對話框:從影像點選顏色與座標、New seed 按鈕(P2・S)(2026-12-27 以無視窗測試 `canvas_pick` 驗證畫布點選;螢幕關閉,未實機目視)
- [x] Curves:輸入 / 輸出數值欄、同時在所有通道加控制點、在影像上定位曲線位置(P3・S)
- [x] Brightness-Contrast:Edit these settings as Levels(P3・S)
- [x] Color Balance、Hue-Saturation:重設目前範圍(P3・S)
- [x] Color Rotate:反轉範圍按鈕(P3・S)
- [x] Convolution Matrix:旋轉 / 翻轉矩陣按鈕(P3・S)
- [x] Newsprint:鎖定圖樣、週期、角度(P3・S)
- [x] 路徑:Paste Path(P3・S) — 路徑面板的 Paste(2026-12-30 核對)
- [x] 資源面板:清單 / 格狀檢視切換、分頁鎖定與拆離(P3・S) — 資源面板清單 / 格狀(偏好設定 Display);分頁鎖定與拆離沒做(沒有停駐分頁)
- [ ] 圖層混合 / 合成空間:RGB (from color profile)(P3・S)
- [x] 工具提示(tooltip)說明文字、各工具的狀態列操作提示、操作被拒絕時的訊息(目前只有部分工具有)(P3・M) — 圖示按鈕的 tooltip 與操作被拒絕的訊息原本就有;狀態列依版面原則不放工具提示

## 10. 偏好設定

下列為 GIMP 的分頁;只做用得到的設定。

- [x] Default New Image 與 Default Image Grid(P2・M)
- [x] Folders(筆刷、圖樣、外掛等路徑)(P2・M)(只有筆刷、圖樣、漸層、色盤的額外資料夾,啟動時讀;外掛路徑不適用)
- [x] System Resources(復原步數與記憶體上限)(P2・M)
- [x] Color Management(預設值、開檔時的描述檔政策)(P2・M)(開檔的描述檔政策、預設渲染意圖與黑點補償;工作色彩空間與顯示描述檔仍在 View 選單)
- [x] Image Import & Export(P2・M)(匯入選項與匯出中繼資料預設)
- [x] Interface / Toolbox(P2・M)(工具分組與前景 / 背景色塊開關)
- [x] Snapping(P2・M)(吸附距離)
- [x] Canvas Interaction 與 Modifiers(P2・M)(空白鍵與中鍵的行為;修飾鍵自訂未做)
- [x] Display(P3・M) — 原本就有:透明棋盤(Preferences › Interface)與螢幕解析度(Display)
- [ ] Window Management(P3・M)
- [x] Image Windows / Appearance / Title & Status(P3・M) — Preferences › Display 的視窗標題格式三種(沒有狀態列格式:狀態列內容固定)
- [x] Theme / Icon Theme 的其他項目(P3・M) — 加了 Gray 配色與圖示主題資料夾(<名稱>.svg 覆蓋內建圖示,Preferences > Folders);不讀 GIMP 的 GTK 主題與圖示主題格式
- [x] Dialog Defaults(P3・M) — Preferences › Dialog Defaults:新圖層(名稱、模式、不透明度、填色)、合併可見圖層、圖層遮罩反相、選取半徑、索引色;GIMP 該頁其他欄位在本專案沒有對應選項,或已在色彩管理設定
- [ ] Input Devices / Input Controllers(MIDI、DirectInput)(P3・M)
- [ ] Help System、Debugging(P3・M) — 說明系統已做(10-34);Debugging 頁不做:GIMP 在 Windows 上也沒有這一頁(2026-12-30 決定)
- [x] 命令列直接帶檔案路徑開啟(目前只認 `--open`,檔案總管的「開啟方式」不能用)(P1・S)
- [x] 保存工作狀態:工具選項、目前工具與顏色、視窗大小、面板配置、檢視開關(目前只存快速鍵、主題與透明棋盤)(P2・M)
- [x] 各裝置(滑鼠、筆尖、橡皮擦端)各自記住工具與選項(P2・M)(2026-12-27 無視窗測試以觸控裝置驗證切換與還原;手寫板的筆尖、橡皮擦端未實測)
- [x] 預設資源(筆刷、動態、MyPaint、圖樣、調色盤、漸層、工具預設、字型)與各工具是否共用(P3・S) — 原本就是 GIMP 預設行為:各工具共用資源,啟動時由工作狀態還原上次選擇
- [x] 預設門檻與預設內插方式(P3・S) — Preferences > Tool Options:預設門檻與內插
- [x] 預覽與縮圖:圖層與群組預覽、預覽大小、縮圖大小與檔案上限(P3・S) — 圖層預覽大小;沒有群組預覽開關與 XCF 縮圖上限
- [x] 是否保存開檔紀錄(P3・S) — Resources 的 Keep record of used files
- [x] 匯出預設值:格式、描述檔、註解、縮圖、中繼資料、更新中繼資料(P3・S) — 中繼資料與描述檔預設、記住匯出副檔名原本就有;註解與縮圖預設沒有對應功能
- [ ] 匯入的 RAW 外掛與浮點提升、抖色(P3・S) — 浮點提升與抖色已做(5-14);RAW 匯入未做(5-18)(2026-12-30 核對)
- [x] 游標與外框:游標模式、筆刷外框、外框吸附、繪畫游標、完美滑鼠、XOR 顏色(P3・S) — Preferences › Display「Show brush outline」;游標外形仍由系統提供
- [x] 顯示:螞蟻線速度、拖曳縮放方式與速度、縮放品質、事件歷史(P3・S) — 螞蟻線速度;拖曳縮放、縮放品質、事件歷史沒有對應設定
- [x] 影像視窗預設:Show All、Dot for Dot、初始縮放、全螢幕外觀、標題與狀態列格式、導覽預覽大小(P3・S) — Preferences › Display 的初始縮放、導覽預覽大小、視窗標題格式
- [x] 螢幕解析度設定與校正(P3・S) — 螢幕解析度(手動輸入;沒有向系統查詢與校正尺)
- [ ] 視窗:縮放或調整大小時跟著改視窗、點選即啟用、停靠視窗類型、自訂標題列(P3・S)
- [x] 工具行為:可否編輯隱藏圖層、移動工具是否改作用中圖層、濾鏡沿用上次設定與最近數量(P3・S) — 濾鏡紀錄數;隱藏圖層可編輯未做(移動工具改作用中圖層:工具選項 Move the active layer)
- [x] 工作階段:還原工作階段與螢幕位置、上次開啟尺寸、新影像大小上限、信任未修改旗標(P3・S) — 新影像大小確認上限;視窗位置與版面原本就會還原
- [ ] 快速鍵:可否在選單上改、自動儲存與還原(P3・S)
- [x] 外觀:色彩配置、圖示主題與大小、相對字級、游標慣用手、工具列上的影像與吉祥物區(P3・S) — 圖示大小四級、游標旁工具圖示與慣用手、工具列吉祥物(本程式自己畫的水滴,不用 Wilber);游標本身仍是系統游標,慣用手只影響旁邊的工具圖示
- [x] 說明系統:啟用、說明按鈕、語系、線上手冊位置、歡迎畫面、指令搜尋紀錄量(P3・S) — Preferences > Help:啟用、說明鈕(預設關)、啟動時歡迎畫面、手冊位置與語系、F1;指令搜尋紀錄原已完成;沒有各對話框專屬的說明頁
- [ ] 單一執行個體、檢查更新(P3・S)

## 11. 內建資源

GIMP 隨附大量素材;漸層(78)與調色盤(40)已內建。

- [x] 使用者筆刷資料夾(目前只讀執行位置的 `brushes/` 或 `GIMP_RUST_BRUSHES`)(P1・S)
- [x] 內建圖樣(目前 6 張程式產生的;GIMP 另有 gimp-data 圖樣庫)(P2・S)(gimp-data 不在本機原始碼,改為自製 10 張產生式圖樣)
- [x] 內建筆刷(GIMP 的 gimp-data 筆刷庫)(P2・S)(同上,自製 8 支產生式筆刷)
- [x] 內建工具預設(GIMP 約 39 個)與筆刷動態(約 18 個)(P3・S) — 18 組動態與 39 個工具預設(唯讀);缺少的筆刷沿用目前的

## 12. 大型項目(動工前需確認)

- [ ] Script-Fu(含 Script-Fu Console)(P3・L)
- [ ] Python-Fu(含 Python Console)(P3・L)
- [ ] GIMP 外掛相容(P3・L)
- [x] 介面多語系(P3・L) — 英文與正體中文,預設跟隨系統、偏好設定可改(2026-12-30 核對)

已決定不做:通用運算圖(完整 GEGL Graph)、多視窗、繪畫選取。量測後不做:GPU 合成、復原步驟壓縮。

## 13. 來自程式註解與文件的缺口


**PSD(見 `psd-gaps.md`)**

- [x] 剪裁群組的合成順序、穿透群組上的剪裁與調整(P2・M)(2026-12-27:剪裁群組順序依 `clbl`、穿透群組上的調整、有樣式的剪裁底層已做;有像素的圖層剪裁在穿透群組上照 GIMP 隔離,見 `psd-gaps.md`)
- [x] 混合範圍(blend if)(P2・M)(PSD 讀入、XCF 存讀;介面沒有編輯,匯出 PSD 不寫)
- [x] 挖空、剪裁底層的填色不透明度(P2・M)(PSD 讀入與合成、XCF 存讀;有樣式的剪裁底層未做,匯出 PSD 不寫)
- [x] 黑白、漸層對應、色版混合器、新版亮度對比等調整圖層(P2・M)(色版混合器、漸層對應已做,並修正 CgEd 讓色階 / 曲線等失效;黑白引擎沒有六色域公式、新版亮度對比公式未公開,未做)
- [ ] 圖樣外框、向量遮罩羽化、無像素的填色圖層(P2・M)
- [ ] 斜角與浮雕、緞面(P2・M)

**介面與檔案**

- [x] 輸入法組字插進文字內顯示(P2・S)(以預覽交易插入並加底線;插入點游標停在組字起點;尚未建立圖層時仍畫在插入點上;實機輸入法未驗證)
- [x] 文字:kerning(P2・S)(選取文字的 Kerning 欄位在 9-54 已做)
- [x] XCF 不存 / 不讀的項目(見 `xcf.rs` 檔頭)(P2・S)(剩下的缺口是浮動選取,已補;檔頭其他舊記載已更新)
- [x] 非破壞性濾鏡:在濾鏡對話框裡設定混合模式與不透明度(目前在清單設定)(P2・S) — 即 3-79,濾鏡對話框已有混合選項(2026-12-30 核對)
- [x] 開啟快速遮罩時若有浮動選取會被拒絕(GIMP 先轉成圖層)(P2・S)
- [x] 合併與 Open as Layers 不做色彩描述檔轉換(P2・S)(Open as Layers 轉到影像描述檔;合併是同一影像內,不需轉換)
- [x] 列印:大於紙張時照原尺寸、預覽、版面存檔(P2・S)(版面存在偏好設定;GIMP 是存在影像 parasite,未對齊;預覽只畫影像所在的矩形,不畫內容)

**引擎**

- [ ] 選取、通道、濾鏡遮罩依文件精度(目前 8 位元)(P3・M)
- [ ] 磁碟換出與分塊壓縮(見 `tile-swap-design.md`)(P3・M)
- [ ] `filter-compare.md` 尚未查清的濾鏡差異(P3・M)

**工具與濾鏡細節**

- [x] `.gbr` 版本 3 與 `.gpb` 附帶圖樣(P3・S) — 原本已支援(LoadedBrush::from_gbr),只是模組註解過時
- [ ] Photoshop 圖樣(`.pat` 8BPT)與影像檔當圖樣(P3・S)
- [ ] 筆刷動態的滾輪與旋轉輸入(P3・S)
- [x] 曲線的自由繪製與超過 64 個控制點(P3・S)
- [x] 直方圖拖曳選取統計範圍(P3・S) — 先前已支援
- [x] Histogram 灰階影像只顯示 Value / Alpha(P3・S)
- [x] Palette 排序的 Lab / LCh / Random(P3・S)
- [x] 連結圖層:有選取時的變形記矩陣(P3・S) — 行為已與 GIMP 相同:有選取時像素切成浮動圖層,連結圖層點陣化,不記矩陣
- [x] Heal / Clone:遮罩與通道當目標(P3・S) — 塗抹等潤飾工具仍不能畫在遮罩上
- [x] Variable Blur、Focus Blur 半徑上限放寬(P3・S)
- [x] 色彩管理:灰階影像的顯示轉換、線性文件的 LUT 型描述檔(P3・M) — 灰階顯示轉換先前已做;LUT 型描述檔的線性版本 GIMP 也做不出來(只支援矩陣型)
- [x] 剪貼簿:貼上置中於檢視範圍、貼上後以內容建立選取、系統剪貼簿保留圖層位置(P3・S) — 貼上置中於視圖;GIMP 貼上不建立選取
- [x] 吸附:矩形吸附路徑的邊與交點、吸附提示線(P3・S) — 切點吸附與指示線;GIMP 的貝茲筆劃沒有實作交點查詢;等距線不標距離
- [x] Equalize 依選取範圍統計(P3・S)
- [x] 中繼資料:PNG / WebP 寫 IPTC、與 GIMP 的 metadata parasite 互通、WebP 解析度(P3・S) — PNG 讀寫 IPTC、WebP 解析度;WebP 容器沒有 IPTC;GIMP 的 gimp-image-metadata parasite(完整 XML 序列化)不互轉
- [x] GIF:灰階影像以灰階開啟(P3・S) — 行為已與 GIMP 相同:file-gif-load.c 一律以索引色開啟灰階 GIF
- [x] 向量圖層的圖樣填色(P3・S) — 編輯向量圖層的對話框沒有圖樣選項;XCF 讀回用純色

## 14. 工具與濾鏡的行為差異

- [x] 矩形選取:拖控制點時套固定規則、放開控制點前即套用(P3・S)
- [x] 自由選取:形狀閉合與移動頂點時即時套用選取(目前 Enter / 雙擊才套用)(P3・S)
- [x] 智慧剪刀:游標變化(P3・S)
- [x] 移動:移動選取時即時移動外框、移動路徑時可點選與用方向鍵(P3・S)
- [x] 對齊:移動路徑與參考線、框選(P3・S)
- [x] 裁切:「只裁選取圖層」時框限制在圖層而非影像(P3・S)
- [x] 旋轉 / 縮放:數值對話框的單位、百分比與軸心選擇器(P3・S) — 數值欄增加百分比與九宮格軸心;沒有公制 / 英制單位
- [x] 統一變形 / 透視:其他限制開關、矩陣顯示、控制點位置、越過地平線裁切後照畫(P3・S) — 控制點位置以角落座標列出
- [x] 3D 變形:影像類型(P3・S) — 先前已支援
- [x] 翻轉:整張影像類型、以參考線為軸(P3・S)
- [x] 形狀:作用中圖層不能畫時改建向量圖層、填色與描邊顏色獨立、圖樣、自訂虛線(P3・S) — 圖樣寫入 XCF 時只記名稱,讀回時改用純色
- [x] 油漆桶:拖曳中讀取修飾鍵、線稿羽化半徑獨立(P3・S) — 修飾鍵在下一次指標移動時生效
- [x] 漸層:固定色用顏色對話框(P3・S)
- [x] 畫筆動態:速度改用螢幕像素(目前影像像素)(P3・S)
- [x] 修復 / 仿製:合併取樣的目的地即時重新合成、跨影像來源保留位元深度(P3・S)
- [x] 透視仿製:透視框的其他操作(P3・S) — 拉角、拉邊、框內移動、框外旋轉;沒有軸心與獨立的菱形控制點
- [ ] 操作工具:任選 GEGL 運算、參數規格的列舉型態(P3・S)
- [x] 位移:有選取時依選取範圍取模、畫布拖曳預覽(P3・S) — 拖曳中的背景填色預覽用預設色
- [x] 吸附參考線:翻轉、取色、放大鏡工具(P3・S) — 行為已與 GIMP 相同:翻轉、取色、放大鏡、移動工具不吸附(set_snap_to FALSE)
- [x] 格線:虛線等線型的實際畫法(目前都畫實線)、背景色、單位、預設格線(P3・S) — 格線單位用文件單位
- [x] 分頁:各文件記住視口、開啟與還原的進度與取消(P3・S) — 分頁視口原本就各自保存;開檔與還原可按 Cancel(丟棄結果),沒有百分比(載入器整檔讀入、沒有回報點)
- [ ] 濾鏡行為差異:Kaleidoscope、Lens Distortion、Selective Gaussian、Cubism、Oilify、Variable Blur、Displace、Lens Blur、Focus Blur、Recursive Transform 等(細節見 `menu-inventory.md`)(P3・S)
- [x] 濾鏡:隨機種子預設值(GIMP 隨機,這裡多為 0)、寬高固定用圖層大小(P3・S)
- [x] 文字:備援字型的選擇規則、畫布浮動列的字型 / 大小 / 對齊(P3・S) — 浮動列已補;備援字型規則不改,GIMP 交給 fontconfig 的系統設定,原始碼裡沒有可移植的規則
- [x] View:旋轉 / 翻轉時尺規與文字輸入框跟著轉、Fullscreen 的獨立顯示設定、Display Filters 可疊加(P3・S) — 尺規沿用螢幕軸並以轉過後的外框為原點;文字輸入框本身不旋轉,只有游標跟著;Display Filters 每種一個;全螢幕不含選取 / 參考線 / 格線的顯示開關(那些是文件狀態);畫面未目視確認
- [x] 填色 / 描邊對話框、以圖樣描邊(P3・S)
