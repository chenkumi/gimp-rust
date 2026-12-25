# GIMP 主選單列（Windows）

依本機 `D:\GitHub\gimp-master` 的 GIMP 3.3.1 開發版整理。以下依主選單由左至右排列，各節展開對應的子選單。

- 橫線表示分隔線，〔〕表示動態清單，星號（*）表示隨附外掛或腳本提供的項目。
- 外掛列出可從原始碼辨識的項目，實際內容與順序依安裝情況而異。部分偵錯與開發功能可能隱藏。
- 名稱以繁中翻譯及英文原名為主，省略助記鍵。部分缺少翻譯的項目採補譯或保留原文。

## 主選單總覽

```text
主選單列
├─ 檔案（File）
├─ 編輯（Edit）
├─ 選取（Select）
├─ 檢視（View）
├─ 影像（Image）
├─ 圖層（Layer）
├─ 顏色（Colors）
├─ 工具（Tools）
├─ 濾鏡（Filters）
├─ 視窗（Windows）
└─ 求助（Help）
```

## 檔案（File）

```text
檔案（File）
├─ 新增…（New…）
├─ 建立（Create）
│  ├─ 貼上作為新影像（Paste as New Image）
│  ├─ PDF *
│  │  └─ 建立多頁面 PDF…（Create multipage PDF…） *
│  ├─ 掃描器/相機…（Scanner/Camera…） *
│  └─ 螢幕擷圖…（Screenshot…） *
├─ 開啟…（Open…）
├─ 開啟作為圖層…（Open as Layers…）
├─ 開啟作為連結圖層…（Open as Link Layer…）
├─ 開啟位置…（Open Location…）
├─ 開啟最近（Open Recent）
│  ├─ 〔最近開啟的檔案〕
│  ├─ ──────────
│  └─ 文件紀錄（Document History）
├─ 除錯（Debug）
│  ├─ 啟動 GtkInspector（Start GtkInspector）
│  ├─ ──────────
│  ├─ 記憶體評測特性（Memory Profile）
│  ├─ 投影效能評測（Benchmark Projection）
│  ├─ 顯示影像圖形（Show Image Graph）
│  ├─ ──────────
│  ├─ 傾印鍵盤快捷鍵（Dump Keyboard Shortcuts）
│  └─ 傾印附加的資料（Dump Attached Data）
├─ ──────────
├─ 儲存（Save）
├─ 另存為新檔…（Save As…）
├─ 儲存到副本…（Save a Copy…）
├─ 回復（Revert）
├─ ──────────
├─ 覆寫（Overwrite）
├─ 匯出…（Export…）
├─ 匯出為…（Export As…）
├─ 建立範本…（Create Template…）
├─ ──────────
├─ 以電子郵件傳送…（Send by Email…） *
├─ 列印…（Print…） *
├─ 頁面設定…（Page Setup…） *
├─ ──────────
├─ 複製影像位址（Copy Image Location）
├─ 在檔案管理員中顯示（Show in File Manager）
├─ ──────────
├─ 關閉檢視（Close View）
├─ 關閉全部（Close All）
└─ 退出（Quit）
```

## 編輯（Edit）

```text
編輯（Edit）
├─ 復原（Undo）
├─ 重做（Redo）
├─ 復原步驟紀錄（Undo History）
├─ ──────────
├─ 剪下（Cut）
├─ 複製（Copy）
├─ 複製可見部分（Copy Visible）
├─ 貼上（Paste）
├─ 原地貼上（Paste In Place）
├─ 貼上作為（Paste as）
│  ├─ 貼上作為單一圖層（Paste as Single Layer）
│  ├─ 原地貼上作為單一圖層（Paste as Single Layer In Place）
│  ├─ ──────────
│  ├─ 貼上作為浮動資料（Paste as Floating Data）
│  ├─ 原地貼上作為浮動資料（Paste as Floating Data in Place）
│  ├─ 貼上作為浮動資料到選取範圍（Paste as Floating Data Into Selection）
│  ├─ 原地貼上作為浮動資料到選取範圍（Paste as Floating Data Into Selection in Place）
│  ├─ ──────────
│  ├─ 貼上作為新影像（Paste as New Image）
│  ├─ 貼上作為新圖樣…（Paste as New Pattern…） *
│  └─ 貼上作為新筆刷…（Paste as New Brush…） *
├─ 緩衝區（Buffer）
│  ├─ 剪下到命名…（Cut Named…）
│  ├─ 複製到命名…（Copy Named…）
│  ├─ 複製可見部分到命名…（Copy Visible Named…）
│  └─ 貼上命名內容…（Paste Named…）
├─ ──────────
├─ 清除（Clear）
├─ 用前景色填色（Fill with FG Color）
├─ 用背景色填色（Fill with BG Color）
├─ 填滿圖樣（Fill with Pattern）
├─ 填充選取範圍輪廓…（Fill Selection Outline…）
├─ 填充路徑…（Fill Paths…）
├─ 沿選取範圍描邊…（Stroke Selection…）
├─ 沿路徑畫線…（Stroke Paths…）
├─ ──────────
├─ 偏好設定（Preferences）
├─ 管理擴充套件（Manage Extensions）
├─ 輸入裝置（Input Devices）
├─ 鍵盤快捷鍵（Keyboard Shortcuts）
├─ 模組（Modules）
└─ 長度單位（Units） *
```

