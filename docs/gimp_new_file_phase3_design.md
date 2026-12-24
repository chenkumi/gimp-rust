# 檔案 › 新增 階段 3 設計:引擎的色彩能力

> **現況(2026-12-25)**:本文的設計已實作(灰階、高位元精度、非線性浮點、色彩描述檔、軟校樣)。內文各段的「未做」是寫作當時的記錄,之後有補上的。

接續 `docs/gimp_new_file_plan.md`。階段 3 要讓新增影像對話方塊的「色彩空間、精準度、Gamma、色彩描述檔、軟校樣」
這些欄位背後真的有東西。**這份文件只做設計,沒有動程式碼**;每一項動手前,仍要先讀文末列的 GIMP 原始碼並逐項對齊
(專案規則)。

## 1. GIMP 的規則(摘要,已查證處標出處)

- 影像有三個彼此獨立的屬性:**基底型別**(RGB、灰階、索引)、**精度**(位元深度 × 傳遞曲線 TRC),以及色彩描述檔。
  精度是 `GimpPrecision`:`U8 / U16 / U32 / HALF / FLOAT`,各有 `LINEAR`、`NON_LINEAR`,8 位元另有 `PERCEPTUAL`
  (`libgimpbase/gimpbaseenums.h:904-906`)。新增對話方塊的「精準度」是位元深度與「是否浮點」,「Gamma」是 TRC。
- **TRC 決定像素值怎麼存**:線性精度存的是線性光的值,非線性存的是編碼後的值。這跟「合成在哪個空間算」是兩回事。
- XCF 檔頭寫基底型別與精度(`xcf-save.c:351-358`,版本 4 以上有精度欄位);色彩描述檔存在 `icc-profile` parasite,軟校樣
  描述檔在 `simulation-icc-profile`(`app/core/gimpimage-color-profile.h:24-25`);註言是 `gimp-comment` parasite。
- GIMP 預設新影像:RGB、8 位元、**非線性**(`gimptemplate.c:215` 的 `trc` 預設 `NON_LINEAR`)。

## 2. 引擎現況

| 項目 | 現況 |
|---|---|
| 圖層儲存 | `Layer.tiles: HashMap<TileCoord, Arc<[u8]>>`,每像素 4 位元組(RGBA8,非預乘,sRGB 編碼值);沒寫過的分塊不存在 |
| 文件屬性 | `State.format: PixelFormat`、`color_space`、`blend_space` 已存在,但 `format` 一律 `RGBA8`,沒有任何程式讀它做事 |
| 合成 | 累加器是預乘線性 RGBA16(`composite.rs`、`linear.rs`),輸出 BGRA8、預乘、sRGB 編碼(顯示用);`BlendSpace` 只決定合成在線性光還是編碼值上算 |
| 像素路徑 | `gimp-engine-mem` 約 1 萬行;處理 4 位元組像素的地方約 140 處(筆刷 `apply.rs`/`brush.rs`、合成、填色、選取、變形、翻轉、裁切、浮動選取、預覽、程序 `procs.rs`、XCF) |
| XCF 讀 | 版本 0–27、RGB 與灰階(含 alpha)8 位元;線性 8 位元會轉成 sRGB 編碼;其他精度明確拒絕 |
| XCF 寫 | 固定版本 23、RGB、`U8_NON_LINEAR`(寫 150) |
| 色彩管理 | 只有 `Engine::register_icc_profile` 的介面,切片沒有實作;沒有色彩轉換函式庫 |

## 3. 三項工作

### 3a. 灰階

> **已完成**(未 commit):`PixelFormat::GRAY_A8`、顏色入口 `apply::color_u8_in`(筆刷、填色、新文件背景、程序的顏色參數)、XCF 灰階寫讀、PNG 灰階加 alpha 匯出、新增對話方塊的「Color space」(進階選項)。
> 未對齊 GIMP 處:亮度公式(babl 不在本機,用 sRGB 原色係數在線性光算)、匯入的彩色 PNG/XCF 不會被轉成灰階(只有開啟灰階檔得到灰階文件)。

**做法(建議)**:儲存維持 RGBA8,但文件標成灰階、並保證 R = G = B。理由:改動面小,而且灰階圖層的所有像素運算
(混合、變形內插)對 R=G=B 的輸入本來就會得到 R=G=B 的輸出。需要處理的只有**顏色的入口**:

- 筆刷、鉛筆、填色、油漆桶、背景圖層填入用的顏色:轉成灰階(亮度)再用。
- 匯入的 PNG、開啟的 XCF、貼上或匯入的圖層:轉成灰階。
- 前景/背景色選擇器仍是 RGB(GIMP 也是,轉換發生在使用時)。

**XCF**:基底型別寫灰階,圖層像素寫 1 通道(+ alpha);讀的一側已有。

**與 GIMP 的差異(要寫進註解與文件)**:GIMP 灰階影像真的只存 1 通道,我們存 4 通道,記憶體多 2 倍;
對外的行為(像素值、存檔格式)一致。灰階的亮度公式與是否在線性光上轉換,動手前讀
`gimp_image_convert_type`、`app/core/gimpimage-convert-grayscale.c` 確認。

