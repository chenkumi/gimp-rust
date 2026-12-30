# WASM 濾鏡外掛

第三方濾鏡編成 `.wasm`,放進偏好設定資料夾的 `plug-ins`(和行程外掛同一處),啟動時載入。介面是 `plugins/wit/filter.wit`(`gimp-rust:filter@0.1.0`),SDK 與範例在 `plugins/`。速度量測見 `prototypes/wasm-filter/README.md`。

## 寫一個外掛

1. 依 `plugins/examples/fast-blur` 建一個 `cdylib` crate,實作 `gimp_filter_sdk::Filter`,用 `export_filter!` 匯出。
2. `rustup target add wasm32-unknown-unknown`,在 `plugins/` 下 `cargo build --release --target wasm32-unknown-unknown`(`.cargo/config.toml` 預設開 SIMD)。
3. 把 `.wasm` 複製到 `plug-ins`,重開程式。

## 新濾鏡與替換

- `replaces` 留空是新濾鏡:名稱是外掛的 `id`,出現在 Filters 下。
- `replaces` 填內建名稱是替換實作:沿用內建的名稱、選單位置與 XCF 對應。要接受原本的全部參數(名稱與型態),新增的要有預設值。
- 替換實作**不會自動生效**:偏好設定檔要有一行 `filter-implementation.<名稱>=<id>`,例如 `filter-implementation.gimp:gaussian-blur-fir=example.fast-blur`。指定的實作不存在時用內建。

## 限制與安全

- 外掛沒有任何 import:碰不到檔案、網路與文件,只拿得到傳入的像素和參數。
- 每次呼叫最多 1 GiB 記憶體;算一個分塊最多 60 秒(查詢 5 秒)。超過、或外掛 panic,整個命令失敗,文件不變。
- 卡住的外掛要等到時間限制到了才會停,期間按取消不會立刻生效。
- 像素是非預乘的 RGBA f32。`margin` 回很大的值代表要整個圖層:此時每個分塊都會傳一次整層,大圖很慢。
- 參數只有布林、整數、浮點、字串、顏色;需要第二個圖層的濾鏡寫不出來,也就不能替換那類內建濾鏡。
- 沒有:縮小草稿預覽、「要加 alpha」的宣告、XCF 記錄實作版本。

## 尚未做

安裝與管理介面(打包格式、選用實作的畫面、授權與版本資訊)。

## 建置選項

宿主在 `gimp-engine-mem` 的 `wasm` feature;`app-core` 預設開啟(`wasm-plugins`)。引擎測試要加 `--features wasm` 才會跑到 `tests/wasm.rs`。範例改了之後,要重新建置並覆蓋 `crates/gimp-engine-mem/tests/data/fast_blur.wasm`。
