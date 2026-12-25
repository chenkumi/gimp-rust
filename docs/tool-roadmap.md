# 工具清單與依賴

依 GIMP 工具箱的註冊順序(`D:\GitHub\gimp-master\app\tools\gimp-tools.c` 的 `gimp_tools_init`)列出每個工具的現況、缺什麼、對應的 GIMP 原始檔。

**怎麼讀這份文件**
- 狀態:✔ 已有(可能有未對齊的選項,見備註)、◐ 部分、✗ 未做。
- 「規模」是**我的判斷**,不是量測:S = 數小時、M = 一到數天、L = 數天到一週以上、XL = 需要大塊新基礎。它假設前置能力已經存在。
- 「GIMP 原始檔」只列了檔名(來自 `ls app/tools`),**每個工具動工前仍要依 `CLAUDE.md` 的規則讀其原始碼**並與預設選項對齊;這份清單沒有讀完它們的內容。

## 一、工具

### 選取工具

| 工具 | GIMP 原始檔 | 狀態 | 缺什麼 | 規模 |
|---|---|---|---|---|
| 矩形選取 | `gimprectangleselecttool.c` | ◐ | 拖曳與選項已有:抗鋸齒、羽化(先羽化新形狀再合併,同 `gimp_channel_select_rectangle`)、圓角(`gimp_channel_select_round_rect`,半徑上限為較短邊的一半)、從中心展開(`fixed-center`)。**擴充(GIMP 沒有,預設關)**:「Lock radius to view」讓圓角半徑以螢幕像素計(同畫筆的 lock-to-view),預覽框與選取用同一個換算。固定規則(`fixed-rule-active`、`fixed-rule`:比例 / 寬 / 高 / 大小,預設關)依 `gimp_tool_rectangle_apply_fixed_rule` 套用在拖曳上、不受影像範圍限制:比例讓太短的邊朝拖曳方向長大(從中心展開時對稱),寬或高固定並以按下的點為中心,大小固定且以指標為中心(點一下就放置)。大小規則共用寬高欄位(GIMP 另存 `desired-fixed-size-*`)。放開後矩形仍可編輯(八個控制點與框內拖曳,調整時取代上一步的選取;Enter、框內點一下、換工具或文件另有變動時結束;框內點一下選取範圍則以其外框成為可調矩形)。**未對齊**:放開控制點才套用選取,拖控制點時不套固定規則。放開後可輸入 X / Y / 寬 / 高;突顯(`highlight`)與構圖參考線、自動縮小(Auto shrink)已有。拖曳中用按鍵切換從中心展開與固定比例已有 | S–M |
| 橢圓選取 | `gimpellipseselecttool.c` | ◐ | 同上(抗鋸齒、羽化、從中心展開已有;沒有圓角選項,與 GIMP 相同) | S |
| 自由選取 | `gimpfreeselecttool.c`、`gimppolygonselecttool.c`、`gimptoolpolygon.c`、`gimpchannel-select.c` | ◐ | 引擎 `SelectionShape::Polygon`(`gimp_channel_select_polygon`:封閉、even-odd、抗鋸齒選項,羽化沿用 `Feathered`)。工具:點擊加頂點、拖曳畫手繪段(每個移動事件一個點,輕微晃動的點擊不留點)、在第一點附近放開或雙擊閉合(抓取半徑 6.5 螢幕像素)、點頂點可拖曳(相鄰手繪段以相似變換跟著動,閉合後也行)、Ctrl 以 15° 為單位限制、Backspace 刪最後一段或重新打開、Esc 取消、Enter 或在閉合形狀內雙擊確定;第一次按下的修飾鍵決定運算(Shift 加、Ctrl 減)。**未對齊**:GIMP 在閉合時與每次移動頂點後即時套用選取,這裡在確定、換工具時才套用一次(換工具時未閉合的形狀也會選);沒有滑鼠移動時的待定線段與狀態列提示(工具還收不到 hover);抗鋸齒是 15 條子掃描線加水平精確覆蓋,不是 cairo 的掃描轉換器,邊緣灰階可能差 1–2 級;頂點移動的相似變換未與 `fit_segment` 逐行比對。**不需要路徑模型** | M |
| 模糊選取(魔術棒) | `gimpfuzzyselecttool.c`、`gimpregionselecttool.c` | ◐ | 十一種比較準則(Select by)已有。按住拖曳調門檻已有(預覽在顯示解析度取樣,比一個螢幕像素細的線可能在預覽漏掉;縮小時距離以螢幕像素計)。洪水填充每像素只算一次(整片同色 4000×4000 約 0.46 s)。GIMP 的種子填色(`gimp_pickable_contiguous_region_by_seed`)也是單執行緒、不可取消;GIMP 平行化的是依顏色選取,這裡同樣逐列平行 | M |
| 依顏色選取 | `gimpbycolorselecttool.c` | ◐ | 工具、選項、拖曳調門檻與比較準則已有 | — |
| 智慧剪刀 | `gimpiscissorstool.c`、`gimptilehandleriscissors.c` | ◐ | `gimp:iscissors`(I):邊緣吸附(Shift 關閉)、最短路徑、拖曳 / 插入 / 刪除(Ctrl)節點、「Interactive boundary」、兩次 Enter 選取、羽化與反鋸齒。梯度圖在儲存的 sRGB 位元組上算(偏移 128),GIMP 現行碼照字面會讓平坦區有偽梯度(未用實機 GIMP 比對);工具內 Undo / Redo 與狀態列提示已有;沒有 GIMP 的游標變化 | L |
| 前景選取 | `gimpforegroundselecttool.c`、`gimpdrawable-foreground-extract.c` | ◐ | `foreground_tool.rs`:外框、前景 / 背景 / 未知筆畫、Matting Levin(預設)與 Global、套用前的遮罩預覽;未對齊處見檔頭 | S |
| 繪畫選取 | `gimppaintselecttool.c` | ✗ | 不做:GIMP 的 Playground 實驗工具,依賴 GEGL workshop 與外部 maxflow | — |