## 選取（Select）

```text
選取（Select）
├─ 全選（All）
├─ 全不選（None）
├─ 反轉（Invert）
├─ 浮動（Float）
│  ├─ 剪下並浮動（Cut and Float）
│  └─ 複製並浮動（Copy and Float）
├─ 依顏色（By Color）
├─ 從路徑轉為選取範圍（Selection From Paths）
├─ 選取範圍編輯器（Selection Editor）
├─ ──────────
├─ 羽化…（Feather…）
├─ 銳利化（Sharpen）
├─ 縮小…（Shrink…）
├─ 擴大…（Grow…）
├─ 邊框…（Border…）
├─ 移除孔洞（Remove Holes）
├─ 圓角矩形…（Rounded Rectangle…） *
├─ 扭曲…（Distort…） *
├─ ──────────
├─ 切換快速遮罩（Toggle Quick Mask）
├─ 儲存到色版（Save to Channel）
└─ 轉為路徑（To Path）
```

## 檢視（View）

```text
檢視（View）
├─ 新增檢視（New View）
├─ 顯示全部（Show All）
├─ 點對點（Dot for Dot）
├─ 遠近縮放（Zoom）
│  ├─ 回復遠近縮放（Revert Zoom）
│  ├─ 拉遠（Zoom Out）
│  ├─ 拉近（Zoom In）
│  ├─ 縮放影像符合視窗大小（Fit Image in Window）
│  ├─ 填滿視窗（Fill Window）
│  ├─ 遠近縮放為選取範圍（Zoom to Selection）
│  ├─ ──────────
│  ├─ 16:1  (1600%)
│  ├─ 8:1  (800%)
│  ├─ 4:1  (400%)
│  ├─ 2:1  (200%)
│  ├─ 1:1  (100%)
│  ├─ 1:2  (50%)
│  ├─ 1:4  (25%)
│  ├─ 1:8  (12.5%)
│  ├─ 1:16  (6.25%)
│  ├─ ──────────
│  └─ 其他遠近縮放係數…（Other zoom factor…）
├─ 翻轉與旋轉（Flip & Rotate）
│  ├─ 重設翻轉與旋轉（Reset Flip & Rotate）
│  ├─ ──────────
│  ├─ 水平翻轉（Flip Horizontally）
│  ├─ 垂直翻轉（Flip Vertically）
│  ├─ ──────────
│  ├─ 順時針旋轉 15°（Rotate 15° clockwise）
│  ├─ 逆時針旋轉 15°（Rotate 15° counter-clockwise）
│  ├─ 順時針旋轉 90°（Rotate 90° clockwise）
│  ├─ 逆時針旋轉 90°（Rotate 90° counter-clockwise）
│  ├─ 旋轉 180°（Rotate 180°）
│  ├─ ──────────
│  └─ 其他旋轉角度…（Other rotation angle…）
├─ 將影像於視窗中置中（Center Image in Window）
├─ ──────────
├─ 收縮視窗包覆（Shrink Wrap）
├─ 全螢幕（Fullscreen）
├─ 移動到其他螢幕（Move to Screen）
│  └─ 開啟顯示器…（Open Display…）
├─ ──────────
├─ 導覽視窗（Navigation Window）
├─ 顯示器濾色片…（Display Filters…）
├─ 色彩管理（Color Management）
│  ├─ 色彩管理這個檢視畫面（Color-Manage this View）
│  ├─ 校樣色彩（Proof Colors）
│  ├─ ──────────
│  ├─ 顯示器顯色對應目標（Display Rendering Intent）
│  │  ├─ 感知轉換（Perceptual）
│  │  ├─ 相對色度轉換（Relative Colorimetric）
│  │  ├─ 飽和度轉換（Saturation）
│  │  └─ 絕對色度轉換（Absolute Colorimetric）
│  ├─ 黑點補償（Black Point Compensation）
│  ├─ ──────────
│  ├─ 標記超出色域的色彩（Mark Out Of Gamut Colors）
│  └─ 如同偏好設定（As in Preferences）
├─ ──────────
├─ 顯示選取範圍（Show Selection）
├─ 顯示圖層邊界（Show Layer Boundary）
├─ 顯示畫布邊界（Show Canvas Boundary）
├─ 顯示參考線（Show Guides）
├─ 顯示格線（Show Grid）
├─ 顯示取樣點（Show Sample Points）
├─ ──────────
├─ 貼齊參考線（Snap to Guides）
├─ 貼齊格線（Snap to Grid）
├─ 貼齊畫布邊緣（Snap to Canvas Edges）
├─ 貼齊作用中路徑（Snap to Active Path）
├─ 貼齊邊界方框（Snap to Bounding Boxes）
├─ 貼齊等距點（Snap to Equidistance）
├─ ──────────
├─ 補白顏色（Padding Color）
│  ├─ 取自佈景主題（From Theme）
│  ├─ 棋盤格中的淺色（Light Check Color）
│  ├─ 棋盤格中的深色（Dark Check Color）
│  ├─ 自訂顏色…（Custom Color…）
│  ├─ ──────────
│  ├─ 在「顯示全部」模式中保持補白（Keep Padding in "Show All" Mode）
│  ├─ ──────────
│  └─ 如同偏好設定（As in Preferences）
├─ 顯示選單列（Show Menubar）
├─ 顯示尺規（Show Rulers）
├─ 顯示捲軸條（Show Scrollbars）
└─ 顯示狀態列（Show Statusbar）
```

