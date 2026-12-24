# 色彩管理後續三項計畫

> **現況(2026-12-25)**:A、B、C 三項都已完成(`c790e79`、`12ec72e`、`1a0f1b2`、`363ab26`)。內文是規劃當時的記錄。

接在 `docs/gimp_new_file_phase3_design.md` 之後。順序:A → B → C。每個步驟是一次獨立的 commit,commit 前跑該步驟動到的測試(不跑整個專案的測試)。
動手前先讀對應的 GIMP 原始碼,無法對齊的寫在程式註解與設計文件。

## A. 新增影像:模擬意圖與黑點補償(小)

**目標**:File › New 進階區選了「Soft-proof profile」之後,可以直接設模擬的顯色對應目標與黑點補償(對齊 GIMP 範本的 `simulation-intent`、`simulation-bpc`,
`gimptemplateeditor.c`、`gimpimage-new.c`)。

| 步驟 | 內容 | 驗收 |
|---|---|---|
| A1 | `NewDraft` 加 `sim_intent`、`sim_bpc`(預設相對比色、關);進階區在**選了模擬描述檔時**才多出「意圖」下拉與「黑點補償」開關(介面規則:不放停用的欄位);建立文件後的 `SetSimulation` 帶這兩個值 | 編譯;人工:選描述檔才出現兩列、建好後 Display intents… 下半顯示相同的值 |

引擎不動。沒有新測試(UI 只傳值,引擎的 `SetSimulation` 已有測試)。

## B. 色域警告色(小到中)

**GIMP 事實**:`out-of-gamut-color`(`libgimpconfig/gimpcolorconfig.c`)預設是**洋紅(magenta)**;我們現在用 Little CMS 預設的灰,**這是與 GIMP 的差異,不只是不能自訂**。
GIMP 以 `cmsSetAlarmCodes` 設警告碼,內容是 sRGB 的 u16(`gimpwidgetsutils.c`)。

| 步驟 | 內容 | 驗收 |
|---|---|---|
| B1 | 引擎:`SoftProof` 加警告色 `alarm: [u8; 3]`(sRGB,預設洋紅);`DisplayXform` 在建立轉換前以 `ThreadContext::set_alarm_codes`(16 個 u16,其餘補 0)設定;更新 `tests/profile.rs` 的色域警告測試(預期洋紅,再測自訂色) | `cargo test -p gimp-engine-mem --test profile` |
| B2 | NSH:Display intents… 對話方塊加「Out of gamut color」十六進位欄(沿用顏色分頁的十六進位欄元件與 `FIELD_*` 常數);設定存在全應用共用的顯示設定(GIMP 放在偏好設定);色域警告開著才顯示 | 編譯;人工:改色後畫面的警告色跟著變 |

注意:警告碼是**輸出(螢幕)色彩空間**的值;螢幕描述檔不是 sRGB 時,GIMP 的做法同樣是直接給 sRGB 數值(它的註解寫明如此),我們照做並在註解標明。

## C. 非線性浮點文件(大)

**GIMP 事實**(`libgimpbase/gimpbaseenums.h`、`app/xcf/xcf-load.c`、`app/gegl/gimp-babl.c`):精度有 `HALF/FLOAT × LINEAR / NON_LINEAR / PERCEPTUAL`,
XCF 編號 500 / 550 / 575(半精度)、600 / 650 / 675(單精度)。我們的非線性整數已把 150 與 175 都當作 sRGB 曲線,浮點照同樣處理(550/575、650/675 → 非線性,sRGB 曲線)。
`NON_LINEAR` 與 `PERCEPTUAL` 的差別(`gimp-babl.c`)在動手前再讀一次,若有實質差異要記在文件。

**現況**:浮點文件被限制為「線性傳遞函數 + 線性光混合」,所有浮點路徑(`fcomp.rs`、`blend_px_f32`、筆刷、變形、濾鏡)都假設存的是線性值(`Light::Raw`)。

**設計**:非線性浮點 = 儲存是 sRGB 編碼的 f32(`Light::Srgb`),混合仍在線性光。與非線性 16 位元整數同一個模型,差別只在值是浮點、不截斷到 0–1。
所以不引入新的混合空間,只讓 f32 路徑也走「解碼 → 線性混合 → 編碼」。

| 步驟 | 內容 | 驗收 |
|---|---|---|
| C1 | **盤點**:列出所有 f32 路徑對 `Light::Raw` 的假設(`grep Light::`、`raw`、`fcomp`、`color_px`、`flatten_f32`、`blend_px_f32`、`paste_f32`、`transform`、`procs` 的浮點分支、`colormgmt`),寫成清單放進設計文件;同時讀 `gimp-babl.c` 確認 550/575 的語意 | 清單與結論寫入文件,無程式變更 |
| C2 | **型別與格式**:`NewDocument` 允許 F16/F32 + sRGB 傳遞函數(混合空間仍須線性光);XCF 讀寫編號 550 / 575 / 650 / 675(寫出用 550 / 650);`State::light()` 對 F16/F32 + Srgb 回 `Light::Srgb`;New 對話方塊的 Gamma 對浮點解鎖(不再強制線性) | `tests/float.rs` 增加非線性案例:建立、XCF 往返、拒絕感知混合 |
| C3 | **合成與讀取**:`fcomp::compose_tile` 與 `flatten_f32` 依 `Light` 解碼 / 編碼(浮點不截斷:解碼用延伸的 sRGB 曲線,對負值與大於 1 的值對稱處理——GIMP 的 babl 做法在動手時讀 babl 原始碼確認);顏色入口 `color_px` 與選取器的值依 `Light` 轉換 | 非線性與線性浮點文件填同一顏色後,`flatten`(線性輸出)相等;顯示分塊相等 |
| C4 | **編輯操作**:筆刷、填色、油漆桶、選取混合、翻轉貼上、變形、Invert / Offset / Blur 的浮點分支逐一檢查 `Light`(濾鏡在線性光或編碼值上做,對齊 U8 非線性路徑已有的行為);補 `supports_float` 的必要項 | `tests/float.rs` 對每個操作各一個非線性案例,與線性案例的結果在容差內一致 |
| C5 | **色彩管理**:`colormgmt::convert` 對非線性浮點用文件本身的描述檔(不做線性版本),格式 `RGBA_FLT`;顯示轉換不變 | `tests/profile.rs` 加非線性 F32 / F16 的轉換往返 |
| C6 | **收尾**:設計文件更新(進度、未對齊項);重測 8 位元基準確認沒有退步(舊版 vs 現在交錯各 3 輪);全專案 NSH 人工驗證一次 | 基準不退步 |

**風險**:
- f32 路徑散在多處,C1 的盤點決定 C3、C4 的實際大小;若 C1 發現改動面遠超預期,先停下來回報,不硬做。
- 浮點非線性的負值與超過 1 的值要有明確定義(延伸曲線);選錯會讓 HDR 值在往返時走樣。測試要鎖住具體數值。
- 半精度(F16)只在輸入與 XCF 讀寫量化的限制不變。

## 範圍外

模擬意圖 / 黑點補償以外的範本欄位、`simulation-optimize` 等偏好設定、U32 精度、8 位元以外的感知混合空間。
