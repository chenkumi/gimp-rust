---
name: nsh-ui-test
description: 在 gimp-rust 的 NSH 前端(prototypes/nsh-canvas)寫或執行無視窗的 UI 測試——以使用者的步驟(按選單、輸入、代答檔案對話框)操作 App 並檢查畫面。新增或修改 nsh-canvas 的選單、對話方塊、分頁、檔案對話框、工具面板行為,或要重現 UI bug、驗證修正時使用;不要用 computer use 或請人手動點。
---

# nsh-canvas 的無視窗 UI 測試

`nsh-testing`(`D:\GitHub\nsh-main\crates\nsh-testing`)在沒有視窗的引擎上跑 App,維護一份視圖模型,讓測試像使用者一樣操作。
通用用法(選取器、步驟表、`EngineConfig`)看 `.agents/skills/nsh/references/rust-testing.md`;本檔只記**這個專案**的做法與陷阱。

## 什麼時候用

| 要驗的東西 | 用什麼 |
|---|---|
| 選單、對話方塊欄位連動、分頁新增 / 關閉、設定值與勾選、檔案對話框之後的流程 | **這個 skill 的 headless 測試**(首選,快、可重複) |
| 引擎行為(像素、色彩管理、XCF) | `crates/gimp-engine-mem/tests`,不要走 UI |
| 畫布實際畫出的像素(警告色重畫、縮圖殘影、視口) | headless 看不到(`Screen` 只有視圖結構);改測引擎層分塊版本號,或請使用者目視 |
| 原生 Windows 檔案對話框本身 | 不測;headless 以 `on_open_dialog` / `on_save_dialog` 代答 |

不要用 computer use 或 Codex 去操作 GUI 驗證能在 headless 驗的東西:原生對話框與選單關閉的時序會讓結果不可靠(曾因此誤判 bug 的成因)。

## 目錄與依賴

- 測試放 `prototypes/nsh-canvas/tests/*.rs`;測試資料放 `tests/data/`(例如 `1x1.png`,用 `include_bytes!`)。
- `Cargo.toml` 的 `[dev-dependencies]` 已有 `nsh-testing`、`nsh-engine`(皆為 path 依賴 `D:/GitHub/nsh-main/crates/...`)。
- `nsh-canvas` 是獨立 workspace,必須在 `prototypes/nsh-canvas` 下執行。

## 執行

```bash
export PATH="$PATH:$USERPROFILE/.cargo/bin:/d/LLVM/bin" CARGO_HOME='D:\cargo-home' LIBCLANG_PATH='D:\LLVM\bin' RUST_MIN_STACK=268435456
cd prototypes/nsh-canvas
cargo test --test open          # 只跑一個測試檔(建議;不要跑整個專案的測試)
```

- **第一次編譯要 10 分鐘以上**(dev 版編整套 NSH),前景指令會被轉到背景,用 Monitor 等輸出;之後增量編譯很快。
- 只跑改動到的測試檔,不跑 `cargo test` 全部。

## 寫一個測試

```rust
use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

let config = EngineConfig {
    viewport: Size::new(px(1280.0), px(800.0)),
    ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>())
};
let mut app = Headless::start(config).unwrap();
app.on_open_dialog(vec![path]).unwrap();   // 要在按 Open… 之前設定
app.first_render().unwrap();
app.press("File").unwrap();
app.press("Open…").unwrap();
app.wait_for("name-of-tab").unwrap();
```

參考 `tests/probe.rs`(最小範例)、`tests/open.rs`(檔案對話框流程)。

## 這個專案的陷阱

1. **一個測試檔一個行程。** App 的 `WORKSPACE`、`DISPLAY` 是行程內的 `static`;同一檔案的多個 `#[test]` 在同一行程的不同執行緒,會互相污染。要碰全域狀態的測試各放一個檔案(整合測試檔各自獨立行程),或同檔只放一個測試。
2. **App 一開始沒有文件。** 要先 `File › New…` 或代答 Open 對話框才有文件;許多選單項目在沒有文件時是停用的(`Entry::NeedsDoc`)。
3. **檔案對話框的結果由背景工作送回。** 一律用 `spawn_detached`(`src/lib.rs`)啟動,**不要**在選單項目的處理器裡直接 `spawn`:選單關閉會釋放擁有者、取消背景工作,對話框的答案就收不到(曾造成 Open / Save As / 選描述檔全部沒反應;`tests/open.rs` 鎖住這點)。
4. **選取器**:含冒號的文字要加前綴,例如 `text:Total: 5`;選單項目的文字照畫面寫(含 `…`,如 `Open…`)。分頁標題是不含副檔名的檔名。
5. **斷言文件狀態**用 `nsh_canvas::workspace()`(文件數、目前文件),斷言畫面用 `wait_for(...)` / `app.shows(...)`;步驟會等 App 安靜,不要 `sleep`。
6. **無視窗測試不掛載 GPU view**(畫布):看不到它的屬性(`MountItem::GpuView` / `ComponentProps` 都不會出現)。畫布何時重畫由 `gpu_view` 的 `serial` / `redraw` 屬性決定,這類問題(新分頁畫面殘影、顯示設定要關掉對話框才重畫)只能目視驗證。
7. 失敗訊息會列出畫面上的文字,先看它判斷是選取器錯還是行為錯。

## 修 UI bug 的流程

1. 先寫一個會失敗的 headless 測試重現(參考 `tests/open.rs`:它在 bug 存在時 5 秒內找不到新分頁)。
2. 修正後測試轉綠。
3. 想確認測試真的抓得到 bug:暫時還原修正、測試要失敗,再還原回來。
4. 測試與修正同一個 commit(訊息繁體中文)。

## 測試規範(沿用專案規則)

- 程式執行時訊息用英文,測試的斷言訊息也用英文;註解用繁體中文。
- 只測改動到的部分,不擴大測試範圍,不加不必要的案例。