**改動**:`State` 加基底型別;顏色入口約 5 處;XCF 灰階寫出;對話方塊加「色彩空間:RGB / 灰階」。
**測試**:灰階文件畫出來的像素 R=G=B 且等於亮度;存檔再開啟相同;匯入彩色圖被轉成灰階。
**預估**:小到中。

### 3b. 精準度(位元深度)與 Gamma

這是真正的儲存格式變更,也是三項裡最大的。

**做法(建議)**:把圖層分塊改成「帶型別的分塊」:

```text
Tiles { U8(HashMap<TileCoord, Arc<[u8]>>), U16(HashMap<TileCoord, Arc<[u16]>>) /* 之後再加 F32 */ }
```

處理像素的程式依性質分兩類:

1. **只搬移、不計算**(翻轉、裁切、浮動選取搬移、平移):改成以「每像素位元組數」運算,與型別無關,改動小。
2. **要計算顏色**(筆刷印章、合成、填色、油漆桶、取色、預覽縮圖):對像素型別做泛型(`Sample` trait:
   轉成 / 轉自 f32),熱路徑靠單型化(monomorphization)維持 8 位元的速度。**動手前先量 `live_stroke` 基準**,改完比對,
   8 位元不能變慢。

合成的累加器已經是 RGBA16,16 位元圖層可以直接餵進去,不必先壓成 8 位元(反而比現在更準)。

**分三步,每步都可獨立交付**:

1. **抽象加 U16 非線性**:分塊型別化、16 位元筆刷與合成、XCF 讀寫 16 位元(讀的一側現在會拒絕)、PNG 16 位元匯入匯出。
   對話方塊加「精準度:8 位元整數 / 16 位元整數」。
2. **TRC(線性精度)**:圖層帶 TRC 標記。合成時線性圖層不必先把編碼值轉成線性;顏色入口與顯示輸出依 TRC 轉換;
   XCF 寫對應的精度編號。對話方塊加「Gamma」。**這一步解掉先前「Gamma 對不上 `BlendSpace`」的問題**。
3. **浮點**(HALF、FLOAT):再加 `F32` 分塊;GIMP 的浮點預設是線性。對話方塊補上 16/32 位元浮點。

**與 GIMP 的差異**:`U32` 整數我們不做(GIMP 也標為特殊用途),新增對話方塊只列 8/16 位元整數與 16/32 位元浮點。
記憶體估計用每像素實際位元組數(8 位元 4、16 位元 8、32 位元浮點 16)。

**風險**:改動面最大(約 140 處);8 位元熱路徑效能;XCF 版本與精度編號要對齊 `xcf-save.c`/`xcf-load.c`
(讀的一側 `xcf.rs` 的 `precision()` 已有對照可延伸)。
**測試**:每個精度各做「畫、合成、存檔再開啟、匯出」往返;8 位元的既有測試全部不變地通過;基準不退步。
**預估**:大(第 1 步佔大半)。

#### 3b 第 1 步的實作決定與盤點(2026-12)

**儲存**:不做 `enum TileData`(約 100 處直接把分塊當 `&[u8]`,全部要動)。`TileData` 維持 `Arc<[u8]>`,16 位元圖層每像素存 8 位元組
(RGBA 各 `u16`,小端,用 `from_le_bytes` 解碼,沒有對齊問題)。**儲存每像素位元組數 ≠ `PixelFormat::bytes_per_pixel()`**
(灰階文件存 RGBA,所以是 4 或 8),引擎自己算。`Layer` 要帶這個值,`zero_tile`、`tile_for_write` 依它配置。

**型別不變的代價**:編譯器不會指出漏改的地方,所以每一處硬寫 4 位元組的程式都要靠盤點。`gimp-engine-mem/src` 內含
`* 4` / `[u8; 4]` / `chunks_exact(4)` / `u8` 的行數:`composite.rs` 62、`selection.rs` 51、`linear.rs` 31、`xcf.rs` 30、
`brush.rs` 28、`apply.rs` 28、`lib.rs` 27、`procs.rs` 22、`transform.rs` 19、`float.rs` 14、`flip.rs` 13、`preview.rs` 11、
`bucket.rs` 7、`state.rs` 6、`crop.rs` 5、`png_format.rs` 4。分兩類:

- 搬移類(`flip`、`crop`、`float`、`transform` 的搬移、`state`):把 4 換成圖層的每像素位元組數。
- 計算類(`composite`/`linear`、`brush`、`apply`、`bucket`、`selection` 的顏色選取、`procs` 模糊、`preview` 縮圖):依精度分支。

**順序(每一段都要 8 位元測試全過、`gimp-cli bench` 不退步)**:
1. 儲存位元組數的接線(`Layer`、`zero_tile`、`tile_for_write`)與入口防護——**未支援的運算對 16 位元文件回錯誤,不 panic**。
2. 16 位元的填色、合成(累加器本來就是 RGBA16)、`flatten`、PNG 16 位元匯入匯出。
3. 16 位元筆刷。
4. XCF 16 位元讀寫(精度編號 U16 non-linear = 250,對照 `xcf-save.c`)。
5. 搬移類運算,再來是變形、模糊、油漆桶、選取。
6. 全部可用後,新增對話方塊才加「精準度」欄位。

