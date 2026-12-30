# 延後項目

`todo-review.md` 判為「延後」的 187 項,使用者已同意延後。編號、項目文字取自 `todo.md`(章節號加節內順序);判定依據見 `todo-review.md`。

## 能否直接進行(2026-12-27 審核)

依 `todo-review.md` 的判定依據加上針對 NSH、引擎型別、外部工具的抽查,沒有逐項讀程式碼或 GIMP 原始碼;動工時仍可能發現前提。

| 分類 | 項數 |
|---|---|
| 可直接進行 | 155(小 126、中 22、大 7) |
| 要先做基礎改動或決定 | 12 |
| 缺驗證依據 | 7 |
| 外部阻礙 | 8 |

### 要先做基礎改動或決定

| 編號 | 原因 |
|---|---|
| 3-90 | 單位是引擎裡的固定列舉,自訂單位要先改模型 |
| 7-18 | 沒有擴充套件系統可管理(依賴 12-03) |
| 8-12 | 需要獨立編輯視窗,和「不做多視窗」衝突,要先定形式 |
| 9-68 | 引擎要能在影像描述檔的色彩空間合成 |
| 10-35 | 單一執行個體已完成;檢查更新要先有發佈來源 |
| 12-01 | 要先定程序呼叫介面(PDB 相容層)與 Scheme 直譯器 |
| 12-02 | 要先定程序呼叫介面與 Python 嵌入方式 |
| 12-03 | 要先定外掛協定 |
| 13-14 | 遮罩要改成依文件精度,是引擎基礎改動 |
| 13-15 | 大型基礎改動(已有 tile-swap-design.md) |
| 14-17 | 沒有 GEGL,「任選運算」的範圍要先定 |

### 缺驗證依據

| 編號 | 原因 |
|---|---|
| 5-21 | 缺 GeoTIFF / 含 Photoshop 資源的樣本 |
| 6-17 | 缺 MPO 樣本(本機 GIMP 不能匯出) |
| 6-27 | 缺 PSP 樣本(本機 GIMP 不能匯出) |
| 6-31 | 缺 Cineon / DPX 樣本(GIMP 只能讀 Cineon) |
| 6-54 | 缺 .kra 樣本 |
| 13-16 | 2026-12-28 重跑比對並修掉新出現的差異;`filter-compare.md`「還沒查清」的表仍未處理 |
| 13-18 | 缺 Photoshop 8BPT .pat 樣本 |

### 外部阻礙

| 編號 | 原因 |
|---|---|
| 3-92 | 要掃描器 / 相機硬體 |
| 3-93 | GIMP 靠 xdg-email / sendmail,Windows 上沒有 |
| 5-18 | 要外部 RAW 處理程式(未安裝)與樣本 |
| 6-29 | 匯入 PostScript 要 Ghostscript(未安裝);只做匯出可行 |
| 7-17 | NSH 只回報壓力與傾斜,沒有裝置軸可設定;要手寫板驗證 |
| 13-05 | 樣本太少(先前量測後決定不做) |
| 13-06 | 公式沒有樣本可驗證(先前量測後決定不做) |
| 13-19 | NSH 的指標事件沒有滾輪與旋轉欄位;要支援的硬體 |

清單中沒有標記的項目就是可直接進行;其他項目行首標了〔決定〕〔缺樣本〕〔阻礙〕。

## 1. 鍵盤快速鍵(1)

- [x] 1-15 只供快速鍵使用的動作:工具大小 / 不透明度 / 角度等的增減、筆刷 / 圖樣 / 漸層的前後切換、圖層不透明度與模式、色票前後色、捲動畫布(P3・M) — 大小以外的增減、資源前後切換、圖層不透明度與模式、背景色票、捲動畫布;預設沒有按鍵,在快速鍵對話框綁定

## 3. 濾鏡與操作(外掛 / 腳本)(27)

