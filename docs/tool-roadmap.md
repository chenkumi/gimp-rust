# 工具清單與依賴

依 GIMP 工具箱的註冊順序(`D:\GitHub\gimp-master\app\tools\gimp-tools.c` 的 `gimp_tools_init`)列出每個工具的現況、缺什麼、對應的 GIMP 原始檔。

**怎麼讀這份文件**
- 狀態:✔ 已有(可能有未對齊的選項,見備註)、◐ 部分、✗ 未做。
- 「規模」是**我的判斷**,不是量測:S = 數小時、M = 一到數天、L = 數天到一週以上、XL = 需要大塊新基礎。它假設前置能力已經存在。
- 「GIMP 原始檔」只列了檔名(來自 `ls app/tools`),**每個工具動工前仍要依 `CLAUDE.md` 的規則讀其原始碼**並與預設選項對齊;這份清單沒有讀完它們的內容。
- 引擎現況:切片實作了圖層(新增、刪除、複製、移動、`SetLayer` 含混合模式與位移)、`Fill`、串流筆劃、`ApplyFilter`(只有高斯模糊與反相)、選取、仿射變形、PNG 開啟與匯出。介面上有但切片**未實作**:`MergeDown`、`ResizeCanvas`、`SetLayerMask`、效果堆疊四個命令、`SaveDocument`(無原生格式)。

## 一、工具

### 選取工具

| 工具 | GIMP 原始檔 | 狀態 | 缺什麼 | 規模 |
|---|---|---|---|---|
| 矩形選取 | `gimprectangleselecttool.c` | ◐ | 引擎與拖曳已有。缺工具選項:羽化、圓角、固定大小/比例/從中心、拖曳後可調整的控制點 | S–M |
| 橢圓選取 | `gimpellipseselecttool.c` | ◐ | 同上(抗鋸齒已有,預設開) | S |
| 自由選取 | `gimpfreeselecttool.c`、`gimppolygonselecttool.c` | ✗ | 多邊形 / 手繪輪廓的抗鋸齒點陣化(GIMP 對應 `gimp_channel_select_polygon`,需讀),以及多邊形編輯 UI。**不需要路徑模型** | M |
| 模糊選取(魔術棒) | `gimpfuzzyselecttool.c`、`gimpregionselecttool.c` | ◐ | 引擎有 Composite 準則。按住拖曳調門檻已有(預覽在顯示解析度取樣,比一個螢幕像素細的線可能在預覽漏掉;縮小時距離以螢幕像素計)。缺:HSV/LCH/單通道準則、洪水填充優化(最壞 0.9 s)、可取消 | M |
| 依顏色選取 | `gimpbycolorselecttool.c` | ◐ | 工具、選項與拖曳調門檻已有。缺:其他比較準則 | S |
| 智慧剪刀 | `gimpiscissorstool.c` | ✗ | 邊緣偵測成本圖 + 最短路徑 + 可編輯曲線,需路徑/曲線模型 | L |
| 前景選取 | `gimpforegroundselecttool.c`、`gimpdrawable-foreground-extract.c` | ✗ | 影像摳圖演算法(SIOX / matting)+ 標記筆刷 UI | L |
| 繪畫選取 | `gimppaintselecttool.c` | ✗ | GIMP 3 的新工具,需先讀其演算法 | L |

### 路徑與形狀

| 工具 | GIMP 原始檔 | 狀態 | 缺什麼 | 規模 |
|---|---|---|---|---|
| 路徑 | `gimppathtool.c` | ✗ | **向量路徑模型**(貝茲筆畫、錨點、與 Undo/文件的整合)、路徑編輯 UI、路徑轉選取、描邊(`gimpdrawable-stroke.c`) | L |
| 形狀 | `gimpshapetool.c` | ✗ | 依賴路徑模型 | M(路徑之後) |

### 非修改類

| 工具 | GIMP 原始檔 | 狀態 | 缺什麼 | 規模 |
|---|---|---|---|---|
| 檢色 | `gimpcolorpickertool.c`、`gimpcolortool.c` | ◐ | 取色、取樣合併、取樣平均已有。缺:資訊視窗、加入調色盤 | S |
| 放大鏡 | `gimpmagnifytool.c` | ✔ | 點擊分級縮放、拖曳框選已有;「自動調整視窗」只適用多視窗模式 | — |
| 測量 | `gimpmeasuretool.c` | ✗ | 純 UI(距離與角度,可拉參考線) | S |

### 變形工具

