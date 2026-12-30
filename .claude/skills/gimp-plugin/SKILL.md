---
name: gimp-plugin
description: Use when writing, changing or debugging a WASM filter plug-in for gimp-rust, or changing the plug-in interface, SDK, host or package format.
---

# gimp-rust 濾鏡外掛

完成 = 外掛(或改過的宿主)建得起來、在引擎裡實際載入執行過、結果確認過。只建置成功不算。

## 先讀哪裡

| 要做的事 | 讀 |
|---|---|
| 寫一個濾鏡 | `manual/plugin-development.md`(範例、參數、限制);`plugins/sdk/src/lib.rs` |
| 介面、宿主、套件格式、XCF 紀錄 | `docs/wasm-plugin.md`;`plugins/wit/filter.wit`;`crates/gimp-engine-mem/src/{nbhd/wasm.rs,plugin_package.rs,plugin_record.rs}` |

Python 或執行檔的行程外掛是另一套系統(`docs/plugin-host-design.md`)。

## 建置與驗證

```bash
export PATH="$PATH:$USERPROFILE/.cargo/bin" CARGO_HOME='D:\cargo-home'
cd plugins   # .cargo/config.toml 在這裡開 SIMD;從別處建置會沒有 SIMD,模糊類慢約 1.5 倍
cargo build --release --target wasm32-unknown-unknown
cargo clippy --release --target wasm32-unknown-unknown
python -I package.py examples/<名稱>
```

宿主在 `gimp-engine-mem` 的 `wasm` feature,少了 `--features wasm` 外掛測試會靜默地什麼都不跑:

```bash
cargo test --release -p gimp-engine-mem --features wasm --test wasm --test plugin_package --test implementations
```

驗證新濾鏡:寫一個暫時的引擎測試,`load_plugins` 載入含 `.wasm` 的暫存資料夾,用名稱(新濾鏡是 `plugin:<id>`)套到**有細節的影像**(自己產生棋盤格,見 `tests/wasm.rs`)。`tests/data/gimp_dropshadow.xcf` 的作用中圖層是整片單色,模糊類套上去不會改變,會誤判成沒執行。驗完刪掉暫時測試。取代型的要和內建結果比對;內建高斯模糊在 σ≥1 預設走 IIR,要比 FIR 就指定 `filter` = 1。

偏好設定頁改動用 `prototypes/nsh-canvas/tests/plugins.rs`(見 `nsh-ui-test` skill)。

## 容易出錯的地方

- **全域登記**:`load_plugins`、`choose_implementations` 是行程內的 static,而且只影響之後建立的 `MemEngine`。用到它們的測試各自放一個測試檔。
- **改了範例或 WIT**:重建後覆蓋 `crates/gimp-engine-mem/tests/data/fast_blur.wasm`,並重新打包覆蓋 `prototypes/nsh-canvas/tests/data/fast-blur.zip`,否則測試跑的是舊外掛。
- **改 WIT**:宿主(`nbhd/wasm.rs` 的 `bindgen!`)與 SDK 一起改;介面不相容時 `plugin_package.rs` 的 `INTERFACE`、各 `manifest.toml` 與兩份文件的版本號一起升。
- **取代型**:`params` 要涵蓋內建的每個參數(名稱與型態);先讀內建的宣告,不要憑印象列。型態是圖層或矩形的內建濾鏡,目前介面表達不了,不能取代。
- **引擎行為靠宣告**:是否逐像素、外擴多少、預設裁不裁切都由 `Procedure` 的方法決定。要改行為就改宣告,不要在引擎裡比對濾鏡名稱。
- **沙箱**:不要給 `Linker` 加任何 import;記憶體與時間上限保留。套件代號會變成資料夾名稱,改安裝邏輯時保留字元檢查。
- **使用者可見的行為改了**(參數控制項、限制、安裝步驟):`manual/plugin-development.md` 一起改。程式訊息用英文,中文加在 `crates/app-core/i18n/zh_TW.tsv`。
