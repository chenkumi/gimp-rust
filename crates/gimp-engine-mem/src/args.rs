//! 讀取程序參數(`Args`)的共用函式。

use gimp_engine::Value;
use gimp_engine::extension::Args;

/// 數值參數(浮點或整數),沒有就用 `default`。
pub(crate) fn float_arg(args: &Args, name: &str, default: f64) -> f64 {
    match args.get(name) {
        Some(Value::Float(v)) => *v,
        Some(Value::Int(v)) => *v as f64,
        _ => default,
    }
}

/// 同 [`float_arg`],布林值也算數(0 / 1)。
pub(crate) fn number_arg(args: &Args, name: &str, default: f64) -> f64 {
    match args.get(name) {
        Some(Value::Bool(b)) => *b as i64 as f64,
        _ => float_arg(args, name, default),
    }
}

/// 模糊類濾鏡的 `perceptual`:開啟時在編碼值上算(Photoshop 的做法),預設在線性光(GEGL)。
pub(crate) fn perceptual(args: &Args) -> bool {
    number_arg(args, "perceptual", 0.0) != 0.0
}

/// 同 [`perceptual`],給存成清單的濾鏡參數。
pub(crate) fn perceptual_pairs(args: &[(String, Value)]) -> bool {
    args.iter().any(|(k, v)| k == "perceptual" && matches!(v, Value::Bool(true)))
}

/// 顏色參數的原始分量(不做色彩空間轉換),沒有就用 `default`。
pub(crate) fn color_arg(args: &Args, name: &str, default: [f32; 4]) -> [f32; 4] {
    match args.get(name) {
        Some(Value::Color(c)) => [c.r, c.g, c.b, c.a],
        _ => default,
    }
}