### 路徑與形狀

| 工具 | GIMP 原始檔 | 狀態 | 缺什麼 | 規模 |
|---|---|---|---|---|
| 路徑 | `gimppathtool.c` | ◐ | 已有:路徑模型、新增 / 編輯 / 移動三種模式、控制柄、路徑轉選取、文字轉路徑與沿路徑排字。描邊路徑(Path 選單與圖層面板,含線型)已有;未對齊處見 `path_tool.rs` 檔頭 | S |
| 形狀 | `gimpshapetool.c` | ◐ | 直線、矩形、橢圓、多邊形、星形、螺旋;固定比例、從中心展開、邊數、螺旋方向;填滿(背景色)與描邊(前景色、寬 6),直接畫在作用中圖層,或建立向量圖層並保留路徑(一個復原步驟,同 GIMP)。**未對齊**:作用中圖層畫不上去時 GIMP 會改建向量圖層,這裡回報錯誤;顏色不獨立(GIMP 預設白填黑邊)、沒有圖樣、自訂虛線與虛線位移(端點、轉角、斜接上限、虛線樣式已有) | S |

### 非修改類

| 工具 | GIMP 原始檔 | 狀態 | 缺什麼 | 規模 |
|---|---|---|---|---|
| 檢色 | `gimpcolorpickertool.c`、`gimpcolortool.c` | ◐ | 取色、取樣合併、取樣平均、資訊視窗(像素值、Hex、HSV)已有。加入調色盤(Pick target: Add to palette)(含 LAB / LCh / CMYK)已有。CMYK 不套描述檔 | S |
| 放大鏡 | `gimpmagnifytool.c` | ✔ | 點擊分級縮放、拖曳框選已有;「自動調整視窗」只適用多視窗模式 | — |
| 測量 | `gimpmeasuretool.c` | ✓ | 距離、角度、第三點、資訊視窗、拉直;未對齊處見 `measure_tool.rs` 檔頭 | — |

### 變形工具

