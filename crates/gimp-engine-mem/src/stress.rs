//! Colors > Tone Mapping > Stress(`gegl:stress`)。
//!
//! 移植自 GEGL(LGPL-3.0-or-later)`operations/common/stress.c` 與 `envelopes.h`:包絡取樣沿用 `c2g.rs`(同一套取樣),
//! 輸出每個通道是像素在包絡上的相對位置:`enhance-shadows` 時 `(pixel − min) / (max − min)`,否則 `pixel / max`;
//! 範圍是 0 時取 0.5。輸出格式是 `RaGaBaA float`(預乘),所以算出的值要除以 alpha 才是圖層的顏色(alpha 為 0 時是透明黑)。
//! 未對齊:與 `c2g.rs` 相同(固定種子的取樣序列、取樣邊界是整個圖層、沒有 OpenCL),見該檔檔頭。

use gimp_engine::extension::{Args, ParamSpec, ParamType, ProcedureContext, ProcedureVersion, ResourceLimits};
use gimp_engine::{Procedure, ProcedureInfo, Result, Value};

use crate::c2g::{envelopes, run_envelope, EnvelopeArgs, Image, Spray};

/// 一個像素的輸出(線性、非預乘 RGBA)。
fn stress_at(img: &Image<'_>, spray: &mut Spray, x: i32, y: i32, o: &EnvelopeArgs) -> [f32; 4] {
    let (min_env, max_env, pixel) = envelopes(img, spray, x, y, o.radius, o.samples, o.iterations);
    let mut out = [0.0f32; 4];
    for c in 0..3 {
        let (base, delta) = if o.enhance_shadows { (min_env[c], max_env[c] - min_env[c]) } else { (0.0, max_env[c]) };
        let v = if delta != 0.0 { (pixel[c] - base) / delta } else { 0.5 };
        // 預乘的 RaGaBaA → 非預乘。
        out[c] = if pixel[3] > 0.0 { v / pixel[3] } else { 0.0 };
    }
    out[3] = pixel[3];
    out
}

pub(crate) struct Stress {
    info: ProcedureInfo,
}

pub(crate) fn stress() -> Stress {
    let int = |name: &str, label: &str, default: i64, range: (f64, f64)| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Int, default: Some(Value::Int(default)), range: Some(range) };
    Stress {
        info: ProcedureInfo {
            name: "gegl:stress".into(),
            version: ProcedureVersion { major: 1, minor: 0 },
            label: "Stress".into(),
            menu_path: vec!["Colors".into(), "Tone Mapping".into(), "Stress".into()],
            params: vec![
                int("radius", "Radius", 300, (2.0, 6000.0)),
                int("samples", "Samples", 5, (2.0, 500.0)),
                int("iterations", "Iterations", 5, (1.0, 1000.0)),
                // GEGL 公開但忽略(同 c2g)。
                ParamSpec { name: "rgamma".into(), label: "Radial gamma".into(), ty: ParamType::Float, default: Some(Value::Float(2.0)), range: Some((0.0, 8.0)) },
                ParamSpec { name: "enhance-shadows".into(), label: "Enhance Shadows".into(), ty: ParamType::Bool, default: Some(Value::Bool(false)), range: None },
            ],
            needs_layer: true,
            effect_capable: false,
            limits: ResourceLimits::default(),
        },
    }
}

impl Procedure for Stress {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        run_envelope(cx, args, "Stress", (5, 5), stress_at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(px: &[[f32; 4]], w: i32, h: i32, x: i32, y: i32, shadows: bool) -> [f32; 4] {
        let img = Image { w, h, px };
        let mut spray = Spray { angle_no: 0, radius_no: 0 };
        stress_at(&img, &mut spray, x, y, &EnvelopeArgs { radius: 40, samples: 8, iterations: 20, enhance_shadows: shadows })
    }

    #[test]
    fn a_flat_color_divides_to_one_or_the_middle_and_alpha_is_kept() {
        // Without a range the max envelope is the pixel itself: pixel / max = 1.
        let flat = vec![[0.5, 0.25, 0.75, 1.0]; 16 * 16];
        assert_eq!(at(&flat, 16, 16, 8, 8, false), [1.0, 1.0, 1.0, 1.0]);
        // With enhance-shadows the range is 0: the middle.
        assert_eq!(at(&flat, 16, 16, 8, 8, true), [0.5, 0.5, 0.5, 1.0]);
        // A black channel has max 0: the middle too.
        let black = vec![[0.0, 0.0, 0.0, 1.0]; 16 * 16];
        assert_eq!(at(&black, 16, 16, 8, 8, false)[..3], [0.5, 0.5, 0.5]);
        // Premultiplied output: a half-transparent flat pixel keeps colour 1 after the division by alpha is undone … (1 / 0.5).
        let half = vec![[0.5, 0.5, 0.5, 0.5]; 16 * 16];
        assert_eq!(at(&half, 16, 16, 8, 8, false), [2.0, 2.0, 2.0, 0.5]);
    }

    #[test]
    fn a_dark_pixel_among_bright_ones_is_stretched_less_than_a_bright_one() {
        // Left half dim, right half bright: the dim side gets a smaller ratio to its envelope maximum.
        let mut px = vec![[0.0; 4]; 32 * 8];
        for y in 0..8 {
            for x in 0..32 {
                px[y * 32 + x] = if x < 16 { [0.2, 0.2, 0.2, 1.0] } else { [0.9, 0.9, 0.9, 1.0] };
            }
        }
        let dim = at(&px, 32, 8, 4, 4, false)[0];
        let bright = at(&px, 32, 8, 28, 4, false)[0];
        assert!(dim < bright, "{dim} {bright}");
    }
}