## 影像（Image）

```text
影像（Image）
├─ 再製影像（Duplicate）
├─ ──────────
├─ 模式（Mode）
│  ├─ RGB
│  ├─ 灰階（Grayscale）
│  └─ 索引色…（Indexed…）
├─ 編碼（Encoding）
│  ├─ 8 位元整數（8-bit integer）
│  ├─ 16 位元整數（16-bit integer）
│  ├─ 32 位元整數（32-bit integer）
│  ├─ 16 位元浮點（16-bit floating point）
│  ├─ 32 位元浮點（32-bit floating point）
│  ├─ 64 位元浮點數（64-bit floating point）
│  ├─ ──────────
│  ├─ 線性光（Linear light）
│  ├─ 非線性（Non-Linear）
│  └─ 感知式 (sRGB)（Perceptual (sRGB)）
├─ 色彩管理（Color Management）
│  ├─ 使用 sRGB 描述檔（Use sRGB Profile）
│  ├─ ──────────
│  ├─ 指派色彩描述檔…（Assign Color Profile…）
│  ├─ 轉換到色彩描述檔…（Convert to Color Profile…）
│  ├─ 捨棄色彩描述檔（Discard Color Profile）
│  ├─ ──────────
│  ├─ 儲存色彩描述檔到檔案…（Save Color Profile to File…）
│  ├─ ──────────
│  ├─ 軟校樣描述檔…（Soft-proof Profile…）
│  ├─ ──────────
│  ├─ 軟校樣顯色對應目標（Soft-Proofing Rendering Intent）
│  │  ├─ 感知轉換（Perceptual）
│  │  ├─ 相對色度轉換（Relative Colorimetric）
│  │  ├─ 飽和度轉換（Saturation）
│  │  └─ 絕對色度轉換（Absolute Colorimetric）
│  └─ 黑點補償（Black Point Compensation）
├─ ──────────
├─ 變換（Transform）
│  ├─ 水平翻轉（Flip Horizontally）
│  ├─ 垂直翻轉（Flip Vertically）
│  ├─ ──────────
│  ├─ 順時針旋轉 90°（Rotate 90° clockwise）
│  ├─ 逆時針旋轉 90°（Rotate 90° counter-clockwise）
│  ├─ 旋轉 180°（Rotate 180°）
│  └─ 任意旋轉…（Arbitrary Rotation…）
├─ 畫布尺寸…（Canvas Size…）
├─ 縮放畫布符合圖層尺寸（Fit Canvas to Layers）
├─ 縮放畫布符合選取範圍尺寸（Fit Canvas to Selection）
├─ 列印尺寸…（Print Size…）
├─ 縮放影像…（Scale Image…）
├─ ──────────
├─ 裁切到選取範圍（Crop to Selection）
├─ 裁切到只剩內容（Crop to Content）
├─ 使用參考線切割（Slice Using Guides） *
├─ 積極裁切（Zealous Crop） *
├─ ──────────
├─ 合併可見圖層…（Merge Visible Layers…）
├─ 整平影像（Flatten Image）
├─ 對齊可見圖層…（Align Visible Layers…） *
├─ ──────────
├─ 參考線（Guides）
│  ├─ New Guides from Rule… *
│  ├─ 新增參考線…（New Guide…） *
│  ├─ 新增參考線（按百分比）⋯（New Guide (by Percent)…） *
│  ├─ 根據選取範圍新增參考線（New Guides from Selection） *
│  └─ 移除所有參考線（Remove all Guides） *
├─ 設定格線組態…（Configure Grid…）
├─ ──────────
├─ 影像屬性（Image Properties）
└─ 中介資料（Metadata）
   ├─ 檢視中介資料（View Metadata） *
   └─ 編輯中介資料（Edit Metadata） *
```

