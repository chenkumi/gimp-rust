# 濾鏡外掛開發

你可以自己寫濾鏡,或用更好的演算法取代內建濾鏡,不需要重新編譯主程式。外掛用 Rust 撰寫,編成 WASM(`.wasm`),打包成一個 zip 給別人安裝。

外掛在沙箱裡執行:碰不到檔案、網路和你的文件,只拿得到主程式交給它的像素與參數。

## 準備

- 本專案的原始碼(外掛的 SDK 在 `plugins/sdk`)
- Rust(支援 edition 2024 的版本),並加上 WASM 目標:

  ```
  rustup target add wasm32-unknown-unknown
  ```

- Python 3(只用來打包)

## 寫第一個濾鏡

下面的濾鏡把影像往指定顏色染。

**1. 建立專案。** 在 `plugins/examples/` 下建立 `tint` 目錄。

`plugins/examples/tint/Cargo.toml`:

```toml
[package]
name = "tint"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
gimp-filter-sdk = { path = "../../sdk" }
```

再把它加進 `plugins/Cargo.toml` 的清單:

```toml
members = ["sdk", "examples/fast-blur", "examples/tint"]
```

**2. 寫程式。** `plugins/examples/tint/src/lib.rs`:

```rust
use gimp_filter_sdk::{export_filter, number, Arg, Filter, Info, Param, Value, Window};

struct Tint;

impl Filter for Tint {
    fn describe() -> Info {
        Info {
            id: "acme.tint".into(),
            version_major: 1,
            version_minor: 0,
            label: "Tint".into(),
            replaces: None,
            params: vec![
                Param { name: "amount".into(), label: "Amount".into(), default: Value::Number(0.5), range: Some((0.0, 1.0)) },
                Param { name: "color".into(), label: "Color".into(), default: Value::Color((1.0, 0.0, 0.0, 1.0)), range: None },
            ],
            linear: false,
            pointwise: true,
        }
    }

    fn run(args: &[Arg], window: Window<'_>, out: &mut [[f32; 4]]) {
        let amount = number(args, "amount", 0.5) as f32;
        let color = args.iter().find_map(|a| match a.value {
            Value::Color(c) if a.name == "color" => Some([c.0, c.1, c.2]),
            _ => None,
        });
        let color = color.unwrap_or([1.0, 0.0, 0.0]);
        let width = window.job.out_width as usize;
        for (i, pixel) in out.iter_mut().enumerate() {
            let source = window.get((i % width) as i32, (i / width) as i32);
            for c in 0..3 {
                pixel[c] = source[c] + (color[c] - source[c]) * amount;
            }
            pixel[3] = source[3];
        }
    }
}

export_filter!(Tint);
```

**3. 寫套件資訊。** `plugins/examples/tint/manifest.toml`,每項一行 `名稱 = "值"`:

```toml
id = "acme.tint"
version = "1.0"
author = "Acme"
license = "MIT"
interface = "0.1.0"
```

`id` 要和程式裡回報的一樣,只能用小寫英數、`.`、`-`、`_`。`interface` 目前固定是 `0.1.0`。

**4. 建置並打包。** 在 `plugins/` 目錄下執行:

```
cargo build --release --target wasm32-unknown-unknown
python package.py examples/tint
```

套件在 `plugins/target/tint.zip`。

## 安裝與使用

1. **Edit > Preferences > Plug-ins**(編輯 > 偏好設定 > 外掛插件),按 **Install…**,選那個 zip。
2. 重新啟動程式。
3. 新濾鏡在 **Filters > Plug-ins** 下。

移除是在同一頁按 **Remove**;同一個 `id` 再安裝一次就是更新。這些都在重新啟動後生效。

開發中想省去打包,可以把 `.wasm` 直接放進外掛資料夾(Windows:`%APPDATA%\gimp-rust\plug-ins`),重開程式即可。

## 外掛怎麼運作

