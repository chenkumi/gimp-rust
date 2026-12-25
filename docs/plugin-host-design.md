# 外掛宿主(B1)

`PluginHost` 的第一版實作:**獨立行程**(`gimp-engine-mem/src/plugin_host.rs`)。外掛是執行檔或 `.py` 腳本,任何語言都能寫;當掉或卡住只影響那一次呼叫。

## 為什麼不是 WASM 或嵌入式直譯器

兩者都要引入大型依賴並定義像素存取的綁定;獨立行程只用標準函式庫與 `serde_json`,腳本直接用系統的 Python。代價是每次呼叫要啟動行程、複製像素。需要沙箱或即時效果時再加第二個宿主,`PluginHost` 介面不變。

## 安裝位置

`%APPDATA%/gimp-rust/plug-ins`(其他平台 `$XDG_CONFIG_HOME/gimp-rust/plug-ins`)下的檔案:Windows 是 `.exe` 與 `.py`,其他平台是任何可執行檔與 `.py`。啟動時掃描一次。**外掛是一般程式,有使用者的全部權限**(同 GIMP);只放自己信任的檔案。

## 協定

1. `外掛 --query`:stdout 印出一個 JSON。

   ```json
   {"procedures": [{"name": "negate", "label": "Negate", "params": [
     {"name": "amount", "label": "Amount", "type": "float", "default": 1.0, "range": [0, 1]}]}]}
   ```

   `type` 是 `float`、`int`、`bool`、`string`。程序在引擎裡的名稱是 `plugin:<name>`。

2. `外掛 --run <name>`:stdin 是一行 JSON,接著 `width × height × 每像素位元組` 的像素(非預乘 RGBA,列優先,多位元組為小端)。

   ```json
   {"args": {"amount": 0.5}, "width": 640, "height": 480, "format": "rgba8", "linear": false}
   ```

   `format` 是 `rgba8`、`rgba16`、`rgba-f32`(半精度浮點文件也傳 `rgba-f32`);`linear` 表示像素值是線性光。stdout 寫回同樣大小的像素,結束碼 0。失敗時非 0,stderr 的最後一行是錯誤訊息。

範圍是作用中圖層(有選取時是選取外框);引擎負責依選取遮罩混合與 Undo。可以取消,超過 60 秒終止。

## 第二版協定(查詢回應帶 `"protocol": 2`)

用來讀寫其他圖層、呼叫引擎的程序、回報進度。`--run <name>` 時引擎先送一行標頭 `{"protocol":2,"args":…,"layer":作用中圖層,"width","height","format","linear"}`,**不附像素**;之後外掛在 stdout 一行一個 JSON 訊息(帶 `bytes` 的後面接那麼多位元組),引擎在 stdin 回一行 `{"ok":true,…}` 或 `{"ok":false,"error":…}`。結束碼 0 = 完成。

| 訊息 | 回覆 |
|---|---|
| `{"op":"layers"}` | `layers`:`id`、`name`、`x`、`y`、`width`、`height`、`active`、`writable`(由上到下) |
| `{"op":"read","layer":id}` | `x`、`y`、`width`、`height`、`format`、`linear`、`bytes` + 像素 |
| `{"op":"write","layer":id,"bytes":N}` + 像素 | 範圍同 `read` |
| `{"op":"call","layer":id,"procedure":"gimp:invert","args":{…}}` | 執行完才回;不能呼叫其他外掛 |
| `{"op":"progress","fraction":0.5,"message":"…"}` | 不回覆 |

`layer` 省略時是作用中圖層。作用中圖層讀寫的範圍是選取外框,其他圖層是整層;寫入一律依選取遮罩混合。只能改沒有鎖定的點陣圖層。整次套用是一個復原步驟,失敗時全部不生效。

## 資源限制

60 秒逾時、可取消。記憶體上限只在 Windows 實作(Job Object,含子行程),預設 4096 MiB,程序可在查詢回應用 `max_memory_mib` 另訂。

## 範圍外

建立圖層或影像、讀寫遮罩與通道、非破壞性效果(XCF 存不了外掛效果)、非 Windows 的記憶體上限。