| 工具 | GIMP 原始檔 | 狀態 | 缺什麼 | 規模 |
|---|---|---|---|---|
| 移動 | `gimpmovetool.c`、`gimpeditselectiontool.c` | ◐ | 移動**圖層**已有(預設移動作用中圖層,GIMP 預設是點選指標下的圖層;`Ctrl` 45°;方向鍵以螢幕像素計,按住到放開是一步 Undo;多選的圖層一起移動)。拖曳中的預覽直接在顯示層級合成(`gimp-engine-mem/src/preview.rs`),是近似值,放開後以原解析度重算;GIMP 沒有低解析度路徑。**有選取時**移動選取內容改走共用的待定變形(見旋轉 / 縮放列,擴充,GIMP 的移動工具是立刻浮動並移動)。選項「Move: Layer / Selection」已有(`gimpmoveoptions.c` `move-type`,預設 Layer;按住 Alt 按下時暫時切成 Selection);Selection 模式只移動遮罩(`SelectionShape::Translate`,對應 `gimp_channel_translate`:整數位移、超出畫布的永久裁掉、Undo 標籤 Move Selection)。未對齊:GIMP 拖曳中即時移動外框,這裡是一個虛線矩形(選取外框)跟著指標、放開才移動遮罩;方向鍵按住到放開是一步。參考線可拖曳(見「參考線」列)。路徑(Move: Path)已有 | S |
| 對齊 | `gimpaligntool.c` | ◐ | 已有:對齊六向、分散(錨點等距與等間距)、相對於影像 / 選取 / 指定圖層、錨點、內容範圍。目標是圖層清單的多選(Ctrl / Shift),畫布點選會同步。參考物件也可以是參考線。缺:移動路徑與參考線本身、框選 | S |
| 裁切 | `gimpcroptool.c`、`gimpcropoptions.c`、`gimpimage-crop.c`、`gimptoolrectangle.c` | ◐ | **裁切框從選取範圍的外框開始**(擴充,GIMP 的工具是自己拖曳畫矩形;這裡等同「Image > Crop to Selection」的互動版,所以選取工具的羽化、圓角、固定中心與固定比例 / 大小都直接適用(固定規則在選取工具上設,框取自結果))。框有八個控制點(角與邊中點)可調整,拖曳框內是移動,框限制在影像內,邊可以交叉翻轉(同 GIMP 的矩形元件);框外(影像內)用半透明黑色蓋住,標示會被裁掉的區域(`highlight`,GIMP 預設開、不透明度 0.5)。調整框不改選取範圍;Esc 把框放回選取。Enter 或在框內點一下裁切,沒有選取時提示;Shift+C。離開工具不會自動裁切(選取一直都在)。引擎 `Command::Crop`(`gimp_image_crop`):畫布換成框,所有圖層與選取遮罩平移,遮罩裁到新畫布(選取會留著);「Delete cropped pixels」(預設關)時圖層另外裁到畫布、完全在外的刪除(鎖定的除外),Undo 標籤 Crop Image / Resize Image。裁切後視圖重新符合視窗。**畫布大小**(Image 選單,`Command::ResizeCanvas`,`gimp_image_resize` 的「圖層:無」:欄位為新寬高與舊影像原點在新畫布上的位置,「Center offset」置中,Undo 標籤 Resize Image;等同 `Crop` 不刪像素,圖層保留所有像素、不填色、不裁切;「Resize layers」的圖層範圍與填色;「Keep canvas aspect ratio」(GIMP 的寬高鎖,預設關);缺單位與解析度欄位)已有。「Allow growing」(框可超出影像,畫布隨之變大)、固定比例 / 寬 / 高 / 大小(套用在框上與拖曳控制點時)、構圖參考線(中心線、三分、五分、黃金分割、對角線)已有。「Highlight opacity」、「Selected layers only」(選取的點陣圖層縮到框的大小)與它的「Fill with」(透明 / 前景 / 背景 / 白,只在這個模式生效,同 GIMP)已有;框仍限制在影像內(GIMP 在這個模式限制在圖層)。「Number of lines」參考線與自動縮小已有(「Line spacing」在 GIMP 的矩形上什麼都不畫,不提供) | M |
| 旋轉 / 縮放 | `gimprotatetool.c`、`gimpscaletool.c`、`gimptransformgridtool.c`、`gimpdrawable-transform.c` | ◐ | 畫布上拖曳,Enter 套用、Esc 取消、切換工具套用;內插無 / 線性(預設)/ 立方;變形作用中圖層,多選時一起變形(只預覽外框;有選取時先剪成浮動選取,限單一圖層);切到工具就顯示控制點(GIMP 要先點畫布);裁切方式(Adjust / Clip / Crop to result / Crop with aspect)已有,拖曳中的預覽一律是 Adjust。旋轉軸可拖曳;角度 / 中心 / 寬高可在屬性列輸入(GIMP 是對話框,另有單位、百分比、軸心選擇器)。**擴充(GIMP 沒有)**:有選取時移動、旋轉、縮放三個工具共用一個待定框(`transform_frame.rs`),在它們之間切換不套用,移動→旋轉→縮放累積成一個矩陣,Enter 或換到其他工具才套用,一次重採樣、一步 Undo;框是矩形,在自己的軸上縮放,不會剪切。沒有選取時維持原行為(切換工具就套用)。GIMP 只有統一變形工具會合成。旋轉與縮放有 *Transform:* Layer / Selection / Path(`gimptransformoptions.c` `type`):選取只轉遮罩、路徑轉目前路徑的錨點與控制柄,框是選取外框(路徑沒有選取時用路徑外框),只預覽外框;翻轉、傾斜、透視、統一、手把與 3D 工具也有(引擎收 3×3 投影矩陣;路徑逐點變形,越過地平線時拒絕);**未對齊**:*Image* 目標,*Image* 目標沒有。縮放有「Around center」選項(GIMP `frompivot-scale`,**GIMP 預設關,這裡預設開**:對側反向移動、中心不動;輸入寬高也以中心為準);修飾鍵對齊 `gimptooltransformgrid.c`:縮放時 Shift 反轉「Keep aspect」、Ctrl 反轉「Around center」(旋轉仍是 Ctrl 反轉 15° 步進)。GIMP 的 Scale 沒有可移動的軸心,「Around center」就是它的以軸心縮放。拖曳中的預覽在顯示解析度計算,是近似值 | M |
| 統一變形 / 傾斜 / 手把變形 / 透視 | `gimpunifiedtransformtool.c`、`gimpsheartool.c`、`gimphandletransformtool.c`、`gimpperspectivetool.c` | ◐ | 四個工具(`quad_tool.rs`):移動四個點,矩陣是對應的單應變換(`gimp_transform_matrix_generic`);引擎 `Transform` 收 3×3 投影矩陣。傾斜照 `gimptoolsheargrid.c`,手把變形照 `gimptoolhandlegrid.c`(新增 / 移動 / 移除模式)。Enter 套用、Esc 重設、切換工具套用。透視與統一變形有「Constrain handles」與「Around center」(Shift / Ctrl 反轉),傾斜有 X / Y 傾斜量欄位;有選取時與移動 / 旋轉 / 縮放共用待定變形(擴充,GIMP 沒有)。**未對齊**:統一變形有「Scale around pivot」(GIMP `frompivot-scale`,預設關,Ctrl 反轉;縮放時 Shift 保持比例,邊控制點沒有等比);其他限制與以軸心開關、透視的矩陣顯示沒有;統一變形的控制點位置和 GIMP 不同;越過地平線的形狀直接拒絕(GIMP 裁切後照畫) | M |
| 3D 變形 | `gimptransform3dtool.c` | ◐ | 框內移動、框外旋轉、拖消失點(Ctrl 沿 Z 軸),數值欄位(角度、位移、視角)。限制軸(Constrain axis,Shift 切換)與旋轉順序已有。區域座標系(Local frame,Alt 切換)與軸心選擇(九個位置)已有。選取與路徑類型已有。缺:影像類型 | S |
| 翻轉 | `gimpfliptool.c` | ✓ | 翻作用中圖層,多選時整組一起翻(有選取時先剪成浮動選取,限單一圖層);沒有 path / image 類型與參考線軸 | S |
| 籠形變形 | `gimpcagetool.c` | ◐ | `cage_tool.rs`;頂點一次拖一個,閉合後不增減 | S |
| 彎曲(Warp) | `gimpwarptool.c` | ✓ | 各種行為、筆劃選項、筆劃 Undo、動畫;未對齊處見 `warp_tool.rs` 檔頭 | — |
| N 點變形 | `gimpnpointdeformationtool.c` | ◐ | `npd_tool.rs`;控制點一次拖一個 | S |

### 繪圖工具