**基準(8 位元,改動前)**:冷合成 8000×6000 約 301 ms、整層模糊 r=8 約 1726 ms、暖快取 0.04 ms。

**進度(第 1、2 段完成)**:`Layer.bpp`(`storage_bpp`)、`zero_tile(bpp)`;`NewDocument` 接受 `RGBA16`(僅線性光合成,浮點仍拒絕);
16 位元的填色(含選取遮罩 `blend_tile16`)、合成(`linear::normal_row16`/`mode_row16`,來源 16 位元、累加器本來就是 RGBA16)、
`flatten`(取線性累加器直出 RGBA16,`to_rgba16`)、PNG 16 位元匯入匯出(大端)。`apply()` 入口的 `supports_16_bit` 白名單:
不在名單內的命令對 16 位元文件回 `this operation does not support 16-bit images yet`;XCF 存檔對 16 位元回錯誤。
檢色(`read_layer`)與圖層縮圖(`layer_preview`)對 16 位元文件回的是降成 8 位元的視圖。
**進度(第 3–6 段完成,3b 第 1 步結束)**:16 位元的筆刷、XCF 讀寫(版本 12 以上每個分量大端;精度 200/250/275 與 v4 的 1
可讀,寫出 250)、翻轉、裁切與調整畫布、浮動選取(`paste16`)、油漆桶與魔術棒(在 8 位元視圖 `flatten8` 上比較顏色)、程序(反相、位移、
模糊)與 `ImageAccess`(16 位元文件回 `RGBA16`)、變形。新增影像對話方塊進階選項加「Precision」(8-bit / 16-bit integer,記憶體估計依
每像素 4 或 8 位元組)。**尚未支援**:圖層遮罩與效果堆疊(引擎的 8 位元切片本來就沒有實作)、16 位元文件的即時變形預覽
(`preview_transform` 靜默略過,提交時才看到結果)、XCF 讀入 16 位元文件含感知混合空間(回錯誤)。

**已知限制(16 位元精度)**:合成的累加器是線性 RGBA16,所以 16 位元來源經過它後,暗部的編碼值**不是無損**(sRGB 16 位元 →
線性 16 位元 → sRGB 16 位元,最大差 6 碼 = 0.009%,約 8 位元一階的 3%;`linear.rs` 的測試鎖住這個數字)。`flatten`、匯出與
單圖層的結果都受影響;只搬移像素的運算(翻轉、裁切、浮動)與 XCF/PNG 讀寫本身是無損的(它們比的是同一條合成路徑的結果)。
要完全無損需要把累加器換成浮點(`F32`),留給 3b 第 3 步。魔術棒與油漆桶在 8 位元視圖上比較顏色(`flatten8`)。
未對齊:合成 16 位元來源時,模式混合的感知空間項用 `encf` 表(索引精度 16 位元),與 GIMP 的浮點運算在最後一位可能差 1。

**進度(3b 第 2 步 TRC 完成)**:`ColorSpace::LINEAR_SRGB` 的文件**真的以線性值儲存**(8 位元與 16 位元皆然;使用者決定,不採「旗標 + 存讀檔轉換」)。
`linear::Light { Off, Srgb, Raw }` 取代原本的 `linear_light: bool`,由 `State::light()` 給出(混合空間 × 傳遞函數);`Raw` 的解碼與編碼表是恆等,
其餘路徑共用。顯示分塊、`flatten`、PNG 匯出、檢色(`px8` 與 `read_layer`、`layer_preview`)永遠是 sRGB 編碼;顏色入口(`color_px`、筆刷像素圖)
把 sRGB 顏色轉成儲存值;感知混合模式的來源值對 `Raw` 先編碼。XCF 精度 100/200 原樣寫出與讀回(不再轉換),150/250 為非線性。
`ImageAccess::layer_color_space` 告訴程序圖層的編碼(內建模糊靠它選表)。線性儲存只配線性光合成(`NewDocument` 與 XCF 讀入都檢查)。
**已知限制**:8 位元線性精度的暗部有色帶(和 GIMP 一樣,線性值只有 256 階);魔術棒、油漆桶在 sRGB 視圖上比較顏色。
Gamma 欄位在對話方塊進階選項(Perceptual (sRGB) / Linear light)。

**更早已做**:`NewDocument` 指定非 8 位元精度時回 `NotAllowed`(原本會默默用 8 位元儲存卻回報 16 位元)。

#### 3b 第 3 步:浮點(進行中)

**範圍決定**:先做 **32 位元浮點(`F32`)、只配線性傳遞函數與線性光合成**(GIMP 的浮點預設);非線性浮點與半精度(`F16`,GIMP 的
`HALF_*`)回 `NotAllowed`,之後再做。儲存是線性、非預乘的 RGBA f32(小端,每像素 16 位元組,`storage_bpp` = 16)。

