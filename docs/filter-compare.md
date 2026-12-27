# 濾鏡與 GIMP 的比對

做法見 `crates/gimp-engine-mem/examples/filter_compare.rs`:256×192 的測試圖(右下角半透明),每個可當效果的濾鏡跑預設值與一組非預設值,本專案匯出 PNG,同一個效果存成 XCF 由 GIMP 3.2.8 套用後匯出,逐像素比較。顏色比的是預乘 alpha 後的值(半透明處攤平時顏色由預乘 8 位元還原,低 alpha 的幾階差異只是量化)。不套濾鏡時兩邊最大差 1,所以最大差 ≤ 2 視為一致。2026-12-28 重跑的結果:可比的 233 組中 203 組一致。另有 21 組沒有 GIMP 輸出(多數是 GIMP 沒有對應的非破壞性濾鏡,開檔時丟掉)。

## 這次修掉的

- Unsharp Mask 的門檻:`gegl:threshold` 的輸入是 `Y'A float`,要比編碼後的亮度;原本比線性亮度(非預設值最大差 199 → 1)。
- Grid:GEGL 的產生器沒有輸入,GIMP 把它的輸出以 Normal 疊在原圖上;原本整層取代(最大差 255 → 0)。
- Inner Glow:模糊的輸入在圖層外是透明,邊緣要有光暈;模糊改用移植的 `gaussian-blur`(最大差 255 → 1)。
- Panorama Projection:指定寬高時 GEGL 的輸出範圍就是那個矩形,外面透明(非預設值相異像素 99.8% → 不到 0.05%)。
- Diffraction Patterns:指定的寬高比圖層小時查表越界,整個行程中止。

先前修掉的:

- Red Eye:GEGL 的係數是 `double`,剛好在邊界的像素用 f32 算會判錯(最大差 35 → 一致)。
- XCF:第五、六輪的濾鏡沒有對照表,GIMP 開檔時整個丟掉;產生器濾鏡沒寫圖層寬高,GIMP 用 1024×768。
- 雜訊濾鏡(RGB、HSV、LCH、Hurl、Pick、Slur、Spread)用自製亂數:改用 `GeglRandom`。
- 正弦的 `ROUND`、image-gradient 的輸出色彩空間與 alpha。
- 先掃描整層的濾鏡(對比拉伸等)把分塊中圖層以外的透明黑算進統計。

- 高斯模糊:移植 `gblur-1d.c` 的 IIR / FIR(`nbhd/gblur.rs`),Gaussian Blur、Unsharp Mask、High Pass、Difference of Gaussians、Softglow、Photocopy、Cartoon、Focus / Variable Blur 共用。
- High Pass 的 gamma / add / multiply 作用在非預乘值;Softglow 的模糊在線性 `Y` 上;Photocopy 的輸出不透明(`Y float`)。
- Engrave 的整欄總和截成整數(`gint inten`)。
- Curves:端點不在 0 / 1 的對角線曲線不是 identity。
- Edge、Convolution Matrix 的 `Loop` 邊界(原本當成 Clamp;Edge 的選單也補上)。

- Noise Reduction:GEGL 是就地更新(後面的像素讀到剛算出的值),原本用兩個緩衝區;改正後相異像素由 7% 降到 1% 以下,剩下的(最大差 44,相異約 1%)落在 64 像素欄邊界(GEGL 分塊處理,結果本身取決於分塊)。

- Median Blur:GEGL(`high-precision` 關閉)把值量化成 1024 階、用整數 alpha 加權;原本的浮點權重在半透明處選到別的值(最大差 147 → 1)。
- Deinterlace:超出影像右、下緣的讀取是透明(最大差 115 → 3)。
- Perlin Noise:梯度表的 `(g_rand_int () % (B + B)) - B` 是無號減法,小於 B 的值回繞成很大的正數;原本用有號數(最大差 219 → 1)。
- Newsprint:網點相位在座標為負時,原始碼的 `fmodf` 保留負號,GIMP 3.2.8 的實際輸出是正餘數;改照實際輸出(最大差 255 → 1)。
- Waterpixels:前置模糊改用移植的 `gaussian-blur`(原本是舊的近似),預設值相異像素 52% → 4%。
- Fractal Trace、Whirl Pinch、Little Planet、Panorama Projection:GEGL 取樣時帶局部縮放矩陣(NoHalo 面積濾波;cubic 在放大率 ≥ 2 時超取樣),原本沒有這一段。Fractal Trace 預設值最大差 177 → 2,Whirl Pinch 41 → 2。

- Kaleidoscope:`get_effective_area` 的 `width - xt` 是整個截成整數,原本先截 `xt` 再減(非預設值最大差 41 → 1)。
- Circular Motion Blur:取樣座標以 `double` 算完才轉 `float`(預設值最大差 12 → 1)。

## 刻意不照抄

- Sobel:GEGL 取像素少位移一格,整張輸出往右下偏 1 像素(GIMP 的 (x, y) 等於我們的 (x−1, y−1))。
- Paper Tile:GEGL 的排序比較式 `a.z - b.z` 會整數溢位,重疊的磚誰在上面取決於平台的 `qsort`;這裡照 `z` 正確排序(預設值最大差 175;暫時照 MSVC 的順序排就一致)。
- Reinhard 2005:GEGL 最後的正規化連 alpha 一起做;這裡保持 alpha(差異只在半透明處,最大 59)。

## 不在選單上的近似實作

`gimp:gaussian-blur`(半徑參數,三次方框近似)匯出 XCF 後由 GIMP 用高斯套用,最大差 17。選單的 Gaussian Blur 是 `gimp:gaussian-blur-fir`,一致。

## GIMP 不接受非破壞性濾鏡,無法比

極座標、等化、白平衡、GEGL Graph。Recursive Transform 的參數定義和 GEGL 不同,沒有對照。

## 第二張輸入圖沒有存進 XCF

Displace、Variable Blur、Bump Map 的差異來自 GIMP 端沒有遮罩圖,不是運算本身的比較。

## 還沒查清

| 濾鏡 | 最大差 / 相異像素 | 目前知道的 |
|---|---|---|
| Fractal Trace(非預設) | 255 / 9% | 參數極端、大量發散點;遠處取樣的結果和 GEGL 不同 |
| Little Planet、Panorama Projection | 241 / ≤ 3% | 少量像素 |
| Wind(非預設,Blast) | 171 / 0.3% | 只差第 48 列:GEGL 依執行緒把影像切成水平條,「跳列」跨過切塊邊界時結果取決於切法。不處理 |
| Waterpixels | 159 / 4%(預設) | 少量區域邊界。非預設值是隨機填色,GEGL 每次用 `g_random_int ()` 當種子,無法比 |
| Panorama Projection(非預設) | 255 / < 0.1% | 少量像素 |
| Gaussian Blur FIR(非預設) | 3 / 1% | |
| Circular Motion Blur(非預設) | 61 / < 0.1% | 22 個像素,在上緣一帶;取樣點剛好落在影像邊界上 |
| Mosaic | 27–28 / ≤ 1.4% | 個別磚塊的明暗不同(同一塊內整片差一個固定量),部分在半透明處;要逐磚對照 GEGL 的光影計算 |
| Noise Reduction | 25–44 / ≤ 0.7% | GEGL 分塊就地處理,結果取決於分塊 |
| Color Rotate(非預設) | 21 / 3 個像素 | 飽和度剛好等於灰色門檻 0.1:8 位元轉浮點和 babl 差一個尾數 |
| Oilify、Noise Spread、CIE LCh Noise、Bloom | 3–13 / 極少(Bloom 5%) | |