| 工具 | GIMP 原始檔 | 狀態 | 缺什麼 | 規模 |
|---|---|---|---|---|
| 無縫仿製 | `gimpseamlessclonetool.c` | ◐ | `seamless_tool.rs`;網格改用 8 px 方格內插 | S |
| 文字 | `gimptexttool.c`、`gimptexttool-editor.c` | ◐ | 文字圖層、排版、畫布上的文字框(控制點、移動、選字、輸入法、快速樣式列)、Text to Path 與 Text along Path 已有,與 GIMP 的對照與未對齊處見 `docs/text-tool.md`。直排(四種方向)已有。缺:組字文字插進文字內 | M |
| 油漆桶 | `gimpbucketfilltool.c`、`gimpdrawable-bucket-fill.c` | ✓ | 前景 / 背景色 / 圖樣、相似色 / 選取、不透明度、門檻、繪圖模式;按下即預覽、拖曳加填、放開成一步;Ctrl 吸色。線稿填色(自動封缺口、向線下生長)已有。手動封口(Manual closure in fill layer)已有。線稿的描邊界(Stroke borders)已有,固定用鉛筆目前的設定(GIMP 可換描繪工具)。缺:修飾鍵只在按下時讀;羽化半徑和模糊選取 / 依顏色選取共用(GIMP 的油漆桶只給線稿填充) | S–M |
| 漸層 | `gimpgradienttool.c`、`gimpdrawable-gradient.c` | ◐ | 已有:內建漸層、八種形狀、重複、反向、位移、拖曳時即時預覽、兩端把手可再拖、Enter 確認(切換工具也確認)、Esc 取消。Shapeburst 三種形狀(歐氏距離;GIMP 另可選距離度量)、抖色(預設開,雜訊由座標決定)與自適應超取樣已有。畫布上的色標:線上按一下新增、拖曳移動色標與中點、拖離 30 像素移除、「Stop color from FG」設顏色。色標 / 中點可輸入位置,中點可改混合函數與著色類型,「Save gradient」存成使用者漸層 Custom(`.ggr`)。色標兩側可分別取色與設顏色類型(固定 / 前景 / 背景及其透明),Undo / Redo 先退色標編輯。固定色可取前景色或輸入十六進位(GIMP 開顏色對話框)。端點拖曳也可 Undo / Redo | M |
| 鉛筆 | `gimppenciltool.c` | ✓ | 畫筆的遮罩非零即全滿(`gimp_brush_core_solidify_mask`);壓感與選項同畫筆 | S |
| 畫筆 | `gimppaintbrushtool.c`、`gimpbrushtool.c` | ◐ | 圓形筆刷、大小、串流筆劃、穩定器已有。前景色、不透明度(GIMP 的 constant 模式:同一筆不超過設定值)已有。Incremental 模式、硬度(GIMP 的產生式圓形筆刷剖面)與間距、`Lock brush to view` 也已有。筆尾橡皮擦端會切到橡皮擦(簡化版:沒有各裝置獨立的工具記憶與 `devices-share-tool`)。筆刷遮罩改走 GIMP 的流程(`gimp-engine-mem/src/brush.rs`):生成式圓形筆刷(`gimp_brush_generated_calc`,含查表與硬度)依縮放後的半徑**重新生成**遮罩(生成式筆刷不做位圖變形);大小 = 畫面像素,縮放 = 大小 / 原生遮罩邊長(預設筆刷 `2. Hardness 050` 半徑 25,遮罩 51 px,所以 20 px 的筆刷實際直徑約 19.2 px,同 GIMP);**長寬比**(`brush-aspect-ratio` -20..20)換成比例 `|值| × 19/20 + 1`(上限 20,負值 = 轉 90°)、**角度**(正值順時針)依 `gimp_brush_generated_transform_mask`;落筆時取 `floor(座標) − 遮罩寬 / 2` 的子像素版本(5×5 個 3×3 核心,`gimp_brush_core_subsample_mask`),鉛筆用硬邊版本(`solidify_mask`:非零即全滿)。**取點**已移植 `gimp_brush_core_interpolate`(`interpolate.rs`:筆刷座標系的距離、官方間距、小於 1 像素的條紋原則與 `last_paint` 例外、`gimp_avoid_exact_integer`)。**未對齊**:預設筆刷的原生值(半徑 25、尖角 2、硬度 0.5、間距 10 %)依記憶、未對照資料檔;壓力縮放大小是這裡自己的動態(GIMP 預設壓力動態作用在不透明度),壓力以線性內插帶到每個點;沒有傾斜 / 滾輪 / 速度的座標;大筆刷(上萬像素)的遮罩是浮點全尺寸,記憶體很大。**筆刷檔(`.gbr`)**:`gimp_brush_load_brush`(版本 1 / 2,灰階與 RGBA)已有,筆刷庫是引擎的全域資源(`Engine::register_brush` / `brushes`),啟動時載入 `GIMP_RUST_BRUSHES` 或 `brushes/` 資料夾的 `.gbr`;位圖筆刷走 `gimp_brush_real_transform_mask`(mipmap + 雙線性定點數取樣 + 硬度模糊,縮放比 = 大小 / 長邊,長寬比用 `1 ± 值/20`);選筆刷時依 GIMP 的「連結」把大小、間距、硬度、長寬比、角度設成筆刷原生值(選項在 Settings 分頁)。**彩色筆刷**:RGBA 的 `.gbr`(RGB 當像素圖、alpha 當遮罩)與舊的 `.gpb`(灰階後附同尺寸圖樣)畫出來的是筆刷自己的顏色(`gimp_brush_core_color_area_with_pixmap`,像素圖與遮罩走同一個變形,一律 incremental)。**版本 3**(CinePaint 16 位浮點灰階)已讀。**`.vbr`**(`gimpbrushgenerated-load.c`,文字檔,版本 1.0 / 1.5,含形狀 circle / square / diamond 與尖角數)已讀,生成式筆刷各自帶半徑、尖角、硬度、長寬比、角度、間距,選筆刷時連結的原生值由筆刷算出。**鏡射對稱繪畫**(`gimpsymmetry-mirror.c`、`gimp_brush_core_eval_transform_symmetry`)已有:水平 / 垂直 / 中心對稱,每個印章(含取點產生的)依序複製到原位置、水平、垂直、中心的位置;筆刷隨之變形(水平 = 180° + 反射、垂直 = 反射、中心 = 180°),位圖筆刷與彩色像素圖走反射變形、生成式筆刷走 `gimp_brush_generated_get_size` 的 cos 反號;`Keep brush`(`disable-transformation`)只複製位置。軸位置是文件座標(圖層位移不影響),第一次啟用時放在畫布中央;開關在工具面板的 Settings 分頁,所有繪畫工具共用(Session 狀態,不存進文件)。軸是參考線,與其他參考線同樣用虛線畫出,工具面板有 Axis X / Axis Y 欄位(文件像素,超出影像的值依 GIMP 忽略)。**對稱未對齊**:軸現在是參考線,可用移動工具拖動(見「參考線」列),拖動時即時更新;Mandala 與 Tiling 對稱已有;對稱設定不隨 XCF 儲存。**筆刷管線(`.gih`)**(`gimpbrushpipe-load.c`、`gimpbrushpipe.c`)已有:名稱行、`筆刷數 參數`(`dim` / `rankN` / `selN`)與串接的 `.gbr`;每個動作事件依 `gimp_brush_pipe_select_brush` 選一支(incremental 從索引 1 起、angular 用移動方向 `gimp_coords_direction`、pressure、random、constant),同一事件的印章共用;縮放比與軸取自第一支筆刷;有 angular 維時原地不動不畫(`want_null_motion`)。**管線未對齊**:velocity 與 xtilt / ytilt 沒有輸入資料(速度當 0、傾斜當 0);random 用固定種子的 xorshift(GIMP 用 `g_random`,本來就不可重現);載入的是整份位元組,沒有 `.gih` 儲存。**未對齊**:彩色筆刷的像素圖超出遮罩處取邊緣像素(GIMP 不複製、沿用緩衝舊內容,差異只在遮罩為 0 的地方,不影響結果);剪貼簿筆刷與 GIMP 的資料夾 / 資源庫 UI(目前只有筆刷名稱的晶片列)。筆刷編輯器可新增與修改產生式筆刷(存 `.vbr`)。繪圖模式(畫筆、鉛筆、噴槍、仿製、油漆桶、漸層與圖層模式:Normal、Behind 與 33 種混合模式,公式照 `gimpoperationlayermode-blend.c`,`blend.rs`)已有;Dissolve、Color erase、Erase、Merge、Split 已有;舊版(legacy)模式 19 種已有。 筆刷動態(`dynamics.rs`,預設 Pressure Size:大小 = 壓力;另有 Pressure Opacity、Basic Dynamics、Velocity / Fade Tapering、Tilt Angle、Track Direction)已有;自訂動態已有(大小 / 不透明度 / 角度 × 壓力 / 速度 / 方向 / 傾斜 / 淡出,直線曲線)。硬度、長寬比、間距、流量、速率輸出與隨機輸入、5 點反應曲線已有。顏色、力道、抖動輸出與 Force、Apply jitter 選項已有;圖形曲線編輯(任意控制點與角點,引擎取 33 點)已有;缺:滾輪與旋轉輸入;速度以影像像素計。 | M |
| 橡皮擦 | `gimperasertool.c` | ◐ | 擦除、Anti erase(Alt 切換)、無 Alpha 圖層畫背景色、筆刷動態已有 | S |
| 噴槍 | `gimpairbrushtool.c` | ◐ | 已有:Flow 累積、Rate(指標停住時持續噴)、Motion only、鏡射與穩定器。流量與速率的筆刷動態:GIMP 內建的動態都沒有接這兩項;自訂動態也沒有流量與速率輸出 | S |
| 墨水 | `gimpinktool.c` | ◐ | 已有:`gimpink.c` 的筆尖(大小依壓力、速度、傾斜;圓 / 方 / 菱、長寬比、角度)、相鄰事件的凸包、8×8 次取樣、模式、鏡射(`ink.rs`)。Mandala / Tiling 對稱已有。筆尖形狀的圖形化編輯器(`gimpblobeditor.c`:拖控制點改長寬比與角度)與穩定器已有。未對齊:速度以影像像素計 | S |
| MyPaint 畫筆 | `gimpmybrushtool.c` | ◐ | `mypaint_tool.rs`:移植 libmypaint 的動態引擎;內建 6 支筆刷,其他 `.myb` 放 `%APPDATA%/gimp-rust/mypaint-brushes`。對稱繪畫已有(每個複本一支筆刷,只搬位置)。 | S |
| 仿製 | `gimpclonetool.c`、`gimpsourcetool.c` | ◐ | 已有:Ctrl+點擊設來源、四種對齊模式、合併取樣、下筆前像素取樣。圖樣來源、跨影像來源、鏡射對稱(複本取原筆的來源並鏡射)、繪圖模式已有 | S |
| 修復 | `gimphealtool.c` | ◐ | 已有:`gimpheal.c` 的 Laplace 解算,操作與選項同仿製。缺:同仿製;合併取樣的目的地不即時重新合成(見 `clone.rs` 檔頭) | S |
| 透視仿製 | `gimpperspectiveclonetool.c` | ◐ | 已有(`clone.rs`、`retouch_tool.rs`);透視框只能拖四角 | S |
| 模糊 / 銳利化(畫) | `gimpconvolvetool.c` | ◐ | 已有:`gimpconvolve.c` 的 3×3 卷積(線性光、Alpha 加權)、類型與 Rate、Ctrl 切換類型。鏡射對稱、筆刷動態已有。筆劃中途按放 Ctrl 即時切換類型(加深 / 加亮同);繪圖模式 GIMP 本身停用 | S |
| 塗抹 | `gimpsmudgetool.c` | ◐ | 已有:`gimpsmudge.c` 的累積緩衝、Rate、Flow(混入前景色)、No erasing effect、合併取樣。鏡射對稱、筆刷動態已有。漸層色(色彩動態)與彩色筆刷像素圖的上色已有(依 `gimp_smudge_motion` 的順序) | S |
| 加深 / 加亮 | `gimpdodgeburntool.c` | ◐ | 已有:三個範圍的公式、Exposure、Incremental、Ctrl 切換類型。鏡射對稱、筆刷動態已有;Ctrl 只在下筆時讀 | S |