## 圖層（Layer）

```text
圖層（Layer）
├─ 新增圖層…（New Layer…）
├─ 從可見部分新增（New from Visible）
├─ 新增圖層群組（New Layer Group）
├─ 再製圖層（Duplicate Layers）
├─ 錨定浮動圖層或遮罩（Anchor Floating Layer or Mask）
├─ 向下合併（Merge Down）
├─ 合併圖層群組（Merge Layer Groups）
├─ 刪除圖層（Delete Layers）
├─ ──────────
├─ 文字轉換為路徑（Text to Path）
├─ 沿路徑彎繞文字（Text along Path）
├─ 柵格化（Rasterize）
├─ 反轉柵格化（Revert Rasterize）
├─ ──────────
├─ 堆疊（Stack）
│  ├─ 選取上面的圖層（Select Previous Layers）
│  ├─ 選取下面的圖層（Select Next Layers）
│  ├─ 選取最上層圖層（Select Top Layer）
│  ├─ 選取最下層圖層（Select Bottom Layer）
│  ├─ ──────────
│  ├─ 提升圖層（Raise Layers）
│  ├─ 降低圖層（Lower Layers）
│  ├─ 提升圖層至最上層（Layers to Top）
│  ├─ 降低圖層至最下層（Layers to Bottom）
│  ├─ ──────────
│  └─ 反轉圖層順序（Reverse Layer Order） *
├─ 遮罩（Mask）
│  ├─ 加入圖層遮罩…（Add Layer Masks…）
│  ├─ 套用圖層遮罩（Apply Layer Masks）
│  ├─ 刪除圖層遮罩（Delete Layer Masks）
│  ├─ ──────────
│  ├─ 顯示圖層遮罩（Show Layer Masks）
│  ├─ 編輯圖層遮罩（Edit Layer Mask）
│  ├─ 停用圖層遮罩（Disable Layer Masks）
│  ├─ ──────────
│  ├─ 遮罩轉為選取範圍（Masks to Selection）
│  ├─ 將遮罩加入選取範圍（Add Masks to Selection）
│  ├─ 從選取範圍去除遮罩（Subtract Masks from Selection）
│  └─ 遮罩和選取範圍交集（Intersect Masks with Selection）
├─ 透明度（Transparency）
│  ├─ 加入 Alpha 色版（Add Alpha Channel）
│  ├─ 移除 Alpha 色版（Remove Alpha Channel）
│  ├─ 顏色轉 Alpha…（Color to Alpha…）
│  ├─ 半整平…（Semi-Flatten…）
│  ├─ 閾值 Alpha…（Threshold Alpha…）
│  ├─ ──────────
│  ├─ Alpha 轉為選取範圍（Alpha to Selection）
│  ├─ 將 Alpha 加入取範圍（Add Alpha to Selection）
│  ├─ 從選取範圍去除 Alpha（Subtract Alpha from Selection）
│  └─ Alpha 和選取範圍交集（Intersect Alpha with Selection）
├─ 變換（Transform）
│  ├─ 水平翻轉（Flip Horizontally）
│  ├─ 垂直翻轉（Flip Vertically）
│  ├─ ──────────
│  ├─ 順時針旋轉 90°（Rotate 90° clockwise）
│  ├─ 逆時針旋轉 90°（Rotate 90° counter-clockwise）
│  ├─ 旋轉 180°（Rotate 180°）
│  ├─ 任意旋轉…（Arbitrary Rotation…）
│  ├─ ──────────
│  └─ 偏移…（Offset…）
├─ ──────────
├─ 圖層邊界尺寸…（Layer Boundary Size…）
├─ 讓圖層符合影像尺寸（Layers to Image Size）
├─ 縮放圖層…（Scale Layer…）
├─ 調整圖層為選取範圍尺寸（Resize Layers to Selection）
└─ 將圖層裁切到只剩內容（Crop Layers to Content）
```

## 顏色（Colors）

