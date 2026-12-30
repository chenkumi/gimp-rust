# WASM 濾鏡原型

量「第三方濾鏡用 WASM 外掛」的速度代價。和主程式無關,獨立工作區。

- `algo/`:反相與可分離高斯模糊,原生與 WASM 共用同一份原始碼。
- `guest-core/`:主程式直接寫客端記憶體(下限)。
- `guest-wit/`:提議的公開介面(`wit/filter.wit`,元件模型)。
- `host/`:`wasmtime` 52,4096×4096 RGBA f32、256 分塊,開著 epoch 中斷檢查;各版本輸出逐值比對(差 < 1e-5)。

```bash
RUSTFLAGS="-C target-feature=+simd128" cargo build --release --target wasm32-unknown-unknown -p guest-core -p guest-wit --target-dir target/simd
cargo build --release --target wasm32-unknown-unknown -p guest-core -p guest-wit
cargo build --release -p host
./target/release/host.exe target/simd/wasm32-unknown-unknown/release target/wasm32-unknown-unknown/release
```

## 結果(2026-12-30,12 邏輯核心,相對原生的倍數,兩次執行)

原生是 x86-64 基本指令集(SSE2),和主程式的內建濾鏡相同。

| 執行緒 | 濾鏡 | 原生(ms) | WIT + SIMD | 直接寫記憶體 + SIMD | WIT 無 SIMD(一次) |
|---|---|---|---|---|---|
| 1 | 反相 | 110–117 | 2.8–2.9x | 1.9–2.0x | 2.7x |
| 1 | 模糊 σ2 | 1016–1072 | 1.0–1.2x | 0.9x | 1.6x |
| 1 | 模糊 σ8 | 3506–3537 | 1.1–1.2x | 1.0x | 1.5x |
| 12 | 反相 | 113–135 | 1.5–1.9x | 1.2–1.4x | 1.7x |
| 12 | 模糊 σ2 | 217–239 | 1.4–1.7x | 1.2–1.3x | 1.6x |
| 12 | 模糊 σ8 | 610–684 | 1.2–1.3x | 1.0–1.1x | 1.5x |

其他:客端 `.wasm` 約 28 KB;載入編譯約 12 ms;建立一個實例 52 µs。主程式端只有量測程式就有 16.5 MB,
完整建置(fat LTO)597 秒,幾乎都是 `wasmtime`。

## 限制

只有兩個濾鏡、一台機器、合成資料。各版本都含相同的切窗口與寫回成本,會讓倍數偏向 1。
沒有量手寫 AVX2 的原生版,沒有實測中斷無窮迴圈與記憶體上限。