### 濾鏡工具

| 工具 | GIMP 原始檔 | 狀態 | 缺什麼 | 規模 |
|---|---|---|---|---|
| 亮度–對比 | `gimpbrightnesscontrasttool.c` | ◐ | Colors / Filters 選單的所有有選項的濾鏡都開同一個對話框(`adjust_dialog`:滑桿加輸入框、選項與開關),每次變動即時預覽在畫布上(`preview_procedure`,交易內),Cancel 回復、Apply 提交成一步 Undo。亮度–對比可在影像上拖曳調整 | S |
| 臨界值 | `gimpthresholdtool.c` | ◐ | 同上(通道選擇、低 / 高臨界值、即時預覽)。直方圖拖曳選範圍與 Auto 已有 | S |
| 色階 | `gimplevelstool.c`、`gimpdrawable-levels.c` | ◐ | 同上(輸入 / 輸出範圍與 Gamma、即時預覽)。直方圖與輸入範圍線已有。通道(Value / 紅 / 綠 / 藍 / Alpha,每通道先過自己的設定再過 Value,同 `gimpoperationlevels.c`)已有。自動與吸管已有。直方圖下的三個把手可拖曳 | M |
| 曲線 | `gimpcurvestool.c` | ◐ | 各通道的曲線編輯、對數直方圖背景、即時預覽、從影像取值(Pick 後在影像上拖曳放開;Shift 加點、Ctrl 各通道加點)已有(`curves_dialog`) | S |
| 位移 | `gimpoffsettool.c`、`gimpdrawable-offset.c`、`gimpoperationoffset.c` | ◐ | 程序 `gimp:offset`(引擎內建,Layer 選單的 Offset 欄位 X / Y 與三個動作:Wrap around、Fill with background、Make transparent;型態值同 `GimpOffsetType` 0 / 1 / 2)。對齊 `gimp_operation_offset_get_offset`:環繞時位移對圖層寬高取模(負數補成正的),其他型態限制在 ±寬高,空出來的填背景色或透明,位移為 0 不產生步驟;整個圖層一起位移,選取只當結果的遮罩,在背景工作執行。**未對齊**:`gimp_drawable_offset` 有選取時先用選取範圍的寬高取模再交給運算子,這裡只用圖層寬高;沒有「位移 x/2、y/2」按鈕、沒有 Shift+Ctrl+O、沒有拖曳預覽的位移工具(`gimpoffsettool.c`,GIMP 3 是工具,拖曳時即時預覽) | S |
| GEGL 工具 / 操作工具 | `gimpgegltool.c`、`gimpoperationtool.c` | ◐ | 濾鏡對話框可由引擎的參數規格(`ProcedureInfo`:數值 → 滑桿、布林 → 開關,列舉名稱由前端給)自動產生(`generic_filter`),Red Eye Removal、Video Degradation、Slur 走這條路。缺:「選任一操作」的工具、參數規格裡的列舉與顏色型態 | S |
| (模糊與反相) | — | ✔ | 目前以選單式按鈕提供,不是 GIMP 的工具 | — |