**第 1 段(完成)**:`fcomp.rs` 的 **f32 累加器**(線性、預乘,不截斷,可超過 1.0)取代 16 位元累加器,沒有 6 碼的量化誤差(測試:
白 50% 疊黑 = 0.5 精確);`flatten` 回 `RGBA_F32`(線性、非預乘);顯示分塊、`px8`(檢色、魔術棒的視圖)降成 sRGB 8 位元。
填色(含選取遮罩 `blend_tile_f32`)、XCF 精度 600(版本 12 以上每個分量大端 f32;讀寫都做)、PNG 匯出(sRGB 編碼 16 位元,超出 0..1 截斷)。
`apply()` 的 `supports_float` 白名單:圖層增刪/複製/移動/屬性、填色、參考線、格線、解析度、選取;其餘命令回
`this operation does not support floating point images yet`。**未對齊**:Screen / Difference / Overlay 的 sRGB 編碼對 0..1 之外的值截斷(GIMP 的 babl 不截斷);
HDR 值只能經 XCF 或程序寫入(顏色選擇器的顏色在 0..1)。
**第 2 段(完成)**:`supports_float` 擴及全部運算:筆刷(線性 f32,同一套算式)、翻轉、裁切、調整畫布、浮動選取(`paste_f32`)、
油漆桶與魔術棒(在 `px8` 的 8 位元 sRGB 視圖上比較顏色,同 16 位元)、程序(反相用線性值 `1 − v`;位移逐位元搬移;模糊在 f32 上算,不量化不截斷)、
`ImageAccess`(`RGBA_F32`)、變形(取樣結果不截斷,三次內插的過衝保留)。新增影像對話方塊的 Precision 加「32-bit floating point」,
選了浮點 Gamma 固定為線性。**仍未做**:半精度浮點(`F16`)、非線性浮點(`FLOAT_NON_LINEAR`)、浮點文件的即時變形預覽(同 16 位元,提交時才看到)、
圖層遮罩與效果堆疊(引擎的 8 位元切片本來就沒有)。

**第 3 段(完成):半精度浮點 `F16`**。同樣只配線性傳遞函數與線性光合成。**未對齊(取捨)**:F16 文件在記憶體裡**以 f32 儲存**(與 F32 共用全部程式路徑,
`storage_bpp` = 16,不省記憶體),數值只在**輸入**(顏色入口 `color_px`)與**讀寫檔**(XCF 精度 500,每分量 2 位元組大端)時量化到半精度;
編輯運算(合成、模糊、變形)的中間結果不量化,存檔時才四捨五入到最接近的偶數(`fcomp::f32_to_half`,測試鎖住已知位元樣式與全部 65536 個半精度值的往返)。
所以 F16 文件存檔後再開啟,與記憶體裡的內容最多差半精度的一個單位;若要嚴格的半精度運算,得為 `bpp == 8` 的浮點另開一條路徑(要與 16 位元整數區分,
目前程式以 `bpp` 分派)。`flatten` 對 F16 也回 `RGBA_F32`。新增影像對話方塊加「16-bit floating point」(記憶體估計用 16 位元組,對應實際儲存)。

**32 位元整數與 64 位元浮點(完成)**:`Precision::U32` / `F64`,同 F16 的做法——記憶體裡以 f32 儲存(`PixelFormat::is_float`),只在讀寫 XCF(精度 300 / 350、700 / 750)時換成檔案的型別。**未對齊**:超過 f32 有效位數(24 位元)的部分不保留;32 位元整數的值只在寫檔時截到 0..1。

### 3c. 色彩描述檔與軟校樣

沒有色彩轉換函式庫就沒有真正的色彩管理。**可以先做的子集**(不引入新依賴):

- 內建 sRGB / 灰階描述檔:文件帶一個描述檔標記,存檔時把描述檔位元組寫進 `icc-profile` parasite,開啟時讀回。
- 讀取並保留未知描述檔(不轉換、原樣寫回),避免開檔再存檔就丟失。

**真正支援**(指定任意 ICC、軟校樣、顯色對應目標、黑點補償)要引入轉換函式庫(候選:純 Rust 的 `moxcms`、
C 函式庫 `lcms2` 的綁定,**未評估,需先確認授權、建置需求與效能**)。需要做的事:

- 顏色入口(筆刷顏色、匯入的圖)從文件描述檔轉進工作空間,輸出(顯示、匯出)轉出去。
- 軟校樣是**顯示層的轉換**:合成後、輸出前,經「模擬描述檔」(含顯色對應目標與黑點補償)轉一次;不改文件像素,
  在 View 加開關(GIMP 的 View › Color Management)。
- 描述檔檔案選擇走系統檔案對話方塊。

**預估**:子集中;完整版大,且依賴 3b(描述檔轉換對 16 位元以上才有意義)。**建議最後做**。

**進度(3c 子集完成)**:`DocumentInfo.icc_profile`(`State.icc_profile`,`Arc<Vec<u8>>`)。XCF 讀寫 `icc-profile` parasite(旗標 PERSISTENT | UNDOABLE = 3,
依 `gimpimage-color-profile.c`),PNG 讀寫 iCCP,開檔再存檔原樣保留;`None` = 內建 sRGB(灰階文件為內建灰階),存檔不寫描述檔
(GIMP 對內建描述檔同樣不寫 parasite,所以不必產生 sRGB 描述檔的位元組)。**未對齊**:描述檔只保留,像素不轉換、也不影響顯示;
不認得描述檔內容(沒有解析名稱、色域或 TRC),所以描述檔與 `ColorSpace` 欄位可能互相矛盾;`simulation-icc-profile` 等 parasite 仍不保留。
對話方塊與選單目前沒有指派描述檔的入口,要等完整版。

