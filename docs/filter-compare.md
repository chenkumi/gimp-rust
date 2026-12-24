# 濾鏡與 GIMP 的比對

做法見 `crates/gimp-engine-mem/examples/filter_compare.rs`:256×192 的測試圖(右下角半透明),每個可當效果的濾鏡跑預設值與一組非預設值,本專案匯出 PNG,同一個效果存成 XCF 由 GIMP 3.2.8 套用後匯出,逐像素比較。不套濾鏡時兩邊最大差 1,所以最大差 ≤ 2 視為一致。2026-12-24 的結果:可比的 228 組中 162 組一致。

## 這次修掉的

- XCF:第五、六輪的濾鏡沒有對照表,GIMP 開檔時整個丟掉;產生器濾鏡沒寫圖層寬高,GIMP 用 1024×768。
- 雜訊濾鏡(RGB、HSV、LCH、Hurl、Pick、Slur、Spread)用自製亂數:改用 `GeglRandom`。
- 正弦的 `ROUND`、image-gradient 的輸出色彩空間與 alpha。
- 先掃描整層的濾鏡(對比拉伸等)把分塊中圖層以外的透明黑算進統計。

## 刻意不照抄

- Sobel:GEGL 取像素少位移一格,整張輸出往右下偏 1 像素(GIMP 的 (x, y) 等於我們的 (x−1, y−1))。

## GIMP 不接受非破壞性濾鏡,無法比

極座標、等化、白平衡、GEGL Graph。Recursive Transform 的參數定義和 GEGL 不同,沒有對照。

## 第二張輸入圖沒有存進 XCF

Displace、Variable Blur、Bump Map 的差異來自 GIMP 端沒有遮罩圖,不是運算本身的比較。

## 還沒查清

| 濾鏡 | 最大差 / 相異像素 | 目前知道的 |
|---|---|---|
| Waterpixels(非預設) | 237 / 100% | 預設值最大差 158 |
| Newsprint(非預設) | 255 / 52% | 預設值一致 |
| Perlin Noise | 219 / 97% | 以獨立程式照 `perlin.c` 重算,結果和本專案相同;GIMP 的值對不上任何試過的參數 |
| Engrave | 255 / 10% | |
| Fractal Trace | 255 / 48% | 部分像素一致,差在邊緣取樣與 alpha |
| Photocopy | 143 / 16% | |
| Reinhard 2005(預設) | 59 / 13% | |
| Cartoon、Color to Alpha、高斯 / USM / High Pass / DoG、Softglow、Focus Blur | 3–46 | 多為小幅數值差 |
| Tile Paper、Convolution Matrix、Deinterlace、Curves、Kaleidoscope、Whirl Pinch 等 | 少量像素 | 多在邊界或半透明處 |
