# GIMP 檔案格式讀寫清單

依本機 `D:\GitHub\gimp-master` 的 GIMP 3.3.1 開發版原始碼整理，涵蓋影像主選單可開啟、儲存或匯出的格式。若要保留圖層與可編輯的專案內容，請儲存為 **XCF**。製作 PNG、JPEG、PSD 等檔案則使用「匯出」。

- **讀取**指開啟或匯入影像。**寫入**區分「儲存」與「匯出」。**—** 表示沒有對應功能。
- 表中列出原始碼支援的能力。實際可用格式取決於建置選項、外掛及編解碼器，未逐一在 Windows 安裝版實測。能雙向讀寫也不保證完整保留原格式的所有功能。
- 副檔名省略開頭的點。表末另列相機 RAW 副檔名。未列入捷徑、擴充套件，以及只能從資源管理介面匯入的檔案。

| 類別 | 格式 | 副檔名 | 讀取 | 寫入 | 備註 |
|---|---|---|:---:|:---:|---|
| GIMP 專案 | XCF | xcf | ✓ | 儲存 | 原生專案格式 |
| GIMP 專案 | XCF + gzip | xcf.gz、xcfgz | ✓ | 儲存 | 壓縮專案 |
| GIMP 專案 | XCF + bzip2 | xcf.bz2、xcfbz2 | ✓ | 儲存 | 壓縮專案 |
| GIMP 專案 | XCF + XZ | xcf.xz、xcfxz | ✓ | 儲存 | 壓縮專案 |
| 常用影像 | JPEG | jpg、jpeg、jpe | ✓ | 匯出 | |
| 常用影像 | PNG | png | ✓ | 匯出 | |
| 常用影像 | GIF | gif | ✓ | 匯出 | 支援動畫 |
| 常用影像 | WebP | webp | ✓ | 匯出 | 需 WebP 程式庫 |
| 常用影像 | TIFF | tif、tiff | ✓ | 匯出 | |
| 常用影像 | BMP | bmp | ✓ | 匯出 | |
| 常用影像 | HEIF / HEIC | heif、heic | ✓ | 匯出 | 需 libheif 與 HEVC 編解碼器 |
| 常用影像 | AVIF | avif | ✓ | 匯出 | 需 libheif 與 AV1 編解碼器 |
| 常用影像 | JPEG XL | jxl | ✓ | 匯出 | 需 libjxl |
| 常用影像 | JPEG 2000 | jp2、j2k、j2c、jpc | ✓ | 匯出 | 需 OpenJPEG |
| 常用影像 | HEIF / JPEG 2000 | hej2 | ✓ | 匯出 | 需 libheif 與對應編解碼器 |
| 常用影像 | HEIF / AVC | avci | ✓ | — | 需 libheif 與 AVC 解碼器 |
| 常用影像 | MPO | mpo | ✓ | — | 多張影像封裝 |
| 常用影像 | QOI | qoi | ✓ | 匯出 | 需啟用 QOI 外掛 |
| 繪圖軟體 | Adobe Photoshop | psd、psb | ✓ | 匯出 | PSB 為大型文件格式 |
| 繪圖軟體 | OpenRaster | ora | ✓ | 匯出 | Python 外掛 |
| 繪圖軟體 | Krita | kra | ✓ | — | Python 外掛 |
| 繪圖軟體 | PaintShop Pro | psp、tub、pspimage、psptube | ✓ | — | 匯出功能尚未啟用 |
| 文件與向量 | PDF | pdf | ✓ | 匯出 | 讀取使用 Poppler，匯出需 Cairo PDF |
| 文件與向量 | SVG | svg | ✓ | 匯出 | |
| 文件與向量 | PostScript / EPS | ps、eps | ✓ | 匯出 | 需啟用 Ghostscript 外掛 |
| 文件與向量 | Windows Metafile | wmf、apm | ✓ | — | 需 libwmf |
| 動畫 | APNG | apng | ✓ | — | PNG 匯出器未註冊 APNG 匯出 |
| 動畫 | MNG | mng | ✓ | 匯出 | 需 libmng |
| 動畫 | Autodesk Animator | fli、flc | ✓ | 匯出 | |
| 攝影與影視 | 相機 RAW | 見下方清單 | ✓ | — | 需可用的 RAW 載入器 |
| 攝影與影視 | OpenEXR | exr | ✓ | 匯出 | 讀取需 OpenEXR，匯出使用 GEGL 的 exr-save |
| 攝影與影視 | Radiance RGBE | hdr | ✓ | 匯出 | 使用 GEGL |
| 攝影與影視 | Cineon | cin | ✓ | — | |
| 攝影與影視 | Digital Picture Exchange | dpx | ✓ | — | |
| 攝影與影視 | Seattle FilmWorks | sfw | ✓ | — | |
| 科學與資料 | DICOM | dcm、dicom | ✓ | 匯出 | |
| 科學與資料 | FITS | fit、fits | ✓ | 匯出 | 需 CFITSIO |
| 科學與資料 | SRTM 高程資料 | hgt、hgt.zip | ✓ | — | 可讀取 ZIP 壓縮的 HGT |
| 科學與資料 | 原始像素資料 | data | ✓ | 匯出 | 需指定像素排列等參數 |
| 科學與資料 | 原始像素資料 | raw | — | 匯出 | 此列僅指像素資料，相機 RAW 另列 |
| 科學與資料 | HRZ | hrz | ✓ | — | |
| 圖示與游標 | Windows 圖示 | ico | ✓ | 匯出 | |
| 圖示與游標 | Windows 游標 | cur、ani | ✓ | 匯出 | ANI 為動畫游標 |
| 圖示與游標 | Apple 圖示 | icns | ✓ | 匯出 | |
| 圖示與游標 | X11 游標 | xmc | ✓ | 匯出 | 需 Xcursor |
| 遊戲與材質 | DirectDraw Surface | dds | ✓ | 匯出 | |
| 遊戲與材質 | Targa | tga | ✓ | 匯出 | |
| 遊戲與材質 | Targa 其他副檔名 | vda、icb、vst | ✓ | — | 可改用 tga 匯出 |
| 遊戲與材質 | PlayStation TIM | tim | ✓ | 匯出 | |
| 遊戲與材質 | PAA | paa | ✓ | — | |
| 遊戲與材質 | PVR | pvr | ✓ | — | |
| 遊戲與材質 | KiSS CEL | cel | ✓ | 匯出 | |
| 其他點陣格式 | Netpbm / PFM | pnm、ppm、pgm、pbm、pam、pfm | ✓ | 匯出 | |
| 其他點陣格式 | Farbfeld | ff | ✓ | 匯出 | |
| 其他點陣格式 | PCX | pcx、pcc | ✓ | 匯出 | |
| 其他點陣格式 | DCX | dcx | ✓ | — | |
| 其他點陣格式 | Alias Pix | pix、matte、mask、alpha、als | ✓ | 匯出 | |
| 其他點陣格式 | SGI | sgi、rgb、rgba、bw、icon | ✓ | 匯出 | |
| 其他點陣格式 | Sun Raster | im1、im8、im24、im32、rs、ras、sun | ✓ | 匯出 | |
| 其他點陣格式 | X Bitmap | xbm、icon、bitmap | ✓ | 匯出 | |
| 其他點陣格式 | X PixMap | xpm | ✓ | 匯出 | 需 libXpm |
| 其他點陣格式 | X Window Dump | xwd | ✓ | 匯出 | |
| 其他點陣格式 | Amiga IFF | iff、ilbm、lbm、acbm、ham、ham6、ham8 | ✓ | — | |
| 其他點陣格式 | MacPaint | mac、pntg | ✓ | — | |
| 其他點陣格式 | Dr. Halo | cut | ✓ | — | |
| 其他點陣格式 | CALS | cal、cals | ✓ | — | |
| 其他點陣格式 | Group 3 傳真 | g3 | ✓ | — | |
| 其他點陣格式 | Wireless Bitmap | wbmp | ✓ | — | |
| 其他點陣格式 | Nokia OTA Bitmap | otb | ✓ | — | |
| GIMP 資源 | 筆刷 | gbr | ✓ | 匯出 | |
| GIMP 資源 | 動態筆刷 | gih | ✓ | 匯出 | |
| GIMP 資源 | 圖樣 | pat | ✓ | 匯出 | |
| 程式與文字 | C 原始碼 | c | — | 匯出 | |
| 程式與文字 | C 標頭檔 | h | — | 匯出 | |
| 程式與文字 | HTML 表格 | html、htm | — | 匯出 | |
| 程式與文字 | 彩色 XHTML | html、xhtml | — | 匯出 | Python 外掛 |
| 程式與文字 | ASCII 文字藝術 | txt、ansi、text | — | 匯出 | 需 AAlib |