- [x] 3-57 Curve Bend(P3・M) — Filters › Distorts;每條曲線只有左中右三點,沒有手繪曲線與圖形編輯器
- [x] 3-58 Pagecurl(P3・M) — Filters › Distorts › Page curl
- [x] 3-59 Sparkle(P3・M) — 沒有預覽圖示;亂數用 seed
- [x] 3-60 Depth Merge(P3・M) — Filters › Combine
- [x] 3-61 Map Object(P3・M) — Filters › Map;沒有超取樣抗鋸齒、互動預覽,結果寫回圖層
- [x] 3-62 Van Gogh (LIC)(P3・M) — 沒指定效果圖時用目標圖層
- [x] 3-63 Contact Sheet(P3・M) — File > Contact Sheet(五種紙張,版面照 contactsheet.scm);字型只能選家族、沒有粗斜體,檔案依名稱排序
- [x] 3-64 Render Font Map(P3・M) — 字型面板的 Render font map;篩選是子字串(GIMP 是 regexp)
- [x] 3-65 Custom Gradient(P3・M) — 漸層面板的 Custom gradient image
- [x] 3-66 CML Explorer(P3・M) — Filters › Render;參數用子選單,沒有參數檔存讀、函數圖與預覽;亂數不同
- [x] 3-67 Qbist(P3・M) — 圖樣用 seed 換;九宮格變化與 .qbe 存讀沒做
- [x] 3-68 Sphere Designer(P3・M) — Filters › Render;3 層材質、固定場景,沒有影像/反射/折射/透明/煙霧材質、霧、漸層、設定檔與預覽
- [x] 3-69 Spyrogimp(P3・M) — Filters › Render;只有齒輪記法,固定齒輪沒有齒條/外框/選取,只用鉛筆描
- [x] 3-70 GIMPressionist(P3・L) — Filters › Artistic;6 支灰階筆刷與 5 種紙張,沒有流動/手動方向、陰影、彩色筆刷、預設組與預覽
- [x] 3-71 Flame(P3・L) — Filters › Render;只有 0–6 號變形,色表用目前漸層,沒有編輯/突變介面與參數檔
- [x] 3-72 Fractal Explorer(P3・L) — Filters › Render;沒有參數檔與預覽介面
- [x] 3-73 IFS Fractal(P3・L) — Filters › Render;沒有拖曳編輯器,最多 4 個元素用數字調整,只有簡單上色
- [x] 3-74 Gfig(P3・L) — Filters › Render › Gfig…:九種物件的互動編輯器(建立、選取、拖控制點與整個物件、刪除、排序、吸附格線、開檔 / 存檔、畫到新圖層);沒有筆刷 / 圖樣 / 漸層樣式與極座標格線
- [x] 3-75 Gradient Flare(P3・L) — Filters › Light and Shadow;只能選 GIMP 隨附的 7 個光暈,沒有編輯器與超取樣
- [x] 3-80 最近使用的濾鏡清單(目前只記最後一個)(P3・S)
- [x] 3-81 色階與曲線互轉(Edit these settings as…)(P3・S)
- [x] 3-87 Palette to Gradient、Palette to Repeating Gradient、Offset Palette(P3・S) — 色盤面板的按鈕
- [x] 3-88 匯出:Save Gradient as CSS、Export Histogram、Krita palette、Colored HTML text(P3・S) — 直方圖用預設值(bucket 0.01、百分比、作用中圖層);彩色 HTML 是匯出格式 .xhtml,不分出獨立 CSS 檔;KPL 沒有註解與唯讀選項
- [ ] 3-90 〔決定〕Units 編輯器(P3・S)
- [x] 3-91 Image Map(P3・L) — Filters › Web › Image Map…:矩形 / 圓 / 多邊形的區域編輯器(拖曳、移動、控制點、排序、網址與地圖資訊、從路徑匯入、CSIM / CERN / NCSA 讀寫);沒有參考線產生器與 JavaScript 欄位
- [ ] 3-92 〔阻礙〕Scanner/Camera(TWAIN、WIA、Linux 掃描器)(P3・L)
- [ ] 3-93 〔阻礙〕Send by Email(P3・S)

## 4. 濾鏡缺的參數(9)

- [x] 4-05 Apply Lens、Cubism:背景色(P3・S)
- [x] 4-06 Recursive Transform:多個矩陣、fade color(P3・S) — 最多 3 個矩陣(GEGL 10 個),以縮放 / 旋轉 / 位移表示
- [x] 4-07 Variable Blur:levels、gamma(P3・S) — 加了 levels、gamma(0 = 自動,預設行為不變);GEGL 正式版不顯示這兩項,屬額外選項
- [x] 4-08 Focus Blur:blur levels、gamma(P3・S) — 加了 blur-levels、blur-gamma(0 = 自動,預設行為不變);GEGL 正式版不顯示這兩項,屬額外選項
- [x] 4-09 Perlin Noise:z offset(P3・S)
- [x] 4-10 Color to Grayscale、Stress:rgamma(P3・S) — 加了 rgamma 參數與欄位;與 GEGL 相同,`process` 不使用它,改了結果不變
- [x] 4-11 Plasma、Solid Noise、Sinus、Spiral、Diffraction、Panorama:自訂寬高(目前固定圖層大小)(P3・S) — Plasma 在 GEGL 沒有寬高屬性
- [ ] 4-12 〔不做〕Checkerboard:輸出格式(P3・S) — 濾鏡結果會轉回圖層格式,做了看不出差別
- [x] 4-14 Median Blur:high precision(P3・S)

## 5. 匯出與匯入(5)