### 3c 函式庫評估(2026-12)

只讀了 README 與 crates 頁面,**沒有實際建置或跑過**;沒查到的標「未確認」,動手前要補。

| | `moxcms` | `lcms2`(Little CMS 的 Rust 綁定) |
|---|---|---|
| 實作 | 純 Rust,不需要 C 工具鏈(README:「in pure Rust」;其 Cargo.toml 的依賴**未確認**) | 包 C 函式庫 Little CMS 2;`lcms2-sys` 預設找系統的函式庫,找不到或開 `static` 就從內附原始碼用 C 編譯(內附 2.15) |
| 授權 | BSD-3-Clause 或 Apache-2.0(二選一) | `lcms2` 綁定是 MIT;Little CMS 本身也是 MIT(此點我是憑知識,搜尋結果沒直接確認) |
| 與本專案授權相容 | 相容(本專案是 GPL-3.0-or-later,可以收進寬鬆授權的依賴) | 相容 |
| 轉換 | RGB↔RGB、RGB↔灰階、CMYK、Lab,最多 16 色墨(README) | 完整,業界標準 |
| 渲染意圖、黑點補償 | **README 未提到,未確認** | 有(Little CMS 的核心功能;Rust 綁定的對應 API 搜尋結果沒涵蓋,**未確認**) |
| 軟校樣(用模擬描述檔做 proofing transform) | **README 未提到,未確認** | Little CMS 有 proofing transform;Rust 綁定是否完整暴露,**未確認** |
| 16 位元整數、f32 | README 只展示 8 位元範例,**未確認** | 支援 |
| 建置成本 | 低(沒有 C) | 需要 C 編譯器(專案已經為 QuickJS 綁定裝了 LLVM/libclang,所以環境上不是新負擔) |
| 執行緒 | 未確認 | `Transform` 預設不是 `Sync`(內部有快取),要設 `NO_CACHE` 才能跨執行緒;我們的渲染在背景執行緒,要注意 |
| 成熟度 | 較新;作者自家基準顯示比 lcms2 快,但數字是自述的 | 成熟,GIMP 自己用的也是 Little CMS |

**初步建議**:GIMP 本身用 Little CMS,而軟校樣、顯色對應目標、黑點補償正是 Little CMS 的強項,要與 GIMP 行為對齊,
`lcms2` 的風險較低;`moxcms` 的優勢是不用 C 工具鏈,但它對 proofing 與黑點補償的支援我沒查到。
**下一步要做的評估**(在做 3c 之前,不需要現在做):在一個小測試專案裡,兩個函式庫各自做一次「sRGB → 某 CMYK 描述檔,
perceptual、有黑點補償」與「軟校樣」,確認 API 有沒有、結果跟 GIMP 的差多少。階段 3c 之前不引入任何依賴。

#### `lcms2` 實測(2026-12,`lcms2` 6.3.0 / `lcms2-sys` 4.2.0,在拋棄式小專案裡跑,沒有加進本專案)

**建置**:`cargo build` 直接成功,C 部分用既有的 LLVM/libclang 環境編譯(內附原始碼),約 10 秒;`lcms2` 與 `lcms2-sys` 都是 MIT。

| 項目 | 結果 |
|---|---|
| 描述檔 | `new_srgb`、`new_rgb`(自訂原色 + 曲線)、`new_gray`、`new_icc(bytes)`、`icc()` 序列化(內建 sRGB 588 位元組)、讀檔(系統的 CMYK `RSWOP.icm` 218 KB)都正常;壞的位元組回錯誤不 panic |
| 像素格式 | `RGBA_8`、`RGBA_16`、`RGBA_FLT`(f32)、`GRAYA_8`、`CMYK_8` 可用;超出 0..1 的 f32(HDR)轉換後保留(`2.0 → 1.52`),不截斷 |
| 渲染意圖 | 四種都能建;用 CMYK 描述檔實測,四種的結果各不相同(感知、相對、飽和度、絕對);**只有 LUT 型描述檔有差別**,矩陣加曲線型(sRGB、AdobeRGB 類)四種意圖結果相同 |
| 黑點補償 | `Flags::BLACKPOINT_COMPENSATION` 有效(相對比色:`[20,20,20]` 的校樣 33 → 44);感知意圖本來就隱含補償,絕對比色不受影響,與 Little CMS 文件一致 |
| 軟校樣 | `Transform::new_proofing(輸入, 輸出, 模擬裝置, 意圖, 模擬意圖, SOFT_PROOFING)` 有效:sRGB 純綠經 SWOP 校樣 `[0,255,0]` → `[104,177,62]`;`GAMUT_CHECK` 把超出色域的像素換成警告色(預設灰 127)。**矩陣型模擬描述檔不會把色域外的值拉進來**(中間值不截斷),實際校樣要 LUT 型(印表機、CMYK)描述檔 |
| alpha | **轉換預設丟掉 alpha**(不在原地、輸出緩衝區的 alpha 保持原值);要加 `Flags::COPY_ALPHA` 才會複製。灰階 → RGBA 同理。我們的圖是非預乘 alpha,所以轉換前後 alpha 不必動,只要帶 `COPY_ALPHA` |
| 執行緒 | **全域 context 的 `Transform` 不是 `Sync`**。要共用得用 `ThreadContext`(各描述檔也要用 `*_context` 建)加 `Flags::NO_CACHE`;實測 12 個執行緒共用一個 `Transform`,結果與單執行緒逐位元相同 |
| 速度(矩陣型,sRGB → 窄色域) | 8000×6000 RGBA8:單執行緒 **0.80 s**(約 17 ns/像素),12 執行緒 **0.14 s**。顯示分塊 512² 約 4 ms,可在背景執行緒做。**RGBA f32 慢得多**:1200 萬像素 3.9 s(約 320 ns/像素,512² 分塊約 85 ms);浮點文件的顯示轉換應先降成 16 位元再轉 |
| 半精度 | 沒有現成的 `HALF` 像素格式常數;我們的 F16 本來以 f32 儲存,走 `RGBA_FLT` 即可 |

