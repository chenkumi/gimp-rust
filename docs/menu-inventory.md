# 選單功能盤點

依 `gimp-master` 的 `menus/image-menu.ui.in.in` 對照 NSH 前端的選單(2026-12-23)。用標籤比對後人工複核;只列**缺的**,名稱不同但功能已有的不列(例如 Raise / Lower layer、遮罩操作、Sharpen (Unsharp Mask)、Color to Grayscale、Clip RGB)。停靠面板類(Windows、Histogram、Undo History)已是面板;Tools 選單等同工具列,缺的工具見 `tool-roadmap.md`;Debug、Help 不列。

「小」= 引擎已有對應能力,只差選單或少量程式。

| 選單 | 缺 | 備註 |
|---|---|---|
| File | Save a Copy、Revert、Overwrite | 小 |
| File | Open Recent、Open Location、Open as Link Layer、Create Template、Copy Image Location、Show in File Manager | |
| Edit | Copy Visible、Paste as floating(In Place / Into Selection) | 小 |
| Edit | 具名緩衝區(Cut / Copy / Paste Named)、Fill Selection Outline、Keyboard Shortcuts、Preferences(目前只有部分 Settings) | |
| Select | Copy and Float(目前只有 Float) | 小 |
| View | 縮放比例清單(16:1–1:16)、Revert Zoom、Fill Window、Center Image | 小 |
| View | 視圖旋轉與翻轉、Fullscreen、Dot for Dot、Show All、Show Layer / Canvas Boundary、Show Sample Points、Snap 到路徑 / 邊界 / 等距、Padding Color、Display Filters | |
| Image | Canvas Size 對話框的圖層範圍與填色、Crop to Content、Configure Grid、Image Properties、Print Size | |
| Image | Indexed 模式、32 位元整數 / 64 位元浮點、任意角度旋轉 | |
| Layer | New from Visible、選取圖層(上 / 下 / 頂 / 底)、Resize Layers to Selection、Crop Layers to Content | 小 |
| Layer | Offset(引擎已有 `gimp:offset`,沒有選單) | 小 |
| Layer | 多圖層的 Add / Apply / Delete Masks、任意角度旋轉、Rasterize | |
| Colors | Histogram 對話框(面板已有) | |
| Filters | Repeat Last、Re-Show Last、Reset all Filters | |
| Filters / Blur | Focus、Lens、Selective Gaussian、Variable Blur | GEGL 移植 |
| Filters / Enhance | Deinterlace | GEGL 移植 |
| Filters / Distorts | Apply Lens、Engrave、Lens Distortion、Kaleidoscope、Mosaic、Newsprint、Value Propagate(只有 Dilate / Erode)、Wind | GEGL 移植 |
| Filters / Light and Shadow | Bloom、Supernova、Lens Flare | GEGL 移植 |
| Filters / Edge-Detect | Difference of Gaussians、Neon、Image Gradient | GEGL 移植 |
| Filters / Generic | Convolution Matrix、Distance Map、Normal Map、GEGL Graph | |
| Filters / Artistic | Apply Canvas、Cartoon、Cubism、Glass Tile、Oilify、Photocopy、SLIC、Softglow、Waterpixels | GEGL 移植 |
| Filters / Map | Bump Map、Displace、Fractal Trace、Illusion、Little Planet、Panorama、Recursive Transform、Paper Tile、Tile Seamless | GEGL 移植 |
| Filters / Render | 雜訊(Cell、Perlin、Plasma、Simplex、Solid)、圖案(Bayer、Diffraction、Sinusoid、Maze、Sinus、Spiral) | GEGL 移植 |