- [x] 5-11 PSD 匯出:剪裁路徑、duotone(P3・S) — 路徑讀寫、剪裁路徑保留(匯出選項 clipping-path)、雙色調原樣寫回;沒有匯出對話框,雙色調沒有樣本可測
- [ ] 5-18 〔阻礙〕相機 RAW 匯入(GIMP 交給外部程式)(P3・M)
- [x] 5-19 XCF 儲存的壓縮與相容性選項(P3・M) — File > Better XCF Compression(預設開);版本相容性選項 GIMP 3 存檔對話框沒有
- [x] 5-20 XCF:浮動選取存成浮動選取(目前存成一般圖層)、濾鏡的 clip / region(P3・M) — 浮動選取原本就照浮動選取存;濾鏡可超出圖層範圍(clip),XCF 讀寫 PROP_FILTER_CLIP / REGION
- [ ] 5-21 〔缺樣本〕TIFF 匯出:GeoTIFF 資訊、Photoshop 資源(P3・S)

## 6. 新檔案格式(13)

- [x] 6-15 APNG(P3・S) — 讀取(每格一個圖層);GIMP 沒有 APNG 匯出
- [ ] 6-17 〔缺樣本〕MPO(P3・S)
- [x] 6-18 ICNS(P3・S) — 讀寫 ICNS(`icns_format.rs`),以 GIMP 3.2 匯出檔與 GIMP 讀回驗證像素一致;PNG 內的描述檔不讀寫
- [x] 6-19 Windows 游標(CUR / ANI)(P3・S) — 熱點記在圖層名稱的 hot:x,y
- [x] 6-25 FITS(P3・S) — 讀寫 FITS(`fits_format.rs`);依 GIMP 以最小 / 最大值正規化,彩色匯出寫出全部列(GIMP 少最後一列);未定義像素固定換黑、不讀壓縮 FITS
- [x] 6-26 DICOM(P3・S) — 讀寫 DICOM(`dicom_format.rs`),GIMP 讀回像素一致;一律開成 8 位元、只靠副檔名辨識、原檔其他元素不保留
- [ ] 6-27 〔缺樣本〕PSP(P3・S)
- [ ] 6-29 〔阻礙〕PostScript / EPS(P3・S)
- [ ] 6-31 〔缺樣本〕Cineon / DPX(P3・S)
- [x] 6-45 Raw data(P3・S) — 8 / 16 位元灰階與 RGB(A);32 位元、565、低位元灰階、索引色、分面排列不支援
- [x] 6-51 GIMP 筆刷與圖樣的匯出(.gbr / .gih / .pat)(P3・S) — 檔案 > 匯出 支援三種;GIH 固定一層一格、一維、random;名稱與間距用預設值
- [x] 6-53 PFM(P3・S)
- [ ] 6-54 〔缺樣本〕Krita(.kra)匯入(P3・S)

## 7. 主選單指令(7)

- [x] 7-14 View:Shrink Wrap(P3・S) — View › Shrink Wrap:視窗改成貼合目前縮放的影像(最大化 / 全螢幕時不動)
- [x] 7-15 Help:指令搜尋(P3・S) — Help › Search and run a command(按鍵 /)
- [x] 7-16 Help:Tip、Welcome、線上連結(P3・S) — Help 選單:Tip of the Day、Welcome、User Manual(GIMP 線上手冊)、GIMP Website;提示是本程式自己寫的
- [ ] 7-17 〔阻礙〕Edit:Input Devices Editor(P3・M)
- [ ] 7-18 〔決定〕Edit:Manage Extensions(P3・M)
- [x] 7-22 Windows:Tabs Position(P3・S) — 文件分頁可放上或下;左右沒做(分頁列只有橫向)
- [x] 7-23 Colormap:重排時交換顏色(P3・S) — 路徑鎖定只在本次工作階段,不寫入 XCF

## 8. 工具選項(18)