**結論**:`lcms2` 滿足 3c 完整版需要的全部能力(任意 ICC、四種意圖、黑點補償、軟校樣、色域警告、8/16/f32、灰階與 CMYK),採用。要注意的設計約束:
1. 執行緒:每個文件(或顯示管線)持有一個 `ThreadContext` 與以它建立的描述檔、`NO_CACHE` 的 `Transform`,才能讓背景渲染執行緒共用。
2. `COPY_ALPHA` 一律要帶。
3. 轉換發生在**顯示輸出**(文件空間 → 螢幕描述檔,必要時先過軟校樣)與**匯入/匯出**(檔案描述檔 ↔ 文件描述檔);文件內部的像素不因為換描述檔而轉換(那是「指派」與「轉換」兩個動作,GIMP 的 Image › Color Management 兩者都有)。
4. 浮點的顯示轉換先降成 16 位元再轉;顯示器描述檔的取得(Windows 的 `GetICMProfile`)另外處理。
5. 風險:C 相依(已有 LLVM 環境,不是新負擔)、`ThreadContext` 的生命週期要跟 `Transform` 綁在一起。

#### 3c 完整版第一段:引擎端的描述檔指派與轉換(完成)

`gimp-engine-mem` 加了 `lcms2` 依賴(`colormgmt.rs`)。新命令(`gimp-engine` 的 `Command`):
`AssignProfile { doc, profile: Option<Vec<u8>> }`(只換描述檔、像素不動;`None` = 內建 sRGB,標籤「Assign color profile」/「Discard color profile」)與
`ConvertProfile { doc, profile, intent: RenderingIntent, black_point_compensation }`(像素轉到目標描述檔,標籤「Color profile conversion」;來源與目標相同時
不建立歷史步驟,同 GIMP)。`RenderingIntent` 預設相對比色、黑點補償預設開(對齊 `gimpdialogconfig.c` 的 `image-convert-profile-intent` / `-black-point-compensation`)。
轉換在 `ThreadContext` 內以 `NO_CACHE` 的 `Transform` 平行處理分塊,一律帶 `COPY_ALPHA`;兩個命令都可 Undo,XCF/PNG 沿用上一步的描述檔保留。
**16 位元轉換不用 Little CMS 的最佳化**(`NO_OPTIMIZE`):定點數矩陣對很寬的色域實測差約 1%(2×10^-2 以上),會抵消 16 位元的意義,代價是較慢。
**線性與浮點文件(後續完成)**:線性傳輸函數的文件(含 F16 / F32)把來源與目標描述檔換成線性版本(原色取自矩陣型描述檔的三個原色標籤、白點 D50、曲線為直線)再轉,
F32 用 `RGBA_FLT`(約 320 ns/像素,背景工作內可接受),F16 轉完再量化回半精度;LUT 型的 RGB 描述檔取不出原色,對線性 / 浮點文件回 `NotAllowed`(錯誤訊息含「LUT based」,文件不變,`AssignProfile` 不受影響;
測試 `tests/profile.rs` 手工組了一個 33 格 lut16 的 sRGB 描述檔驗證,它對 8 位元感知文件的轉換正常)。
**灰階文件(後續完成)**:只收灰階描述檔、RGB 文件只收 RGB 描述檔;非線性的 8 / 16 位元灰階經 lcms 的 GRAY_8 / GRAY_16 轉(以 R 通道為灰階值、alpha 不動),
線性與浮點的灰階只換描述檔(亮度為線性,灰階描述檔之間只差曲線)。顯示:非線性灰階文件經灰階描述檔轉成 RGB;線性灰階文件當作內建灰階、不轉。
**未對齊 / 未做**:不看選取、有浮動選取要先錨定;描述檔只驗證「是 RGB 的 ICC」;**顯示仍當作 sRGB**
(轉到非 sRGB 的描述檔後畫面顏色與實際不符,第二段做顯示轉換);轉換在 `execute` 內同步執行,UI 要走 `submit`(背景)才不會卡畫面;
沒有進度回報與取消。第二段:顯示轉換與軟校樣、View 選單開關、UI 的 Image › Color Management 對話方塊(指派 / 轉換)、`ConvertProfile` 的線性 / 浮點支援。