```text
顏色（Colors）
├─ 色彩平衡…（Color Balance…）
├─ 色溫…（Color Temperature…）
├─ 色相及彩度…（Hue-Chroma…）
├─ 色相及飽和度…（Hue-Saturation…）
├─ 飽和度…（Saturation…）
├─ 曝光…（Exposure…）
├─ 陰影及亮部…（Shadows-Highlights…）
├─ 亮度及對比…（Brightness-Contrast…）
├─ 色階…（Levels…）
├─ 曲線…（Curves…）
├─ ──────────
├─ 反轉（Invert）
├─ 線性反轉（Linear Invert）
├─ 明度反轉（Value Invert）
├─ ──────────
├─ 自動（Auto）
│  ├─ 亮度等化（Equalize）
│  ├─ 白平衡（White Balance）
│  ├─ 拉大對比度…（Stretch Contrast…）
│  ├─ 拉大對比 HSV（Stretch Contrast HSV）
│  └─ 色彩增強（Color Enhance）
├─ 色彩要素（Components）
│  ├─ 色版混合器…（Channel Mixer…）
│  ├─ 取出色彩要素…（Extract Component…）
│  ├─ 單色版混合器…（Mono Mixer…）
│  ├─ 分解…（Decompose…） *
│  ├─ 組合…（Compose…） *
│  └─ 重組（Recompose） *
├─ 去飽和度（Desaturate）
│  ├─ 顏色轉灰階…（Color to Gray…）
│  ├─ 去飽和…（Desaturate…）
│  ├─ 單色版混合器…（Mono Mixer…）
│  └─ 深褐色…（Sepia…）
├─ 映射（Map）
│  ├─ 設定顏色映射表…（Set Colormap…） *
│  ├─ 重新排列顏色映射表…（Rearrange Colormap…） *
│  ├─ ──────────
│  ├─ 異國風映射…（Alien Map…）
│  ├─ 顏色交換…（Color Exchange…）
│  ├─ 旋轉顏色…（Rotate Colors…）
│  ├─ ──────────
│  ├─ 樣本著色…（Sample Colorize…） *
│  ├─ 漸層映射（Gradient Map） *
│  └─ 調色盤映射（Palette Map） *
├─ 色調映射（Tone Mapping）
│  ├─ Fattal et al. 2002…
│  ├─ Mantiuk 2006…
│  ├─ Reinhard 2005…
│  ├─ STRESS 演算法…（Stress…）
│  ├─ Retinex…（Retinex…） *
│  └─ 消去條紋…（Destripe…） *
├─ 資訊（Info）
│  ├─ 色階分佈圖（Histogram）
│  ├─ Export Histogram… *
│  ├─ 平滑色調色盤…（Smooth Palette…） *
│  └─ 邊框平均色…（Border Average…） *
├─ ──────────
├─ 閾值…（Threshold…）
├─ 著色…（Colorize…）
├─ 色調分離…（Posterize…）
├─ 顏色轉 Alpha…（Color to Alpha…）
├─ 遞色抖動…（Dither…）
├─ RGB 裁剪…（RGB Clip…）
└─ 熱點…（Hot…） *
```

## 工具（Tools）

```text
工具（Tools）
├─ 選取工具（Selection Tools）
│  ├─ 矩形選取（Rectangle Select）
│  ├─ 橢圓形選取（Ellipse Select）
│  ├─ 自由選取（Free Select）
│  ├─ 前景選取（Foreground Select）
│  ├─ 模糊選取（Fuzzy Select）
│  ├─ 依顏色選取（By Color Select）
│  └─ 剪刀選取（Scissors Select）
├─ 繪圖工具（Paint Tools）
│  ├─ 填色（Bucket Fill）
│  ├─ 漸層（Gradient）
│  ├─ 鉛筆（Pencil）
│  ├─ 畫筆（Paintbrush）
│  ├─ 橡皮擦（Eraser）
│  ├─ 噴槍（Airbrush）
│  ├─ 墨水筆（Ink）
│  ├─ MyPaint 筆刷（MyPaint Brush）
│  ├─ 形狀（Shape）
│  ├─ 仿製（Clone）
│  ├─ 修補（Heal）
│  ├─ 透視法仿製（Perspective Clone）
│  ├─ 模糊 / 銳利化（Blur / Sharpen）
│  ├─ 塗抹（Smudge）
│  └─ 遮亮 / 曝深（Dodge / Burn）
├─ 變換工具（Transform Tools）
│  ├─ 對齊及分佈（Align and Distribute）
│  ├─ 移動（Move）
│  ├─ 裁切（Crop）
│  ├─ 旋轉（Rotate）
│  ├─ 縮放（Scale）
│  ├─ 偏斜（Shear）
│  ├─ 透視法（Perspective）
│  ├─ 3D 變換（3D Transform）
│  ├─ 統合變換（Unified Transform）
│  ├─ 控制柄變換（Handle Transform）
│  ├─ 翻轉（Flip）
│  ├─ 籠套變換（Cage Transform）
│  └─ 彎曲變換（Warp Transform）
├─ 路徑（Paths）
├─ 文字（Text）
├─ ──────────
├─ 取色器（Color Picker）
├─ 測量（Measure）
├─ 遠近縮放（Zoom）
├─ ──────────
├─ GEGL 操作…（GEGL Operation…）
├─ ──────────
├─ 工具箱（Toolbox）／新增工具箱（New Toolbox）
├─ 預設顏色（Default Colors）
└─ 交換顏色（Swap Colors）
```

## 濾鏡（Filters）