| 工具 | GIMP 原始檔 | 狀態 | 缺什麼 | 規模 |
|---|---|---|---|---|
| 移動 | `gimpmovetool.c`、`gimpeditselectiontool.c` | ◐ | 移動**圖層**已有(預設移動作用中圖層,GIMP 預設是點選指標下的圖層;`Ctrl` 45°;方向鍵以螢幕像素計,按住到放開是一步 Undo;一次一層)。拖曳中的預覽直接在顯示層級合成(`gimp-engine-mem/src/preview.rs`),是近似值,放開後以原解析度重算;GIMP 沒有低解析度路徑。缺:移動**選取內容**(需要浮動選取)、移動選取範圍本身(需要遮罩位移)、路徑、參考線 | S(圖層)/ M(選取內容) |
| 對齊 | `gimpaligntool.c` | ✗ | 多圖層位移運算,依賴移動 | S–M |
| 裁切 | `gimpcroptool.c` | ✗ | `ResizeCanvas`(介面有、切片未實作)+ 裁切 UI;「裁切圖層」選項 | M |
| 旋轉 / 縮放 | `gimprotatetool.c`、`gimpscaletool.c`、`gimptransformgridtool.c`、`gimpdrawable-transform.c` | ◐ | 畫布上拖曳,Enter 套用、Esc 取消、切換工具套用;內插無 / 線性(預設)/ 立方;只變形作用中圖層(有選取時先剪成浮動選取再變形,與 GIMP 相同);切到工具就顯示控制點(GIMP 要先點畫布);裁切方式只有「調整」。旋轉軸可拖曳;角度 / 中心 / 寬高可在屬性列輸入(GIMP 是對話框,另有單位、百分比、軸心選擇器)。缺:從軸心縮放、其他裁切方式、NoHalo / LoHalo、旋轉軸吸附。拖曳中的預覽在顯示解析度計算,是近似值 | M |
| 統一變形 / 傾斜 / 手把變形 / 透視 | `gimpunifiedtransformtool.c`、`gimpsheartool.c`、`gimphandletransformtool.c`、`gimpperspectivetool.c` | ✗ | 仿射的(傾斜、統一的一部分)只缺控制點 UI;透視需要引擎支援 3×3 矩陣 | S–M |
| 3D 變形 | `gimptransform3dtool.c` | ✗ | 同上,另需 3D 取景 | M(變形之後) |
| 翻轉 | `gimpfliptool.c` | ✓ | 只翻作用中圖層(有選取時先剪成浮動選取再翻);沒有 path / image 類型與參考線軸 | S |
| 籠形變形 | `gimpcagetool.c` | ✗ | GEGL 籠形操作的移植 + 籠形編輯 UI | XL |
| 彎曲(Warp) | `gimpwarptool.c` | ✗ | 位移場的累積與套用 | L |
| N 點變形 | `gimpnpointdeformationtool.c` | ✗ | 變形演算法移植 | L |

### 繪圖工具

| 工具 | GIMP 原始檔 | 狀態 | 缺什麼 | 規模 |
|---|---|---|---|---|
| 無縫仿製 | `gimpseamlessclonetool.c` | ✗ | 泊松融合 + 浮動選取 | XL |
| 文字 | `gimptexttool.c` | ✗ | **文字圖層**(`LayerKind::Text` 介面有、切片沒有)、字型載入與排版、編輯 UI、文字轉路徑 | L–XL |
| 油漆桶 | `gimpbucketfilltool.c`、`gimpdrawable-bucket-fill.c` | ✓ | 前景 / 背景色、相似色 / 選取、不透明度、門檻等判定選項;放開才填(沒有即時預覽與拖曳累加),沒有圖樣、線稿、混合模式、Ctrl 取色;羽化半徑和模糊選取 / 依顏色選取共用(GIMP 的油漆桶只給線稿填充) | S–M |
| 漸層 | `gimpgradienttool.c`、`gimpdrawable-gradient.c` | ✗ | 漸層定義(資源)、形狀(線性、徑向、圓錐…)、重複與抖色、拖曳 UI、預覽 | M |
| 鉛筆 | `gimppenciltool.c` | ✓ | 畫筆的遮罩非零即全滿(`gimp_brush_core_solidify_mask`);壓感與選項同畫筆 | S |
| 畫筆 | `gimppaintbrushtool.c`、`gimpbrushtool.c` | ◐ | 圓形筆刷、大小、串流筆劃、穩定器已有。前景色、不透明度(GIMP 的 constant 模式:同一筆不超過設定值)已有。Incremental 模式、硬度(GIMP 的產生式圓形筆刷剖面)與間距、`Lock brush to view` 也已有。筆尾橡皮擦端會切到橡皮擦(簡化版:沒有各裝置獨立的工具記憶與 `devices-share-tool`)。缺:筆刷形狀、動態(壓感)、繪圖模式、平滑選項 | M |
| 橡皮擦 | `gimperasertool.c` | ◐ | 擦除已有(`erase` 旗標)。同畫筆缺選項;「抗鋸齒擦除 / 還原為背景色」 | S |
| 噴槍 | `gimpairbrushtool.c` | ✗ | 流量與累積速率 | S–M |
| 墨水 | `gimpinktool.c` | ✗ | 依速度與傾斜改變筆寬的專用筆刷 | M |
| MyPaint 畫筆 | `gimpmybrushtool.c` | ✗ | 移植或綁定 libmypaint | L |
| 仿製 | `gimpclonetool.c`、`gimpsourcetool.c` | ✗ | 來源取樣點、對齊模式、來源圖層 | M |
| 修復 | `gimphealtool.c` | ✗ | 仿製 + 泊松式融合 | M–L |
| 透視仿製 | `gimpperspectiveclonetool.c` | ✗ | 仿製 + 透視變形 | L |
| 模糊 / 銳利化(畫) | `gimpconvolvetool.c` | ✗ | 局部卷積筆刷 | M |
| 塗抹 | `gimpsmudgetool.c` | ✗ | 筆刷內推移像素 | M |
| 加深 / 加亮 | `gimpdodgeburntool.c` | ✗ | 依色調範圍的曝光筆刷 | M |