- [ ] 8-12 〔決定〕文字:Use editor window、Show on-canvas editor(P3・S)
- [x] 8-13 濾鏡:On-canvas controls(P3・S) — 暈影與直線動態模糊可在影像上拖曳(簡化版)
- [x] 8-21 無縫仿製:Refinement scale(P3・S) — Seamless Clone 改用受限 Delaunay 細分(spade),工具選項 max-refine-scale 0–50,預設 5
- [x] 8-22 模糊選取 / 依顏色選取:Draw mask(P3・S)
- [x] 8-23 路徑:Auto-connect on click、即時填色與描邊(P3・S) — 即時填色與描邊原本就有(路徑改動後向量圖層重畫),本次補 Auto-connect on click 開關
- [x] 8-25 前景選取:matting 的層數與迭代次數(P3・S)
- [x] 8-26 對齊:路徑作為目標(P3・S) — 14-05 已讓對齊工具點選路徑並一起對齊、分散(GIMP 的 Selected paths),沒有另外的啟用開關
- [x] 8-28 鉛筆、噴槍、橡皮擦:Force;橡皮擦、噴槍:Apply jitter(P3・S) — 鉛筆沒有 Force(GIMP 也沒有),抖動原本就有
- [x] 8-29 繪畫:動態的漸層取色(重複方式、混色空間)(P3・S) — 反向與混色空間;gradient-repeat GIMP 取色時沒有使用
- [x] 8-30 裁切:Highlight 開關(P3・S)
- [x] 8-31 翻轉:Clipping(P3・S)
- [x] 8-32 變形:預覽的構圖參考線(P3・S) — 沿用矩形工具的構圖線種類,沒有 Line spacing
- [x] 8-34 文字:字級單位、外框寬度單位(P3・S) — 單位 px / pt / mm / in,只換欄位顯示與輸入;沒有百分比單位
- [x] 8-35 油漆桶:線稿的來源選擇(P3・S)
- [x] 8-36 漸層:Shapeburst 距離度量(曼哈頓、棋盤;目前只有歐氏)(P3・S)
- [x] 8-37 油漆桶:Stroke borders 可選描邊工具(目前固定鉛筆)(P3・S) — 鉛筆或畫筆;GIMP 還能選其他繪畫工具
- [x] 8-38 3D 變形:Unified interaction 開關(P3・S) — 預設開(GIMP 預設關),維持原本的操作
- [x] 8-39 放大鏡:Auto-resize window(P3・S) — Preferences › Display「Resize window on zoom」

## 9. 對話框與面板(36)

- [x] 9-07 格線顏色對話框與背景色(P3・S) — Configure Grid 的顏色多了 Custom…
- [x] 9-08 Padding Color 顏色對話框(P3・S) — Padding Color 多了 Custom…
- [x] 9-09 Display Filters:ACES RRT、Clip Warning、可疊多個(P3・S) — Clip Warning 完成(View > Clip warning,浮點影像重新合成後檢查超出 0–1 的值);ACES RRT 與可疊多個原已完成
- [x] 9-10 Dashboard:快取與置換檔群組;Device Status:各裝置獨立設定(P3・S) — Dashboard 加顯示快取、合成快取、儲存分塊;裝置各自的工具狀態原本就有(沒有置換檔,所以沒有 swap 群組)
- [x] 9-24 調色盤合併(P3・S)
- [x] 9-26 重設工具選項(單一與全部)(P3・S) — 設定分頁底部的 Reset / Reset all
- [x] 9-27 路徑:反轉筆劃、移動起點(P3・S)
- [x] 9-31 面板拖曳重新排列(P3・S) — 下方面板拖曳標頭重排,跨次保存
- [x] 9-32 數值欄位接受算式與單位(P3・S) — 新影像、新圖層、偏移、列印尺寸與表單對話框的欄位接受 + - * / 括號與 px/in/mm/cm/pt/pc;其他數值欄位仍只收數字;這些欄位沒有上下鍵微調
- [x] 9-34 狀態列的軟打樣按鈕、視窗標題格式(P3・S) — 視窗標題格式原已完成;狀態列加了 Soft-proof 切換鈕(使用者同意放寬版面原則,CLAUDE.md 已改);GIMP 按鈕的右鍵彈出設定未做,描述檔與色域警告在 View 選單
- [x] 9-37 通道與路徑清單的首尾 / 前後選取、移到最上 / 最下(P3・S)
- [x] 9-38 資源面板(筆刷、圖樣、漸層、調色盤、動態、工具預設):Copy Location、Open as Image、重新整理圖樣 / 漸層 / 調色盤(P3・S) — 圖樣有 Open as Image;筆刷沒有「Copy location」
- [x] 9-39 漸層面板:新增漸層、另存 POV-Ray(P3・S)
- [x] 9-41 工具預設:編輯、複製、重新整理、以目前設定覆寫(P3・S)
- [x] 9-42 暫存區:貼成新影像、原地貼上、貼入選取(含原地)、原地貼成新圖層(P3・S)
- [x] 9-43 Colormap:從背景色新增、依此色選取(P3・S)
- [x] 9-44 調色盤:從背景色新增顏色(P3・S)
- [x] 9-45 Document History:移除單筆、清除失效項目、重建縮圖(P3・S) — 沒有「重建縮圖」(這裡不存縮圖)
- [x] 9-46 Error Console:存檔、依嚴重度篩選(P3・S) — 依嚴重度篩選 = 只看錯誤
- [x] 9-47 Fonts:重新掃描(P3・S)
- [x] 9-48 Layers:圖層屬性對話框、攤平檢視下的上 / 下一層(P3・S) — 圖層位置子選單與上一個 / 下一個圖層;其他屬性原本就在選單
- [x] 9-49 Edit:Strong Undo / Redo、浮動貼入選取的原地版本(P3・S)
- [x] 9-50 Select:以上次設定填色 / 描邊選取範圍(P3・S)
- [x] 9-51 文字:Open text file(P3・S)
- [x] 9-53 直方圖:Linear / Perceptual 切換(P3・S)
- [x] 9-55 路徑:鎖定筆劃、位置與可見性(P3・S)
- [x] 9-56 直方圖:唯一顏色數(P3・S)
- [x] 9-60 Curves:輸入 / 輸出數值欄、同時在所有通道加控制點、在影像上定位曲線位置(P3・S)
- [x] 9-61 Brightness-Contrast:Edit these settings as Levels(P3・S)
- [x] 9-62 Color Balance、Hue-Saturation:重設目前範圍(P3・S)
- [x] 9-63 Color Rotate:反轉範圍按鈕(P3・S)
- [x] 9-64 Convolution Matrix:旋轉 / 翻轉矩陣按鈕(P3・S)
- [x] 9-65 Newsprint:鎖定圖樣、週期、角度(P3・S)
- [x] 9-67 資源面板:清單 / 格狀檢視切換、分頁鎖定與拆離(P3・S) — 資源面板清單 / 格狀(偏好設定 Display);分頁鎖定與拆離沒做(沒有停駐分頁)
- [ ] 9-68 〔決定〕圖層混合 / 合成空間:RGB (from color profile)(P3・S)
- [x] 9-69 工具提示(tooltip)說明文字、各工具的狀態列操作提示、操作被拒絕時的訊息(目前只有部分工具有)(P3・M) — 圖示按鈕的 tooltip 與操作被拒絕的訊息原本就有;狀態列依版面原則不放工具提示