```text
濾鏡（Filters）
├─ 重複上一步（Repeat Last）
├─ 重新顯示上一步（Re-Show Last）
├─ 最近使用（Recently Used）
│  └─ 〔最近使用的濾鏡〕
├─ 重設所有濾鏡（Reset all Filters）
├─ ──────────
├─ 模糊（Blur）
│  ├─ 焦點模糊…（Focus Blur…）
│  ├─ 高斯模糊…（Gaussian Blur…）
│  ├─ 鏡頭模糊…（Lens Blur…）
│  ├─ 平均值曲線模糊…（Mean Curvature Blur…）
│  ├─ 中位數模糊…（Median Blur…）
│  ├─ 像素化…（Pixelize…）
│  ├─ 選擇性高斯模糊…（Selective Gaussian Blur…）
│  ├─ 變動模糊…（Variable Blur…）
│  ├─ 圓形動態模糊…（Circular Motion Blur…）
│  ├─ 線性動態模糊…（Linear Motion Blur…）
│  ├─ 調焦動態模糊…（Zoom Motion Blur…）
│  └─ 可鋪排式模糊…（Tileable Blur…） *
├─ 增強（Enhance）
│  ├─ 防鋸齒（Antialias）
│  ├─ 去隔行…（Deinterlace…）
│  ├─ 高通濾波…（High Pass…）
│  ├─ 降低雜訊…（Noise Reduction…）
│  ├─ 消除紅眼…（Red Eye Removal…）
│  ├─ 對稱近鄰演算法…（Symmetric Nearest Neighbor…）
│  ├─ 銳利化（解除銳利遮罩）…（Sharpen (Unsharp Mask)…）
│  ├─ Wavelet Decompose… *
│  ├─ 去除斑點…（Despeckle…） *
│  └─ 非線性濾鏡…（NL Filter…） *
├─ 扭曲（Distorts）
│  ├─ 套用鏡片…（Apply Lens…）
│  ├─ 浮雕…（Emboss…）
│  ├─ 雕刻…（Engrave…）
│  ├─ 鏡頭畸變…（Lens Distortion…）
│  ├─ 萬花筒…（Kaleidoscope…）
│  ├─ 馬賽克效果…（Mosaic…）
│  ├─ 報紙印刷…（Newsprint…）
│  ├─ 極座標…（Polar Coordinates…）
│  ├─ 漣漪…（Ripple…）
│  ├─ 位移…（Shift…）
│  ├─ 球弧…（Spherize…）
│  ├─ 明度傳播…（Value Propagate…）
│  ├─ 影片雜訊…（Video Degradation…）
│  ├─ 波浪…（Waves…）
│  ├─ 漩渦與擠捏…（Whirl and Pinch…）
│  ├─ 疾風…（Wind…）
│  ├─ 依曲線彎曲…（Curve Bend…） *
│  ├─ 百葉窗…（Blinds…） *
│  └─ 頁角捲曲…（Pagecurl…） *
├─ 光影（Light and Shadow）
│  ├─ 泛光…（Bloom…）
│  ├─ 超新星…（Supernova…）
│  ├─ 鏡頭耀斑…（Lens Flare…）
│  ├─ 打光效果…（Lighting Effects…） *
│  ├─ 漸層耀光…（Gradient Flare…） *
│  ├─ 火花…（Sparkle…） *
│  ├─ ──────────
│  ├─ 下方陰影…（Drop Shadow…）
│  ├─ 長陰影…（Long Shadow…）
│  ├─ 暗角…（Vignette…）
│  ├─ Xach 效果…（Xach-Effect…） *
│  ├─ 下方陰影（舊式）…（Drop Shadow (legacy)…） *
│  └─ 透視角…（Perspective…） *
├─ 雜訊（Noise）
│  ├─ CIE lch 雜訊…（CIE lch Noise…）
│  ├─ HSV 雜訊…（HSV Noise…）
│  ├─ 投格…（Hurl…）
│  ├─ 挑選…（Pick…）
│  ├─ RGB 雜訊…（RGB Noise…）
│  ├─ 糊點…（Slur…）
│  └─ 擴散…（Spread…）
├─ 邊緣偵測（Edge-Detect）
│  ├─ 高斯差…（Difference of Gaussians…）
│  ├─ 邊緣…（Edge…）
│  ├─ 拉普拉斯…（Laplace…）
│  ├─ 霓虹…（Neon…）
│  ├─ 索貝爾…（Sobel…）
│  └─ 影像漸層…（Image Gradient…）
├─ 通用（Generic）
│  ├─ 卷積矩陣…（Convolution Matrix…）
│  ├─ 距離映射…（Distance Map…）
│  ├─ 法線貼圖…（Normal Map…）
│  ├─ 膨脹（Dilate）
│  ├─ 侵蝕（Erode）
│  ├─ ──────────
│  └─ GEGL 圖形…（GEGL Graph…）
├─ 合併（Combine）
│  ├─ 膠卷…（Filmstrip…） *
│  └─ 色深合併…（Depth Merge…） *
├─ 藝術效果（Artistic）
│  ├─ 套用畫布…（Apply Canvas…）
│  ├─ 卡通…（Cartoon…）
│  ├─ 方塊主義…（Cubism…）
│  ├─ 玻璃瓷磚…（Glass Tile…）
│  ├─ 油畫化…（Oilify…）
│  ├─ 影印…（Photocopy…）
│  ├─ 簡單線性迭代集群演算法…（Simple Linear Iterative Clustering…）
│  ├─ 柔和發光…（Softglow…）
│  ├─ 分水像素…（Waterpixels…）
│  ├─ 印象派風格…（GIMPressionist…） *
│  ├─ 布料化…（Clothify…） *
│  ├─ 梵谷 (LIC)…（Van Gogh (LIC)…） *
│  └─ 編織…（Weave…） *
├─ 裝飾（Decor）
│  ├─ Fog… *
│  ├─ Fuzzy Border… *
│  ├─ 加上斜邊…（Add Bevel…） *
│  ├─ 加上邊框…（Add Border…） *
│  ├─ 咖啡污漬…（Stain…） *
│  ├─ 圓角化…（Round Corners…） *
│  ├─ 投影片…（Slide…） *
│  ├─ 模板鍍鉻…（Stencil Chrome…） *
│  ├─ 模板雕刻…（Stencil Carve…） *
│  └─ 舊照片…（Old Photo…） *
├─ 映射（Map）
│  ├─ 凹凸貼圖…（Bump Map…）
│  ├─ 錯置…（Displace…）
│  ├─ 碎形描繪…（Fractal Trace…）
│  ├─ 幻覺…（Illusion…）
│  ├─ 小小星球…（Little Planet…）
│  ├─ 全景投影…（Panorama Projection…）
│  ├─ 遞迴變換…（Recursive Transform…）
│  ├─ 切塊紙張…（Paper Tile…）
│  ├─ 無縫平鋪…（Tile Seamless…）
│  ├─ 彎曲…（Warp…） *
│  ├─ 映射物件…（Map Object…） *
│  ├─ 鋪小磚…（Small Tiles…） *
│  └─ 鋪排…（Tile…） *
├─ 算繪（Render）
│  ├─ 碎形（Fractals）
│  │  ├─ IFS 碎形…（IFS Fractal…） *
│  │  ├─ 火焰…（Flame…） *
│  │  └─ 碎形瀏覽器…（Fractal Explorer…） *
│  ├─ 雜訊（Noise）
│  │  ├─ 細胞雜訊…（Cell Noise…）
│  │  ├─ 培林噪訊…（Perlin Noise…）
│  │  ├─ 電漿…（Plasma…）
│  │  ├─ 單體雜訊…（Simplex Noise…）
│  │  ├─ 單一雜訊…（Solid Noise…）
│  │  └─ 差值雲（Difference Clouds） *
│  ├─ 圖樣（Pattern）
│  │  ├─ 拜爾矩陣…（Bayer Matrix…）
│  │  ├─ 棋盤…（Checkerboard…）
│  │  ├─ 繞射圖樣…（Diffraction Patterns…）
│  │  ├─ 格線…（Grid…）
│  │  ├─ 線性正弦波…（Linear Sinusoid…）
│  │  ├─ 迷宮…（Maze…）
│  │  ├─ 正弦…（Sinus…）
│  │  ├─ 螺旋…（Spiral…）
│  │  ├─ CML 瀏覽器…（CML Explorer…） *
│  │  ├─ Qbist…（Qbist…） *
│  │  ├─ 拼圖…（Jigsaw…） *
│  │  ├─ 格線（舊式）…（Grid (legacy)…） *
│  │  └─ 棋盤（舊式）…（Checkerboard (legacy)…） *
│  ├─ ──────────
│  ├─ Gfig 幾何圖…（Gfig…） *
│  ├─ Spyrogimp… *
│  ├─ 新登場集中線…（Line Nova…） *
│  ├─ 火山熔岩…（Lava…） *
│  ├─ 球體設計工具…（Sphere Designer…） *
│  └─ 電路紋…（Circuit…） *
├─ 網頁（Web）
│  ├─ 半整平…（Semi-Flatten…）
│  └─ 影像地圖編輯器…（Image Map…） *
├─ ──────────
├─ 動畫（Animation）
│  ├─ 取消最佳化（Unoptimize） *
│  ├─ 同心波紋…（Waves…） *
│  ├─ 尋找背景（Find Backdrop） *（僅實驗版功能啟用時）
│  ├─ 移除背景（Remove Backdrop） *（僅實驗版功能啟用時）
│  ├─ 播放…（Playback…） *
│  ├─ 旋轉球體…（Spinning Globe…） *
│  ├─ 最佳化（GIF）（Optimize for GIF） *
│  ├─ 最佳化（差異）（Optimize Difference） *
│  ├─ 混合…（Blend…） *
│  ├─ 漣波起伏…（Rippling…） *
│  └─ 燒入…（Burn-In…） *
└─ 開發（Development）
   ├─ 外掛插件範例（Plug-In Examples）
   │  └─ 〔依已載入的範例外掛而定〕
   ├─ Python-Fu
   │  └─ Python Console *
   └─ Script-Fu
      ├─ Refresh Scripts *
      ├─ Script-Fu Console *
      └─ Start Server… *
```