### 濾鏡工具

| 工具 | GIMP 原始檔 | 狀態 | 缺什麼 | 規模 |
|---|---|---|---|---|
| 亮度–對比 | `gimpbrightnesscontrasttool.c` | ✗ | 濾鏡程序 + **濾鏡即時預覽**(目前只有筆劃有預覽,濾鏡是完成才提交) | M |
| 臨界值 | `gimpthresholdtool.c` | ✗ | 程序 + 直方圖 + 預覽 | M |
| 色階 | `gimplevelstool.c`、`gimpdrawable-levels.c` | ✗ | 程序 + 直方圖 + 預覽 + 通道選擇 | M |
| 曲線 | `gimpcurvestool.c` | ✗ | 程序 + 曲線編輯 UI + 直方圖 + 預覽 | M |
| 位移 | `gimpoffsettool.c`、`gimpdrawable-offset.c` | ✗ | 程序(環繞 / 填色 / 透明),不需預覽 | S |
| GEGL 工具 / 操作工具 | `gimpgegltool.c`、`gimpoperationtool.c` | ✗ | 通用「選一個濾鏡、依參數規格長出表單」。可由 `ProcedureInfo` 的參數規格自動產生,前提是有足夠多的程序 | M |
| (模糊與反相) | — | ✔ | 目前以選單式按鈕提供,不是 GIMP 的工具 | — |

## 二、跨工具的缺口(依解鎖的工具數排序)

下表的「解鎖」是看上面各表的「缺什麼」數出來的,是我的整理,不是 GIMP 的分類。

| 缺口 | 解鎖哪些工具 | 規模 | 備註 |
|---|---|---|---|
| **前景 / 背景色 + 色彩選擇 UI** | 畫筆、鉛筆、噴槍、墨水、橡皮擦(背景色)、油漆桶、漸層、文字、檢色 | S–M | 已有:色塊點擊開啟彈出框(彩度 / 明度、色相、十六進位)、X / D、檢色。缺:RGB 滑桿、顏色歷史、GIMP 式對話框;用到背景色前要先讀 GIMP 的 `Fill` 型態與背景色語意 |
| **筆刷選項**(不透明度、硬度、間距、動態、模式、筆刷形狀) | 畫筆、鉛筆、橡皮擦、噴槍、墨水、仿製、修復、塗抹、加深加亮、模糊 | M | `BrushSettings` 已有部分欄位;動態需壓感輸入(NSH 觸控 / 手寫筆事件) |
| **透視重採樣** | 透視、手把、3D 變形、透視仿製 | M | 仿射的 `Transform` 已有(`gimp-engine-mem/src/transform.rs`) |
| **浮動選取 / 貼上** | 移動選取內容、貼上、無縫仿製、拖放 | ◐ | 對應 `gimpselection.c` 的 `gimp_selection_float`、`gimplayer-floating-selection.c`。已有:浮動(附著在原圖層上方、清除選取)、錨定(`Enter` 或 `Ctrl+H`;工具沒處理 `Enter` 時才輪到錨定)、取消(`Esc`,GIMP 沒有:附著圖層與選取還原成浮動之前,附著圖層之後被改過就拒絕)、轉成圖層(`gimp-engine-mem/src/float.rs`);變形與翻轉有選取時先浮動;新的選取命令會先錨定。未對齊:錨定一律 Normal 模式、浮動圖層沒有操作限制、沒有浮動範圍的選取外框、換選圖層不會自動錨定。缺:移動工具移動選取內容、貼上 |
| **選取修改**(邊界、銳利化、儲存到通道) | 所有選取工具 | S–M | 羽化、擴張、收縮已有(屬性列的半徑 + 按鈕,半徑共用、預設 5;GIMP 是對話框且各自記憶,擴張 / 收縮預設 1;羽化固定視選取延伸到畫布外、收縮固定不延伸,同 GIMP 預設) |
| **圖層遮罩** | 快速遮罩、選取轉遮罩、所有「在遮罩上繪圖」的工具 | M | 介面有 `SetLayerMask`,未實作;遮罩是 `MaskTile` 同型資料,可重用 |
| **濾鏡即時預覽**(`GimpDrawableFilter` 式非破壞性) | 亮度對比、臨界值、色階、曲線、所有 GEGL 濾鏡 | L | 需要效果堆疊(介面有、未實作)與預覽層;與筆劃預覽是不同機制 |
| **向量路徑模型** | 路徑、形狀、智慧剪刀、描邊路徑、文字轉路徑、自由選取的可編輯版 | L | 全新的資料型別與 Undo 整合 |
| **文字圖層** | 文字工具 | L–XL | 字型、排版、重新編輯 |
| **直方圖與統計** | 色階、曲線、臨界值、自動色階 | S–M | `gimpdrawable-histogram.c` |
| **資源庫**(筆刷、圖樣、漸層、調色盤) | 畫筆、油漆桶(圖樣)、漸層 | M | GIMP 的資源有檔案格式(`.gbr`、`.pat`、`.ggr`),匯入要對齊 |

