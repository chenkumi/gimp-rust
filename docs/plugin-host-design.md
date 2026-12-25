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

## 範圍外(第一版沒有)

讀寫其他圖層、建立圖層或影像、回呼引擎命令、進度回報、記憶體上限、非破壞性效果(XCF 存不了外掛效果)。