## 視窗（Windows）

```text
視窗（Windows）
├─ 最近關閉的面板（Recently Closed Docks）
│  └─ 〔最近關閉的面板〕
├─ 浮動面板（Dockable Dialogs）
│  ├─ 工具選項（Tool Options）
│  ├─ 裝置狀態（Device Status）
│  ├─ ──────────
│  ├─ 圖層（Layers）
│  ├─ 色版（Channels）
│  ├─ 路徑（Paths）
│  ├─ 顏色映射表（Colormap）
│  ├─ 色階分佈圖（Histogram）
│  ├─ 選取範圍編輯器（Selection Editor）
│  ├─ 導覽（Navigation）
│  ├─ 復原步驟紀錄（Undo History）
│  ├─ 指標（Pointer）
│  ├─ 取樣點（Sample Points）
│  ├─ 對稱繪圖（Symmetry Painting）
│  ├─ ──────────
│  ├─ 顏色（Colors）
│  ├─ 筆刷（Brushes）
│  ├─ 繪圖動態（Paint Dynamics）
│  ├─ MyPaint 筆刷（MyPaint Brushes）
│  ├─ 圖樣（Patterns）
│  ├─ 漸層（Gradients）
│  ├─ 調色盤（Palettes）
│  ├─ 字型（Fonts）
│  ├─ 工具預設集（Tool Presets）
│  ├─ 緩衝區（Buffers）
│  ├─ ──────────
│  ├─ 影像（Images）
│  ├─ 文件紀錄（Document History）
│  ├─ 範本（Templates）
│  ├─ 錯誤訊息主控台（Error Console）
│  └─ 儀表板（Dashboard）
├─ 工具箱（Toolbox）／新增工具箱（New Toolbox）
├─ ──────────
├─ 〔已開啟的影像視窗〕
├─ ──────────
├─ 〔獨立面板視窗〕
├─ ──────────
├─ 隱藏各面板（Hide Docks）
├─ 顯示分頁（Show Tabs）
├─ 分頁位置（Tabs Position）
│  ├─ 頂端（Top）
│  ├─ 底部（Bottom）
│  ├─ 左邊（Left）
│  └─ 右邊（Right）
└─ 單視窗模式（Single-Window Mode）
```