#### 3c 完整版第二段:顯示轉換與軟校樣(引擎完成,選單 UI 未做)

新命令 `SetDisplayColor { doc, display: DisplayColor }`:螢幕描述檔(`None` = sRGB)、顯示的顯色對應目標(預設相對比色)與黑點補償(預設開)、
可選的軟校樣 `SoftProof { profile, intent, gamut_check }`。**不進 Undo、不算修改**,設定存在文件槽、不在文件狀態裡;設定一變,顯示分塊快取整個作廢並發 `PixelsChanged`。
轉換在 `render_tiles` 的最後一步,只轉這次要回傳的分塊(`unchanged` 不轉),路徑是「文件描述檔(沒有就是 sRGB)→(軟校樣)→ 螢幕描述檔」,三者都沒有時完全不轉。
`flatten` 與匯出不受影響。`AssignProfile` / `ConvertProfile` 現在也會讓顯示分塊失效。軟校樣用 Little CMS 的 proofing transform + `SOFT_PROOFING`,色域警告加 `GAMUT_CHECK`
(警告色是 Little CMS 預設的灰)。**實測**:軟校樣只有 LUT 型描述檔(CMYK 等)才有效果,矩陣型描述檔的校樣與沒校樣相同;測試用 Windows 內建的 RSWOP.icm(找不到就略過)。
app-core 有 `Intent::SetDisplayColor` 與 `Intent::AssignProfile`。
**未對齊 / 未做**:向作業系統取螢幕描述檔(`display-profile-from-gdk`);自訂色域警告色;灰階文件不經轉換;顯示轉換以 8 位元進行(F16/F32 先量化成 8 位元);
`Intent::ConvertProfile` 走 `start_task`(背景、標籤「Converting color profile」),轉換回報進度(每 16 個分塊一次)並可取消(全部轉完才寫回,取消時文件原封不動);**NSH 選單(已加,未經人工操作驗證)**:Image 選單末段「Assign color profile…」「Convert color profile…」(對話方塊:目標描述檔〔預設內建 sRGB,按下以選 .icc / .icm〕、四種顯色對應目標、黑點補償;預設相對比色、補償開)、
「Discard color profile」;View 選單末段「Monitor profile…」「Monitor profile: built-in sRGB」「Soft-proof profile…」「Soft-proofing」
「Mark out of gamut colors」(這三項有勾選記號;「Monitor profile: built-in sRGB」在沒指定螢幕描述檔時打勾)。顯示設定是全應用共用(`DISPLAY`,像 GIMP 放在偏好設定),變更時套用到所有分頁、新文件開啟時也套用。
View 選單另有「Display intents…」對話方塊:顯示轉換的顯色對應目標、黑點補償、軟校樣的顯色對應目標(上下兩排顯色對應目標依序是顯示、軟校樣;改了立刻套用)。
**未做**:目前用了哪個描述檔的顯示。

#### 新增影像對話方塊的「Color profile」欄位(完成)

`Command::NewDocument` 多了 `icc_profile: Option<Vec<u8>>`(對應 GIMP 範本的 `color-profile`;驗證同指派:RGB 文件收 RGB 描述檔、灰階收灰階描述檔),
新文件直接帶描述檔、不算修改(沒有 Undo 步驟)。NSH 的 File › New 進階區新增「Color profile」下拉:內建(RGB 為 sRGB、灰階為內建灰階)或選檔(選檔時先驗證,
不合的訊息顯示在狀態列;切換色彩空間會清掉已選的描述檔)。**未做**:GIMP 範本的 `simulation-profile` / `simulation-intent` / `simulation-bpc`(每張影像自己的軟校樣設定,
存成 `simulation-icc-profile` 等 parasite)——目前軟校樣是全應用共用的顯示設定。

#### 每張影像自己的軟校樣設定(完成)