## 二、跨工具的缺口(依解鎖的工具數排序)

下表的「解鎖」是看上面各表的「缺什麼」數出來的,是我的整理,不是 GIMP 的分類。

| 缺口 | 解鎖哪些工具 | 規模 | 備註 |
|---|---|---|---|
| **前景 / 背景色 + 色彩選擇 UI** | 畫筆、鉛筆、噴槍、墨水、橡皮擦(背景色)、油漆桶、漸層、文字、檢色 | S–M | 已有:右側工具面板的 Color 分頁(彩度 / 明度、色相、十六進位、Alpha、色票)、X / D、檢色。RGB 滑桿與顏色歷史已有。缺:GIMP 式對話框;用到背景色前要先讀 GIMP 的 `Fill` 型態與背景色語意 |
| **筆刷選項**(不透明度、硬度、間距、動態、模式、筆刷形狀) | 畫筆、鉛筆、橡皮擦、噴槍、墨水、仿製、修復、塗抹、加深加亮、模糊 | 大多已有(見畫筆列);動態需壓感輸入(NSH 觸控 / 手寫筆事件) | ✔ |
| **透視重採樣** | 透視、手把、3D 變形、透視仿製 | 已有:仿射與透視的 `Transform`(`gimp-engine-mem/src/transform.rs`),透視、手把、3D 變形、透視仿製都已做 | ✔ |
| **浮動選取 / 貼上** | 移動選取內容、貼上、無縫仿製、拖放 | ◐ | 對應 `gimpselection.c` 的 `gimp_selection_float`、`gimplayer-floating-selection.c`。已有:浮動(附著在原圖層上方、清除選取)、錨定(`Enter` 或 `Ctrl+H`;工具沒處理 `Enter` 時才輪到錨定)、取消(`Esc`,GIMP 沒有:附著圖層與選取還原成浮動之前,附著圖層之後被改過就拒絕)、轉成圖層(`gimp-engine-mem/src/float.rs`);變形與翻轉有選取時先浮動;新的選取命令會先錨定。貼上(剪貼簿、原地貼上、貼成新圖層 / 影像)、移動選取內容(移動工具,擴充:放開前只是待定變形)已有;錨定依浮動圖層的模式與不透明度,浮動期間不能換選圖層(同 `gimp_image_set_selected_layers`)。浮動期間的圖層操作限制照 `layers-actions.c`(「新增圖層」把浮動選取變成一般圖層),畫布上畫浮動範圍的邊界。未對齊:向下合併以外的少數操作(合併可見、平面化)仍是先錨定再做(GIMP 停用) |
| **選取修改**(邊界、銳利化、儲存到通道) | 所有選取工具 | 已有:羽化、擴張、收縮、邊界、銳利化、扭曲(Distort)、儲存到通道;半徑共用、預設 5(GIMP 是對話框且各自記憶,擴張 / 收縮預設 1);羽化固定視選取延伸到畫布外、收縮固定不延伸,同 GIMP 預設 | ✔ |
| **圖層遮罩** | 快速遮罩、選取轉遮罩、所有「在遮罩上繪圖」的工具 | ◐ | 已有(`gimp-engine-mem/src/layermask.rs`):新增、顯示、套用 / 刪除、停用、填滿 / 清除編輯、用筆刷畫在遮罩上、快速遮罩(Shift+Q)、隨 XCF 存讀。其餘見檔頭 |
| **非破壞性濾鏡**(效果堆疊,`GimpDrawableFilter`) | 所有 `effect_capable` 的濾鏡 | ◐ | 引擎:`AddEffect` / `SetEffect` / `RemoveEffect` / `MoveEffect` / `MergeEffects` 各一個復原步驟;原始像素不動,合成、攤平、匯出與合併時套用(像素或效果改變時整層重算);XCF 依 `xcf_save_effect` 存讀,名稱與參數換成 GIMP 的寫法(`xcf_filters.rs`)。2026-12-23 用本機 GIMP 3 對照:68 個濾鏡中 GIMP 收 65 個(不收自動白平衡、等化、極座標),尺寸、解析度、參考線、群組、混合模式、遮罩一致;兩邊像素的比對結果見 `filter-compare.md`。NSH:濾鏡對話框的「Merge filter」(預設關,同 GIMP)、圖層面板的濾鏡清單(顯示 / 上移 / 下移 / 重開對話框改參數 / 刪除 / 全部合併);Curves 同樣可非破壞性。加入濾鏡時的選取範圍是它的遮罩(跟著圖層翻轉、旋轉、縮放、裁切);清單每列可改混合模式(預設 Replace)與不透明度,三者都存入 XCF。群組圖層也可以掛濾鏡(套在子層合成的結果上,不能合併進像素)。與 GIMP 一致:濾鏡遮罩沒有編輯介面;沒有對話框的濾鏡直接套進像素。**未對齊**:不透明度與模式在清單設定(GIMP 在濾鏡對話框的 Blending options);群組範圍改變時濾鏡遮罩不跟著對齊 | M |
| **描邊路徑** | 路徑、形狀 | — | 已有(Stroke Path / Stroke Selection,含線型) |
| **文字圖層** | 文字工具 | — | 已有:字型、排版、重新編輯(見文字工具列) |
| **直方圖與統計** | 色階、曲線、臨界值、自動色階 | — | 已有(`gimpdrawable-histogram.c`);Colors > Histogram 對話框已有 |
| **參考線** | `gimpimage-guides.c`、`gimpguide.c`、`gimpguidetool.c`、`gimpmovetool.c`、`gimpimage-crop.c` / `-resize.c`、`gimpimage-pick-item.c`、script-fu `guides-*.scm` | ◐ | 引擎:參考線是影像狀態(水平 / 垂直、整數位置),新增 / 移動 / 移除各是一個 Undo 步驟(標籤 Add Horizontal / Vertical Guide、Move Guide、Remove Guide);裁切與畫布大小依 `gimp_image_crop` / `gimp_image_resize` 搬移,落在 `[0, 邊長]` 外的移除。app-core:`gimp_image_pick_guides` 的挑選(8 螢幕像素內,水平與垂直各取最近)、移動工具(圖層模式)先抓參考線、拖曳到影像外就移除、同時抓兩條時一個 Undo 步驟(Move / Remove Guides)、Image > Guides 的 New Guide(位置在 `[0, 邊長]` 內)/ by Percent(取整數)/ from Selection(x1、y1、x2、y2,右下為排除邊界)/ Remove all、View > Show Guides。NSH:上方與左側的尺標條拖出新參考線、Image 選單的欄位與項目、畫布上虛線顯示。**未對齊**:吸附只做「吸附到參考線」(`gimp_image_snap_point`:8 螢幕像素內,x / y 各自取最近,View > Snap to Guides 預設開;移動 / 翻轉 / 顏色選擇 / 放大鏡不吸附),另有格線與畫布邊緣吸附(見「格線」列,依序參考線、格線、畫布邊緣,距離相同先到先贏);路徑與邊界框吸附、移動 / 裁切 / 選取框 / 變形控制點的矩形吸附已有;等距吸附已有(移動圖層與選取,View > Snap to equidistance);參考線沒有游標提示;游標離開視窗不算移除(只看影像範圍);鏡射軸已是 `GuideStyle::Mirror` 的自訂參考線(啟用方向時建立、停用時移除,位置取整數、預設為邊長的一半;不進 Undo、不弄髒文件,Undo / Redo 不影響;移動工具可拖動,拖到影像外就關掉該方向與中心對稱;裁切照一般參考線搬移),拖曳中即時移動(同 GIMP,位置與對稱立刻跟著走,Esc / 取消會還原);沒有 `guides-from-rule`;XCF 存檔時存一般參考線(`PROP_GUIDES`),自訂的鏡射軸不存;影像翻轉、旋轉、縮放時參考線跟著搬移。影像與圖層縮放(Image > Scale image、Layer > Scale layer)已有;沒有以百分比或實際單位輸入。 | M |
| **格線** | `gimpgrid.c`、`gimpimage-grid.c`、`gimpcanvasgrid.c`、`gimpimage-snap.c`(`gimp_image_snap_point`)、`gimpdisplayshell.c`(`gimp_display_shell_snap_coords`) | ◐ | 引擎:`Grid`(線型、X / Y 間距、X / Y 偏移,影像像素;預設實線、10、0)是影像狀態,`SetGrid` 一個 Undo 步驟「Grid」,相同時不產生步驟,範圍同 `GimpGrid` 的屬性(間距 0 到 `GIMP_MAX_IMAGE_SIZE`、偏移正負該值)。app-core:Snap to Grid(`offset + RINT((x - offset) / spacing) * spacing`,間距 0 不吸附)與 Snap to Canvas Edges(0 與邊長),都預設關;游標在影像外超過吸附距離時兩者都不吸附;View > Show Grid(預設關)。NSH:View 與 Image 選單的項目(Image 裡填間距 / 偏移 / 線型再按 Apply grid)、畫布上畫格線(實線一條線一個四邊形)。**自動細分(我們自己的延伸,GIMP 沒有)**:格線間距的螢幕像素小於 8(`GRID_MIN_PX`)時,間距乘上整數倍率(`grid_multiplier`,2×、3×、4×…)讓格線縮小時仍看得見;吸附用的是畫面上實際畫出來的格線(同一個倍率)。繪製順序:圖層、格線、選取框 / 參考線(框蓋在格線上)。**未對齊**:只有前景色可設(四個預設色),沒有背景色與單位;五種線型畫法相同(黑白交替虛線,沒有實線 / 單雙虛線的差別),只有交叉點與點是各自的畫法;Image > Configure Grid 是選單內的欄位,不是獨立對話框;格線存進 XCF 的 `gimp-image-grid` parasite,但只存線型、間距與偏移(沒有顏色與單位);格線不受裁切影響(同 GIMP);沒有預設格線設定(`default-grid`)。 | S |
| **檔案與版面(XCF)** | `xcf-save.c`、`xcf-load.c`、`xcf-private.h`、`gimpimage.c`(`gimp_image_get_xcf_version`、`gimp_image_set_resolution` / `_set_unit`)、`gimpgrid.c`(parasite)、`gimptemplate.c`(預設 300 ppi) | ◐ | 引擎:`Resolution`(X / Y ppi,範圍 `GIMP_MIN/MAX_RESOLUTION`,預設 300)與 `Unit`(像素、英吋、毫米、點、派卡,另加公分)是影像狀態,`SetResolution` 一個 Undo 步驟「Change Image Resolution」;`Unit::from_pixels / to_pixels` 做像素與實際長度的換算。XCF(`xcf.rs`)是原生格式,寫出版本 23、讀入版本 0–27;存讀的內容與未對齊處見 `xcf.rs` 檔頭。`SaveDocument` 先寫暫存檔再改名,成功後 `saved_history` 更新(Undo 回存檔狀態仍是乾淨)。NSH:分頁:`Workspace`(app-core)持有多份文件(每份一個 `Session`),對應 GIMP 單視窗模式的 notebook;File > New / Open(XCF、PNG、JPEG、WebP、BMP、TIFF、GIF、PSD,可多選)都開新分頁並切過去,分頁列有名稱、未存檔標記(•)與關閉鈕,關閉有未存檔修改的分頁會先詢問,關最後一個分頁就結束程式;切換分頁時視口重設為「符合視窗」、分塊紋理與背景拉取工作換成新文件的(`epoch`)。File > Save / Save As / Export As(PNG、JPEG、WebP、BMP、TIFF、GIF、PSD,依副檔名;預設值照 GIMP,見 `raster_formats.rs` 檔頭);Edit > Settings 的 Layout 分頁:寬高、X / Y 解析度、單位(顯示實際尺寸),按 Apply 才套用。**未對齊**:Layout 分頁的版面設定只有 XCF 有的欄位(沒有色彩模式 / 精度切換、沒有 Scale Image / Print Size 的重新取樣);版面單位尚未用在格線與其他以像素表示的設定;New 有內建與使用者範本(範本沒有編輯 / 刪除介面);沒有自動儲存;分頁不能拖曳排序、沒有分頁位置與顯示選項(`tabs-position`、`show-tabs`)、沒有多視窗模式;切換分頁不記住各文件的視口;New 的文件視為乾淨(同 GIMP);Open / Revert 在背景執行(沒有百分比與取消);`--new` / `--open` 命令列只開第一份文件。 | M |
| **資源庫**(筆刷、圖樣、漸層、調色盤) | 畫筆、油漆桶(圖樣)、漸層 | M 使用者調色盤(新增、加顏色,存 `.gpl` 到 `%APPDATA%\gimp-rust\palettes`;內建唯讀)已有;使用者調色盤可改名、刪除,顏色可換、可刪;沒有顏色名稱與欄數的編輯。使用者漸層可由漸層工具存成 `.ggr`。 | GIMP 的資源有檔案格式(`.gbr`、`.pat`、`.ggr`),匯入要對齊 |

