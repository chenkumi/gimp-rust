# 併入項目遺漏子功能的實作計畫

2026-12-30。範圍是 `todo-deferred.md` 第 16 節的 9 項。已讀過對應的 GIMP 原始碼;下列位置相對於 `D:\GitHub\gimp-master\app`。

## 結論

| 編號 | 項目 | 建議 | 規模 |
|---|---|---|---|
| 9-17 | 精度轉換的抖色 | 做 | S–M |
| 9-40 | 漸層編輯:再置中、端點顏色載入 / 儲存 | 做 | S |
| 8-24 | 描邊的 Emulate brush dynamics | 做 | S–M |
| 9-28 | 筆刷、調色盤以影像開啟 | 做 | S |
| 9-35 | 資源的 Show in File Manager、筆刷的 Copy location | 做 | S |
| 9-33 | 儀表板記錄 | 做(CSV 簡化版) | S |
| 9-30 | Documents 面板重建縮圖 | 不做 | — |
| 10-15 | Debugging 偏好頁 | 不做 | — |
| 10-24 | RAW 匯入 | 不在本計畫 | — |

建議不做 / 不列入的理由:

- **9-30**:本程式的開檔紀錄不存縮圖,沒有東西可重建。要做得先加縮圖儲存,那是另一項功能。
- **10-15**:GIMP 自己在 Windows 上沒有這一頁(`dialogs/preferences-dialog.c` 的 `#ifndef G_OS_WIN32`),內容是 Unix 的 backtrace 政策。
- **10-24**:剩下的只有 RAW,就是 5-18(外部阻礙:要外部 RAW 處理程式)。
- **9-33**:GIMP 的記錄是給 GIMP 開發者分析效能用的 XML(`widgets/gimpdashboard.c` 的 `gimp_dashboard_log_*`),內容綁定 GIMP 內部變數,照搬沒有讀取端。

## 實作項目

依順序執行,每項完成即跑該模組的測試與 clippy,各自一個 commit。

### 1. 9-17 精度轉換抖色(P2)

GIMP 行為:
- 只在位元數降低且目標 ≤ 8 位元時提供(`dialogs/convert-precision-dialog.c`,`CONVERT_PRECISION_DIALOG_MAX_DITHER_BITS` = 8)。
- 三個選項:圖層、文字圖層、通道與遮罩,預設都是 None(`config/gimpdialogconfig.c`)。
- 抖色是 `gegl:dither`,階數 `1 << 位元數`,先抖色再轉格式(`core/gimplayer.c`)。

做法:
- 引擎已有 `gegl:dither`(`colorprocs.rs` 的 `dither_pixels`),`convert_precision` 直接使用。
- `Command::ConvertPrecision` 與對應的 `Intent` 加抖色方法。
- 前端:目前選單點了就轉換;符合條件時改為開一個小表單(圖層、文字圖層兩個下拉),其他情況維持直接轉換。
- 不做「通道與遮罩」:本引擎的遮罩與通道固定 8 位元(13-14),沒有可抖的來源。寫進註解。

測試:16 位元漸層轉 8 位元,None 與今天的結果逐位元組相同;Floyd-Steinberg 與直接呼叫 `gegl:dither` 一致;升位元時忽略抖色。

### 2. 9-40 漸層編輯(P3)

GIMP 行為(`actions/gradient-editor-commands.c`、`core/gimpgradient.c`):
- 再置中:選取範圍內每段的 `middle = (left + right) / 2`。
- 左端點顏色可取自:左鄰段右端、本段右端、前景、背景、10 個儲存格;右端點對稱。
- 可把端點顏色存進 10 個儲存格(`GRAD_NUM_COLORS`)。

做法:
- `gimp_engine::gradient` 加 `recenter`;漸層工具的命令表加 `recenter`、鄰段 / 端點兩種載入、儲存格的存與取。
- 前景 / 背景已有(Left/Right from FG,及端點色類型),不重做。
- 儲存格只在本次執行期間保留;動手前確認 GIMP 是否跨次保存。

測試:各操作對兩段以上漸層的端點值;首段的左鄰段是末段(照 GIMP 的環狀串接,動手時以原始碼確認)。

### 3. 8-24 Emulate brush dynamics(P3)

GIMP 行為(`paint/gimppaintcore-stroke.c`):預設關。開啟時,每條筆劃前 1/3 壓力由 0 升到 1、後 1/3 由 1 降到 0,速度沿全程由 0 升到 1,方向取相鄰點。斜坡依「點的序號」計算,路徑的點是先以 1.0 像素精度內插過的(`gimp_stroke_interpolate`)。

做法:
- `Command::StrokeWithBrush` 加 `emulate_dynamics`。
- `apply/paint.rs` 的 `stroke_lines` 目前只送頂點且壓力固定 1:開啟時先把折線依約 1 像素重新取樣,再套上述斜坡。關閉時行為不變。
- 描邊對話框加開關。

測試:開啟時筆劃兩端比中段細(用壓力影響大小的筆刷動態);關閉時像素與今天相同。

### 4. 9-28、9-35 資源面板(P3,一起做)

做法(都在 `nsh-canvas/src/docks.rs`):
- `resource_entries` 加 *Show in File Manager*,沿用 `dialogs.rs` 開資料夾並選取檔案的那段。
- 筆刷面板的選單補上 `resource_entries`(Copy location、Show in File Manager)。
- *Open as image* 擴到筆刷(筆尖灰階或彩色圖)與調色盤(色格排成影像);調色盤的排版先讀 GIMP `actions/data-commands.c` 再定,讀不到對應行為就不做並回報。
- 沒有自己檔案的內建資源,沿用現有訊息 `This resource has no file of its own`。

測試:無視窗測試確認選單項目存在;開影像後的尺寸與一個取樣像素。

### 5. 9-33 儀表板記錄(CSV 簡化版)

開始 / 停止,每秒把面板上的數值寫一列 CSV。與 GIMP 的 XML 記錄格式不同(刻意:那份格式綁定 GIMP 內部變數)。

## 時間

項目 1–4 我自己做約 2–3 小時,大部分花在前端編譯與測試。

## 決定(2026-12-30)

- 9-30、10-15 改標「不做」。
- 9-33 做 CSV 簡化版。

## 結果(2026-12-30)

項目 1–5 全部完成。與計畫不同的地方:

- 9-28:GIMP 只有筆刷與圖樣有「以影像開啟」(`actions/brushes-actions.c`、`patterns-actions.c`),調色盤沒有,所以沒做。
- 8-24:GIMP 依「點的序號」分配斜坡,它的點來自曲線細分,直線上只有少數幾點(計畫裡說「以 1.0 像素精度內插」是誤讀,那是細分的容許誤差)。這裡改為每 1 像素取一點,斜坡依長度分布。第一點的方向沒有照 GIMP 取第二點的值。