## 10. 偏好設定(19)

- [x] 10-09 Display(P3・M) — 原本就有:透明棋盤(Preferences › Interface)與螢幕解析度(Display)
- [x] 10-11 Image Windows / Appearance / Title & Status(P3・M) — Preferences › Display 的視窗標題格式三種(沒有狀態列格式:狀態列內容固定)
- [x] 10-12 Theme / Icon Theme 的其他項目(P3・M) — 加了 Gray 配色與圖示主題資料夾(<名稱>.svg 覆蓋內建圖示,Preferences > Folders);不讀 GIMP 的 GTK 主題與圖示主題格式
- [x] 10-13 Dialog Defaults(P3・M) — Preferences › Dialog Defaults:新圖層(名稱、模式、不透明度、填色)、合併可見圖層、圖層遮罩反相、選取半徑、索引色;GIMP 該頁其他欄位在本專案沒有對應選項,或已在色彩管理設定
- [x] 10-19 預設資源(筆刷、動態、MyPaint、圖樣、調色盤、漸層、工具預設、字型)與各工具是否共用(P3・S) — 原本就是 GIMP 預設行為:各工具共用資源,啟動時由工作狀態還原上次選擇
- [x] 10-20 預設門檻與預設內插方式(P3・S) — Preferences > Tool Options:預設門檻與內插
- [x] 10-21 預覽與縮圖:圖層與群組預覽、預覽大小、縮圖大小與檔案上限(P3・S) — 圖層預覽大小;沒有群組預覽開關與 XCF 縮圖上限
- [x] 10-22 是否保存開檔紀錄(P3・S) — Resources 的 Keep record of used files
- [x] 10-23 匯出預設值:格式、描述檔、註解、縮圖、中繼資料、更新中繼資料(P3・S) — 中繼資料與描述檔預設、記住匯出副檔名原本就有;註解與縮圖預設沒有對應功能
- [x] 10-25 游標與外框:游標模式、筆刷外框、外框吸附、繪畫游標、完美滑鼠、XOR 顏色(P3・S) — Preferences › Display「Show brush outline」;游標外形仍由系統提供
- [x] 10-26 顯示:螞蟻線速度、拖曳縮放方式與速度、縮放品質、事件歷史(P3・S) — 螞蟻線速度;拖曳縮放、縮放品質、事件歷史沒有對應設定
- [x] 10-27 影像視窗預設:Show All、Dot for Dot、初始縮放、全螢幕外觀、標題與狀態列格式、導覽預覽大小(P3・S) — Preferences › Display 的初始縮放、導覽預覽大小、視窗標題格式
- [x] 10-28 螢幕解析度設定與校正(P3・S) — 螢幕解析度(手動輸入;沒有向系統查詢與校正尺)
- [x] 10-30 工具行為:可否編輯隱藏圖層、移動工具是否改作用中圖層、濾鏡沿用上次設定與最近數量(P3・S) — 濾鏡紀錄數;隱藏圖層可編輯與移動工具改作用中圖層未做
- [x] 10-31 工作階段:還原工作階段與螢幕位置、上次開啟尺寸、新影像大小上限、信任未修改旗標(P3・S) — 新影像大小確認上限;視窗位置與版面原本就會還原
- [ ] 10-32 〔不做〕快速鍵:可否在選單上改、自動儲存與還原(P3・S) — GIMP 3.2 的 `can-change-accels` 已忽略(GTK 棄用該功能),不必移植;自動儲存(變更即寫入)與 Reset all 已有
- [x] 10-33 外觀:色彩配置、圖示主題與大小、相對字級、游標慣用手、工具列上的影像與吉祥物區(P3・S) — 圖示大小四級、游標旁工具圖示與慣用手、工具列吉祥物(本程式自己畫的水滴,不用 Wilber);游標本身仍是系統游標,慣用手只影響旁邊的工具圖示
- [x] 10-34 說明系統:啟用、說明按鈕、語系、線上手冊位置、歡迎畫面、指令搜尋紀錄量(P3・S) — Preferences > Help:啟用、說明鈕(預設關)、啟動時歡迎畫面、手冊位置與語系、F1;指令搜尋紀錄原已完成;沒有各對話框專屬的說明頁
- [ ] 10-35 〔決定〕單一執行個體、檢查更新(P3・S) — 單一執行個體已完成(`--new-instance` 另開);檢查更新要先有發佈來源

