# WASM 濾鏡外掛

第三方濾鏡編成 `.wasm`,打包後從 Edit > Preferences > Plug-ins 安裝,啟動時載入。開發中也可以直接把 `.wasm` 放進偏好設定資料夾的 `plug-ins`(和行程外掛同一處)。介面是 `plugins/wit/filter.wit`(`gimp-rust:filter@0.1.0`),SDK 與範例在 `plugins/`。速度量測見 `prototypes/wasm-filter/README.md`。

## 寫一個外掛

1. 依 `plugins/examples/fast-blur` 建一個 `cdylib` crate,實作 `gimp_filter_sdk::Filter`,用 `export_filter!` 匯出。
2. `rustup target add wasm32-unknown-unknown`,在 `plugins/` 下 `cargo build --release --target wasm32-unknown-unknown`(`.cargo/config.toml` 預設開 SIMD)。
3. 在 crate 目錄放 `manifest.toml`(與可選的 `i18n/zh_TW.tsv`),`python package.py examples/fast-blur` 打包成 `target/fast-blur.zip`。
4. 在偏好設定安裝,重開程式。

## 新濾鏡與替換

- `replaces` 留空是新濾鏡:名稱是外掛的 `id`,出現在 Filters 下。
- `replaces` 填內建名稱是替換實作:沿用內建的名稱、選單位置與 XCF 對應。要接受原本的全部參數(名稱與型態),新增的要有預設值。
- 替換實作**不會自動生效**:在 Preferences > Plug-ins 勾選 Use instead of the built-in filter(偏好設定 `filter-implementation.<名稱>=<id>`)。指定的實作不存在時用內建。

## 限制與安全

- 外掛沒有任何 import:碰不到檔案、網路與文件,只拿得到傳入的像素和參數。
- 每次呼叫最多 1 GiB 記憶體;算一個分塊最多 60 秒(查詢 5 秒)。超過、或外掛 panic,整個命令失敗,文件不變。
- 卡住的外掛要等到時間限制到了才會停,期間按取消不會立刻生效。
- 像素是非預乘的 RGBA f32。`margin` 回很大的值代表要整個圖層:此時每個分塊都會傳一次整層,大圖很慢。
- 參數只有布林、整數、浮點、字串、顏色;需要第二個圖層的濾鏡寫不出來,也就不能替換那類內建濾鏡。
- 沒有:縮小草稿預覽、「要加 alpha」的宣告。

## 套件格式

zip,內含:

| 檔案 | 內容 |
|---|---|
| `manifest.toml` | `id`、`version`、`author`、`license`、`interface`(目前 `0.1.0`),每項一行 `名稱 = "值"`(只讀這種寫法)|
| `filter.wasm` | 外掛(64 MiB 以內)|
| `i18n/zh_TW.tsv` | 可選;`英文<TAB>譯文`,只補內建表沒有的字串,不支援 `{}` |

- `id` 只能用 `a-z`、`0-9`、`.`、`-`、`_`(當資料夾名稱),要和外掛自己回報的一致。
- 裝到 `plug-ins/<id>/`;同代號再裝一次就是更新。安裝、啟用、移除都在**重新啟動**後生效。
- 安裝時會在沙箱裡載入一次:介面版本不合、或替換品的參數和內建對不上就拒絕。
- 套件沒有簽章;來源由使用者自己判斷。`author` 與 `license` 是套件自己宣稱的。

## XCF 的紀錄

非破壞性濾鏡用到外掛時,XCF 多存一個影像 parasite(`gimp-rust-meta:filter-plugins`:程序名稱、外掛代號、版本),GIMP 會原樣保留。開檔時和目前的狀態比對,版本不同、改用內建、或外掛不在(該濾鏡會被移除)就在狀態列提示。反過來的情況(用內建存、現在改用外掛)不提示。

## 建置選項

宿主在 `gimp-engine-mem` 的 `wasm` feature;`app-core` 預設開啟(`wasm-plugins`)。引擎測試要加 `--features wasm` 才會跑到 `tests/wasm.rs`。範例改了之後,要重新建置並覆蓋 `crates/gimp-engine-mem/tests/data/fast_blur.wasm`。