## 求助（Help）

```text
求助（Help）
├─ 求助（Help）
├─ 情境求助說明（Context Help）
├─ 使用者手冊（User Manual）
│  ├─ 〔使用手冊目錄〕
│  ├─ 目次（Table of Contents） *
│  ├─ ──────────
│  ├─ 使用路徑（Using Paths） *
│  ├─ 基本概念（Basic Concepts） *
│  ├─ 如何使用對話方塊（How to Use Dialogs） *
│  ├─ 將影像上傳網路的事前準備（Preparing your Images for the Web） *
│  ├─ 建立和運用選取範圍（Create and Use Selections） *
│  ├─ 數位相機照片的處理作業（Working with Digital Camera Photos） *
│  ├─ 繪製簡單物件（Drawing Simple Objects） *
│  └─ 製作、開啟和儲存檔案（Create, Open and Save Files） *
├─ 每日提示（Tip of the Day）
├─ 歡迎對話方塊（Welcome Dialog）
├─ ──────────
├─ 搜尋並執行命令（Search and Run a Command）
├─ ──────────
├─ GEGL Filter Browser *
├─ 外掛插件瀏覽器（Plug-In Browser） *
├─ 處理程序瀏覽器（Procedure Browser） *
├─ ──────────
├─ GIMP 線上文件（GIMP Online）
│  ├─ 官方網站（Main Web Site）
│  ├─ 使用手冊網站（User Manual Web Site）
│  ├─ 錯誤回報（Bug Reports）
│  └─ 開發者網站（Developer Web Site）
└─ 關於 GIMP（About GIMP）
```

## 原始碼依據

- 選單層級與排列順序取自 `menus/image-menu.ui.in.in` 和 `menus/dialogs-menuitems.ui.in`。
- 指令名稱與動態清單參考 `app/actions/`、`app/tools/` 和 `app/menus/`。
- 外掛與腳本參考 `plug-ins/`，繁中翻譯參考 `po/`、`po-plug-ins/` 和 `po-script-fu/` 下的 `zh_TW.po`。