## 11. 內建資源(1)

- [x] 11-04 內建工具預設(GIMP 約 39 個)與筆刷動態(約 18 個)(P3・S) — 18 組動態與 39 個工具預設(唯讀);缺少的筆刷沿用目前的

## 12. 大型項目(動工前需確認)(4)

- [ ] 12-01 〔決定〕Script-Fu(含 Script-Fu Console)(P3・L)
- [ ] 12-02 〔決定〕Python-Fu(含 Python Console)(P3・L)
- [ ] 12-03 〔決定〕GIMP 外掛相容(P3・L)
- [x] 12-04 〔決定〕介面多語系(P3・L):英文與正體中文,預設跟隨系統,偏好設定可改、重啟生效;引擎的小寫錯誤訊息與資源名稱仍是英文

## 13. 來自程式註解與文件的缺口(22)

- [ ] 13-05 〔阻礙〕圖樣外框、向量遮罩羽化、無像素的填色圖層(P2・M)
- [ ] 13-06 〔阻礙〕斜角與浮雕、緞面(P2・M)
  - 註(2026-12-28):13-05、13-06 指的是 **PSD 匯入**,仍未做。程式本身已另以自有設計提供斜角與浮雕、緞面、圖樣描邊濾鏡,以及由路徑建立、可羽化的圖層遮罩(Layer > Mask > Mask from path…);不追求與 Photoshop 相同。
- [ ] 13-14 〔決定〕選取、通道、濾鏡遮罩依文件精度(目前 8 位元)(P3・M)
- [ ] 13-15 〔決定〕磁碟換出與分塊壓縮(見 `tile-swap-design.md`)(P3・M)
- [ ] 13-16 〔缺樣本〕`filter-compare.md` 尚未查清的濾鏡差異(P3・M)
- [x] 13-17 `.gbr` 版本 3 與 `.gpb` 附帶圖樣(P3・S) — 原本已支援(LoadedBrush::from_gbr),只是模組註解過時
- [ ] 13-18 〔缺樣本〕Photoshop 圖樣(`.pat` 8BPT)與影像檔當圖樣(P3・S)
- [ ] 13-19 〔阻礙〕筆刷動態的滾輪與旋轉輸入(P3・S)
- [x] 13-20 曲線的自由繪製與超過 64 個控制點(P3・S)
- [x] 13-21 直方圖拖曳選取統計範圍(P3・S) — 先前已支援
- [x] 13-22 Histogram 灰階影像只顯示 Value / Alpha(P3・S)
- [x] 13-23 Palette 排序的 Lab / LCh / Random(P3・S)
- [x] 13-24 連結圖層:有選取時的變形記矩陣(P3・S) — 行為已與 GIMP 相同:有選取時像素切成浮動圖層,連結圖層點陣化,不記矩陣
- [x] 13-25 Heal / Clone:遮罩與通道當目標(P3・S) — 塗抹等潤飾工具仍不能畫在遮罩上
- [x] 13-26 Variable Blur、Focus Blur 半徑上限放寬(P3・S)
- [x] 13-27 色彩管理:灰階影像的顯示轉換、線性文件的 LUT 型描述檔(P3・M) — 灰階顯示轉換先前已做;LUT 型描述檔的線性版本 GIMP 也做不出來(只支援矩陣型)
- [x] 13-28 剪貼簿:貼上置中於檢視範圍、貼上後以內容建立選取、系統剪貼簿保留圖層位置(P3・S) — 貼上置中於視圖;GIMP 貼上不建立選取
- [x] 13-29 吸附:矩形吸附路徑的邊與交點、吸附提示線(P3・S) — 切點吸附與指示線;GIMP 的貝茲筆劃沒有實作交點查詢;等距線不標距離
- [x] 13-30 Equalize 依選取範圍統計(P3・S)
- [x] 13-31 中繼資料:PNG / WebP 寫 IPTC、與 GIMP 的 metadata parasite 互通、WebP 解析度(P3・S) — PNG 讀寫 IPTC、WebP 解析度;WebP 容器沒有 IPTC;GIMP 的 gimp-image-metadata parasite(完整 XML 序列化)不互轉
- [x] 13-32 GIF:灰階影像以灰階開啟(P3・S) — 行為已與 GIMP 相同:file-gif-load.c 一律以索引色開啟灰階 GIF
- [x] 13-33 向量圖層的圖樣填色(P3・S) — 編輯向量圖層的對話框沒有圖樣選項;XCF 讀回用純色