## 相機 RAW 副檔名

GIMP 可透過 LibRaw、darktable 或 RawTherapee 載入相機 RAW。以下是原始碼登記的副檔名，實際支援的相機型號依載入器及版本而定。

- Canon：cr2、cr3、crw
- Nikon：nef、nrw
- Sony：arw、sr2、srf
- Fujifilm：raf
- Olympus：orf
- Panasonic：raw、rw2
- Pentax：pef、raw
- Hasselblad：3fr、fff
- Kodak：dc2、dcr、k25、kc2、kdc
- Phase One：cap、iiq
- Minolta：mdc、mrw
- Sinar：cs1、ia、sti
- Adobe Digital Negative：dng
- 其他：ari、bay、cin、cine、erf、mef、mos、pxn、qtk、rdc、rwl、srw、x3f

## 原始碼依據

- 專案與資源格式見 `app/xcf/xcf.c`、`app/file-data/file-data.c` 和 `plug-ins/common/file-compressor.c`。
- 讀取及匯出功能以 `plug-ins/common/file-*.c`、`plug-ins/file-*/` 和 `plug-ins/python/` 中實際註冊的程序為準。
- 相機 RAW 清單見 `plug-ins/file-raw/file-raw-formats.h`。選配元件見 `plug-ins/meson.build`、`plug-ins/common/meson.build` 和 `plug-ins/python/meson.build`。
