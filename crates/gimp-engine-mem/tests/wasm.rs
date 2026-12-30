//! WASM 濾鏡外掛。`tests/data/fast_blur.wasm` 由 `plugins/` 的範例建置而得。用到行程內的全域登記,所以自成一個測試檔。
#![cfg(feature = "wasm")]

use gimp_engine::command::ProcedureCall;
use gimp_engine::{Command, Engine, Value};
use gimp_engine_mem::{choose_implementations, load_plugins, MemEngine};

const NAME: &str = "gimp:gaussian-blur-fir";

fn data() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data")
}

/// 300×300 的棋盤格(跨過分塊邊界)。
fn checkerboard() -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("gimp-rust-wasm-{}.png", std::process::id()));
    let mut encoder = png::Encoder::new(std::fs::File::create(&path).unwrap(), 300, 300);
    encoder.set_color(png::ColorType::Rgb);
    let pixels: Vec<u8> = (0..300 * 300).flat_map(|i| if (i % 300 / 20 + i / 300 / 20) % 2 == 0 { [230, 40, 40] } else { [20, 60, 200] }).collect();
    encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
    path
}

fn blurred() -> Vec<u8> {
    let e = MemEngine::new();
    let doc = e.execute(Command::OpenDocument { path: checkerboard() }).unwrap().created_docs[0];
    let layer = e.document(doc).unwrap().active_layer.unwrap();
    // 指定 FIR(`filter` = 1):內建版自動模式在 σ ≥ 1 時用 IIR 近似,範例外掛一律用 FIR。
    let filter = ProcedureCall { name: NAME.into(), args: vec![("std-dev-x".into(), Value::Float(6.0)), ("std-dev-y".into(), Value::Float(6.0)), ("filter".into(), Value::Int(1))] };
    e.execute(Command::ApplyFilter { doc, layer, filter, region: None }).unwrap();
    e.flatten(doc).unwrap().data
}

#[test]
fn a_wasm_plug_in_replaces_a_built_in_filter_when_chosen() {
    let builtin = blurred();
    let dir = std::env::temp_dir().join(format!("gimp-rust-wasm-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(data().join("fast_blur.wasm"), dir.join("fast_blur.wasm")).unwrap();
    std::fs::write(dir.join("broken.wasm"), b"not wasm").unwrap();
    let loaded = load_plugins(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(loaded.unwrap(), 1, "the broken file is skipped");
    assert_eq!(blurred(), builtin, "loading alone changes nothing");

    choose_implementations([(NAME.to_owned(), "example.fast-blur".to_owned())].into());
    let replaced = blurred();
    let worst = replaced.iter().zip(&builtin).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(worst > 0, "the plug-in did not run");
    assert!(worst <= 4, "the plug-in blur differs too much: {worst}");
}