主程式把影像切成分塊。每一塊呼叫一次 `run`,給你一個**輸入窗口**,你填滿這一塊的輸出 `out`(逐列排列,寬 `window.job.out_width`)。分塊之間可能同時執行,而且不保留任何狀態。

`window.get(x, y)` 讀像素,`(0, 0)` 是這一塊輸出的左上角。超出窗口時取最近的邊緣像素。

像素是 `[紅, 綠, 藍, 透明度]`,各為 0.0–1.0 的浮點數,顏色**沒有**預乘透明度。`linear: false` 給你一般的 sRGB 數值,`linear: true` 給你線性光(模糊、縮放類通常要用線性光)。

你拿不到像素在圖層裡的座標,所以暗角、漸層這類「依位置變化」的效果目前寫不出來。

### 需要看鄰近像素的濾鏡

用 `margin` 宣告要向外看幾個像素,窗口才會包含它們:

```rust
fn margin(args: &[Arg]) -> u32 {
    number(args, "radius", 3.0) as u32
}
```

- 沒宣告就讀不到鄰居,分塊交界會出現接縫。
- 需要看整個圖層時回傳很大的值(`1 << 20`),但每個分塊都會收到整層,大圖會很慢。
- `pointwise` 只有在「結果只由該像素本身決定」時設 `true`。
- 做模糊之類的加總時,顏色要先乘上透明度再相加、最後除回來,否則透明像素的顏色會滲出來(見 `plugins/examples/fast-blur`)。

結果要畫到圖層原本範圍之外時(例如陰影),再實作 `output_growth`,回傳左、上、右、下各長多少;模糊類邊緣不外擴的回 `[0; 4]`。

## 參數

| 預設值型態 | 對話框控制項 |
|---|---|
| `Value::Number`、`Value::Integer` | 滑桿。**一定要給 `range`**,否則不顯示 |
| `Value::Flag` | 開關 |
| `Value::Color` | 黑、白、前景色、背景色的選單 |
| `Value::Text` | 不顯示在對話框,只能用預設值 |

`number(args, 名稱, 預設值)` 讀數值與開關;顏色和文字自己從 `args` 找。沒有下拉列舉,也不能取用第二個圖層。

## 取代內建濾鏡

把 `replaces` 填上內建濾鏡的名稱,例如 `Some("gimp:gaussian-blur-fir".into())`。

- 原本的每個參數都要接受,名稱與型態相同;自己新增的參數要有預設值。對不上的套件無法安裝。
- 模糊類的內建濾鏡有布林參數 `perceptual`,取代它們時也要宣告。使用者開啟時,宿主改給你編碼值(即使你寫了 `linear: true`),程式不用另外處理。
- 安裝後**不會自動取代**。在外掛插件頁勾選 **Use instead of the built-in filter**(取代內建濾鏡),重新啟動後生效。取消勾選就換回內建。
- 選單位置和名稱沿用原本的。
- 存成 XCF 時,非破壞性濾鏡會記下用了哪個外掛版本;開檔時環境不同,狀態列會提示。

完整範例:`plugins/examples/fast-blur`(取代高斯模糊)。

## 翻譯

套件可以附 `i18n/zh_TW.tsv`,一行一條 `英文<TAB>中文`。用在你的濾鏡名稱和參數標籤;主程式已有譯文的字串以主程式為準。

## 限制與除錯

- 每次呼叫最多 1 GiB 記憶體;一個分塊最多算 60 秒。超過或程式 panic,整個操作失敗,影像不會被改到。
- 卡住的外掛要等時間到才會停,按取消不會立刻生效。
- 外掛裡不能開執行緒、讀檔或連網。
- 安裝失敗的原因會顯示在外掛插件頁。啟動時載入失敗的訊息印在主控台,從終端機啟動程式才看得到。
- 模糊類濾鏡在整片單色的圖層上看不出變化,測試時用有細節的影像。

## 分享

把 zip 給對方,從外掛插件頁安裝即可。套件沒有簽章,作者與授權是套件自己填的,請提醒對方只安裝信任來源的外掛。