對齊 GIMP:模擬描述檔、顯色對應目標與黑點補償是**影像的屬性**(`gimp_image_set_simulation_profile` / `_intent` / `_bpc`),不是全應用共用。
`DocumentInfo.simulation: Simulation { profile, intent, black_point_compensation }`(預設無描述檔、相對比色、黑點補償**關**,見 `gimpimage.c` 初始值);
`Command::SetSimulation`:不進 Undo、不算修改(GIMP 以不可還原的 parasite 存),設定存在文件槽的 `Core`(像鏡射軸一樣不屬於歷史狀態)。
XCF 讀寫三個 parasite:`simulation-icc-profile`(旗標 3)、`image-simulation-intent`、`image-simulation-bpc`(各一個位元組、旗標 PERSISTENT);寫檔時只寫與預設不同的值。
`DisplayColor.soft_proof` 變成純檢視開關 `Option<SoftProof { gamut_check }>`(對應 View › Soft-Proofing 與 Mark out of gamut colors),描述檔等取自影像;影像沒有模擬描述檔時等於關。
**修正**:軟校樣的轉換改成與 `gimp_color_transform_new_proofing` 同一個意圖順序——Little CMS 的 `Intent` 是影像的模擬意圖、`ProofingIntent` 才是顯示意圖
(先前順序相反,但矩陣型描述檔看不出差別);黑點補償有軟校樣時用影像的設定、沒有時用顯示設定(`gimp_widget_get_color_transform`)。
NSH:View › Soft-proof profile… 設定目前影像的模擬描述檔(並打開軟校樣);Display intents… 的下半是目前影像的模擬意圖與黑點補償;File › New 進階區多「Soft-proof profile」。
**未做**:新增影像對話方塊的模擬意圖與黑點補償(建好後在 Display intents… 設);色域警告色自訂;`simulation-optimize` 等偏好設定。

#### 非線性浮點文件(完成)

浮點(半精度 / 單精度)文件的傳遞函數現在可以是 sRGB(XCF 精度 550 / 575 / 650 / 675;感知與非線性同樣當作 sRGB 曲線,如整數的 150 / 175),混合仍須線性光。
**設計**:記憶體裡浮點圖層**永遠存線性值**(`State::light()` 對浮點一律回 `Light::Raw`),所以合成、筆刷、填色、油漆桶、變形、翻轉、濾鏡全部不用改;只在「值被外界看見」的邊界做 sRGB 編碼 / 解碼(`fcomp::encode_ext` / `decode_ext`:符號對稱、不截斷,HDR 與負值往返不走樣):
- XCF 寫出時編碼、讀入時解碼(半精度解碼後再量化);精度編號依傳遞函數選 500 / 550、600 / 650。
- `ConvertProfile`:非線性浮點先編碼、用文件自己的描述檔(不是線性版本)轉、再解碼,與非線性整數文件同一個語意。
- `ImageAccess::layer_color_space` 對浮點文件回報線性傳遞函數(程序拿到的像素就是線性值),所以內建程序不用改。
- `flatten` / 匯出的浮點緩衝區本來就是線性場景值,不變。
**未對齊**:半精度的量化發生在線性值上(GIMP 是在編碼值上);非線性浮點**灰階**文件的 `ConvertProfile` 只換描述檔、不重新編碼曲線差異;感知與非線性不區分。
NSH:File › New 選浮點精度時 Gamma 預設切到 Linear light(GIMP 同),可再改回 Perceptual。
測試:`tests/float.rs`(非線性與線性文件同樣編輯後 flatten 與 PNG 完全相同、XCF 編號與往返)、`tests/profile.rs`(與 8 位元文件的轉換一致)、`fcomp` 單元測試(曲線對稱不截斷)。8 位元基準重測無退步(cold composite 240–276 ms,先前 254–302 ms)。

## 4. 建議順序與對話方塊的對應

| 順序 | 內容 | 完成後對話方塊多出 |
|---|---|---|
| 1 | 3a 灰階 | 色彩空間:RGB / 灰階 |
| 2 | 3b 第 1 步:U16 | 精準度:8 / 16 位元整數 |
| 3 | 3b 第 2 步:TRC | Gamma:線性 / 非線性 |
| 4 | 3c 子集:內建描述檔、保留未知描述檔 | 色彩描述檔(內建兩個) |
| 5 | 3b 第 3 步:浮點 | 精準度補 16/32 位元浮點 |
| 6 | 3c 完整:任意 ICC、軟校樣 | 軟校樣描述檔、顯色對應目標、黑點補償 |

每一項完成才加欄位,不放停用的選項(介面保持乾淨)。每一項都是獨立的一次 commit(或一組),不互相綁死。

## 5. 動手前要讀的 GIMP 原始碼

- 灰階:`app/core/gimpimage-convert-grayscale.c`、`app/core/gimpimage-convert-type.c`、`app/gegl/gimp-babl.c`(`gimp_babl_format`)。
- 精度與 TRC:`app/core/gimpimage-convert-precision.c`、`app/gegl/gimp-babl.c`(`gimp_babl_precision`、`gimp_babl_trc`)、
  `libgimpbase/gimpbaseenums.h`。
- XCF:`app/xcf/xcf-save.c`、`xcf-load.c`(精度編號、版本對照、灰階與 16 位元分塊的寫法)。
- 描述檔:`app/core/gimpimage-color-profile.c`、`gimpimage-color-profile.h`、`app/core/gimpcolorconfig.c`、
  `app/display/gimpdisplayshell-profile.c`(軟校樣的顯示轉換)。

## 6. 需要你決定

1. 順序依上表可以嗎?(第一步灰階,不動儲存格式)
2. 3b 要引入「泛型像素」改寫整個引擎,這是長期的大改動。要接受它的改動面與效能驗證成本嗎?
   不接受的替代方案只剩「永遠只有 8 位元」,對話方塊就永遠不放精準度與 Gamma。
3. 3c 的完整版會新增外部依賴(色彩轉換函式庫)。可以接受嗎?要不要先限定在子集?