## 14. 工具與濾鏡的行為差異(25)

- [x] 14-01 矩形選取:拖控制點時套固定規則、放開控制點前即套用(P3・S)
- [x] 14-02 自由選取:形狀閉合與移動頂點時即時套用選取(目前 Enter / 雙擊才套用)(P3・S)
- [x] 14-03 智慧剪刀:游標變化(P3・S)
- [x] 14-04 移動:移動選取時即時移動外框、移動路徑時可點選與用方向鍵(P3・S)
- [x] 14-05 對齊:移動路徑與參考線、框選(P3・S)
- [x] 14-06 裁切:「只裁選取圖層」時框限制在圖層而非影像(P3・S)
- [x] 14-07 旋轉 / 縮放:數值對話框的單位、百分比與軸心選擇器(P3・S) — 數值欄增加百分比與九宮格軸心;沒有公制 / 英制單位
- [x] 14-08 統一變形 / 透視:其他限制開關、矩陣顯示、控制點位置、越過地平線裁切後照畫(P3・S) — 控制點位置以角落座標列出
- [x] 14-09 3D 變形:影像類型(P3・S) — 先前已支援
- [x] 14-10 翻轉:整張影像類型、以參考線為軸(P3・S)
- [x] 14-11 形狀:作用中圖層不能畫時改建向量圖層、填色與描邊顏色獨立、圖樣、自訂虛線(P3・S) — 圖樣寫入 XCF 時只記名稱,讀回時改用純色
- [x] 14-12 油漆桶:拖曳中讀取修飾鍵、線稿羽化半徑獨立(P3・S) — 修飾鍵在下一次指標移動時生效
- [x] 14-13 漸層:固定色用顏色對話框(P3・S)
- [x] 14-14 畫筆動態:速度改用螢幕像素(目前影像像素)(P3・S)
- [x] 14-15 修復 / 仿製:合併取樣的目的地即時重新合成、跨影像來源保留位元深度(P3・S)
- [x] 14-16 透視仿製:透視框的其他操作(P3・S) — 拉角、拉邊、框內移動、框外旋轉;沒有軸心與獨立的菱形控制點
- [ ] 14-17 〔決定〕操作工具:任選 GEGL 運算、參數規格的列舉型態(P3・S)
- [x] 14-18 位移:有選取時依選取範圍取模、畫布拖曳預覽(P3・S) — 拖曳中的背景填色預覽用預設色
- [x] 14-19 吸附參考線:翻轉、取色、放大鏡工具(P3・S) — 行為已與 GIMP 相同:翻轉、取色、放大鏡、移動工具不吸附(set_snap_to FALSE)
- [x] 14-20 格線:虛線等線型的實際畫法(目前都畫實線)、背景色、單位、預設格線(P3・S) — 格線單位用文件單位
- [x] 14-21 分頁:各文件記住視口、開啟與還原的進度與取消(P3・S) — 分頁視口原本就各自保存;開檔與還原可按 Cancel(丟棄結果),沒有百分比(載入器整檔讀入、沒有回報點)
- [x] 14-23 濾鏡:隨機種子預設值(GIMP 隨機,這裡多為 0)、寬高固定用圖層大小(P3・S)
- [x] 14-24 文字:備援字型的選擇規則、畫布浮動列的字型 / 大小 / 對齊(P3・S) — 浮動列已補;備援字型規則不改,GIMP 交給 fontconfig 的系統設定,原始碼裡沒有可移植的規則
- [x] 14-25 View:旋轉 / 翻轉時尺規與文字輸入框跟著轉、Fullscreen 的獨立顯示設定、Display Filters 可疊加(P3・S) — 尺規沿用螢幕軸並以轉過後的外框為原點;文字輸入框本身不旋轉,只有游標跟著;Display Filters 每種一個;全螢幕不含選取 / 參考線 / 格線的顯示開關(那些是文件狀態);畫面未目視確認
- [x] 14-26 填色 / 描邊對話框、以圖樣描邊(P3・S)