### 合成色彩空間(已處理)與剩下的差異

文件的 `BlendSpace::Linear`(新文件與 PNG 載入的預設)依 GIMP 的圖層模式表合成:合成在線性光;Multiply 在線性光混合,Screen、Overlay、Difference 在感知空間混合(`gimp-engine-mem/src/linear.rs`)。筆刷印章的顏色混合與依選取遮罩內插寫入同樣在線性光。非 Normal 模式的合成模式是 clip-to-backdrop(兩種 `BlendSpace` 都是)。`Perceptual` 保留原本直接混合編碼值的做法。

尚未對齊 GIMP:
- Filters 選單的 Gaussian Blur 是 `gblur-1d.c` 的移植(`gimp:gaussian-blur-fir`);另一個 `gimp:gaussian-blur`(快速模糊)在線性光預乘下運算,核心仍是三次方框近似。
- mip 縮圖已改在線性光平均(依 `D:\GitHub\gegl` 0.4.73 的 `gegl-algorithms.c`);GEGL 不依 alpha 加權,我們的預乘分塊依 alpha 加權。層級之間由 GPU 在 sRGB 值上做雙線性取樣,未對齊。

代價(8000×6000 基準,單次量測):冷合成 185 → 277 ms,Undo 後重合成 2.6 → 5.3 ms;前綴快取每像素 4 → 8 位元組,上限 256 → 512 MiB。

## 三、剩下的大項

大型工具(無縫仿製、籠形、N 點、MyPaint、前景選取、透視仿製)都已完成;繪畫選取不做。之後的項目見 `execution-plan.md`。

## 四、這份清單沒有涵蓋的

- GIMP 的**選單功能**:見 `menu-inventory.md`。
- **檔案格式**(XCF、PNG、JPEG、WebP、BMP、TIFF、GIF、PSD;各格式未做的部分見各 `*_format.rs` 檔頭與 `execution-plan.md` 第十輪)與**色彩管理**。
- 面板:見 `menu-inventory.md` 的〈面板盤點〉。
- 每個工具的**選項細節**要在動工時從原始碼對齊,這份清單只標了「缺什麼」的大項。