### 合成色彩空間(已處理)與剩下的差異

文件的 `BlendSpace::Linear`(新文件與 PNG 載入的預設)依 GIMP 的圖層模式表合成:合成在線性光;Multiply 在線性光混合,Screen、Overlay、Difference 在感知空間混合(`gimp-engine-mem/src/linear.rs`)。筆刷印章的顏色混合與依選取遮罩內插寫入同樣在線性光。非 Normal 模式的合成模式是 clip-to-backdrop(兩種 `BlendSpace` 都是)。`Perceptual` 保留原本直接混合編碼值的做法。

尚未對齊 GIMP:
- 高斯模糊已改在線性光預乘下運算(依 GEGL `gblur-1d.c`);核心仍是三次方框近似,不是 GEGL 的高斯。
- mip 縮圖已改在線性光平均(依 `D:\GitHub\gegl` 0.4.73 的 `gegl-algorithms.c`);GEGL 不依 alpha 加權,我們的預乘分塊依 alpha 加權。層級之間由 GPU 在 sRGB 值上做雙線性取樣,未對齊。

代價(8000×6000 基準,單次量測):冷合成 185 → 277 ms,Undo 後重合成 2.6 → 5.3 ms;前綴快取每像素 4 → 8 位元組,上限 256 → 512 MiB。

## 三、建議順序(待你決定)

這是我依「成本低、解鎖多、風險低」排的**提案**,不是已定案。

**第一批:不需要新的引擎基礎**
1. 前景 / 背景色與色彩選擇 UI(解鎖最多)。
2. 檢色、放大鏡(純 UI + 讀像素)。
3. 依顏色選取、魔術棒選項 UI(引擎已就緒)。
4. 鉛筆、橡皮擦與畫筆的選項(不透明度、硬度、間距)。
5. 移動(圖層)、翻轉。
6. 油漆桶。

**第二批:補一個引擎能力,各自解鎖一串工具**
7. 選取修改(羽化、擴張、收縮)→ 補齊矩形 / 橢圓選取選項。
8. 自由選取。
9. `Transform` + 重採樣 → 旋轉、縮放、傾斜、裁切。
10. 漸層(需要資源庫的漸層部分)。
11. 位移、臨界值、色階、曲線(需要濾鏡預覽與直方圖,可先做不需預覽的位移)。

**第三批:大塊基礎**
12. 圖層遮罩、浮動選取。
13. 文字圖層、向量路徑 → 文字、路徑、形狀、智慧剪刀。
14. 仿製、修復、塗抹、加深加亮、噴槍、墨水。

**暫不排**:無縫仿製、籠形、Warp、N 點、MyPaint、前景選取、繪畫選取(各自要移植一個大型演算法,等前面穩了再看需求)。

## 四、這份清單沒有涵蓋的

- GIMP 的**選單功能**(濾鏡選單的幾十個 GEGL 濾鏡、色彩選單的調整、圖層選單、影像選單的縮放 / 畫布大小 / 模式轉換)。很多比工具更常用,值得另外盤點。
- **檔案格式**(XCF、JPEG、WebP…)與**色彩管理**。
- 面板(圖層、通道、路徑、歷史、筆刷、圖樣、漸層、調色盤)。
- 每個工具的**選項細節**要在動工時從原始碼對齊,這份清單只標了「缺什麼」的大項。