## 15. 畫面檢查發現(2026-12-28,不在上面的 187 項內)

- [x] 15-1 濾鏡對話框沒有 GIMP 的 Clipping 選項:介面上新增的濾鏡一律裁在圖層內,下方陰影等無法超出圖層(只有 XCF 讀入的不裁切濾鏡可以)(已完成:對話框加上「濾鏡結果裁切到圖層內」)
- [x] 15-2 濾鏡堆疊只能整串決定是否超出圖層:堆疊裡有會取樣鄰近像素的裁切濾鏡(例如模糊)時,整串仍裁在圖層內;GIMP 逐個濾鏡裁切(已完成:裁切的鄰域濾鏡只裁自己的輸出,之後不裁切的濾鏡照樣超出圖層。仍未對齊:GIMP 裡裁切的色彩濾鏡也會清掉圖層外,這裡保留)

## 17. 濾鏡堆疊和 GIMP 的差異(2026-12-30 與本機 GIMP 3.2 比對,不在上面的 187 項內)

修正步驟見 `filter-stack-plan.md`。

- [x] 17-1 濾鏡遮罩讓整串裁在圖層內:堆疊裡任一濾鏡帶遮罩(有選取範圍時套用),下方陰影等就超不出圖層;GIMP 只限制那一個濾鏡的作用範圍(P2・S)(已完成:遮罩以外的像素不受該濾鏡影響,陰影保留在圖層外。圖層遮罩仍讓整串不外擴,GIMP 的行為未測;超出圖層的選取範圍存不住)
- [ ] 17-2 〔決定〕裁切的色彩濾鏡保留圖層外像素:GIMP 會清掉;要對齊得同時改色彩濾鏡的裁切預設值(P3・S)
- [ ] 17-3 高斯模糊的顏色和 GIMP 不同:陰影後接模糊,同一點 alpha 相同(204),紅色值本程式 180、GIMP 224;原因未查(P2・S)
- [ ] 17-4 外擴範圍四邊等寬:GIMP 依前一個濾鏡實際的輸出範圍做邊緣延伸(`abyss-policy = clamp`),這裡四邊都補透明,圖層左、上緣的模糊因此變淡(alpha 186 對 GIMP 255)(P3・M)

## 16. 併入項目遺漏的子功能(2026-12-30 核對,不在上面的 187 項內)

這些項目審查時併入別的項目;併入的目標完成後,下列子功能當時仍未做。2026-12-30 依 `todo-subitems-plan.md` 做完,9-30、10-15 改標不做,10-24 只剩 RAW(5-18)。

- [x] 8-24 Fill / Stroke Path 對話框:圖樣、Emulate brush dynamics(P3・S) — 描邊選單的 Emulate brush dynamics;斜坡依長度(每 1 像素取點),GIMP 依點的序號(2026-12-30)
- [x] 9-17 精度轉換的抖色選項(P2・S) — 降到 8 位元時詢問圖層與文字圖層的抖色;通道與遮罩本來就是 8 位元(2026-12-30)
- [x] 9-28 漸層另存 POV-Ray、調色盤 / 筆刷 / 圖樣以影像開啟(P3・S) — 漸層另存 POV-Ray、筆刷與圖樣以影像開啟;GIMP 的調色盤沒有這個動作(2026-12-30)
- [ ] 9-30 〔不做〕Documents 面板的重建縮圖與移除失效項目(P3・S) — 移除與清除失效項目已做(9-45);重建縮圖不做:這裡的開檔紀錄不存縮圖(2026-12-30 決定)
- [x] 9-33 儀表板的記錄功能(P3・S) — 儀表板的 Record…:每秒一列 CSV(簡化版,不是 GIMP 的 XML)(2026-12-30)
- [x] 9-35 資源面板:Copy Location、Show in File Manager、Refresh(圖樣、漸層、調色盤)、Open as Image(P3・S) — 漸層、調色盤、圖樣、筆刷都有 Copy location 與 Show in File Manager(2026-12-30)
- [x] 9-40 漸層編輯:鄰段與端點顏色的載入 / 儲存、再置中與重新分佈(P3・S) — Recenter midpoints、端點顏色的載入與儲存(10 個儲存格只在本次執行保留,同 GIMP)(2026-12-30)
- [ ] 10-15 〔不做〕Help System、Debugging(P3・M) — 說明系統已做(10-34);Debugging 頁不做:GIMP 在 Windows 上也沒有這一頁(2026-12-30 決定)
- [ ] 10-24 匯入的 RAW 外掛與浮點提升、抖色(P3・S) — 浮點提升與抖色已做(5-14);RAW 匯入未做(5-18)(2026-12-30 核對)
